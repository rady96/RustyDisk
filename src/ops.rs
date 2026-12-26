//! The pending list. Nothing here touches a disk until `apply`.
use crate::{
    copy::{self, Progress, Res, say},
    disk::{self, Disk, Partition, Style, Volume, snapshot},
    gpt::crc32,
    layout::{MIB, Span, check_fit, human},
    rescue, tools,
};
use std::{path::PathBuf, process::Command};

type Kind = (u32, u16, u16, [u8; 8]);
pub const BASIC: Kind = (0xEBD0A0A2, 0xB9E5, 0x4433, [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7]);
pub const EFI: Kind = (0xC12A7328, 0xF81F, 0x11D2, [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);

/// Partitions are named by where they start, because numbers can change as the list runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Erase,
    Init(Style),
    /// An empty `fs` leaves the contents alone, which brings back a lost partition.
    Create { span: Span, fs: String, label: String, letter: Option<char> },
    Delete { at: u64 },
    Format { at: u64, fs: String, label: String, quick: bool },
    Resize { at: u64, len: u64 },
    Move { at: u64, to: u64 },
    Letter { at: u64, letter: Option<char> },
    Active { at: u64 },
    Wipe { at: Option<u64> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub disk: u32,
    pub op: Op,
}

impl Step {
    pub fn describe(&self) -> String {
        let d = self.disk;
        match &self.op {
            Op::Erase => format!("Erase disk {d}"),
            Op::Init(Style::Mbr) => format!("Set up disk {d} as MBR"),
            Op::Init(_) => format!("Set up disk {d} as GPT"),
            Op::Create { span, fs, .. } => format!("Create a {} {fs} partition on disk {d}", human(span.len)),
            Op::Delete { .. } => format!("Delete a partition on disk {d}"),
            Op::Format { fs, .. } => format!("Format a partition on disk {d} as {fs}"),
            Op::Resize { len, .. } => format!("Resize a partition on disk {d} to {}", human(*len)),
            Op::Move { .. } => format!("Move a partition on disk {d}"),
            Op::Letter { letter: Some(c), .. } => format!("Use letter {c}: for a partition on disk {d}"),
            Op::Letter { .. } => format!("Remove the letter from a partition on disk {d}"),
            Op::Active { .. } => format!("Mark a partition on disk {d} as active"),
            Op::Wipe { at: None } => format!("Overwrite all of disk {d} with zeros"),
            Op::Wipe { .. } => format!("Overwrite a partition on disk {d} with zeros"),
        }
    }
}

fn check_label(fs: &str, label: &str) -> Res<()> {
    let max = match fs {
        "" => 0,
        "NTFS" | "ReFS" => 32,
        "FAT32" | "exFAT" => 11,
        _ => return Err(format!("{fs} is not supported here.")),
    };
    // Windows refuses these characters in names too, but only after the disk has been formatted.
    if label.encode_utf16().count() > max || label.chars().any(|c| c.is_control() || "\"*?/\\|<>:+=;,[]".contains(c)) {
        return Err(format!("Names can have up to {max} characters and no special symbols."));
    }
    Ok(())
}

fn check_letter(c: char) -> Res<()> {
    if c.is_ascii_uppercase() && c > 'B' { Ok(()) } else { Err("Pick a letter from C to Z.".into()) }
}

fn find(d: &Disk, at: u64) -> Res<usize> {
    d.parts.iter().position(|p| p.span.start == at).ok_or("That partition no longer exists.".into())
}

// shortcut: logical partitions can be used and formatted but not created, deleted, moved or resized. Edit their linked tables to lift this.
fn outside_extended(d: &Disk, s: Span) -> Res<()> {
    if d.extended.is_some_and(|e| s.start < e.end() && e.start < s.end()) { Err("Logical partitions on old MBR disks cannot be changed yet.".into()) } else { Ok(()) }
}

/// Refuses changes that would stop the running copy of Windows from working.
pub fn guard(d: &Disk, p: &Partition) -> Res<()> {
    let drive = std::env::var("SystemDrive").unwrap_or("C:".into()).to_uppercase();
    let windows = p.vol.as_ref().is_some_and(|v| v.mounts.iter().any(|m| m.to_uppercase().starts_with(&drive)));
    if windows || (d.system && (d.style == Style::Mbr || p.kind != BASIC)) {
        return Err("Windows needs this partition to run.".into());
    }
    Ok(())
}

/// Checks one step and shows its effect on `d`, without touching the real disk.
pub fn preview(d: &mut Disk, op: &Op) -> Res<()> {
    let whole_disk = matches!(op, Op::Erase | Op::Init(_) | Op::Wipe { at: None });
    if whole_disk && d.system {
        return Err("Windows is running from this disk.".into());
    }
    if !whole_disk && d.style == Style::Raw {
        return Err("Set up this disk first.".into());
    }
    match op {
        Op::Erase | Op::Wipe { at: None } => {
            d.parts.clear();
            d.style = Style::Raw;
        }
        Op::Init(style) => {
            if d.style != Style::Raw || !d.parts.is_empty() || *style == Style::Raw {
                return Err("Only an empty disk can be set up.".into());
            }
            d.style = *style;
            // An estimate: Windows' own numbers replace it once the step has run.
            let end = if *style == Style::Mbr { d.size.min((u32::MAX as u64 + 1) * d.sector) } else { d.size - MIB };
            d.usable = Span { start: MIB, len: end - MIB };
        }
        Op::Create { span, fs, label, letter } => {
            check_label(fs, label)?;
            letter.map_or(Ok(()), check_letter)?;
            check_fit(d.usable, &d.spans(), None, *span, d.sector)?;
            if span.start % MIB != 0 || span.len % MIB != 0 {
                return Err("New partitions must line up to 1 MB.".into());
            }
            outside_extended(d, *span)?;
            if d.style == Style::Mbr && d.parts.len() + d.extended.is_some() as usize >= 4 {
                return Err("An MBR disk can hold four primary partitions.".into());
            }
            let number = d.parts.iter().map(|p| p.number).max().unwrap_or(0) + 1;
            let kind = if d.style == Style::Gpt { BASIC } else { (7, 0, 0, [0; 8]) };
            d.parts.push(Partition { number, span: *span, kind, name: label.clone(), active: false, vol: None });
            d.parts.sort_by_key(|p| p.span.start);
        }
        Op::Delete { at } => {
            let i = find(d, *at)?;
            guard(d, &d.parts[i])?;
            outside_extended(d, d.parts[i].span)?;
            d.parts.remove(i);
        }
        Op::Format { at, fs, label, .. } => {
            check_label(fs, label)?;
            guard(d, &d.parts[find(d, *at)?])?;
        }
        Op::Wipe { at: Some(at) } => {
            if d.system {
                return Err("Partitions on the disk running Windows cannot be wiped.".into());
            }
            guard(d, &d.parts[find(d, *at)?])?;
        }
        Op::Resize { at, len } => {
            let i = find(d, *at)?;
            let old = d.parts[i].span;
            outside_extended(d, Span { start: old.start, len: old.len.max(*len) })?;
            check_fit(d.usable, &d.spans(), Some(i), Span { start: old.start, len: *len }, d.sector)?;
            if old.len.abs_diff(*len) < MIB || old.len.abs_diff(*len) % MIB != 0 {
                return Err("Change the size in steps of 1 MB.".into());
            }
            if let Some(v) = &mut d.parts[i].vol {
                if v.fs != "NTFS" {
                    return Err(format!("Windows can only resize NTFS partitions, and this one is {}.", if v.fs.is_empty() { "not formatted" } else { &v.fs }));
                }
                if *len < v.total - v.free {
                    return Err(format!("The files on it need {}.", human(v.total - v.free)));
                }
                v.free = (v.free + *len).saturating_sub(old.len);
                v.total = (v.total + *len).saturating_sub(old.len);
            }
            d.parts[i].span.len = *len;
        }
        Op::Move { at, to } => {
            let i = find(d, *at)?;
            guard(d, &d.parts[i])?;
            if d.system {
                return Err("Partitions on the disk running Windows can only be moved from the rescue USB.".into());
            }
            let len = d.parts[i].span.len;
            if to == at || to % MIB != 0 {
                return Err("Move partitions in steps of 1 MB.".into());
            }
            check_fit(d.usable, &d.spans(), Some(i), Span { start: *to, len }, d.sector)?;
            outside_extended(d, d.parts[i].span)?;
            outside_extended(d, Span { start: *to, len })?;
            d.parts[i].span.start = *to;
            d.parts.sort_by_key(|p| p.span.start);
        }
        Op::Letter { at, letter } => {
            letter.map_or(Ok(()), check_letter)?;
            guard(d, &d.parts[find(d, *at)?])?;
        }
        Op::Active { at } => {
            find(d, *at)?;
            if d.style != Style::Mbr || d.system {
                return Err("Only partitions on MBR disks that do not run Windows can be marked active.".into());
            }
        }
    }
    Ok(())
}

/// The last lines a Windows tool printed, which is where the reason is.
fn tail(what: &str, output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<_> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    format!("{what}: {}", lines[lines.len().saturating_sub(2)..].join(" "))
}

/// One journal per disk, named by its identity because disk numbers can change between runs.
fn journal_path(d: &Disk) -> Res<PathBuf> {
    let id = crc32(format!("{}|{}|{}", d.model, d.serial, d.size).as_bytes());
    let folder = if tools::in_rescue() {
        // Everything else here lives in memory and is lost with the power.
        let disks = snapshot().map_err(say("Could not read the disks"))?;
        match rescue::usb(&disks) {
            Some((i, root)) if i != d.index => root,
            Some(_) => return Err("Partitions on the rescue USB itself cannot be moved.".into()),
            None => return Err("Plug the rescue USB back in. Progress is saved on it, so a power cut cannot cost you data.".into()),
        }
    } else {
        std::env::var_os("ProgramData").unwrap_or(r"C:\ProgramData".into()).into()
    };
    Ok(folder.join(format!("RustyDisk-move-{id:08x}.journal")))
}

/// A move that was interrupted, if its disk is connected. Running it again finishes it.
pub fn unfinished(disks: &[Disk]) -> Option<Step> {
    disks.iter().find_map(|d| {
        let text = std::fs::read_to_string(journal_path(d).ok()?).ok()?;
        let mut f = text.lines().next()?.rsplit('|');
        let (to, _, at) = (f.next()?.parse().ok()?, f.next()?, f.next()?.parse().ok()?);
        d.parts.iter().any(|p| p.span.start == at).then_some(Step { disk: d.index, op: Op::Move { at, to } })
    })
}

/// The volume at `at`. Windows needs a moment to notice a new partition.
fn wait_for_volume(disk: u32, at: u64) -> Res<(Disk, Volume)> {
    for _ in 0..50 {
        let now = snapshot().map_err(say("Could not read the disks"))?;
        let d = now.into_iter().find(|d| d.index == disk).ok_or("That disk is no longer connected.")?;
        if let Some(v) = d.parts.iter().find(|p| p.span.start == at).and_then(|p| p.vol.clone()) {
            return Ok((d, v));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err("Windows did not recognise the partition. Unplug the disk, plug it in again and retry.".into())
}

fn mbr_type(fs: &str) -> u8 {
    if fs == "FAT32" { 0x0C } else { 7 }
}

fn format(d: &Disk, v: &Volume, span: Span, fs: &str, label: &str, quick: bool) -> Res<()> {
    if fs == "FAT32" {
        copy::format_fat32(d, span, label)?;
    } else {
        // Proves nothing is using it before Windows' formatter forces its way in.
        drop(copy::lock(d, span)?);
        let root = std::env::var("SystemRoot").unwrap_or(r"C:\Windows".into());
        let mut c = Command::new(format!(r"{root}\System32\format.com"));
        c.arg(v.path.trim_end_matches('\\')).args([&format!("/FS:{fs}"), "/V:X", "/Y"]);
        if quick {
            c.arg("/Q");
        }
        let out = c.stdin(std::process::Stdio::null()).output().map_err(say("Could not start the formatter"))?;
        if !out.status.success() {
            return Err(tail("Windows could not format it", &out.stdout));
        }
        disk::set_label(v, label).map_err(say("It was formatted, but could not be named"))?;
    }
    let raw = copy::Raw::disk(d.index, true).map_err(say("Could not open the disk"))?;
    disk::set_mbr(&raw.0, span.start, Some(mbr_type(fs)), false).map_err(say("Could not update the partition table"))
}

fn run(d: &Disk, op: &Op, progress: Progress) -> Res<()> {
    let whole = Span { start: 0, len: d.size };
    let table = "Could not update the partition table";
    let raw = || copy::Raw::disk(d.index, true).map_err(say("Could not open the disk"));
    let part = |at: &u64| find(d, *at).map(|i| &d.parts[i]);
    let vol = |at: &u64| part(at)?.vol.as_ref().ok_or("Windows cannot use this partition.".to_string());
    match op {
        Op::Wipe { at: None } => copy::wipe(d, whole, progress),
        Op::Wipe { at: Some(at) } => copy::wipe(d, part(at)?.span, progress),
        Op::Move { at, to } => copy::move_partition(d, part(at)?.span, *to, copy::Journal { path: &journal_path(d)? }, progress),
        Op::Erase => {
            let _locks = copy::lock(d, whole)?;
            let r = raw()?;
            copy::clear_ends(&r, whole)?;
            r.refresh();
            Ok(())
        }
        Op::Init(style) => {
            let r = raw()?;
            disk::init(&r.0, *style, copy::random_id()).map_err(say(table))?;
            r.refresh();
            Ok(())
        }
        Op::Create { span, fs, label, letter } => {
            let r = raw()?;
            if !fs.is_empty() {
                // Otherwise Windows could mount what an old partition left here.
                copy::clear_ends(&r, *span)?;
            }
            disk::add_partition(&r.0, *span, mbr_type(fs), label, copy::random_id()).map_err(say(table))?;
            r.refresh();
            drop(r);
            let (d, v) = wait_for_volume(d.index, span.start)?;
            if !fs.is_empty() {
                format(&d, &v, *span, fs, label, true)?;
            }
            if letter.is_some() { disk::set_letter(&v, *letter).map_err(say("It was created, but the letter could not be used")) } else { Ok(()) }
        }
        Op::Delete { at } => {
            let _locks = copy::lock(d, part(at)?.span)?;
            let r = raw()?;
            disk::remove_partition(&r.0, *at).map_err(say(table))?;
            r.refresh();
            Ok(())
        }
        Op::Format { at, fs, label, quick } => format(d, vol(at)?, part(at)?.span, fs, label, *quick),
        Op::Resize { at, len } => {
            let p = part(at)?;
            if *len > p.span.len {
                return disk::grow(&raw()?.0, p, vol(at)?, *len, d.sector).map_err(say("Could not make the partition larger"));
            }
            if tools::in_rescue() {
                return tools::shrink_with_diskpart(d.index, p.number, (p.span.len - *len) / MIB);
            }
            // Shrinking may have to move files out of the way, which Windows' storage service does.
            // The size is absolute, so running it twice cannot shrink twice.
            tools::powershell(&format!("Update-HostStorageCache; Resize-Partition -DiskNumber {} -PartitionNumber {} -Size {len}", d.index, p.number)).map(|_| ())
        }
        Op::Letter { at, letter } => disk::set_letter(vol(at)?, *letter).map_err(say("Could not change the letter")),
        Op::Active { at } => disk::set_mbr(&raw()?.0, *at, None, true).map_err(say(table)),
    }
}

#[derive(Default, Clone)]
pub struct Queue {
    pub steps: Vec<Step>,
    /// The disks as they were when the first step was added.
    base: Vec<Disk>,
}

impl Queue {
    /// The disks as they will look once every step has run.
    pub fn result(&self, now: &[Disk]) -> Vec<Disk> {
        let mut disks = if self.steps.is_empty() { now.to_vec() } else { self.base.clone() };
        for s in &self.steps {
            if let Some(d) = disks.iter_mut().find(|d| d.index == s.disk) {
                let _ = preview(d, &s.op);
            }
        }
        disks
    }

    pub fn add(&mut self, now: &[Disk], step: Step) -> Res<()> {
        let mut disks = self.result(now);
        let d = disks.iter_mut().find(|d| d.index == step.disk).ok_or("That disk is no longer connected.")?;
        preview(d, &step.op)?;
        if self.steps.is_empty() {
            self.base = now.to_vec();
        }
        self.steps.push(step);
        Ok(())
    }

    /// Runs the list and removes each finished step. Stops at the first problem.
    pub fn apply(&mut self, progress: &mut dyn FnMut(usize, u64, u64) -> bool) -> Res<()> {
        if tools::in_rescue() && self.base.iter().flat_map(|d| &d.parts).filter_map(|p| p.vol.as_ref()).any(|v| rescue::asleep(v.path.as_ref())) {
            return Err("Windows on this PC is asleep, not shut down, so changing its disks now could destroy files.\nStart Windows, choose Restart (not Shut down), and start from the rescue USB again. Nothing was changed.".into());
        }
        let mut expected = self.base.clone();
        let mut n = 0;
        while let Some(step) = self.steps.first().cloned() {
            let now = snapshot().map_err(say("Could not read the disks"))?;
            let pair = (now.iter().find(|d| d.index == step.disk), expected.iter().find(|d| d.index == step.disk));
            let (Some(d), Some(old)) = pair else { return Err("That disk is no longer connected. Nothing more was changed.".into()) };
            if !d.same_as(old) {
                return Err(format!("Disk {} changed since you planned this. Nothing more was changed.", step.disk));
            }
            preview(&mut d.clone(), &step.op)?;
            run(d, &step.op, &mut |a, b| progress(n, a, b)).map_err(|e| format!("{} failed. {e}", step.describe()))?;
            self.steps.remove(0);
            n += 1;
            expected = snapshot().map_err(say("Could not read the disks"))?;
            self.base = expected.clone();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(system: bool) -> Disk {
        let part = |number, start: u64, len: u64, kind| Partition { number, span: Span { start: start * MIB, len: len * MIB }, kind, name: String::new(), active: false, vol: None };
        Disk {
            index: 1, model: "Test".into(), serial: "1".into(), size: 1000 * MIB, sector: 512, style: Style::Gpt,
            usable: Span { start: MIB, len: 998 * MIB }, parts: vec![part(1, 1, 100, EFI), part(2, 101, 400, BASIC)], extended: None, system,
        }
    }
    fn step(op: Op) -> Step {
        Step { disk: 1, op }
    }
    fn create(start: u64, len: u64, label: &str) -> Op {
        Op::Create { span: Span { start: start * MIB, len: len * MIB }, fs: "NTFS".into(), label: label.into(), letter: Some('T') }
    }

    #[test]
    fn later_steps_see_earlier_ones() {
        let (mut q, now) = (Queue::default(), vec![disk(false)]);
        assert!(q.add(&now, step(create(401, 100, ""))).is_err());
        q.add(&now, step(Op::Resize { at: 101 * MIB, len: 300 * MIB })).unwrap();
        q.add(&now, step(create(401, 100, "New"))).unwrap();
        assert_eq!(q.result(&now)[0].parts.len(), 3);
        assert_eq!(now[0].parts.len(), 2);
    }

    #[test]
    fn preview_updates_free_space() {
        let mut d = disk(false);
        d.parts[1].vol = Some(Volume { path: String::new(), mounts: vec![], label: String::new(), fs: "NTFS".into(), total: 400 * MIB, free: 300 * MIB, extents: vec![] });
        assert!(preview(&mut d, &Op::Resize { at: 101 * MIB, len: 99 * MIB }).is_err());
        preview(&mut d, &Op::Resize { at: 101 * MIB, len: 150 * MIB }).unwrap();
        assert_eq!(d.parts[1].vol.as_ref().unwrap().free, 50 * MIB);
    }

    #[test]
    fn protects_the_windows_disk() {
        let d = disk(true);
        for op in [Op::Erase, Op::Wipe { at: None }, Op::Wipe { at: Some(101 * MIB) }, Op::Delete { at: MIB }, Op::Move { at: 101 * MIB, to: 201 * MIB }] {
            assert!(preview(&mut d.clone(), &op).is_err(), "{op:?}");
        }
    }

    #[test]
    fn refuses_bad_names_before_formatting() {
        for bad in ["a\"\r\nclean", "x\ny", "a\"b", &"n".repeat(33)] {
            assert!(preview(&mut disk(false), &create(600, 100, bad)).is_err());
        }
        assert!(preview(&mut disk(false), &create(600, 100, "Fotos für Mama")).is_ok());
    }

    #[test]
    fn notices_a_changed_disk() {
        let (a, mut b) = (disk(false), disk(false));
        assert!(a.same_as(&b));
        b.parts[1].span.len -= MIB;
        assert!(!a.same_as(&b));
    }
}
