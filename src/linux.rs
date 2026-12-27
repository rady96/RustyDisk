//! Reading and changing disks on Linux. Disks are numbered by their device number.
use crate::{
    copy::Res,
    disk::{Disk, Partition, Volume},
    unix::{Found, lock, set_length, space, tool, tool_or, user_command},
};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io,
    os::{fd::AsRawFd, unix::fs::{DirBuilderExt, OpenOptionsExt}},
    path::Path,
    thread::sleep,
    time::Duration,
};

pub const OS: &str = "Linux";
pub const FORMATS: &[(&str, usize)] = &[("ext4", 16), ("btrfs", 200), ("exFAT", 11), ("NTFS", 32), ("FAT32", 11)];

pub fn can_make(fs: &str) -> bool {
    let tool = match fs {
        "FAT32" => return true,
        "ext4" => "mkfs.ext4",
        "btrfs" => "mkfs.btrfs",
        "exFAT" => "mkfs.exfat",
        _ => "mkfs.ntfs",
    };
    std::env::var("PATH").unwrap_or_default().split(':').chain(["/sbin", "/usr/sbin"]).any(|d| Path::new(d).join(tool).exists())
}

pub fn name(index: u32) -> String {
    let link = fs::read_link(format!("/sys/dev/block/{}:{}", index >> 20, index & 0xFFFFF)).unwrap_or_default();
    link.file_name().map_or("a missing disk".into(), |n| n.to_string_lossy().into_owned())
}

fn node(name: &str) -> String {
    format!("/dev/{}", name.replace('!', "/"))
}

pub fn part_path(index: u32, number: u32) -> String {
    let n = name(index);
    match number {
        0 => node(&n),
        _ if n.ends_with(|c: char| c.is_ascii_digit()) => node(&format!("{n}p{number}")),
        _ => node(&format!("{n}{number}")),
    }
}

pub fn open_raw(index: u32, write: bool) -> io::Result<File> {
    OpenOptions::new().read(true).write(write).custom_flags(libc::O_DIRECT).open(node(&name(index)))
}

pub fn flush(f: &File) -> io::Result<()> {
    f.sync_all()
}

pub fn thread_user(uid: u32, gid: u32) -> bool {
    // These affect only the calling thread. They return the old value, so asking twice shows whether it worked.
    unsafe {
        libc::setfsgid(gid);
        libc::setfsuid(uid);
        libc::setfsgid(u32::MAX) as u32 == gid && libc::setfsuid(u32::MAX) as u32 == uid
    }
}

/// lsblk writes KEY="value", with odd characters as \x20.
fn pairs(line: &str) -> HashMap<&str, String> {
    let mut out = HashMap::new();
    let mut rest = line;
    while let Some((key, after)) = rest.split_once("=\"") {
        let Some((value, next)) = after.split_once('"') else { break };
        out.insert(key.trim(), unescape(value, "\\x", 16));
        rest = next;
    }
    out
}

fn unescape(s: &str, mark: &str, base: u32) -> String {
    let digits = if base == 16 { 2 } else { 3 };
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find(mark) {
        out.extend(&rest.as_bytes()[..i]);
        let code = rest.get(i + mark.len()..i + mark.len() + digits).and_then(|d| u8::from_str_radix(d, base).ok());
        match code {
            Some(c) => out.push(c),
            None => out.extend(mark.as_bytes()),
        }
        rest = &rest[i + mark.len() + if code.is_some() { digits } else { 0 }..];
    }
    out.extend(rest.as_bytes());
    String::from_utf8_lossy(&out).into_owned()
}

/// (kernel name, where it is mounted). Swap counts as mounted at "[SWAP]".
fn mounts() -> io::Result<Vec<(String, String)>> {
    let kernel_name = |dev: &str| fs::canonicalize(unescape(dev, "\\", 8)).ok()?.strip_prefix("/dev").ok().map(|p| p.to_string_lossy().replace('/', "!"));
    let mut out = Vec::new();
    for l in fs::read_to_string("/proc/self/mountinfo")?.lines() {
        // "36 35 8:1 / /mnt rw - ext4 /dev/sda1 rw". The number is the truth, because the name can be a made-up
        // one such as /dev/root. Only btrfs hides its number, and then the name is right.
        let Some((first, last)) = l.split_once(" - ") else { continue };
        let (f, dev): (Vec<_>, _) = (first.split(' ').collect(), last.split(' ').nth(1).unwrap_or_default());
        let (Some(number), Some(at)) = (f.get(2), f.get(4)) else { continue };
        let by_number = fs::read_link(format!("/sys/dev/block/{number}")).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
        if let Some(k) = by_number.or_else(|| kernel_name(dev).filter(|_| dev.starts_with("/dev/"))) {
            out.push((k, unescape(at, "\\", 8)));
        }
    }
    for l in fs::read_to_string("/proc/swaps").unwrap_or_default().lines().skip(1) {
        if let Some(dev) = l.split_whitespace().next().and_then(kernel_name) {
            out.push((dev, "[SWAP]".into()));
        }
    }
    Ok(out)
}

