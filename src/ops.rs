//! The pending list. Nothing here touches a disk until `apply`.
use crate::{
    apply::{guard, ready, run},
    copy::{Res, say},
    disk::{self, Disk, FORMATS, OS, Partition, Style, snapshot},
    layout::{MIB, Span, check_fit, human},
};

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
            Op::Wipe { at: None } => format!("Overwrite all of {d} with zeros"),
            Op::Wipe { .. } => format!("Overwrite a partition on {d} with zeros"),
        }
    }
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
    // shortcut: outside Windows these need each file system's own tools and are not built yet.
    if cfg!(unix) && matches!(op, Op::Resize { .. } | Op::Move { .. } | Op::Letter { .. } | Op::Active { .. }) {
        return Err(format!("This is not available on {OS} yet."));
    }
    if cfg!(unix) && d.system {
        return Err(format!("{OS} is running from this disk, so it cannot be changed."));
    }
    let whole_disk = matches!(op, Op::Erase | Op::Init(_) | Op::Wipe { at: None });
    if whole_disk && d.system {
        return Err(format!("{OS} is running from this disk."));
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
            if fs == "APFS" && d.style == Style::Mbr {
                return Err("APFS needs a disk set up as GPT.".into());
            }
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
            if fs == "APFS" && d.style == Style::Mbr {
                return Err("APFS needs a disk set up as GPT.".into());
            }
        }
        Op::Wipe { at: Some(at) } => {
            if d.system {
                return Err(format!("Partitions on the disk running {OS} cannot be wiped."));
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
        ready(&self.base)?;
        let mut expected = self.base.clone();
        let mut n = 0;
        while let Some(step) = self.steps.first().cloned() {
            let now = snapshot().map_err(say("Could not read the disks"))?;
            let pair = (now.iter().find(|d| d.index == step.disk), expected.iter().find(|d| d.index == step.disk));
            let (Some(d), Some(old)) = pair else { return Err("That disk is no longer connected. Nothing more was changed.".into()) };
            if !d.same_as(old) {
                return Err(format!("The partitions on {} changed since you planned this. Nothing more was changed.", disk::name(step.disk)));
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
    #[cfg(windows)]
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
        for op in [Op::Erase, Op::Wipe { at: None }, Op::Wipe { at: Some(101 * MIB) }, Op::Delete { at: MIB }, Op::Move { at: 101 * MIB, to: 201 * MIB }] {
            assert!(preview(&mut d.clone(), &op).is_err(), "{op:?}");
        }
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
