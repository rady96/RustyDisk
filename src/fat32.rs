//! FAT32 formatter, because Windows refuses to make FAT32 volumes above 32 GB.
use crate::layout::MIB;

/// Data to write, as (offset in the partition, bytes). The `zero` ranges, (offset, length), must be cleared first.
pub struct Plan {
    pub zero: Vec<(u64, u64)>,
    pub writes: Vec<(u64, Vec<u8>)>,
}

pub fn plan(start: u64, len: u64, sector: u64, label: &str, serial: u32) -> Result<Plan, String> {
    let total = u32::try_from(len / sector).map_err(|_| "FAT32 cannot be larger than 2 TB.")?;
    let cluster = match len / MIB {
        0..260 => sector,
        260..8192 => 4096,
        8192..16384 => 8192,
        16384..32768 => 16384,
        _ => 32768,
    }.max(sector);
    let (spc, reserved) = (cluster / sector, 32u64);
    let fat = ((total as u64 - reserved.min(total as u64)) * 4).div_ceil(cluster + 8) + 1;
    let data = reserved + 2 * fat;
    let clusters = (total as u64).saturating_sub(data) / spc;
    // Windows reads anything with fewer clusters as FAT16.
    if clusters < 65525 {
        return Err("This partition is too small for FAT32.".into());
    }
    let mut name = [b' '; 11];
    for (slot, c) in name.iter_mut().zip(label.chars()) {
        *slot = if c.is_ascii() { c.to_ascii_uppercase() as u8 } else { b'_' };
    }
    let s = sector as usize;
    let mut boot = vec![0u8; s];
    boot[..11].copy_from_slice(b"\xEB\x58\x90MSWIN4.1");
    boot[11..13].copy_from_slice(&(sector as u16).to_le_bytes());
    boot[13] = spc as u8;
    boot[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
    boot[16] = 2;
    boot[21] = 0xF8;
    boot[24] = 63;
    boot[26] = 255;
    boot[28..32].copy_from_slice(&u32::try_from(start / sector).unwrap_or(0).to_le_bytes());
    boot[32..36].copy_from_slice(&total.to_le_bytes());
    boot[36..40].copy_from_slice(&(fat as u32).to_le_bytes());
    boot[44] = 2;
    boot[48] = 1;
    boot[50] = 6;
    boot[64] = 0x80;
    boot[66] = 0x29;
    boot[67..71].copy_from_slice(&serial.to_le_bytes());
    boot[71..82].copy_from_slice(if label.is_empty() { b"NO NAME    " } else { &name });
    boot[82..90].copy_from_slice(b"FAT32   ");
    boot[510..512].copy_from_slice(&[0x55, 0xAA]);
    let mut info = vec![0u8; s];
    info[..4].copy_from_slice(b"RRaA");
    info[484..488].copy_from_slice(b"rrAa");
    info[488..492].copy_from_slice(&(clusters as u32 - 1).to_le_bytes());
    info[492..496].copy_from_slice(&3u32.to_le_bytes());
    info[510..512].copy_from_slice(&[0x55, 0xAA]);
    let mut table = vec![0u8; s];
    for (i, v) in [0x0FFF_FFF8u32, 0x0FFF_FFFF, 0x0FFF_FFFF].iter().enumerate() {
        table[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    let mut writes = vec![
        (sector, info.clone()), (6 * sector, boot.clone()), (7 * sector, info),
        (reserved * sector, table.clone()), ((reserved + fat) * sector, table),
    ];
    if !label.is_empty() {
        let mut root = vec![0u8; s];
        root[..11].copy_from_slice(&name);
        root[11] = 8;
        writes.push((data * sector, root));
    }
    // The main boot sector goes last, so a half-finished format is never mistaken for a good one.
    writes.push((0, boot));
    Ok(Plan { zero: vec![(0, (data + spc) * sector)], writes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_cover_every_cluster() {
        for (len, sector) in [(40 * MIB, 512), (260 * MIB, 512), (64 << 30, 512), (2000 << 30, 512), (512 << 30, 4096)] {
            let p = plan(MIB, len, sector, "usb", 1).unwrap();
            let b = &p.writes.last().unwrap().1;
            let fat = u32::from_le_bytes(b[36..40].try_into().unwrap()) as u64;
            let clusters = (len / sector - 32 - 2 * fat) / b[13] as u64;
            assert!(fat * sector / 4 >= clusters + 2, "{len} {sector}");
            assert!((65525..0x0FFF_FFF5).contains(&clusters));
        }
        assert!(plan(MIB, 20 * MIB, 512, "", 1).is_err());
        assert!(plan(MIB, 3 << 40, 512, "", 1).is_err());
    }
}
