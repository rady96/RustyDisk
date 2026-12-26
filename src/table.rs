//! Reads and edits partition tables directly. Windows has its own way to do this, so only Linux and macOS use it.
use crate::{
    gpt::{self, entries_len, refit},
    layout::{MIB, Span},
    model::{Partition, Style},
};
use std::io;

pub type Kind = (u32, u16, u16, [u8; 8]);
const ENTRIES: usize = 128 * 128;

pub struct Table {
    pub style: Style,
    pub usable: Span,
    pub extended: Option<Span>,
    pub parts: Vec<Partition>,
}

pub enum Edit<'a> {
    /// Layout and disk id.
    Init(Style, [u8; 16]),
    /// Type for GPT, type for MBR, name and id.
    Add(Span, Kind, u8, &'a str, [u8; 16]),
    Remove(u64),
    SetKind(u64, Kind, u8),
    /// Start and new length.
    Resize(u64, u64),
    /// Marks what old PCs start from. Only MBR disks have this.
    Active(u64),
}

/// Bytes to write, in this order.
pub type Writes = Vec<(u64, Vec<u8>)>;

fn n32(b: &[u8], o: usize) -> u64 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as u64
}
fn n64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn kind_bytes(k: Kind) -> [u8; 16] {
    let mut b = [0; 16];
    b[..4].copy_from_slice(&k.0.to_le_bytes());
    b[4..6].copy_from_slice(&k.1.to_le_bytes());
    b[6..8].copy_from_slice(&k.2.to_le_bytes());
    b[8..].copy_from_slice(&k.3);
    b
}

/// The four MBR slots as (slot, active, type, first sector, sectors), or None if this is not a partition table.
fn slots(b: &[u8]) -> Option<Vec<(usize, bool, u8, u64, u64)>> {
    if b[510..512] != [0x55, 0xAA] {
        return None;
    }
    // A file system written straight to the disk ends its first sector the same way.
    if &b[3..11] == b"NTFS    " || &b[3..11] == b"EXFAT   " || &b[82..87] == b"FAT32" || &b[54..57] == b"FAT" {
        return None;
    }
    let all: Vec<_> = (0..4).map(|i| 446 + i * 16).map(|o| (o, b[o], b[o + 4], n32(b, o + 8), n32(b, o + 12))).collect();
    if all.iter().any(|s| s.1 & 0x7F != 0) {
        return None;
    }
    Some(all.into_iter().enumerate().filter(|(_, s)| s.2 != 0 && s.4 != 0).map(|(i, s)| (i, s.1 == 0x80, s.2, s.3, s.4)).collect())
}

