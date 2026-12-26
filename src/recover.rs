//! Finds lost partitions and deleted files. Reading only; recovered files go to another disk.
use crate::{
    copy::{Progress, Raw, Res, buffer, as_bytes, say},
    disk::Disk,
    layout::{MIB, Span, gaps},
};
use std::{fs::File, io::Write, path::Path};

fn n16(b: &[u8], o: usize) -> Option<u64> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?) as u64)
}
fn n32(b: &[u8], o: usize) -> Option<u64> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as u64)
}
fn n64(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// File system and size in bytes, if this is a boot sector.
pub(crate) fn boot_sector(b: &[u8]) -> Option<(&'static str, u64)> {
    if b.get(510..512)? != [0x55, 0xAA] {
        return None;
    }
    let sector = n16(b, 11)?;
    let ok = matches!(sector, 512 | 1024 | 2048 | 4096);
    if ok && &b[3..11] == b"NTFS    " {
        // NTFS leaves out the last sector, which holds its backup boot sector.
        return n64(b, 40)?.checked_add(1)?.checked_mul(sector).map(|n| ("NTFS", n));
    }
    if &b[3..11] == b"EXFAT   " {
        return n64(b, 72)?.checked_mul(1u64.checked_shl(b[108] as u32)?).map(|n| ("exFAT", n));
    }
    if ok && &b[82..87] == b"FAT32" {
        return Some(("FAT32", n32(b, 32)? * sector));
    }
    None
}

#[derive(Clone, Debug)]
pub struct Lost {
    pub fs: &'static str,
    pub span: Span,
}

/// Looks for file systems in unallocated space.
// shortcut: checks every 1 MB, so partitions made by pre-Vista systems on odd boundaries are missed. Scan per track to find those.
pub fn lost_partitions(d: &Disk, progress: Progress) -> Res<Vec<Lost>> {
    let raw = Raw::disk(d.index, false).map_err(say("Could not open the disk"))?;
    let mut page = buffer();
    let b = &mut as_bytes(&mut page)[..4096];
    let free = gaps(d.usable, &d.spans());
    let (total, mut done) = (free.iter().map(|g| g.len).sum(), 0);
    let mut found = Vec::new();
    for g in free {
        let mut at = g.start;
        while at < g.end() {
            if !progress(done + at - g.start, total) {
                return Err("Cancelled.".into());
            }
            let hit = raw.read(at, b).ok().and_then(|_| boot_sector(b)).filter(|(_, len)| *len >= MIB && *len <= g.end() - at);
            at += match hit {
                Some((fs, len)) => {
                    let len = len.next_multiple_of(MIB).min(g.end() - at);
                    found.push(Lost { fs, span: Span { start: at, len } });
                    len
                }
                None => MIB,
            };
        }
        done += g.len;
    }
    Ok(found)
}

#[derive(Clone, Debug, PartialEq)]
enum Content {
    Inside(Vec<u8>),
    /// (cluster, count); no cluster means zeros.
    Runs(Vec<(Option<u64>, u64)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Deleted {
    pub name: String,
    pub size: u64,
    content: Content,
}

/// Undoes NTFS' per-sector protection. False if the record is damaged.
fn fix_up(r: &mut [u8]) -> Option<()> {
    if r.get(..4)? != b"FILE" {
        return None;
    }
    let (at, count) = (n16(r, 4)? as usize, n16(r, 6)? as usize);
    let mark = [*r.get(at)?, *r.get(at + 1)?];
    for i in 1..count {
        let (end, from) = (i * 512, at + i * 2);
        if *r.get(end - 2..end)? != mark {
            return None;
        }
        let real = [*r.get(from)?, *r.get(from + 1)?];
        r[end - 2..end].copy_from_slice(&real);
    }
    Some(())
}

fn runs(mut b: &[u8]) -> Option<Vec<(Option<u64>, u64)>> {
    let (mut out, mut at) = (Vec::new(), 0i64);
    while let Some(&head) = b.first().filter(|h| **h != 0) {
        let (l, o) = ((head & 15) as usize, (head >> 4) as usize);
        if l == 0 || l > 8 || o > 8 {
            return None;
        }
        let little = |s: &[u8]| s.iter().rev().fold(0u64, |v, x| v << 8 | *x as u64);
        let count = little(b.get(1..1 + l)?);
        let delta = b.get(1 + l..1 + l + o)?;
        out.push(if o == 0 {
            (None, count)
        } else {
            let shift = 64 - 8 * o as u32;
            at = at.checked_add((little(delta) << shift) as i64 >> shift)?;
            (Some(u64::try_from(at).ok()?), count)
        });
        b = &b[1 + l + o..];
    }
    Some(out)
}

/// Reads one file record. Returns (still in use, file).
fn record(r: &mut [u8]) -> Option<(bool, Deleted)> {
    fix_up(r)?;
    let flags = n16(r, 22)?;
    if flags & 2 != 0 {
        return None; // a folder
    }
    let (mut name, mut data) = (None, None);
    let mut at = n16(r, 20)? as usize;
    loop {
        let kind = n32(r, at)?;
        if kind == 0xFFFF_FFFF {
            break;
        }
        let len = n32(r, at + 4)? as usize;
        let a = r.get(at..at.checked_add(len)?).filter(|a| a.len() >= 24)?;
        let outside = a[8] != 0;
        if kind == 0x30 && !outside {
            let v = a.get(n16(a, 20)? as usize..)?;
            let chars = *v.get(64)? as usize;
            // Skip the short 8.3 name when there is a full one.
            if *v.get(65)? != 2 || name.is_none() {
                let w: Vec<u16> = v.get(66..66 + chars * 2)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                name = Some(String::from_utf16_lossy(&w));
            }
        }
        // Flags mark compressed or encrypted data, which cannot be copied out as is.
        if kind == 0x80 && a[9] == 0 && n16(a, 12)? & 0x4001 == 0 {
            data = Some(if outside {
                (n64(a, 48)?, Content::Runs(runs(a.get(n16(a, 32)? as usize..)?)?))
            } else {
                let (size, from) = (n32(a, 16)? as usize, n16(a, 20)? as usize);
                (size as u64, Content::Inside(a.get(from..from + size)?.to_vec()))
            });
        }
        at += len;
    }
    let (size, content) = data?;
    Some((flags & 1 != 0, Deleted { name: name?, size, content }))
}

struct Ntfs {
    start: u64,
    cluster: u64,
    record: usize,
    mft: u64,
}

fn ntfs(raw: &Raw, d: &Disk, part: Span) -> Res<Ntfs> {
    let mut page = buffer();
    let b = &mut as_bytes(&mut page)[..4096];
    raw.read(part.start, b).map_err(say("Could not read the partition"))?;
    if !matches!(boot_sector(b), Some(("NTFS", _))) {
        return Err("Deleted files can only be recovered from NTFS partitions.".into());
    }
    let sector = n16(b, 11).unwrap();
    // Values above 128 mean a power of two, both here and for the record size.
    let spc = if b[13] > 128 { 1u64 << (256 - b[13] as u32).min(16) } else { b[13] as u64 };
    let cluster = sector * spc;
    let record = if (b[64] as i8) < 0 { 1u64 << (-(b[64] as i8 as i32)).min(16) } else { b[64] as u64 * cluster };
    let mft = n64(b, 48).unwrap().checked_mul(cluster).filter(|m| *m < part.len);
    match mft {
        Some(mft) if cluster > 0 && cluster % d.sector == 0 && matches!(record, 1024 | 4096) => Ok(Ntfs { start: part.start, cluster, record: record as usize, mft }),
        _ => Err("The file system is damaged.".into()),
    }
}

/// Lists deleted files whose records are still intact.
pub fn deleted_files(d: &Disk, part: Span, progress: Progress) -> Res<Vec<Deleted>> {
    let raw = Raw::disk(d.index, false).map_err(say("Could not open the disk"))?;
    let v = ntfs(&raw, d, part)?;
    let mut page = buffer();
    let b = as_bytes(&mut page);
    raw.read(v.start + v.mft, &mut b[..4096]).map_err(say("Could not read the file list"))?;
    // Record 0 describes the file list itself.
    let Some((_, Deleted { size, content: Content::Runs(list), .. })) = record(&mut b[..v.record]) else {
        return Err("The file list is damaged.".into());
    };
    let (mut out, mut done) = (Vec::new(), 0);
    for (at, count) in list {
        let (Some(at), Some(len)) = (at, count.checked_mul(v.cluster)) else { return Err("The file list is damaged.".into()) };
        let mut off = 0;
        while off < len && done < size {
            if !progress(done, size) {
                return Err("Cancelled.".into());
            }
            let n = MIB.min(len - off) as usize;
            let from = at.checked_mul(v.cluster).and_then(|a| a.checked_add(off)).filter(|a| a + n as u64 <= part.len).ok_or("The file list is damaged.")?;
            // A bad spot should not hide every other file.
            if raw.read(v.start + from, &mut b[..n]).is_ok() {
                out.extend(b[..n].chunks_mut(v.record).filter_map(record).filter(|(used, f)| !used && f.size > 0).map(|(_, f)| f));
            }
            off += n as u64;
            done += n as u64;
        }
    }
    Ok(out)
}

/// Copies a deleted file out. `to` must be on another disk, or it could overwrite what is being saved.
pub fn restore(d: &Disk, part: Span, f: &Deleted, to: &Path) -> Res<()> {
    let fail = "Could not save the file";
    let mut out = File::create_new(to).map_err(say(fail))?;
    #[cfg(unix)]
    crate::unix::give_to_user(&out);
    let list = match &f.content {
        Content::Inside(data) => return out.write_all(data).map_err(say(fail)),
        Content::Runs(list) => list,
    };
    let raw = Raw::disk(d.index, false).map_err(say("Could not open the disk"))?;
    let v = ntfs(&raw, d, part)?;
    let mut page = buffer();
    let b = as_bytes(&mut page);
    let mut left = f.size;
    for (at, count) in list {
        let mut off = 0;
        let len = count.checked_mul(v.cluster).ok_or("The file's record is damaged.")?;
        while off < len && left > 0 {
            let n = MIB.min(len - off) as usize;
            match at {
                Some(at) => {
                    let from = at.checked_mul(v.cluster).and_then(|a| a.checked_add(off)).filter(|a| a + n as u64 <= part.len).ok_or("The file's record is damaged.")?;
                    raw.read(v.start + from, &mut b[..n]).map_err(say("Could not read the disk"))?;
                }
                None => b[..n].fill(0),
            }
            let take = left.min(n as u64);
            out.write_all(&b[..take as usize]).map_err(say(fail))?;
            left -= take;
            off += n as u64;
        }
    }
    if left > 0 { Err("Only part of the file could be recovered.".into()) } else { out.sync_all().map_err(say(fail)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_runs_with_negative_jumps_and_holes() {
        let b = [0x11, 5, 100, 0x11, 3, 0xF6, 0x01, 4, 0];
        assert_eq!(runs(&b), Some(vec![(Some(100), 5), (Some(90), 3), (None, 4)]));
        assert_eq!(runs(&[0x11, 1, 0xFF, 0]), None);
        assert_eq!(runs(&[0x48, 1]), None);
    }

    #[test]
    fn damaged_records_never_panic() {
        let mut x = 7u32;
        for _ in 0..20_000 {
            let mut r = vec![0u8; 1024];
            for b in &mut r {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                *b = if x >> 30 == 0 { (x >> 16) as u8 } else { 0 };
            }
            r[..8].copy_from_slice(b"FILE\x30\0\0\0");
            r[20..22].copy_from_slice(&56u16.to_le_bytes());
            r[56..60].copy_from_slice(&[if x & 1 == 0 { 0x30 } else { 0x80 }, 0, 0, 0]);
            r[60..64].copy_from_slice(&(x >> 20 & 0x3FF).to_le_bytes());
            let _ = record(&mut r);
            let _ = boot_sector(&r);
        }
    }
}
