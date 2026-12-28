//! What Linux and macOS share: raw access, reading disks and carrying out steps.
#[cfg(target_os = "linux")]
use crate::linux as system;
#[cfg(target_os = "macos")]
use crate::mac as system;
pub use crate::model::*;
pub use system::{FORMATS, OS, can_make, name, part_path};

use crate::{
    copy::{self, Progress, Res, as_bytes, buffer, say},
    layout::{MIB, Span},
    ops::{BASIC, Job, Op, find},
    recover::boot_sector,
    table::{self, Edit, Kind},
};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, OsStr},
    fs::File,
    io,
    os::{fd::AsRawFd, unix::{ffi::OsStrExt, fs::FileExt, process::CommandExt}},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const LINUX: Kind = (0x0FC63DAF, 0x8483, 0x4772, [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4]);
const HFS: Kind = (0x48465300, 0x0000, 0x11AA, [0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC]);

/// A disk as the system describes it. Its partitions come from the disk itself.
pub(crate) struct Found {
    pub index: u32,
    pub model: String,
    pub serial: String,
    pub size: u64,
    pub sector: u64,
    pub system: bool,
    pub usb: bool,
    /// By partition number. 0 is a file system that fills the disk without a partition table. Without a file
    /// system name, it is looked up on the disk.
    pub vols: HashMap<u32, Volume>,
}

/// A whole disk, opened for raw access.
pub struct Raw(File);

impl Raw {
    pub fn disk(index: u32, write: bool) -> io::Result<Raw> {
        system::open_raw(index, write).map(Raw)
    }
    pub(crate) fn read(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        self.0.read_exact_at(buf, at)
    }
    pub(crate) fn write(&self, at: u64, buf: &[u8]) -> io::Result<()> {
        self.0.write_all_at(buf, at)
    }
    pub(crate) fn flush(&self) -> io::Result<()> {
        system::flush(&self.0)
    }
    /// The system rereads the table when the lock is dropped.
    pub(crate) fn refresh(&self) {}
}

/// Keeps a disk's file systems unmounted. Dropping it makes the system read the disk again.
pub struct Lock {
    index: u32,
    held: Option<File>,
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.held = None;
        system::rescan(self.index);
    }
}

/// Unmounts everything on the disk, or fails if any of it is in use.
pub fn lock(d: &Disk, _: Span) -> Res<Lock> {
    if d.system {
        return Err(format!("{OS} is running from this disk, so it cannot be changed."));
    }
    let held = system::release(d.index)?;
    Ok(Lock { index: d.index, held })
}

/// Runs one of the system's own tools and returns what it printed.
pub(crate) fn tool(what: &str, program: &str, args: &[&str]) -> Res<String> {
    tool_or(what, program, args, 0)
}

