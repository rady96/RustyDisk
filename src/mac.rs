//! Reading and changing disks on macOS, with the help of diskutil.
use crate::{
    copy::Res,
    disk::{Disk, Partition, Volume},
    unix::{Found, space, tool, user_home},
};
use std::{
    collections::HashMap,
    ffi::CStr,
    fs::{self, File, OpenOptions},
    io,
    os::fd::AsRawFd,
    path::Path,
    thread::sleep,
    time::Duration,
};

pub const OS: &str = "macOS";
pub const FORMATS: &[(&str, usize)] = &[("APFS", 200), ("HFS+", 200), ("exFAT", 11), ("FAT32", 11)];

pub fn can_make(_: &str) -> bool {
    true
}

pub fn name(index: u32) -> String {
    format!("disk{index}")
}

pub fn part_path(index: u32, number: u32) -> String {
    if number == 0 { format!("/dev/disk{index}") } else { format!("/dev/disk{index}s{number}") }
}

pub fn open_raw(index: u32, write: bool) -> io::Result<File> {
    OpenOptions::new().read(true).write(write).open(format!("/dev/rdisk{index}"))
}

pub fn flush(f: &File) -> io::Result<()> {
    const DKIOCSYNCHRONIZECACHE: libc::c_ulong = 0x2000_6416;
    if unsafe { libc::ioctl(f.as_raw_fd(), DKIOCSYNCHRONIZECACHE) } == 0 {
        return Ok(());
    }
    // Disk images have no cache to flush.
    match io::Error::last_os_error() {
        e if matches!(e.raw_os_error(), Some(libc::ENOTTY | libc::ENOTSUP)) => Ok(()),
        e => Err(e),
    }
}

pub fn thread_user(uid: u32, gid: u32) -> bool {
    unsafe extern "C" {
        // Affects only the calling thread.
        fn pthread_setugid_np(uid: libc::uid_t, gid: libc::gid_t) -> libc::c_int;
    }
    unsafe { pthread_setugid_np(uid, gid) == 0 && libc::geteuid() == uid }
}

/// The value that follows a key in a property list. Keys nested deeper come later, so the first one wins.
fn value<'a>(plist: &'a str, key: &str) -> Option<&'a str> {
    let after = plist.split_once(&format!("<key>{key}</key>"))?.1.trim_start();
    if after.starts_with("<true/>") {
        return Some("true");
    }
    let (tag, rest) = after.strip_prefix('<')?.split_once('>')?;
    Some(rest.split_once(&format!("</{tag}>"))?.0)
}

fn text(plist: &str, key: &str) -> String {
    value(plist, key).unwrap_or_default().replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&").trim().to_string()
}

fn number(plist: &str, key: &str) -> u64 {
    value(plist, key).and_then(|v| v.parse().ok()).unwrap_or(0)
}

struct Container {
    /// The made-up disk its volumes live on, such as disk3.
    disk: String,
    /// The partitions it is stored on, such as disk0s2.
    stores: Vec<String>,
    label: String,
    total: u64,
    free: u64,
}

fn containers() -> Res<Vec<Container>> {
    let list = tool("Could not list the APFS volumes", "diskutil", &["apfs", "list", "-plist"])?;
    Ok(list.split("<key>APFSContainerUUID</key>").skip(1).map(|c| {
        let (stores, volumes) = c.split_once("<key>Volumes</key>").unwrap_or((c, ""));
        Container {
            disk: text(c, "ContainerReference"),
            stores: stores.split_once("<key>PhysicalStores</key>").map_or(vec![], |s| s.1.split("<key>DeviceIdentifier</key>").skip(1).filter_map(|s| s.split_once("<string>")?.1.split_once("</string>").map(|x| x.0.to_string())).collect()),
            label: text(volumes, "Name"),
            total: number(c, "CapacityCeiling"),
            free: number(c, "CapacityFree"),
        }
    }).collect())
}

/// "disk0s2" and "disk0" are both on disk 0.
fn whole(dev: &str) -> Option<u32> {
    dev.trim_start_matches("/dev/").strip_prefix("disk")?.split('s').next()?.parse().ok()
}

