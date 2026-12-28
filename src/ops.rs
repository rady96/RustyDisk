//! The pending list. Nothing here touches a disk until `apply`.
use crate::{
    apply::{guard, ready, run},
    copy::{self, Progress, Res, say},
    disk::{self, Disk, FORMATS, OS, Partition, Style, Volume, snapshot},
    layout::{MIB, Span, check_fit, gaps, human},
    maker::{self, Make},
};
use std::path::PathBuf;

type Kind = (u32, u16, u16, [u8; 8]);
pub const BASIC: Kind = (0xEBD0A0A2, 0xB9E5, 0x4433, [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7]);
pub const EFI: Kind = (0xC12A7328, 0xF81F, 0x11D2, [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);

/// File systems whose partitions can change size with the files still in them.
pub const RESIZABLE: &[&str] = if cfg!(windows) { &["NTFS"] } else if cfg!(target_os = "macos") { &["APFS", "HFS+"] } else { &["ext4", "btrfs", "NTFS"] };

/// Work on one partition that the system's own tools do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Job {
    Check,
    Repair,
    ToNtfs,
    Optimize,
    /// BitLocker.
    Encrypt,
    Decrypt,
    RepairBoot,
}

/// What can take the place of everything on a disk.
#[derive(Clone, Debug, PartialEq)]
pub enum With {
    Clone(Box<Disk>),
    Image(PathBuf),
    Iso(PathBuf),
    /// Uses this drive letter while it is made.
    Rescue(char),
    Usb(Box<Make>),
}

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
    /// Writes to every spot of a disk and reads it back.
    Prove,
    /// Erases a disk and gives it one partition of full size.
    FormatDisk { style: Style, fs: String, label: String, letter: Option<char> },
    Replace(With),
    /// Converts the disk Windows runs from, keeping its files.
    ToGpt,
    Tool { at: u64, job: Job },
}

impl Op {
    /// Replaces everything on the disk.
    pub fn takes_disk(&self) -> bool {
        matches!(self, Op::Erase | Op::Prove | Op::Wipe { at: None } | Op::FormatDisk { .. } | Op::Replace(_))
    }

    pub fn loses_files(&self) -> bool {
        self.takes_disk() || matches!(self, Op::Delete { .. } | Op::Format { .. } | Op::Wipe { .. })
    }