/// `ok` is the highest exit code that means success. Checkers use 1 for "found and repaired".
pub(crate) fn tool_or(what: &str, program: &str, args: &[&str], ok: i32) -> Res<String> {
    let started = std::time::Instant::now();
    let out = Command::new(program).args(args).env("LC_ALL", "C").stdin(Stdio::null()).output().map_err(say(what))?;
    if cfg!(debug_assertions) && std::env::var_os("RUSTYDISK_TRACE").is_some() {
        eprintln!("[{:.1?}] {program} {}: {}", started.elapsed(), args.join(" "), out.status);
    }
    if out.status.code().is_some_and(|c| (0..=ok).contains(&c)) {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let text = [out.stdout, out.stderr].concat();
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<_> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    Err(format!("{what}: {}", lines[lines.len().saturating_sub(2)..].join(" ")))
}

/// Total and free bytes of a mounted file system.
pub(crate) fn space(mount: &str) -> (u64, u64) {
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    match CString::new(mount) {
        Ok(p) if unsafe { libc::statvfs(p.as_ptr(), &mut s) } == 0 => (s.f_blocks as u64 * s.f_frsize as u64, s.f_bavail as u64 * s.f_frsize as u64),
        _ => (0, 0),
    }
}

fn read_table(f: &Found) -> io::Result<table::Table> {
    let raw = Raw::disk(f.index, false)?;
    let (mut page, mut one) = (buffer(), buffer());
    let first = as_bytes(&mut page);
    raw.read(0, first)?;
    table::read(first, f.size, f.sector, &mut |at| {
        let b = &mut as_bytes(&mut one)[..f.sector as usize];
        raw.read(at, b)?;
        Ok(b.to_vec())
    })
}

/// Names the file system at `at`. macOS keeps naming one after it was wiped, and takes seconds to do so, so there
/// the disk itself is asked.
fn look(index: u32, at: u64, mut v: Volume) -> Option<Volume> {
    if v.fs.is_empty() {
        let mut page = buffer();
        let b = &mut as_bytes(&mut page)[..4096];
        Raw::disk(index, false).and_then(|r| r.read(at, b)).ok()?;
        v.fs = match boot_sector(b) {
            Some((fs, _)) => fs,
            None if matches!(&b[1024..1026], b"H+" | b"HX") => "HFS+",
            None if b[510..512] == [0x55, 0xAA] && &b[54..57] == b"FAT" => "FAT16",
            None => return None,
        }.into();
    }
    Some(v)
}

pub fn snapshot() -> io::Result<Vec<Disk>> {
    let mut found = system::disks()?;
    found.retain(|f| f.size >= 4 * MIB);
    Ok(found.into_iter().map(|mut f| {
        let mut d = Disk {
            index: f.index, model: std::mem::take(&mut f.model), serial: std::mem::take(&mut f.serial), size: f.size, sector: f.sector,
            style: Style::Raw, usable: Span { start: MIB, len: f.size - MIB }, parts: vec![], extended: None, system: f.system, usb: f.usb,
        };
        // Fills the disk, so nobody mistakes it for an empty one.
        let mut fill = |name: &str, vol| d.parts.push(Partition { number: 0, span: Span { start: 0, len: f.size }, kind: (0, 0, 0, [0; 8]), name: name.into(), active: false, vol });
        match read_table(&f) {
            Err(e) => fill(&format!("Cannot be read: {e}"), None),
            Ok(t) if t.style == Style::Raw => {
                if let Some(v) = f.vols.remove(&0).and_then(|v| look(f.index, 0, v)) {
                    fill("", Some(v));
                }
            }
            Ok(t) => {
                (d.style, d.usable, d.extended, d.parts) = (t.style, t.usable, t.extended, t.parts);
                for p in &mut d.parts {
                    p.vol = f.vols.remove(&p.number).and_then(|v| look(f.index, p.span.start, v));
                }
            }
        }
        d
    }).collect())
}

/// Checked once, before the first step.
pub(crate) fn ready(_: &[Disk], _: &[crate::ops::Step]) -> Res<()> {
    Ok(())
}

pub fn guard(d: &Disk, _: &Partition) -> Res<()> {
    if d.system { Err(format!("{OS} is running from this disk, so it cannot be changed.")) } else { Ok(()) }
}

fn kinds(fs: &str) -> (Kind, u8) {
    match fs {
        "ext4" | "btrfs" => (LINUX, 0x83),
        // macOS claims anything marked as APFS at once, so diskutil has to set that mark while formatting.
        "APFS" | "HFS+" => (HFS, 0xAF),
        "FAT32" => (BASIC, 0x0C),
        _ => (BASIC, 7),
    }
}

fn edit(raw: &Raw, d: &Disk, change: Edit) -> Res<()> {
    let mut page = buffer();
    let b = as_bytes(&mut page);
    raw.read(0, b).map_err(say("Could not read the partition table"))?;
    let writes = table::edit(b, d.size, d.sector, change)?;
    (|| {
        for (at, data) in writes {
            b[..data.len()].copy_from_slice(&data);
            raw.write(at, &b[..data.len()])?;
            raw.flush()?;
        }
        Ok(())
    })().map_err(say::<io::Error>("Could not update the partition table"))
}

fn format(d: &Disk, number: u32, span: Span, fs: &str, label: &str) -> Res<()> {
    // Every Linux can make FAT32 this way, even without extra tools.
    if fs == "FAT32" && cfg!(target_os = "linux") { copy::format_fat32(d, span, label) } else { system::format(d.index, number, fs, label) }
}

pub(crate) fn run(d: &Disk, op: &Op, progress: Progress) -> Res<String> {
    let Op::Tool { at, job } = op else { return change(d, op, progress).map(|_| String::new()) };
    let p = &d.parts[find(d, *at)?];
    let fs = p.vol.as_ref().map_or("", |v| v.fs.as_str());
    if cfg!(target_os = "linux") {
        // The checkers want it unmounted.
        drop(lock(d, p.span)?);
    }
    system::check(d.index, p.number, fs, *job == Job::Repair)
}

fn change(d: &Disk, op: &Op, progress: Progress) -> Res<()> {
    let whole = Span { start: 0, len: d.size };
    let raw = || Raw::disk(d.index, true).map_err(say("Could not open the disk"));
    match op {
        Op::Wipe { at: None } => copy::wipe(d, whole, progress),
        Op::Wipe { at: Some(at) } => copy::wipe(d, d.parts[find(d, *at)?].span, progress),
        Op::Erase => {
            let _lock = lock(d, whole)?;
            copy::clear_ends(&raw()?, whole)
        }
        Op::Init(style) => {
            let _lock = lock(d, whole)?;
            edit(&raw()?, d, Edit::Init(*style, copy::random_id()))
        }
        Op::Create { span, fs, label, .. } => {
            {
                let _lock = lock(d, whole)?;
                let r = raw()?;
                if !fs.is_empty() {
                    // Otherwise the system could mount what an old partition left here.
                    copy::clear_ends(&r, *span)?;
                }
                let (gpt, mbr) = kinds(fs);
                edit(&r, d, Edit::Add(*span, gpt, mbr, label, copy::random_id()))?;
            }
            let now = snapshot().map_err(say("Could not read the disks"))?;
            let number = now.iter().find(|n| n.index == d.index).and_then(|n| n.parts.iter().find(|p| p.span.start == span.start)).ok_or("The new partition did not appear.")?.number;
            wait_for(d.index, number)?;
            if fs.is_empty() { Ok(()) } else { format(d, number, *span, fs, label) }
        }
        Op::Delete { at } => {
            let _lock = lock(d, whole)?;
            edit(&raw()?, d, Edit::Remove(*at))
        }
        Op::Format { at, fs, label, .. } => {
            let p = &d.parts[find(d, *at)?];
            {
                let _lock = lock(d, whole)?;
                let r = raw()?;
                // With the old contents gone, the desktop cannot mount it again before it is formatted.
                copy::clear_ends(&r, p.span)?;
                let (gpt, mbr) = kinds(fs);
                edit(&r, d, Edit::SetKind(*at, gpt, mbr))?;
            }
            wait_for(d.index, p.number)?;
            format(d, p.number, p.span, fs, label)
        }
        Op::Resize { at, len } => {
            let p = &d.parts[find(d, *at)?];
            let fs = p.vol.as_ref().map_or("", |v| v.fs.as_str());
            system::resize(d, p, fs, *len)
        }
        Op::Active { at } => {
            let _lock = lock(d, whole)?;
            edit(&raw()?, d, Edit::Active(*at))
        }
        _ => Err(format!("This is not available on {OS} yet.")),
    }
}

/// Changes where a partition ends in the partition table. Its contents stay as they are.
#[cfg(target_os = "linux")]
pub(crate) fn set_length(d: &Disk, p: &Partition, len: u64) -> Res<()> {
    {
        let _lock = lock(d, p.span)?;
        edit(&Raw::disk(d.index, true).map_err(say("Could not open the disk"))?, d, Edit::Resize(p.span.start, len))?;
    }
    wait_for(d.index, p.number)
}

fn wait_for(index: u32, number: u32) -> Res<()> {
    let node = system::part_path(index, number);
    for _ in 0..50 {
        if Path::new(&node).exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!("{OS} did not recognise the partition. Unplug the disk, plug it in again and retry."))
}

/// The person using the app, when it runs as root.
pub fn user() -> Option<(u32, u32)> {
    if unsafe { libc::geteuid() } != 0 {
        return None;
    }
    let uid = ["RUSTYDISK_UID", "PKEXEC_UID", "SUDO_UID"].iter().find_map(|n| std::env::var(n).ok()?.parse::<u32>().ok())?;
    let p = unsafe { libc::getpwuid(uid) };
    if p.is_null() || uid == 0 { None } else { Some((uid, unsafe { (*p).pw_gid })) }
}

/// Files this app makes belong to the person using it, not to root.
pub(crate) fn give_to_user(f: &File) {
    if let Some((uid, gid)) = user() {
        unsafe { libc::fchown(f.as_raw_fd(), uid, gid) };
    }
}

/// From here on, this thread can only touch files the person using the app could touch. Used by everything on
/// the Clean up page, where a planted link could otherwise trick root into deleting the wrong file.
pub fn as_user() -> Res<()> {
    let Some((uid, gid)) = user() else { return Ok(()) };
    if system::thread_user(uid, gid) { Ok(()) } else { Err("Could not switch to your account.".into()) }
}

/// The home folder of the person using the app.
pub fn user_home() -> Option<PathBuf> {
    let Some((uid, _)) = user() else { return std::env::var_os("HOME").map(PathBuf::from) };
    let p = unsafe { libc::getpwuid(uid) };
    if p.is_null() { None } else { Some(OsStr::from_bytes(unsafe { CStr::from_ptr((*p).pw_dir) }.to_bytes()).into()) }
}

/// Starts a program as the person using the app, not as root.
pub fn user_command(program: &str) -> Command {
    let mut c = Command::new(program);
    if let Some((uid, gid)) = user() {
        c.uid(uid).gid(gid);
        if let Some(h) = user_home() {
            c.env("HOME", h);
        }
    }
    c
}

/// The disks a file or folder is on. A file that does not exist yet counts as its folder.
pub fn disks_of(path: &Path) -> Vec<u32> {
    let real = if path.exists() { path } else { path.parent().unwrap_or(path) };
    let Ok(o) = Command::new("df").arg("-P").arg("--").arg(real).env("LC_ALL", "C").output() else { return vec![] };
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    text.lines().nth(1).and_then(|l| l.split_whitespace().next()).map_or(vec![], system::roots)
}

pub fn trash(path: &Path) -> Res<()> {
    system::trash(path)
}

/// Starts the app again as root and waits for it. Ok(true) means this copy has nothing left to do.
pub fn elevate() -> Res<bool> {
    if unsafe { libc::geteuid() } == 0 {
        return Ok(false);
    }
    system::elevate()
}