/// The disks macOS runs from.
fn system_disks(all: &[Container]) -> Vec<u32> {
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c"/".as_ptr(), &mut s) } != 0 {
        return vec![];
    }
    let from = unsafe { CStr::from_ptr(s.f_mntfromname.as_ptr()) }.to_string_lossy().into_owned();
    let Some(n) = whole(&from) else { return vec![] };
    match all.iter().find(|c| whole(&c.disk) == Some(n)) {
        Some(c) => c.stores.iter().filter_map(|s| whole(s)).collect(),
        None => vec![n],
    }
}

pub fn disks() -> io::Result<Vec<Found>> {
    let apfs = containers().map_err(io::Error::other)?;
    let system = system_disks(&apfs);
    let mut names: Vec<String> = fs::read_dir("/dev")?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("disk")).collect();
    names.sort();
    // One call for every partition, because asking about each one takes diskutil over a second.
    let list = tool("Could not list the disks", "diskutil", &["list", "-plist"]).map_err(io::Error::other)?;
    let about = |dev: &str| list.split("<key>DeviceIdentifier</key>").skip(1).find(|s| s.trim_start().starts_with(&format!("<string>{dev}</string>"))).unwrap_or("");
    let mut out = Vec::new();
    for n in names.iter().filter(|n| n[4..].bytes().all(|b| b.is_ascii_digit())) {
        let Some(index) = whole(n) else { continue };
        if apfs.iter().any(|c| c.disk == *n) {
            continue;
        }
        // A disk can be unplugged between listing and asking.
        let Ok(i) = tool("Could not read a disk", "diskutil", &["info", "-plist", n]) else { continue };
        if value(&i, "WritableMedia") != Some("true") {
            continue;
        }
        let mut vols = HashMap::new();
        for p in names.iter().filter(|p| whole(p) == Some(index)) {
            let Some(at) = p.strip_prefix(&format!("{n}s")).map_or(Some(0), |s| s.parse().ok()) else { continue };
            let v = if let Some(c) = apfs.iter().find(|c| c.stores.contains(p)) {
                Volume { path: format!("/dev/{p}"), mounts: vec![], label: c.label.clone(), fs: "APFS".into(), total: c.total, free: c.free, extents: vec![] }
            } else {
                let mount = text(about(p), "MountPoint");
                let (total, free) = if mount.is_empty() { (0, 0) } else { space(&mount) };
                Volume { path: format!("/dev/{p}"), mounts: if mount.is_empty() { vec![] } else { vec![mount] }, label: text(about(p), "VolumeName"), fs: String::new(), total, free, extents: vec![] }
            };
            vols.insert(at, v);
        }
        out.push(Found {
            index, model: text(&i, "MediaName"), serial: text(&i, "DiskUUID"), size: number(&i, "Size"), sector: number(&i, "DeviceBlockSize").max(512), vols,
            // If macOS does not say where it runs from, change nothing.
            usb: value(&i, "Internal") == Some("false"),
            system: system.is_empty() || system.contains(&index),
        });
    }
    Ok(out)
}

/// Unmounts the disk and opens it for writing. macOS refuses that while anything on it is mounted, and mounts
/// nothing on it while it stays open. Closing it makes macOS look at the disk again.
pub fn release(index: u32) -> Res<Option<File>> {
    let mut last = String::new();
    for _ in 0..12 {
        for c in containers()?.iter().filter(|c| c.stores.iter().any(|s| whole(s) == Some(index))) {
            tool("A volume is in use. Close any programs using it and try again", "diskutil", &["unmountDisk", &c.disk])?;
        }
        tool("The disk is in use. Close any programs using it and try again", "diskutil", &["unmountDisk", &name(index)])?;
        match open_raw(index, true) {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => last = e.to_string(),
            Ok(f) => return Ok(Some(f)),
            // A disk that cannot be written can still be copied from.
            Err(_) => return Ok(None),
        }
        sleep(Duration::from_millis(250));
    }
    Err(format!("{} is in use. ({last})", name(index)))
}