/// `first` is the disk's first megabyte. `sector_at` reads one more sector, for logical partitions.
pub fn read(first: &[u8], size: u64, sector: u64, sector_at: &mut dyn FnMut(u64) -> io::Result<Vec<u8>>) -> io::Result<Table> {
    let s = sector as usize;
    let mut t = Table { style: Style::Raw, usable: Span { start: MIB, len: size.saturating_sub(MIB) }, extended: None, parts: vec![] };
    let Some(slots) = slots(first) else { return Ok(t) };
    let part = |number, start: u64, count: u64, kind, active| Partition { number, span: Span { start: start * sector, len: count * sector }, kind, name: String::new(), active, vol: None };
    let header = &first[s..2 * s];
    if slots.iter().any(|x| x.2 == 0xEE) && let Ok(len) = entries_len(header) && n64(header, 72) == 2 {
        t.style = Style::Gpt;
        let (from, to) = (n64(header, 40) * sector, (n64(header, 48) + 1) * sector);
        t.usable = Span { start: from, len: to.min(size).saturating_sub(from) };
        for (i, e) in first[2 * s..2 * s + len].chunks(128).enumerate().filter(|(_, e)| e[..16] != [0; 16]) {
            let (a, b) = (n64(e, 32), n64(e, 40));
            if a > b || b >= size / sector {
                return Err(io::Error::other("The partition table is damaged."));
            }
            let kind = (n32(e, 0) as u32, n32(e, 4) as u16, (n32(e, 4) >> 16) as u16, e[8..16].try_into().unwrap());
            let mut p = part(i as u32 + 1, a, b - a + 1, kind, false);
            p.name = String::from_utf16_lossy(&e[56..128].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect::<Vec<_>>());
            t.parts.push(p);
        }
        t.parts.sort_by_key(|p| p.span.start);
        return Ok(t);
    }
    t.style = Style::Mbr;
    t.usable.len = size.min((u32::MAX as u64 + 1) * sector).saturating_sub(MIB);
    for (i, active, kind, at, count) in slots {
        if !matches!(kind, 5 | 0xF | 0x85) {
            t.parts.push(part(i as u32 + 1, at, count, (kind as u32, 0, 0, [0; 8]), active));
            continue;
        }
        t.extended = Some(Span { start: at * sector, len: count * sector });
        // Each logical partition sits behind its own small table, which points to the next one.
        let (mut next, mut number) = (at, 5);
        while number < 64 {
            let Some(links) = self::slots(&sector_at(next * sector)?) else { break };
            if let Some(l) = links.iter().find(|l| l.0 == 0) {
                t.parts.push(part(number, next + l.3, l.4, (l.2 as u32, 0, 0, [0; 8]), false));
                number += 1;
            }
            match links.iter().find(|l| l.0 == 1) {
                Some(l) if at + l.3 > next => next = at + l.3,
                _ => break,
            }
        }
    }
    t.parts.sort_by_key(|p| p.span.start);
    Ok(t)
}

