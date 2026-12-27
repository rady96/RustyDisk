//! ext4 formatter, for the part of a Linux USB that keeps changes. Windows has none of its own.
use crate::{fat32::Plan, layout::MIB};

const BLOCK: u64 = 4096;
const PER_GROUP: u64 = 32768;
const INODES: u64 = 4096;
const INODE: usize = 256;
const TABLE: u64 = INODES * INODE as u64 / BLOCK;
/// 16 MB, so a USB drive that is pulled out does not end up damaged.
const JOURNAL: u64 = 4096;
pub const SMALLEST: u64 = 64 * MIB;

/// Every value is little endian, at the offsets the kernel's documentation gives.
fn put(b: &mut [u8], at: usize, len: usize, v: u64) {
    b[at..at + len].copy_from_slice(&v.to_le_bytes()[..len]);
}

/// Copies of the main tables are kept in groups 0, 1 and the powers of 3, 5 and 7.
fn has_copy(group: u64) -> bool {
    group < 2 || [3, 5, 7].iter().any(|b| { let mut n = *b; while n < group { n *= b } n == group })
}

/// A file or folder of `blocks` blocks in one piece.
fn inode(mode: u64, links: u64, size: u64, at: u64, blocks: u64) -> [u8; INODE] {
    let mut i = [0; INODE];
    put(&mut i, 0, 2, mode);
    put(&mut i, 4, 4, size);
    put(&mut i, 26, 2, links);
    put(&mut i, 28, 4, blocks * BLOCK / 512);
    put(&mut i, 32, 4, 0x80000); // uses extents
    for (off, len, v) in [(40, 2, 0xF30A), (42, 2, 1), (44, 2, 4), (56, 2, blocks), (60, 4, at)] {
        put(&mut i, off, len, v);
    }
    put(&mut i, 128, 2, 32);
    i
}

/// A folder's only block. Entries are (inode, kind, name), where kind 1 is a file and 2 a folder.
fn folder(entries: &[(u64, u64, &str)]) -> Vec<u8> {
    let mut b = vec![0; BLOCK as usize];
    let mut at = 0;
    for (n, (inode, kind, name)) in entries.iter().enumerate() {
        let len = if n + 1 == entries.len() { b.len() - at } else { (8 + name.len()).next_multiple_of(4) };
        for (off, size, v) in [(0, 4, *inode), (4, 2, len as u64), (6, 1, name.len() as u64), (7, 1, *kind)] {
            put(&mut b, at + off, size, v);
        }
        b[at + 8..at + 8 + name.len()].copy_from_slice(name.as_bytes());
        at += len;
    }
    b
}