pub fn rescan(index: u32) {
    // macOS reads the table again by itself once the disk is closed. This also waits for that.
    let _ = tool("mount", "diskutil", &["mountDisk", &name(index)]);
}

/// Looks for file system errors. With `fix`, repairs them.
pub fn check(index: u32, number: u32, _: &str, fix: bool) -> Res<String> {
    let (what, verb) = if fix { ("Not everything could be repaired", "repairVolume") } else { ("Problems were found", "verifyVolume") };
    tool(what, "diskutil", &[verb, &part_path(index, number)])
}

/// Changes the partition and its file system together.
pub fn resize(d: &Disk, p: &Partition, fs: &str, len: u64) -> Res<()> {
    let (dev, size) = (part_path(d.index, p.number), format!("{len}B"));
    let args: &[&str] = if fs == "APFS" { &["apfs", "resizeContainer", &dev, &size] } else { &["resizeVolume", &dev, &size] };
    // Spotlight looking at the drive makes this fail with -69787, but not for long.
    for _ in 0..3 {
        match tool("Could not change the size", "diskutil", args) {
            Err(e) if e.contains("-69787") => std::thread::sleep(std::time::Duration::from_secs(3)),
            r => return r.map(|_| ()),
        }
    }
    tool("Could not change the size", "diskutil", args).map(|_| ())
}

pub fn format(index: u32, number: u32, fs: &str, label: &str) -> Res<()> {
    let kind = match fs { "HFS+" => "JHFS+", "exFAT" => "ExFAT", f => f };
    let label = if label.is_empty() { "Untitled" } else { label };
    let upper = label.to_uppercase();
    let label = if fs == "FAT32" { &upper } else { label };
    tool("Could not format it", "diskutil", &["eraseVolume", kind, label, &part_path(index, number)]).map(|_| ())
}

/// The disks behind a device such as /dev/disk3s5.
pub fn roots(dev: &str) -> Vec<u32> {
    let Some(n) = whole(dev) else { return vec![] };
    match containers().unwrap_or_default().iter().find(|c| whole(&c.disk) == Some(n)) {
        Some(c) => c.stores.iter().filter_map(|s| whole(s)).collect(),
        None => vec![n],
    }
}

/// Runs on a thread that already acts as the person using the app.
pub fn trash(path: &Path) -> Res<()> {
    let (Some(home), Some(file)) = (user_home(), path.file_name()) else { return Err("The Trash was not found.".into()) };
    let folder = home.join(".Trash");
    let mut to = folder.join(file);
    let mut n = 1;
    while to.symlink_metadata().is_ok() {
        n += 1;
        to = folder.join(format!("{n} {}", file.to_string_lossy()));
    }
    fs::rename(path, to).map_err(|e| e.to_string())
}

pub fn elevate() -> Res<bool> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let script = "do shell script \"RUSTYDISK_UID=\" & (system attribute \"RUSTYDISK_UID\") & \" \" & quoted form of (system attribute \"RUSTYDISK_EXE\") & \" >/dev/null 2>&1 &\" with prompt \"RustyDisk needs administrator rights to work with disks.\" with administrator privileges";
    let o = std::process::Command::new("osascript").args(["-e", script]).env("RUSTYDISK_EXE", exe).env("RUSTYDISK_UID", unsafe { libc::getuid() }.to_string()).output().map_err(|e| e.to_string())?;
    let why = String::from_utf8_lossy(&o.stderr);
    // -128 means the person closed the password window.
    if o.status.success() || why.contains("-128") { Ok(true) } else { Err(format!("It could not start as administrator: {}", why.trim())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_property_lists() {
        let p = "<key>Size</key>\n\t<integer>42</integer><key>Name</key><string>A &amp; B</string><key>Ok</key><true/>";
        assert_eq!((number(p, "Size"), text(p, "Name"), value(p, "Ok"), value(p, "No")), (42, "A & B".to_string(), Some("true"), None));
        assert_eq!((whole("/dev/disk3s1s1"), whole("disk12"), whole("tty")), (Some(3), Some(12), None));
    }
}