/// Each device with the disk it ends up on, following encryption, RAID and LVM.
fn devices() -> io::Result<Vec<(HashMap<String, String>, Vec<String>)>> {
    let text = tool("Could not list the disks", "lsblk", &["-P", "-b", "-o", "KNAME,PKNAME,TYPE,FSTYPE,LABEL,MODEL,SERIAL,RO,HOTPLUG"]).map_err(io::Error::other)?;
    let all: Vec<HashMap<String, String>> = text.lines().map(|l| pairs(l).into_iter().map(|(k, v)| (k.to_string(), v)).collect()).collect();
    let up = |n: &str| all.iter().filter(|r| r["KNAME"] == n).map(|r| r["PKNAME"].clone()).filter(|p| !p.is_empty()).collect::<Vec<_>>();
    Ok(all.iter().map(|r| {
        let (mut roots, mut todo) = (Vec::new(), vec![r["KNAME"].clone()]);
        for _ in 0..64 {
            let Some(n) = todo.pop() else { break };
            let parents = up(&n);
            if parents.is_empty() { roots.push(n) } else { todo.extend(parents) }
        }
        (r.clone(), roots)
    }).collect())
}

fn is_system(mount: &str) -> bool {
    mount == "/" || mount == "[SWAP]" || ["/boot", "/efi", "/usr", "/var", "/home", "/nix", "/opt", "/srv"].iter().any(|m| mount == *m || mount.starts_with(&format!("{m}/")))
}

fn sys(name: &str, file: &str) -> Option<String> {
    fs::read_to_string(format!("/sys/class/block/{name}/{file}")).ok().map(|s| s.trim().to_string())
}

pub fn disks() -> io::Result<Vec<Found>> {
    let (all, mounted) = (devices()?, mounts()?);
    let mut out: Vec<Found> = Vec::new();
    for (r, _) in &all {
        let n = &r["KNAME"];
        if !matches!(r["TYPE"].as_str(), "disk" | "loop") || r["RO"] != "0" || n.starts_with("zram") || n.starts_with("ram") {
            continue;
        }
        let number = |f: &str| sys(n, f).and_then(|s| s.parse::<u64>().ok());
        let Some((major, minor)) = sys(n, "dev").and_then(|d| d.split_once(':').map(|(a, b)| (a.parse::<u32>(), b.parse::<u32>()))) else { continue };
        let (Ok(major), Ok(minor), Some(size)) = (major, minor, number("size")) else { continue };
        let index = major << 20 | minor;
        if out.iter().any(|d| d.index == index) {
            continue;
        }
        let mut vols = HashMap::new();
        for (p, roots) in all.iter().filter(|(p, _)| p["KNAME"] == *n || p["PKNAME"] == *n) {
            debug_assert!(!roots.is_empty());
            let k = &p["KNAME"];
            let at = if k == n { 0 } else { match sys(k, "partition").and_then(|s| s.parse().ok()) { Some(i) => i, None => continue } };
            if p["FSTYPE"].is_empty() {
                continue;
            }
            let fs = match p["FSTYPE"].as_str() { "vfat" => "FAT32", "ntfs" => "NTFS", "exfat" => "exFAT", "crypto_LUKS" => "Encrypted", "LVM2_member" => "LVM", f => f };
            let here: Vec<String> = mounted.iter().filter(|m| m.0 == *k).map(|m| m.1.clone()).collect();
            let (total, free) = here.first().map_or((0, 0), |m| space(m));
            vols.insert(at, Volume { path: node(k), mounts: here, label: p["LABEL"].clone(), fs: fs.into(), total, free, extents: vec![] });
        }
        let on_it = |k: &str| all.iter().any(|(r, roots)| r["KNAME"] == k && roots.contains(n));
        out.push(Found {
            index, size: size * 512, sector: number("queue/logical_block_size").unwrap_or(512), vols,
            model: if r["TYPE"] == "loop" { "Disk image".into() } else { r["MODEL"].trim().to_string() },
            serial: r["SERIAL"].trim().to_string(),
            usb: r["HOTPLUG"] == "1",
            system: mounted.iter().any(|m| is_system(&m.1) && on_it(&m.0)),
        });
    }
    Ok(out)
}