/// Works out what an edit writes. The backup goes first, so one of the two tables is whole at any moment.
pub fn edit(first: &[u8], size: u64, sector: u64, change: Edit) -> Result<Writes, String> {
    let (s, sectors) = (sector as usize, size / sector);
    let gone = || "That partition no longer exists.".to_string();
    if let Edit::Init(style, disk_id) = &change {
        let mut mbr = vec![0; s];
        mbr[510..512].copy_from_slice(&[0x55, 0xAA]);
        if *style == Style::Mbr {
            mbr[440..444].copy_from_slice(&disk_id[..4]);
            return Ok(vec![(0, mbr)]);
        }
        mbr[447..462].copy_from_slice(&[0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0, 0, 0, 0, 0]);
        mbr[458..462].copy_from_slice(&u32::try_from(sectors - 1).unwrap_or(u32::MAX).to_le_bytes());
        let entries = vec![0; ENTRIES];
        let mut h = vec![0; s];
        h[..8].copy_from_slice(b"EFI PART");
        h[10] = 1;
        h[12] = 92;
        h[40..48].copy_from_slice(&(2 + ENTRIES.div_ceil(s) as u64).to_le_bytes());
        h[56..72].copy_from_slice(disk_id);
        h[72] = 2;
        h[80] = 128;
        h[84] = 128;
        gpt::seal(&mut h, &entries);
        return gpt_writes(mbr, &h, entries, sectors, s);
    }
    let Some(slots) = slots(first) else { return Err("Set up this disk first.".into()) };
    if slots.iter().any(|x| x.2 == 0xEE) {
        let mut h = first[s..2 * s].to_vec();
        let len = entries_len(&h)?;
        let mut entries = first[2 * s..2 * s + len].to_vec();
        if n64(&h, 72) != 2 || gpt::crc32(&entries) as u64 != n32(&h, 88) {
            return Err("The partition table is damaged.".into());
        }
        let used = |e: &[u8]| e[..16] != [0; 16];
        let at = |entries: &mut Vec<u8>, at: u64| entries.chunks(128).position(|e| used(e) && n64(e, 32) * sector == at).map(|i| i * 128).ok_or_else(gone);
        match change {
            Edit::Add(span, kind, _, name, id) => {
                let i = entries.chunks(128).position(|e| !used(e)).ok_or("The partition table is full.")? * 128;
                let e = &mut entries[i..i + 128];
                e[..16].copy_from_slice(&kind_bytes(kind));
                e[16..32].copy_from_slice(&id);
                e[32..40].copy_from_slice(&(span.start / sector).to_le_bytes());
                e[40..48].copy_from_slice(&(span.end() / sector - 1).to_le_bytes());
                for (slot, c) in e[56..128].chunks_mut(2).zip(name.encode_utf16()) {
                    slot.copy_from_slice(&c.to_le_bytes());
                }
            }
            Edit::Remove(from) => {
                let i = at(&mut entries, from)?;
                entries[i..i + 128].fill(0);
            }
            Edit::SetKind(from, kind, _) => {
                let i = at(&mut entries, from)?;
                entries[i..i + 16].copy_from_slice(&kind_bytes(kind));
            }
            Edit::Resize(from, len) => {
                let i = at(&mut entries, from)?;
                entries[i + 40..i + 48].copy_from_slice(&((from + len) / sector - 1).to_le_bytes());
            }
            Edit::Active(_) => return Err("Only partitions on MBR disks can be marked active.".into()),
            Edit::Init(..) => unreachable!(),
        }
        gpt::seal(&mut h, &entries);
        return gpt_writes(first[..s].to_vec(), &h, entries, sectors, s);
    }
    let mut mbr = first[..s].to_vec();
    let at = |from: u64| slots.iter().find(|x| x.3 * sector == from).map(|x| 446 + x.0 * 16).ok_or_else(gone);
    let big = |n: u64| u32::try_from(n / sector).map_err(|_| "MBR disks cannot use space past 2 TB.");
    match change {
        Edit::Add(span, _, kind, ..) => {
            let i = (0..4).find(|i| mbr[446 + i * 16 + 4] == 0).ok_or("An MBR disk can hold four primary partitions.")?;
            let e = &mut mbr[446 + i * 16..462 + i * 16];
            e.copy_from_slice(&[0, 0xFE, 0xFF, 0xFF, kind, 0xFE, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0]);
            e[8..12].copy_from_slice(&big(span.start)?.to_le_bytes());
            e[12..16].copy_from_slice(&big(span.len)?.to_le_bytes());
        }
        Edit::Remove(from) => {
            let i = at(from)?;
            mbr[i..i + 16].fill(0);
        }
        // A logical partition keeps its type: systems go by what is in it.
        Edit::SetKind(from, _, kind) => {
            if let Ok(i) = at(from) {
                mbr[i + 4] = kind;
            }
        }
        Edit::Resize(from, len) => {
            let i = at(from)?;
            mbr[i + 12..i + 16].copy_from_slice(&big(len)?.to_le_bytes());
        }
        Edit::Active(from) => {
            let i = at(from)?;
            (0..4).for_each(|n| mbr[446 + n * 16] = 0);
            mbr[i] = 0x80;
        }
        Edit::Init(..) => unreachable!(),
    }
    Ok(vec![(0, mbr)])
}