    /// The partition it is about, if that exists already.
    fn part(&self) -> Option<u64> {
        match self {
            Op::Delete { at } | Op::Format { at, .. } | Op::Resize { at, .. } | Op::Move { at, .. } | Op::Letter { at, .. } | Op::Active { at } | Op::Tool { at, .. } => Some(*at),
            Op::Wipe { at } => *at,
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub disk: u32,
    pub op: Op,
}

impl Step {
    pub fn describe(&self) -> String {
        let d = disk::name(self.disk);
        match &self.op {
            Op::Erase => format!("Erase {d}"),
            Op::Init(Style::Mbr) => format!("Set up {d} as MBR"),
            Op::Init(_) => format!("Set up {d} as GPT"),
            Op::Create { span, fs, .. } => format!("Create a {} {fs} partition on {d}", human(span.len)),
            Op::Delete { .. } => format!("Delete a partition on {d}"),
            Op::Format { fs, .. } => format!("Format a partition on {d} as {fs}"),
            Op::Resize { len, .. } => format!("Resize a partition on {d} to {}", human(*len)),
            Op::Move { .. } => format!("Move a partition on {d}"),
            Op::Letter { letter: Some(c), .. } => format!("Use letter {c}: for a partition on {d}"),
            Op::Letter { .. } => format!("Remove the letter from a partition on {d}"),
            Op::Active { .. } => format!("Mark a partition on {d} as active"),
            Op::Wipe { at: None } => format!("Wipe all of {d} with zeros"),
            Op::Wipe { .. } => format!("Wipe a partition on {d} with zeros"),
            Op::Prove => format!("Test every spot of {d}"),
            Op::FormatDisk { fs, .. } => format!("Format all of {d} as {fs}"),
            Op::Replace(With::Clone(from)) => format!("Clone {} onto {d}", disk::name(from.index)),
            Op::Replace(With::Image(f)) => format!("Restore {} onto {d}", file_name(f)),
            Op::Replace(With::Iso(f)) => format!("Write {} to {d}", file_name(f)),
            Op::Replace(With::Rescue(_)) => format!("Turn {d} into a rescue USB"),
            Op::Replace(With::Usb(m)) => format!("Turn {d} into a {} from {}", m.describe(), file_name(&m.iso)),
            Op::ToGpt => format!("Convert {d} to GPT"),
            Op::Tool { job, .. } => match job {
                Job::Check => format!("Check a partition on {d} for errors"),
                Job::Repair => format!("Check and repair a partition on {d}"),
                Job::ToNtfs => format!("Convert a partition on {d} to NTFS"),
                Job::Optimize => format!("Optimize a partition on {d}"),
                Job::Encrypt => format!("Turn BitLocker on for a partition on {d}"),
                Job::Decrypt => format!("Turn BitLocker off for a partition on {d}"),
                Job::RepairBoot => format!("Repair the startup files of Windows on a partition on {d}"),
            },
        }
    }

    /// The same, but says which partition. `d` is the disk as it is just before this step.
    pub fn describe_on(&self, d: &Disk) -> String {
        let title = self.op.part().and_then(|at| find(d, at).ok()).map(|i| d.parts[i].title());
        match title {
            Some(t) => self.describe().replacen("a partition", &t, 1),
            None => self.describe(),
        }
    }
}

fn file_name(f: &std::path::Path) -> String {
    f.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// What a freshly formatted partition will show.
fn empty_volume(fs: &str, label: &str, letter: Option<char>, len: u64) -> Option<Volume> {
    (!fs.is_empty()).then(|| Volume { path: String::new(), mounts: letter.map(|c| format!("{c}:\\")).into_iter().collect(), label: label.into(), fs: fs.into(), total: len, free: len, extents: vec![] })
}

/// An estimate of what partitions can use: the system's own numbers replace it once the step has run.
fn usable(d: &Disk, style: Style) -> Span {
    let end = if style == Style::Mbr { d.size.min((u32::MAX as u64 + 1) * d.sector) } else { d.size - MIB };
    Span { start: MIB, len: end - MIB }
}

/// The steps that format a whole disk. The last one depends on what the first two leave, so it is worked out late.
fn full_size(d: &Disk, fs: &str, label: &str, letter: Option<char>) -> Res<Op> {
    let span = gaps(d.usable, &d.spans()).into_iter().max_by_key(|g| g.len).ok_or("The disk is too small.")?;
    Ok(Op::Create { span, fs: fs.into(), label: label.into(), letter })
}

fn check_label(fs: &str, label: &str) -> Res<()> {
    let max = if fs.is_empty() { 0 } else { FORMATS.iter().find(|f| f.0 == fs).ok_or(format!("{fs} is not supported here."))?.1 };
    // ext4 counts bytes, Windows counts characters.
    let len = if cfg!(windows) { label.encode_utf16().count() } else { label.len() };
    // Windows refuses these characters in names too, but only after the disk has been formatted.
    if len > max || label.chars().any(|c| c.is_control() || "\"*?/\\|<>:+=;,[]".contains(c)) {
        return Err(format!("Names can have up to {max} characters and no special symbols."));
    }
    Ok(())
}

fn check_letter(c: char) -> Res<()> {
    if c.is_ascii_uppercase() && c > 'B' { Ok(()) } else { Err("Pick a letter from C to Z.".into()) }
}

pub(crate) fn find(d: &Disk, at: u64) -> Res<usize> {
    d.parts.iter().position(|p| p.span.start == at).ok_or("That partition no longer exists.".into())
}

// shortcut: logical partitions can be used and formatted but not created, deleted, moved or resized. Edit their linked tables to lift this.
fn outside_extended(d: &Disk, s: Span) -> Res<()> {
    if d.extended.is_some_and(|e| s.start < e.end() && e.start < s.end()) { Err("Logical partitions on old MBR disks cannot be changed yet.".into()) } else { Ok(()) }
}

/// Checks one step and shows its effect on `d`, without touching the real disk.
pub fn preview(d: &mut Disk, op: &Op) -> Res<()> {
    // shortcut: moving needs a journal and a way to finish after a power cut, which only the Windows app has yet.
    let windows_only = matches!(op, Op::Move { .. } | Op::Letter { .. } | Op::ToGpt | Op::Replace(With::Rescue(_))) || matches!(op, Op::Tool { job, .. } if !matches!(job, Job::Check | Job::Repair));
    if cfg!(unix) && windows_only {
        return Err(format!("This is not available on {OS} yet."));
    }
    if cfg!(unix) && d.system {
        return Err(format!("{OS} is running from this disk, so it cannot be changed."));
    }
    let whole_disk = op.takes_disk() || matches!(op, Op::Init(_));
    if whole_disk && d.system {
        return Err(format!("{OS} is running from this disk."));
    }
    if !whole_disk && d.style == Style::Raw {
        return Err("Set up this disk first.".into());
    }
    match op {
        Op::Erase | Op::Prove | Op::Wipe { at: None } => {
            d.parts.clear();
            d.style = Style::Raw;
        }
        Op::Init(style) => {
            if d.style != Style::Raw || !d.parts.is_empty() || *style == Style::Raw {
                return Err("Only an empty disk can be set up.".into());
            }
            d.style = *style;
            d.usable = usable(d, *style);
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
            if fs == "APFS" && d.style == Style::Mbr {
                return Err("APFS needs a disk set up as GPT.".into());
            }
            let kind = if d.style == Style::Gpt { BASIC } else { (7, 0, 0, [0; 8]) };
            d.parts.push(Partition { number, span: *span, kind, name: label.clone(), active: false, vol: empty_volume(fs, label, *letter, span.len) });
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
            let i = find(d, *at)?;
            guard(d, &d.parts[i])?;
            if fs == "APFS" && d.style == Style::Mbr {
                return Err("APFS needs a disk set up as GPT.".into());
            }
            let p = &mut d.parts[i];
            let mounts = p.vol.take().map_or(vec![], |v| v.mounts);
            p.vol = empty_volume(fs, label, None, p.span.len).map(|v| Volume { mounts, ..v });
        }
        Op::Wipe { at: Some(at) } => {
            if d.system {
                return Err(format!("Partitions on the disk running {OS} cannot be wiped."));
            }
            let i = find(d, *at)?;
            guard(d, &d.parts[i])?;
            if let Some(v) = &mut d.parts[i].vol {
                (v.fs, v.label, v.total, v.free) = (String::new(), String::new(), 0, 0);
            }
        }
        Op::Resize { at, len } => {
            let i = find(d, *at)?;
            let old = d.parts[i].span;
            if cfg!(target_os = "macos") && d.style == Style::Mbr {
                return Err("macOS can only resize partitions on disks set up as GPT.".into());
            }
            outside_extended(d, Span { start: old.start, len: old.len.max(*len) })?;
            check_fit(d.usable, &d.spans(), Some(i), Span { start: old.start, len: *len }, d.sector)?;
            if old.len.abs_diff(*len) < MIB || old.len.abs_diff(*len) % MIB != 0 {
                return Err("Change the size in steps of 1 MB.".into());
            }
            if let Some(v) = &mut d.parts[i].vol {
                if !RESIZABLE.contains(&v.fs.as_str()) {
                    return Err(format!("{OS} can only resize {} partitions, and this one is {}.", RESIZABLE.join(", "), if v.fs.is_empty() { "not formatted" } else { &v.fs }));
                }
                if *len < v.total.saturating_sub(v.free) {
                    return Err(format!("The files on it need {}.", human(v.total - v.free)));
                }
                // Outside Windows, the sizes are only known while it is mounted.
                if v.total > 0 {
                    v.free = (v.free + *len).saturating_sub(old.len);
                    v.total = (v.total + *len).saturating_sub(old.len);
                }
            } else if cfg!(unix) {
                return Err("This partition is not formatted.".into());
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
            let i = find(d, *at)?;
            guard(d, &d.parts[i])?;
            if let Some(v) = &mut d.parts[i].vol {
                v.mounts.retain(|m| m.len() != 3);
                v.mounts.extend(letter.map(|c| format!("{c}:\\")));
            }
        }
        Op::Active { at } => {
            let i = find(d, *at)?;
            if d.style != Style::Mbr || d.system {
                return Err(format!("Only partitions on MBR disks that do not run {OS} can be marked active."));
            }
            outside_extended(d, d.parts[i].span)?;
            d.parts.iter_mut().enumerate().for_each(|(n, p)| p.active = n == i);
        }
        Op::FormatDisk { style, fs, label, letter } => {
            preview(d, &Op::Erase)?;
            preview(d, &Op::Init(*style))?;
            let op = full_size(d, fs, label, *letter)?;
            preview(d, &op)?;
        }
        Op::Replace(With::Clone(from)) => {
            copy::check_clone(from, d)?;
            d.style = from.style;
            d.usable = usable(d, d.style);
            d.extended = from.extended;
            d.parts = from.parts.clone();
            // The copies get letters of their own, or none.
            d.parts.iter_mut().filter_map(|p| p.vol.as_mut()).for_each(|v| v.mounts.clear());
        }
        Op::Replace(with) => {
            if cfg!(target_os = "macos") && matches!(with, With::Usb(_)) {
                return Err("This is not available on macOS yet. Use Write ISO instead.".into());
            }
            let name = match with { With::Image(f) | With::Iso(f) => format!("From {}", file_name(f)), With::Usb(_) => "Bootable USB".into(), _ => "Rescue USB".into() };
            // Its partitions are only known once it is there, so nothing else can be planned on it.
            d.style = Style::Raw;
            d.parts = vec![Partition { number: 0, span: Span { start: 0, len: d.size }, kind: (0, 0, 0, [0; 8]), name, active: false, vol: None }];
        }
        Op::ToGpt => {
            if !d.system || d.style != Style::Mbr {
                return Err("This is for MBR disks that run Windows. This disk does not need it.".into());
            }
            // UEFI would go on starting the old files there, which no longer find Windows.
            if d.parts.iter().any(|p| p.active && p.vol.as_ref().is_some_and(|v| v.fs.starts_with("FAT"))) {
                return Err("Windows on this disk starts from a FAT32 partition, as on portable drives. It would not start any more after this, and new PCs can usually start it as it is.".into());
            }
            d.style = Style::Gpt;
        }
        Op::Tool { at, job } => {
            let i = find(d, *at)?;
            let v = d.parts[i].vol.as_mut().filter(|v| !v.fs.is_empty()).ok_or("This partition is not formatted.")?;
            match job {
                Job::ToNtfs if !v.fs.starts_with("FAT") => return Err("Only FAT partitions can be converted.".into()),
                Job::ToNtfs => v.fs = "NTFS".into(),
                _ => {}
            }
        }
    }
    Ok(())
}

#[derive(Default, Clone)]
pub struct Queue {
    pub steps: Vec<Step>,
    /// What finished steps had to say, such as the result of a check or a recovery key.
    pub notes: Vec<String>,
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

    /// The steps in words, each naming the partition as it will be by then.
    pub fn list(&self) -> Vec<String> {
        let mut disks = self.base.clone();
        self.steps.iter().map(|s| {
            let Some(d) = disks.iter_mut().find(|d| d.index == s.disk) else { return s.describe() };
            let text = s.describe_on(d);
            let _ = preview(d, &s.op);
            text
        }).collect()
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
        ready(&self.base, &self.steps)?;
        let mut expected = self.base.clone();
        let mut n = 0;
        self.notes.clear();
        while let Some(mut step) = self.steps.first().cloned() {
            let now = snapshot().map_err(say("Could not read the disks"))?;
            let pair = (now.iter().find(|d| d.index == step.disk), expected.iter().find(|d| d.index == step.disk));
            let (Some(d), Some(old)) = pair else { return Err("That disk is no longer connected. Nothing more was changed.".into()) };
            if !d.same_as(old) {
                return Err(format!("The partitions on {} changed since you planned this. Nothing more was changed.", disk::name(step.disk)));
            }
            if let Op::Replace(With::Clone(from)) = &mut step.op {
                let same = |v: &[Disk]| v.iter().find(|x| x.index == from.index).cloned();
                match (same(&now), same(&expected)) {
                    (Some(a), Some(b)) if a.same_as(&b) => **from = a,
                    _ => return Err(format!("{} changed since you planned this. Nothing more was changed.", disk::name(from.index))),
                }
            }
            preview(&mut d.clone(), &step.op)?;
            let what = step.describe_on(d);
            let note = carry_out(d, &step.op, &mut |a, b| progress(n, a, b)).map_err(|e| format!("{what} failed. {e}"))?;
            if !note.is_empty() {
                self.notes.push(format!("{what}\n{note}"));
            }
            self.steps.remove(0);
            n += 1;
            expected = snapshot().map_err(say("Could not read the disks"))?;
            self.base = expected.clone();
        }
        Ok(())
    }
}

/// Steps that work the same everywhere. The rest is up to each system.
fn carry_out(d: &Disk, op: &Op, progress: Progress) -> Res<String> {
    let done = |_| String::new();
    match op {
        Op::Replace(With::Clone(from)) => copy::clone_disk(from, d, progress).map(done),
        Op::Replace(With::Image(f)) => copy::restore_image(f, d, progress).map(done),
        Op::Replace(With::Iso(f)) => copy::write_iso(f, d, progress).map(done),
        Op::Replace(With::Usb(m)) => maker::build(d, m, progress),
        Op::Prove => copy::prove(d, progress),
        Op::FormatDisk { style, fs, label, letter } => {
            let again = || snapshot().map_err(say("Could not read the disks"))?.into_iter().find(|n| n.index == d.index).ok_or("That disk is no longer connected.".to_string());
            run(d, &Op::Erase, progress)?;
            run(&again()?, &Op::Init(*style), progress)?;
            let d = again()?;
            run(&d, &full_size(&d, fs, label, *letter)?, progress)
        }
        _ => run(d, op, progress),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(system: bool) -> Disk {
        let part = |number, start: u64, len: u64, kind| Partition { number, span: Span { start: start * MIB, len: len * MIB }, kind, name: String::new(), active: false, vol: None };
        Disk {
            index: 1, model: "Test".into(), serial: "1".into(), size: 1000 * MIB, sector: 512, style: Style::Gpt,
            usable: Span { start: MIB, len: 998 * MIB }, parts: vec![part(1, 1, 100, EFI), part(2, 101, 400, BASIC)], extended: None, system, usb: true,
        }
    }
    fn step(op: Op) -> Step {
        Step { disk: 1, op }
    }
    fn create(start: u64, len: u64, label: &str) -> Op {
        Op::Create { span: Span { start: start * MIB, len: len * MIB }, fs: "exFAT".into(), label: label.into(), letter: if cfg!(windows) { Some('T') } else { None } }
    }

    #[cfg(windows)]
    #[test]
    fn later_steps_see_earlier_ones() {
        let (mut q, now) = (Queue::default(), vec![disk(false)]);
        assert!(q.add(&now, step(create(401, 100, ""))).is_err());
        q.add(&now, step(Op::Resize { at: 101 * MIB, len: 300 * MIB })).unwrap();
        q.add(&now, step(create(401, 100, "New"))).unwrap();
        assert_eq!(q.result(&now)[0].parts.len(), 3);
        assert!(q.add(&now, step(Op::Resize { at: 401 * MIB, len: 90 * MIB })).is_err(), "exFAT cannot be resized");
        q.add(&now, step(Op::Letter { at: 401 * MIB, letter: Some('X') })).unwrap();
        q.add(&now, step(Op::Format { at: 401 * MIB, fs: "FAT32".into(), label: "Old".into(), quick: true })).unwrap();
        q.add(&now, step(Op::Tool { at: 401 * MIB, job: Job::ToNtfs })).unwrap();
        assert!(q.list()[4].contains("Convert partition X: Old (100.0 MB)"), "{:?}", q.list());
        assert_eq!(now[0].parts.len(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn preview_updates_free_space() {
        let mut d = disk(false);
        d.parts[1].vol = Some(crate::model::Volume { path: String::new(), mounts: vec![], label: String::new(), fs: "NTFS".into(), total: 400 * MIB, free: 300 * MIB, extents: vec![] });
        assert!(preview(&mut d, &Op::Resize { at: 101 * MIB, len: 99 * MIB }).is_err());
        preview(&mut d, &Op::Resize { at: 101 * MIB, len: 150 * MIB }).unwrap();
        assert_eq!(d.parts[1].vol.as_ref().unwrap().free, 50 * MIB);
    }

    #[test]
    fn protects_the_windows_disk() {
        let d = disk(true);
        let other = Disk { index: 2, ..disk(false) };
        for op in [Op::Erase, Op::FormatDisk { style: Style::Gpt, fs: "exFAT".into(), label: String::new(), letter: None }, Op::Replace(With::Clone(Box::new(other))), Op::Replace(With::Iso("a.iso".into())), Op::Wipe { at: None }, Op::Wipe { at: Some(101 * MIB) }, Op::Delete { at: MIB }, Op::Move { at: 101 * MIB, to: 201 * MIB }] {
            assert!(preview(&mut d.clone(), &op).is_err(), "{op:?}");
        }
    }

    #[test]
    fn a_whole_disk_can_be_formatted_or_replaced_in_one_step() {
        let now = vec![disk(false), Disk { index: 2, size: 2000 * MIB, ..disk(false) }];
        for style in [Style::Gpt, Style::Mbr] {
            let mut q = Queue::default();
            q.add(&now, step(Op::FormatDisk { style, fs: "exFAT".into(), label: "All".into(), letter: None })).unwrap();
            let d = &q.result(&now)[0];
            assert_eq!((d.style, d.parts.len(), d.parts[0].span.start), (style, 1, MIB));
            assert!(d.parts[0].span.len >= 998 * MIB && d.room_after(&d.parts[0]) == 0);
            // Later steps see the new partition, and the list names it.
            q.add(&now, step(Op::Delete { at: MIB })).unwrap();
            assert!(q.list()[1].contains("partition All ("), "{:?}", q.list());
        }
        let mut q = Queue::default();
        q.add(&now, Step { disk: 2, op: Op::Replace(With::Clone(Box::new(now[0].clone()))) }).unwrap();
        assert_eq!(q.result(&now)[1].spans(), now[0].spans());
        assert!(q.add(&now, Step { disk: 1, op: Op::Replace(With::Clone(Box::new(now[0].clone()))) }).is_err(), "onto itself");
        q.add(&now, step(Op::Replace(With::Image("a.rdimg".into())))).unwrap();
        for op in [Op::Init(Style::Gpt), create(600, 100, ""), Op::Delete { at: 0 }] {
            assert!(q.add(&now, step(op)).is_err(), "nothing can be planned on a disk that is not there yet");
        }
        q.add(&now, step(Op::Erase)).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn converts_only_a_windows_that_starts_afterwards() {
        let old = |fs: &str| {
            let mut d = disk(true);
            (d.style, d.parts[0].active) = (Style::Mbr, true);
            d.parts[0].vol = Some(crate::model::Volume { path: String::new(), mounts: vec![], label: String::new(), fs: fs.into(), total: 100 * MIB, free: 50 * MIB, extents: vec![] });
            d
        };
        assert!(preview(&mut old("NTFS"), &Op::ToGpt).is_ok());
        assert!(preview(&mut old("FAT32"), &Op::ToGpt).unwrap_err().contains("portable"));
        assert!(preview(&mut disk(true), &Op::ToGpt).is_err(), "it is GPT already");
    }

    #[test]
    fn knows_how_far_a_partition_can_grow() {
        let mut d = disk(false);
        let room = |d: &Disk, i: usize| d.room_after(&d.parts[i]) / MIB;
        assert_eq!((room(&d, 0), room(&d, 1)), (0, 498));
        d.extended = Some(Span { start: 601 * MIB, len: 300 * MIB });
        assert_eq!(room(&d, 1), 100);
        d.extended = Some(Span { start: 101 * MIB, len: 700 * MIB });
        assert_eq!(room(&d, 1), 0);
    }

    #[test]
    fn refuses_bad_names_before_formatting() {
        for bad in ["a\"\r\nclean", "x\ny", "a\"b", &"n".repeat(33)] {
            assert!(preview(&mut disk(false), &create(600, 100, bad)).is_err());
        }
        assert!(preview(&mut disk(false), &create(600, 100, "Für Mama")).is_ok());
    }

    #[test]
    fn notices_a_changed_disk() {
        let (a, mut b) = (disk(false), disk(false));
        assert!(a.same_as(&b));
        b.parts[1].span.len -= MIB;
        assert!(!a.same_as(&b));
    }
}