/// Unmounts the disk and claims it. Linux refuses the claim while anything on the disk is in use, including RAID,
/// LVM and encryption, so nothing can be written underneath a file system.
pub fn release(index: u32) -> Res<Option<File>> {
    let n = name(index);
    let fail = |e: io::Error| format!("Could not read the disks: {e}");
    let all = devices().map_err(fail)?;
    let mut here = mounts().map_err(fail)?;
    here.retain(|(k, _)| all.iter().any(|(r, roots)| r["KNAME"] == *k && roots.contains(&n)));
    if let Some((_, at)) = here.iter().find(|m| is_system(&m.1)) {
        return Err(format!("Linux is using {at} on this disk."));
    }
    // Last mounted first, because one can sit inside another.
    for (_, at) in here.iter().rev() {
        tool(&format!("Could not unmount {at}. Close any programs using it and try again"), "umount", &[at])?;
    }
    for _ in 0..12 {
        match OpenOptions::new().read(true).custom_flags(libc::O_EXCL).open(node(&n)) {
            Ok(f) => return Ok(Some(f)),
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => sleep(Duration::from_millis(250)),
            Err(e) => return Err(format!("Could not open {n}: {e}")),
        }
    }
    Err(format!("{n} is in use. If it holds an encrypted, RAID or LVM volume, close that first."))
}

pub fn rescan(index: u32) {
    const BLKRRPART: libc::Ioctl = 0x125F;
    for _ in 0..20 {
        let done = File::open(node(&name(index))).is_ok_and(|f| unsafe { libc::ioctl(f.as_raw_fd(), BLKRRPART) } == 0);
        // udev looks at a disk right after it was written, which makes it busy for a moment.
        let _ = tool("udev", "udevadm", &["settle", "--timeout=10"]);
        if done {
            break;
        }
        sleep(Duration::from_millis(200));
    }
    // Unmounting it was our doing, so put back what the system mounts by itself.
    let used = mounts().unwrap_or_default();
    for l in fs::read_to_string("/etc/fstab").unwrap_or_default().lines().filter(|l| !l.trim_start().starts_with('#')) {
        let Some(at) = l.split_whitespace().nth(1).map(|a| unescape(a, "\\", 8)).filter(|a| a.starts_with('/')) else { continue };
        if !l.contains("noauto") && !used.iter().any(|m| m.1 == at) {
            let _ = tool("mount", "mount", &[&at]);
        }
    }
}

/// Looks for file system errors. With `fix`, repairs them.
pub fn check(index: u32, number: u32, fs: &str, fix: bool) -> Res<String> {
    let dev = part_path(index, number);
    let (program, args): (_, &[&str]) = match (fs, fix) {
        ("ext4" | "ext3" | "ext2", false) => ("e2fsck", &["-f", "-n"]),
        ("ext4" | "ext3" | "ext2", true) => ("e2fsck", &["-f", "-y"]),
        ("FAT32", false) => ("fsck.fat", &["-n"]),
        ("FAT32", true) => ("fsck.fat", &["-a"]),
        ("exFAT", false) => ("fsck.exfat", &["-n"]),
        ("exFAT", true) => ("fsck.exfat", &["-y"]),
        ("NTFS", false) => ("ntfsfix", &["-n"]),
        ("NTFS", true) => ("ntfsfix", &[]),
        ("btrfs", false) => ("btrfs", &["check", "--readonly"]),
        // Its own authors warn against the repair mode.
        ("btrfs", true) => return Err("btrfs partitions can only be checked, not repaired.".into()),
        _ => return Err(format!("{fs} partitions cannot be checked here.")),
    };
    tool_or(if fix { "Not everything could be repaired" } else { "Problems were found" }, program, &[args, &[&dev]].concat(), fix as i32)
}

/// A folder only root can reach, with a partition mounted in it for a moment.
pub(crate) fn mounted<R>(dev: &str, options: &str, f: impl FnOnce(&str) -> Res<R>) -> Res<R> {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = format!("/run/rustydisk-{}-{}", std::process::id(), COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|e| format!("Could not make {dir}: {e}"))?;
    let r = tool("Could not open the partition", "mount", &["-o", options, dev, &dir]).and_then(|_| {
        let r = f(&dir);
        tool("Could not close the partition", "umount", &[&dir]).and(r)
    });
    let _ = fs::remove_dir(&dir);
    r
}