fn gpt_writes(mbr: Vec<u8>, header: &[u8], mut entries: Vec<u8>, sectors: u64, s: usize) -> Result<Writes, String> {
    let (primary, backup, backup_at) = refit(header, &mut entries, sectors, s, None)?;
    entries.resize(entries.len().next_multiple_of(s), 0);
    let start = [mbr, primary, entries.clone()].concat();
    Ok(vec![(backup_at * s as u64, entries), ((sectors - 1) * s as u64, backup), (0, start)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{BASIC, EFI};

    const SIZE: u64 = 100 * MIB;

    fn apply(disk: &mut [u8], sector: u64, e: Edit) -> Result<(), String> {
        for (at, b) in edit(&disk[..MIB as usize], SIZE, sector, e)? {
            assert_eq!((at % sector, b.len() as u64 % sector), (0, 0));
            disk[at as usize..at as usize + b.len()].copy_from_slice(&b);
        }
        Ok(())
    }
    fn look(disk: &[u8], sector: u64) -> Table {
        read(&disk[..MIB as usize], SIZE, sector, &mut |at| Ok(disk[at as usize..(at + sector) as usize].to_vec())).unwrap()
    }
    fn span(start: u64, len: u64) -> Span {
        Span { start: start * MIB, len: len * MIB }
    }

    #[test]
    fn edits_can_be_read_back() {
        for sector in [512, 4096] {
            for style in [Style::Gpt, Style::Mbr] {
                let mut disk = vec![0; SIZE as usize];
                assert_eq!(look(&disk, sector).style, Style::Raw);
                assert!(apply(&mut disk, sector, Edit::Remove(MIB)).is_err());
                apply(&mut disk, sector, Edit::Init(style, [9; 16])).unwrap();
                for (at, name) in [(1, "Eins"), (21, "Zwei")] {
                    apply(&mut disk, sector, Edit::Add(span(at, 20), BASIC, 7, name, [at as u8; 16])).unwrap();
                }
                apply(&mut disk, sector, Edit::SetKind(21 * MIB, EFI, 0x83)).unwrap();
                apply(&mut disk, sector, Edit::Remove(MIB)).unwrap();
                apply(&mut disk, sector, Edit::Resize(21 * MIB, 30 * MIB)).unwrap();
                assert_eq!(apply(&mut disk, sector, Edit::Active(21 * MIB)).is_ok(), style == Style::Mbr);
                let t = look(&disk, sector);
                assert_eq!((t.style, t.parts.len(), t.parts[0].number, t.parts[0].span), (style, 1, 2, span(21, 30)));
                assert_eq!(t.parts[0].active, style == Style::Mbr);
                assert_eq!(t.parts[0].kind, if style == Style::Gpt { EFI } else { (0x83, 0, 0, [0; 8]) });
                assert!(t.usable.start <= MIB && t.usable.end() <= SIZE);
                if style == Style::Gpt {
                    assert_eq!(t.parts[0].name, "Zwei");
                    // The backup at the end must stand on its own.
                    let last = (SIZE - sector) as usize;
                    let len = entries_len(&disk[last..]).unwrap();
                    let at = n64(&disk[last..], 72) as usize * sector as usize;
                    assert_eq!(gpt::crc32(&disk[at..at + len]) as u64, n32(&disk[last..], 88));
                }
                assert!(apply(&mut disk, sector, Edit::Remove(MIB)).is_err());
            }
        }
    }

    #[test]
    fn a_file_system_without_a_table_is_not_mistaken_for_one() {
        let mut disk = vec![0; SIZE as usize];
        disk[510..512].copy_from_slice(&[0x55, 0xAA]);
        disk[82..87].copy_from_slice(b"FAT32");
        assert_eq!(look(&disk, 512).style, Style::Raw);
    }

    #[test]
    fn follows_logical_partitions_and_stops_at_loops() {
        let mut disk = vec![0; SIZE as usize];
        let mut slot = |table: u64, i: usize, kind: u8, at: u64, len: u64| {
            let o = (table * MIB) as usize;
            disk[o + 510..o + 512].copy_from_slice(&[0x55, 0xAA]);
            let e = &mut disk[o + 446 + i * 16..o + 462 + i * 16];
            e[4] = kind;
            e[8..12].copy_from_slice(&((at * MIB / 512) as u32).to_le_bytes());
            e[12..16].copy_from_slice(&((len * MIB / 512) as u32).to_le_bytes());
        };
        slot(0, 0, 0x83, 1, 9);
        slot(0, 1, 5, 10, 80);
        slot(10, 0, 0x83, 1, 9); // logical partition 5
        slot(10, 1, 5, 10, 20);
        slot(20, 0, 7, 1, 9); // logical partition 6, whose table points back to itself
        slot(20, 1, 5, 10, 20);
        let t = look(&disk, 512);
        assert_eq!(t.extended, Some(span(10, 80)));
        assert_eq!(t.parts.iter().map(|p| (p.number, p.span)).collect::<Vec<_>>(), [(1, span(1, 9)), (5, span(11, 9)), (6, span(21, 9))]);
    }
}