/// `file` is a name and contents of up to 4 KB to put in the main folder.
pub fn plan(len: u64, label: &str, id: [u8; 16], file: Option<(&str, &[u8])>) -> Result<Plan, String> {
    let mut blocks = (len / BLOCK).min(u32::MAX as u64);
    if len < SMALLEST {
        return Err("This partition is too small for ext4.".into());
    }
    let groups_of = |blocks: u64| blocks.div_ceil(PER_GROUP);
    let descriptors = (groups_of(blocks) * 32).div_ceil(BLOCK);
    let extra = |g: u64| if has_copy(g) { 1 + descriptors } else { 0 };
    // A last group without room for its own tables is left out.
    let last = groups_of(blocks) - 1;
    if last > 0 && blocks - last * PER_GROUP < extra(last) + 2 + TABLE + 64 {
        blocks = last * PER_GROUP;
    }
    let groups = groups_of(blocks);

    let data = extra(0) + 2 + TABLE;
    let (root, lost, journal, text) = (data, data + 1, data + 2, data + 2 + JOURNAL);
    let used_first = 2 + JOURNAL + file.is_some() as u64;
    let used_inodes = 11 + file.is_some() as u64;

    let mut table = vec![0u8; (descriptors * BLOCK) as usize];
    let (mut zero, mut writes, mut free) = (Vec::new(), Vec::new(), 0);
    for g in 0..groups {
        let start = g * PER_GROUP;
        let size = (blocks - start).min(PER_GROUP);
        let first = start + extra(g);
        let used = extra(g) + 2 + TABLE + if g == 0 { used_first } else { 0 };
        let inodes = if g == 0 { used_inodes } else { 0 };
        let bits = |used: u64, all: u64| {
            let mut b = vec![0u8; BLOCK as usize];
            // Whatever does not exist counts as taken.
            (0..used).chain(all..BLOCK * 8).for_each(|n| b[n as usize / 8] |= 1 << (n % 8));
            b
        };
        writes.push((first * BLOCK, bits(used, size)));
        writes.push(((first + 1) * BLOCK, bits(inodes, INODES)));
        zero.push(((first + 2) * BLOCK, TABLE * BLOCK));
        let d = &mut table[g as usize * 32..][..32];
        for (off, len, v) in [(0, 4, first), (4, 4, first + 1), (8, 4, first + 2), (12, 2, size - used), (14, 2, INODES - inodes), (16, 2, if g == 0 { 2 } else { 0 })] {
            put(d, off, len, v);
        }
        free += size - used;
    }

    let mut nodes = vec![0u8; BLOCK as usize];
    let mut set = |n: usize, i: [u8; INODE]| nodes[(n - 1) * INODE..n * INODE].copy_from_slice(&i);
    set(2, inode(0o040755, 3, BLOCK, root, 1));
    let log = inode(0o100600, 1, JOURNAL * BLOCK, journal, JOURNAL);
    set(8, log);
    set(11, inode(0o040700, 2, BLOCK, lost, 1));
    let mut names = vec![(2, 2, "."), (2, 2, ".."), (11, 2, "lost+found")];
    if let Some((name, contents)) = file {
        set(12, inode(0o100644, 1, contents.len() as u64, text, 1));
        names.push((12, 1, name));
        let mut b = contents.to_vec();
        b.resize(BLOCK as usize, 0);
        writes.push((text * BLOCK, b));
    }
    let node_table = extra(0) + 2;
    writes.push((node_table * BLOCK, nodes));
    writes.push((root * BLOCK, folder(&names)));
    writes.push((lost * BLOCK, folder(&[(11, 2, "."), (2, 2, "..")])));
    // The journal is the one part that is big endian.
    let mut j = vec![0u8; BLOCK as usize];
    for (at, v) in [(0, 0xC03B3998u32), (4, 4), (12, BLOCK as u32), (16, JOURNAL as u32), (20, 1), (24, 1), (64, 1)] {
        j[at..at + 4].copy_from_slice(&v.to_be_bytes());
    }
    j[48..64].copy_from_slice(&id);
    zero.push((journal * BLOCK, JOURNAL * BLOCK));
    writes.push((journal * BLOCK, j));

    let mut s = vec![0u8; 1024];
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
    for (at, len, v) in [
        (0, 4, groups * INODES), (4, 4, blocks), (8, 4, blocks / 100), (12, 4, free), (16, 4, groups * INODES - used_inodes),
        (24, 4, 2), (28, 4, 2), (32, 4, PER_GROUP), (36, 4, PER_GROUP), (40, 4, INODES), (48, 4, now), (54, 2, 0xFFFF), (56, 2, 0xEF53),
        (58, 2, 1), (60, 2, 1), (64, 4, now), (76, 4, 1), (84, 4, 11), (88, 2, INODE as u64),
        // Journal; file kinds and extents; sparse copies and large files.
        (92, 4, 0x4), (96, 4, 0x42), (100, 4, 0x3), (224, 4, 8), (252, 1, 1), (253, 1, 1), (264, 4, now), (348, 2, 32), (350, 2, 32),
    ] {
        put(&mut s, at, len, v);
    }
    s[104..120].copy_from_slice(&id);
    s[120..120 + label.len().min(16)].copy_from_slice(&label.as_bytes()[..label.len().min(16)]);
    s[236..252].copy_from_slice(&id);
    // A spare copy of where the journal is, which the checker expects.
    s[268..328].copy_from_slice(&log[40..100]);
    put(&mut s, 332, 4, JOURNAL * BLOCK);
    for g in (1..groups).filter(|g| has_copy(*g)) {
        put(&mut s, 90, 2, g);
        let mut b = s.clone();
        b.resize(BLOCK as usize, 0);
        b.extend(&table);
        writes.push((g * PER_GROUP * BLOCK, b));
    }
    put(&mut s, 90, 2, 0);
    writes.push((BLOCK, table));
    // The main record goes last, so a half-finished format is never mistaken for a good one.
    let mut b = vec![0u8; 1024];
    b.extend(s);
    b.resize(BLOCK as usize, 0);
    writes.push((0, b));
    Ok(Plan { zero, writes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_and_tables_stay_inside_the_partition() {
        assert_eq!((0..100).filter(|g| has_copy(*g)).collect::<Vec<_>>(), [0, 1, 3, 5, 7, 9, 25, 27, 49, 81]);
        for len in [SMALLEST, 128 * MIB + 4096, 300 * MIB + 1234, 5 << 30, 200 << 30] {
            let p = plan(len, "writable", [7; 16], Some(("a.conf", b"x"))).unwrap();
            let all = p.zero.iter().copied().chain(p.writes.iter().map(|w| (w.0, w.1.len() as u64)));
            assert!(all.into_iter().all(|(at, n)| at + n <= len && at % BLOCK == 0 && n % BLOCK == 0), "{len}");
            assert_eq!(p.writes.last().unwrap().0, 0);
        }
        assert!(plan(SMALLEST - 1, "", [0; 16], None).is_err());
    }
}