/// Looks for damage first, before anything changes. Then grows the partition before its file system, and shrinks
/// it after, so stopping halfway never cuts off files.
pub fn resize(d: &Disk, p: &Partition, fs: &str, len: u64) -> Res<()> {
    let dev = part_path(d.index, p.number);
    drop(lock(d, p.span)?);
    match fs {
        "ext4" => tool_or("The file system has problems. Repair it first", "e2fsck", &["-f", "-p", &dev], 1)?,
        "NTFS" => tool("The file system has problems. Repair it in Windows first", "ntfsresize", &["--info", "--force", &dev])?,
        "btrfs" => tool("The file system has problems", "btrfs", &["check", "--readonly", &dev])?,
        _ => return Err(format!("{fs} partitions cannot be resized here.")),
    };
    let grow = len > p.span.len;
    if grow {
        set_length(d, p, len)?;
    }
    let fail = if grow { "The partition is larger now, but its file system is not" } else { "It could not be made smaller" };
    match fs {
        "ext4" => tool(fail, "resize2fs", &[&dev, &format!("{}K", len / 1024)])?,
        // After a resize NTFS asks for a check, which only the doubled --force accepts. It was checked above.
        "NTFS" => tool(fail, "ntfsresize", &["--force", "--force", "--size", &len.to_string(), &dev])?,
        _ => mounted(&dev, "rw", |at| tool(fail, "btrfs", &["filesystem", "resize", &if grow { "max".into() } else { len.to_string() }, at]))?,
    };
    let _ = tool("udev", "udevadm", &["settle", "--timeout=10"]);
    if grow { Ok(()) } else { set_length(d, p, len) }
}

pub fn format(index: u32, number: u32, fs: &str, label: &str) -> Res<()> {
    let dev = part_path(index, number);
    let (program, args): (_, &[&str]) = match fs {
        "ext4" => ("mkfs.ext4", &["-F", "-q", "-L", label, &dev]),
        "btrfs" => ("mkfs.btrfs", &["-f", "-q", "-L", label, &dev]),
        "exFAT" => ("mkfs.exfat", &["-L", label, &dev]),
        "NTFS" => ("mkfs.ntfs", &["-Q", "-L", label, &dev]),
        _ => return Err(format!("{fs} is not supported here.")),
    };
    tool("Could not format it", program, args)?;
    let _ = tool("udev", "udevadm", &["settle", "--timeout=10"]);
    Ok(())
}

/// The disks behind a device such as /dev/mapper/home.
pub fn roots(dev: &str) -> Vec<u32> {
    let Ok(real) = fs::canonicalize(dev) else { return vec![] };
    let Some(k) = real.file_name().map(|n| n.to_string_lossy().into_owned()) else { return vec![] };
    devices().unwrap_or_default().into_iter().filter(|(r, _)| r["KNAME"] == k).flat_map(|(_, roots)| roots).filter_map(|n| {
        let (a, b) = sys(&n, "dev")?.split_once(':').map(|(a, b)| (a.parse::<u32>(), b.parse::<u32>()))?;
        Some(a.ok()? << 20 | b.ok()?)
    }).collect()
}

pub fn trash(path: &Path) -> Res<()> {
    let o = user_command("gio").arg("trash").arg("--").arg(path).output().map_err(|e| format!("The Trash needs gio: {e}"))?;
    if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

pub fn elevate() -> Res<bool> {
    let help = "Close this window and start RustyDisk from a terminal with: sudo -E rustydisk";
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // pkexec clears these, and without them a window cannot open.
    let keep = ["DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP", "LANG"];
    let vars = keep.iter().filter_map(|k| std::env::var(k).ok().map(|v| format!("{k}={v}")));
    match std::process::Command::new("pkexec").arg("env").args(vars).arg(exe).status().map(|s| s.code()) {
        // 126 means the person closed the password window.
        Ok(Some(0 | 126)) => Ok(true),
        Ok(_) => Err(format!("It could not start as administrator. {help}")),
        Err(_) => Err(format!("pkexec is not installed, so it cannot ask for your password. {help}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_lsblk_and_the_kernel_print() {
        let p = pairs(r#"KNAME="sda1" LABEL="My\x20disk" MODEL="""#);
        assert_eq!((p["KNAME"].as_str(), p["LABEL"].as_str(), p["MODEL"].as_str()), ("sda1", "My disk", ""));
        assert_eq!(unescape("/media/a\\040b\\", "\\", 8), "/media/a b\\");
        assert!(is_system("/boot/efi") && !is_system("/bootleg") && !is_system("/media/me/home"));
    }
}
