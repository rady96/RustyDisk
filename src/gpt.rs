//! Repairs a GPT after it was copied to a disk of another size.

const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let (mut c, mut bit) = (i as u32, 0);
        while bit < 8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, &b| (c >> 8) ^ CRC_TABLE[(c as u8 ^ b) as usize])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn put64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

/// Bytes the partition entries take, if `header` is a valid GPT header.
pub fn entries_len(header: &[u8]) -> Result<usize, String> {
    let bad = || "The partition table is damaged.".to_string();
    if header.len() < 512 || &header[..8] != b"EFI PART" || u32_at(header, 12) != 92 {
        return Err(bad());
    }
    let mut h = header[..92].to_vec();
    h[16..20].fill(0);
    if crc32(&h) != u32_at(header, 16) {
        return Err(bad());
    }
    let (count, size) = (u32_at(header, 80) as usize, u32_at(header, 84) as usize);
    if count == 0 || count > 1024 || size != 128 { Err(bad()) } else { Ok(count * size) }
}

/// Recomputes both checksums of a header whose entries changed.
pub(crate) fn seal(header: &mut [u8], entries: &[u8]) {
    header[88..92].copy_from_slice(&crc32(entries).to_le_bytes());
    header[16..20].fill(0);
    let c = crc32(&header[..92]);
    header[16..20].copy_from_slice(&c.to_le_bytes());
}

/// Fits header and entries to `sectors`. Returns (primary, backup, first sector of the backup entries).
/// `new_ids` replaces the disk and partition ids, because Windows refuses two disks with the same id.
pub fn refit(header: &[u8], entries: &mut [u8], sectors: u64, sector: usize, mut new_ids: Option<&mut dyn FnMut() -> [u8; 16]>) -> Result<(Vec<u8>, Vec<u8>, u64), String> {
    let len = entries_len(header)?;
    if entries.len() != len || crc32(entries) != u32_at(header, 88) {
        return Err("The partition table is damaged.".into());
    }
    let table = len.div_ceil(sector) as u64;
    let last_usable = sectors.checked_sub(table + 2).ok_or("The target disk is too small.")?;
    for e in entries.chunks_mut(128).filter(|e| e[..16] != [0; 16]) {
        if u64_at(e, 40) > last_usable {
            return Err("The target disk is too small for the last partition.".into());
        }
        if let Some(id) = &mut new_ids {
            e[16..32].copy_from_slice(&id());
        }
    }
    let mut h = vec![0u8; sector];
    h[..92].copy_from_slice(&header[..92]);
    if let Some(id) = &mut new_ids {
        h[56..72].copy_from_slice(&id());
    }
    put64(&mut h, 48, last_usable);
    h[88..92].copy_from_slice(&crc32(entries).to_le_bytes());
    let seal = |mut h: Vec<u8>, me: u64, other: u64, at: u64| {
        put64(&mut h, 24, me);
        put64(&mut h, 32, other);
        put64(&mut h, 72, at);
        h[16..20].fill(0);
        let c = crc32(&h[..92]);
        h[16..20].copy_from_slice(&c.to_le_bytes());
        h
    };
    let backup_at = last_usable + 1;
    Ok((seal(h.clone(), 1, sectors - 1, 2), seal(h, sectors - 1, 1, backup_at), backup_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Vec<u8>, Vec<u8>) {
        let mut entries = vec![0u8; 128 * 128];
        entries[0] = 1;
        put64(&mut entries, 32, 2048);
        put64(&mut entries, 40, 9999);
        let mut h = vec![0u8; 512];
        h[..8].copy_from_slice(b"EFI PART");
        h[12] = 92;
        h[80] = 128;
        h[84] = 128;
        h[88..92].copy_from_slice(&crc32(&entries).to_le_bytes());
        let c = crc32(&h[..92]);
        h[16..20].copy_from_slice(&c.to_le_bytes());
        (h, entries)
    }

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn refits_to_a_larger_disk_with_valid_checksums() {
        let (h, mut e) = sample();
        let mut id = || [7u8; 16];
        let (p, b, at) = refit(&h, &mut e, 100_000, 512, Some(&mut id)).unwrap();
        assert!(entries_len(&p).is_ok() && entries_len(&b).is_ok());
        assert_eq!((u64_at(&p, 32), u64_at(&b, 24), at), (99_999, 99_999, 99_967));
        assert_eq!(u64_at(&p, 48), 99_966);
        assert_eq!(e[16..32], [7; 16]);
        assert_eq!(u32_at(&p, 88), crc32(&e));
    }

    #[test]
    fn refuses_small_disks_and_damage() {
        let (h, mut e) = sample();
        assert!(refit(&h, &mut e, 10_000, 512, None).is_err());
        e[200] ^= 1;
        assert!(refit(&h, &mut e, 100_000, 512, None).is_err());
        let mut bad = h.clone();
        bad[60] ^= 1;
        assert!(entries_len(&bad).is_err());
    }
}
