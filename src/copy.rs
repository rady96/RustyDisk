//! Raw reads and writes: clone, image, wipe, move, surface and speed tests.
use crate::{
    disk::{self, Disk, Handle, Style, open, query, wide},
    gpt,
    layout::{MIB, Span, human},
};
use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::Path,
    ptr,
    time::Instant,
};
use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*, System::Ioctl::*};

pub type Res<T> = Result<T, String>;
/// Called with (done, total). Returning false cancels.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64) -> bool;
const CANCELLED: &str = "Cancelled.";

pub fn say<E: std::fmt::Display>(what: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// 1 MiB buffer aligned to 4096 bytes, as unbuffered disk access requires.
#[repr(C, align(4096))]
#[derive(Clone)]
pub(crate) struct Page([u8; 4096]);
pub(crate) fn buffer() -> Vec<Page> {
    vec![Page([0; 4096]); (MIB / 4096) as usize]
}
pub(crate) fn as_bytes(b: &mut [Page]) -> &mut [u8] {
    unsafe { std::slice::from_raw_parts_mut(b.as_mut_ptr() as *mut u8, b.len() * 4096) }
}

/// A whole disk, opened for raw access.
pub struct Raw(pub(crate) Handle);

impl Raw {
    pub fn disk(index: u32, write: bool) -> io::Result<Raw> {
        Self::path(&format!(r"\\.\PhysicalDrive{index}"), write)
    }

    fn path(path: &str, write: bool) -> io::Result<Raw> {
        let access = if write { GENERIC_READ | GENERIC_WRITE } else { GENERIC_READ };
        let h = unsafe {
            CreateFileW(wide(path).as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, ptr::null(), OPEN_EXISTING, FILE_FLAG_NO_BUFFERING, ptr::null_mut())
        };
        if h == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(Raw(Handle(h))) }
    }

    fn seek(&self, at: u64) -> io::Result<()> {
        if unsafe { SetFilePointerEx(self.0.0, at as i64, ptr::null_mut(), FILE_BEGIN) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    pub(crate) fn read(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        self.seek(at)?;
        let mut n = 0;
        if unsafe { ReadFile(self.0.0, buf.as_mut_ptr(), buf.len() as u32, &mut n, ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if n as usize == buf.len() { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
    }

    fn write(&self, at: u64, buf: &[u8]) -> io::Result<()> {
        self.seek(at)?;
        let mut n = 0;
        if unsafe { WriteFile(self.0.0, buf.as_ptr(), buf.len() as u32, &mut n, ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if n as usize == buf.len() { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
    }

    fn flush(&self) -> io::Result<()> {
        if unsafe { FlushFileBuffers(self.0.0) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    pub(crate) fn refresh(&self) {
        // Failure is harmless: Windows rereads the table when the disk is next opened.
        let _ = query(&self.0, IOCTL_DISK_UPDATE_PROPERTIES, &[], 8);
    }
}

/// Locks and dismounts every volume touching `span`. Dropping the result unlocks them.
pub fn lock(d: &Disk, span: Span) -> Res<Vec<Handle>> {
    let mut held = Vec::new();
    for v in d.parts.iter().filter(|p| p.span.start < span.end() && span.start < p.span.end()).filter_map(|p| p.vol.as_ref()) {
        let name = v.mounts.first().cloned().unwrap_or("a volume without a letter".into());
        let h = open(v.path.trim_end_matches('\\'), GENERIC_READ | GENERIC_WRITE).map_err(say(&format!("Could not open {name}")))?;
        // Windows and virus scanners hold a drive briefly after it appears, so try for about 3 seconds.
        let mut tries = 0;
        while let Err(e) = query(&h, FSCTL_LOCK_VOLUME, &[], 8) {
            tries += 1;
            if tries == 12 {
                return Err(format!("{name} is in use. Close any programs using it and try again. ({e})"));
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        query(&h, FSCTL_DISMOUNT_VOLUME, &[], 8).map_err(say(&format!("Could not dismount {name}")))?;
        held.push(h);
    }
    Ok(held)
}

fn whole(d: &Disk) -> Span {
    Span { start: 0, len: d.size }
}

fn chunks(len: u64) -> impl Iterator<Item = (u64, usize)> {
    (0..len.div_ceil(MIB)).map(move |i| (i * MIB, MIB.min(len - i * MIB) as usize))
}

pub(crate) fn random_id() -> [u8; 16] {
    use std::hash::{BuildHasher, RandomState};
    let mut id = [0; 16];
    for half in id.chunks_mut(8) {
        half.copy_from_slice(&RandomState::new().hash_one(Instant::now()).to_le_bytes());
    }
    id[7] = id[7] & 0x0F | 0x40;
    id[8] = id[8] & 0x3F | 0x80;
    id
}

/// Writes the first megabyte of a copied disk, which holds its partition table. It goes last and in one piece,
/// with new ids, because Windows starts using the partitions as soon as it sees them.
fn write_table(to: &Raw, d: &Disk, style: Style, first: &mut [u8]) -> Res<()> {
    let s = d.sector as usize;
    let fail = "Could not write the partition table";
    if style == Style::Mbr {
        first[440..444].copy_from_slice(&random_id()[..4]);
    } else {
        let header = first[s..2 * s].to_vec();
        let len = gpt::entries_len(&header)?;
        let mut entries = first[2 * s..2 * s + len].to_vec();
        let (primary, backup, backup_at) = gpt::refit(&header, &mut entries, d.size / d.sector, s, Some(&mut random_id))?;
        first[s..2 * s].copy_from_slice(&primary);
        first[2 * s..2 * s + len].copy_from_slice(&entries);
        let mut page = buffer();
        let b = as_bytes(&mut page);
        for (at, data) in [(backup_at, &entries), (d.size / d.sector - 1, &backup)] {
            b.fill(0);
            b[..data.len()].copy_from_slice(data);
            to.write(at * d.sector, &b[..data.len().next_multiple_of(s)]).map_err(say(fail))?;
        }
    }
    to.flush().and_then(|_| to.write(0, first)).and_then(|_| to.flush()).map_err(say(fail))?;
    to.refresh();
    Ok(())
}

/// Bytes that must be copied to carry every partition.
fn used_end(d: &Disk) -> u64 {
    d.parts.iter().map(|p| p.span.end()).max().unwrap_or(MIB).max(MIB)
}

fn check_target(from_end: u64, from_sector: u64, to: &Disk) -> Res<()> {
    if to.system {
        return Err("The disk running Windows cannot be overwritten.".into());
    }
    if from_sector != to.sector {
        return Err("The two disks use different sector sizes, so a direct copy would not work.".into());
    }
    if to.size < from_end + MIB {
        return Err(format!("The target disk is too small. It needs at least {}.", human(from_end + MIB)));
    }
    Ok(())
}

pub fn clone_disk(from: &Disk, to: &Disk, progress: Progress) -> Res<()> {
    let end = used_end(from);
    if from.index == to.index {
        return Err("Pick two different disks.".into());
    }
    if from.system {
        return Err("Windows is running from this disk, so its files are changing. Use Move Windows instead.".into());
    }
    check_target(end, from.sector, to)?;
    let _locks = (lock(from, whole(from))?, lock(to, whole(to))?);
    let src = Raw::disk(from.index, false).map_err(say("Could not open the source disk"))?;
    let dst = Raw::disk(to.index, true).map_err(say("Could not open the target disk"))?;
    // The old table goes first, so a copy that stops halfway looks blank instead of broken.
    clear_ends(&dst, whole(to))?;
    let (mut page, mut first) = (buffer(), buffer());
    let b = as_bytes(&mut page);
    src.read(0, as_bytes(&mut first)).map_err(say("Could not read the source"))?;
    for (at, n) in chunks(end).skip(1) {
        if !progress(at, end) {
            return Err(CANCELLED.into());
        }
        src.read(at, &mut b[..n]).map_err(|e| format!("Could not read the source at {}: {e}", human(at)))?;
        dst.write(at, &b[..n]).map_err(|e| format!("Could not write the target at {}: {e}", human(at)))?;
    }
    write_table(&dst, to, from.style, as_bytes(&mut first))
}

// Image file: "RDISKIMG", u32 version, u32 sector, u32 style (0 MBR, 1 GPT), u64 length, all little endian.
// Then one record per 1 MiB: u8 kind (0 zeros, 1 data), and for data the bytes and their CRC-32.
const MAGIC: &[u8; 8] = b"RDISKIMG";

pub fn save_image(from: &Disk, path: &Path, progress: Progress) -> Res<()> {
    if from.system {
        return Err("Windows is running from this disk, so its files are changing. Use Move Windows instead.".into());
    }
    let _locks = lock(from, whole(from))?;
    let src = Raw::disk(from.index, false).map_err(say("Could not open the disk"))?;
    let end = used_end(from);
    let part = path.with_extension("partial");
    let result = (|| {
        let mut f = BufWriter::new(File::create(&part).map_err(say("Could not create the image"))?);
        let io = |e: io::Error| format!("Could not write the image: {e}");
        f.write_all(MAGIC).map_err(io)?;
        for v in [1, from.sector as u32, (from.style == Style::Gpt) as u32] {
            f.write_all(&v.to_le_bytes()).map_err(io)?;
        }
        f.write_all(&end.to_le_bytes()).map_err(io)?;
        let mut page = buffer();
        let b = as_bytes(&mut page);
        for (at, n) in chunks(end) {
            if !progress(at, end) {
                return Err(CANCELLED.into());
            }
            src.read(at, &mut b[..n]).map_err(|e| format!("Could not read the disk at {}: {e}", human(at)))?;
            if b[..n].iter().all(|&x| x == 0) {
                f.write_all(&[0]).map_err(io)?;
            } else {
                f.write_all(&[1]).and_then(|_| f.write_all(&b[..n])).and_then(|_| f.write_all(&gpt::crc32(&b[..n]).to_le_bytes())).map_err(io)?;
            }
        }
        f.into_inner().map_err(|e| io(e.into_error()))?.sync_all().map_err(io)?;
        fs::rename(&part, path).map_err(io)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Reads an image, checking every checksum. `each` gets the offset and data of each block.
fn read_image(path: &Path, start: impl FnOnce(u32, Style, u64) -> Res<()>, mut each: impl FnMut(u64, u64, &mut [u8]) -> Res<()>) -> Res<()> {
    let io = |e: io::Error| format!("Could not read the image: {e}");
    let mut f = BufReader::new(File::open(path).map_err(io)?);
    let mut h = [0u8; 28];
    f.read_exact(&mut h).map_err(io)?;
    let n32 = |o: usize| u32::from_le_bytes(h[o..o + 4].try_into().unwrap());
    let len = u64::from_le_bytes(h[20..28].try_into().unwrap());
    if &h[..8] != MAGIC || n32(8) != 1 || !matches!(n32(12), 512 | 4096) || n32(16) > 1 || len == 0 || len % n32(12) as u64 != 0 {
        return Err("This is not a RustyDisk image, or it is from a newer version.".into());
    }
    start(n32(12), if n32(16) == 1 { Style::Gpt } else { Style::Mbr }, len)?;
    let mut page = buffer();
    let b = as_bytes(&mut page);
    for (at, n) in chunks(len) {
        let mut kind = [0];
        f.read_exact(&mut kind).map_err(io)?;
        match kind[0] {
            0 => b[..n].fill(0),
            1 => {
                let mut crc = [0; 4];
                f.read_exact(&mut b[..n]).and_then(|_| f.read_exact(&mut crc)).map_err(io)?;
                if gpt::crc32(&b[..n]) != u32::from_le_bytes(crc) {
                    return Err(format!("The image is damaged at {}.", human(at)));
                }
            }
            _ => return Err(format!("The image is damaged at {}.", human(at))),
        }
        each(at, len, &mut b[..n])?;
    }
    Ok(())
}

pub fn restore_image(path: &Path, to: &Disk, progress: Progress) -> Res<()> {
    // Read it all once first, so a damaged image never costs someone the target's data.
    read_image(path, |s, _, len| check_target(len, s as u64, to), |at, len, _| if progress(at / 2, len) { Ok(()) } else { Err(CANCELLED.into()) })?;
    let _locks = lock(to, whole(to))?;
    let dst = Raw::disk(to.index, true).map_err(say("Could not open the disk"))?;
    clear_ends(&dst, whole(to))?;
    let mut style = Style::Gpt;
    let mut first = buffer();
    read_image(path, |_, st, _| { style = st; Ok(()) }, |at, len, b| {
        if !progress(len / 2 + at / 2, len) {
            return Err(CANCELLED.into());
        }
        if at == 0 {
            as_bytes(&mut first)[..b.len()].copy_from_slice(b);
            return Ok(());
        }
        dst.write(at, b).map_err(|e| format!("Could not write the disk at {}: {e}", human(at)))
    })?;
    write_table(&dst, to, style, as_bytes(&mut first))
}

/// Writes a bootable ISO or raw image to a removable disk as is.
pub fn write_iso(path: &Path, to: &Disk, progress: Progress) -> Res<()> {
    let len = fs::metadata(path).map_err(say("Could not read the file"))?.len();
    if to.system || len == 0 || len > to.size {
        return Err("The file does not fit on this disk, or the disk is running Windows.".into());
    }
    let mut f = File::open(path).map_err(say("Could not read the file"))?;
    let _locks = lock(to, whole(to))?;
    let dst = Raw::disk(to.index, true).map_err(say("Could not open the disk"))?;
    clear_ends(&dst, whole(to))?;
    let (mut page, mut first) = (buffer(), buffer());
    let b = as_bytes(&mut page);
    // The start holds the partition table, so it goes last, once everything it points to is there.
    let head = MIB.min(len) as usize;
    f.read_exact(&mut as_bytes(&mut first)[..head]).map_err(say("Could not read the file"))?;
    for (at, n) in chunks(len).skip(1) {
        if !progress(at, len) {
            return Err(CANCELLED.into());
        }
        let full = n.next_multiple_of(to.sector as usize);
        b[n..full].fill(0);
        f.read_exact(&mut b[..n]).map_err(say("Could not read the file"))?;
        dst.write(at, &b[..full]).map_err(say("Could not write the disk"))?;
    }
    dst.write(0, &as_bytes(&mut first)[..head.next_multiple_of(to.sector as usize)]).map_err(say("Could not write the disk"))?;
    dst.flush().map_err(say("Could not finish writing"))?;
    dst.refresh();
    Ok(())
}

/// Overwrites `span` with zeros.
pub fn wipe(d: &Disk, span: Span, progress: Progress) -> Res<()> {
    if d.system {
        return Err("The disk running Windows cannot be wiped.".into());
    }
    let _locks = lock(d, span)?;
    let raw = Raw::disk(d.index, true).map_err(say("Could not open the disk"))?;
    let mut page = buffer();
    let b = as_bytes(&mut page);
    for (at, n) in chunks(span.len) {
        if !progress(at, span.len) {
            return Err(CANCELLED.into());
        }
        raw.write(span.start + at, &b[..n]).map_err(|e| format!("Could not write at {}: {e}", human(span.start + at)))?;
    }
    raw.flush().map_err(say("Could not finish writing"))?;
    raw.refresh();
    Ok(())
}

/// Clears the first and last megabyte of `span`, which hold partition tables and file system headers.
pub(crate) fn clear_ends(raw: &Raw, span: Span) -> Res<()> {
    let n = MIB.min(span.len);
    let mut page = buffer();
    let b = &as_bytes(&mut page)[..n as usize];
    (|| {
        raw.write(span.start, b)?;
        raw.write(span.end() - n, b)?;
        raw.flush()
    })().map_err(say("Could not write the disk"))
}

/// Formats a partition as FAT32.
pub fn format_fat32(d: &Disk, span: Span, label: &str) -> Res<()> {
    let id = random_id();
    let plan = crate::fat32::plan(span.start, span.len, d.sector, label, u32::from_le_bytes(id[..4].try_into().unwrap()))?;
    let _locks = lock(d, span)?;
    let raw = Raw::disk(d.index, true).map_err(say("Could not open the disk"))?;
    let mut page = buffer();
    let b = as_bytes(&mut page);
    (|| {
        for (at, n) in chunks(plan.zero.next_multiple_of(d.sector)) {
            raw.write(span.start + at, &b[..n])?;
        }
        for (at, data) in &plan.writes {
            b[..data.len()].copy_from_slice(data);
            raw.write(span.start + at, &b[..data.len()])?;
        }
        raw.flush()
    })().map_err(say("Could not format the partition"))
}

/// Reads everything and returns the blocks that failed. Never writes.
pub fn surface_test(d: &Disk, progress: Progress) -> Res<Vec<Span>> {
    let raw = Raw::disk(d.index, false).map_err(say("Could not open the disk"))?;
    let mut page = buffer();
    let b = as_bytes(&mut page);
    let mut bad = Vec::new();
    for (at, n) in chunks(d.size) {
        if !progress(at, d.size) {
            return Err(CANCELLED.into());
        }
        if raw.read(at, &mut b[..n]).is_err() {
            bad.push(Span { start: at, len: n as u64 });
        }
    }
    Ok(bad)
}

/// (sequential MB/s, random 4 KB reads per second). Only reads.
pub fn speed_test(d: &Disk) -> Res<(f64, f64)> {
    let raw = Raw::disk(d.index, false).map_err(say("Could not open the disk"))?;
    let mut page = buffer();
    let b = as_bytes(&mut page);
    let blocks = d.size / MIB;
    if blocks == 0 {
        return Err("The disk is too small to test.".into());
    }
    let fail = |e: io::Error| format!("The disk could not be read: {e}");
    let (t, mut n) = (Instant::now(), 0u64);
    while t.elapsed().as_secs() < 3 {
        raw.read(n % blocks * MIB, b).map_err(fail)?;
        n += 1;
    }
    let sequential = n as f64 / t.elapsed().as_secs_f64();
    let (t, mut n, mut x) = (Instant::now(), 0u64, u64::from_le_bytes(random_id()[..8].try_into().unwrap()) | 1);
    while t.elapsed().as_secs() < 3 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        raw.read(x % (blocks * 256) * 4096, &mut b[..4096]).map_err(fail)?;
        n += 1;
    }
    Ok((sequential, n as f64 / t.elapsed().as_secs_f64()))
}

/// Order and size of the copies that move `len` bytes from `from` to `to`.
/// No copy overlaps its own source, so repeating the last one after a crash is always safe.
fn move_plan(from: u64, to: u64, len: u64) -> impl Iterator<Item = Span> {
    let step = from.abs_diff(to).clamp(1, MIB);
    (0..len.div_ceil(step)).map(move |i| {
        if to < from {
            Span { start: i * step, len: step.min(len - i * step) }
        } else {
            let end = len - i * step;
            Span { start: end.saturating_sub(step), len: step.min(end) }
        }
    })
}

/// How many copies can share one journal entry. Together they never reach past the distance moved, so none of
/// them overwrites what another one still has to read, and the whole group can be repeated after a crash.
fn group(from: u64, to: u64) -> u64 {
    let step = from.abs_diff(to).clamp(1, MIB);
    (from.abs_diff(to).min(64 * MIB) / step).max(1)
}

pub struct Journal<'a> {
    /// Must be on another disk than the one being changed.
    pub path: &'a Path,
}

/// Moves a partition's data, then its table entry. Call again with the same arguments to resume.
pub fn move_partition(d: &Disk, from: Span, to: u64, journal: Journal, progress: Progress) -> Res<()> {
    let tag = format!("{}|{}|{}|{}|{}|{to}", d.model, d.serial, d.size, from.start, from.len);
    let saved = fs::read_to_string(journal.path).unwrap_or_default();
    let done: u64 = match saved.rsplit_once('\n') {
        Some((t, n)) if t == tag => n.parse().map_err(say("The move journal is damaged"))?,
        None if saved.is_empty() => 0,
        // A crash after the table was updated but before the journal was deleted: that move is complete.
        Some((t, _)) if t.rsplit_once('|').is_some_and(|(_, end)| {
            t.starts_with(&format!("{}|{}|{}|", d.model, d.serial, d.size)) && d.parts.iter().any(|p| p.span.start.to_string() == end)
        }) => 0,
        _ => return Err("Another move was interrupted. Finish that one first.".into()),
    };
    let _locks = lock(d, from)?;
    let raw = Raw::disk(d.index, true).map_err(say("Could not open the disk"))?;
    let mut page = buffer();
    let b = as_bytes(&mut page);
    let note = |n: u64| -> Res<()> {
        // Data must be on the disk before the journal says so.
        raw.flush().map_err(say("Could not write the disk"))?;
        let tmp = journal.path.with_extension("tmp");
        let mut f = File::create(&tmp).map_err(say("Could not write the journal"))?;
        write!(f, "{tag}\n{n}").and_then(|_| f.sync_all()).map_err(say("Could not write the journal"))?;
        drop(f);
        replace(&tmp, journal.path).map_err(say("Could not write the journal"))
    };
    if saved.is_empty() {
        raw.read(from.start, &mut b[..4096]).map_err(say("Could not read the disk"))?;
        if &b[3..11] == b"-FVE-FS-" {
            return Err("This partition is encrypted with BitLocker. Turn BitLocker off before moving it.".into());
        }
    }
    let mut moved = 0;
    for (i, s) in move_plan(from.start, to, from.len).enumerate() {
        moved += s.len;
        if (i as u64) < done {
            continue;
        }
        if i as u64 % group(from.start, to) == 0 {
            note(i as u64)?;
        }
        if !progress(moved, from.len) {
            raw.flush().map_err(say("Could not write the disk"))?;
            return Err("Paused. Start the same move again to finish it. The partition cannot be used until then.".into());
        }
        let n = s.len as usize;
        raw.read(from.start + s.start, &mut b[..n]).map_err(say("Could not read the disk"))?;
        raw.write(to + s.start, &b[..n]).map_err(say("Could not write the disk"))?;
    }
    // NTFS and FAT keep their distance from the start of the disk at byte 28; booting needs it right.
    let sector = d.sector as usize;
    raw.read(to, &mut b[..sector]).map_err(say("Could not read the disk"))?;
    if &b[3..7] == b"NTFS" || &b[82..85] == b"FAT" {
        let hidden = u32::try_from(to / d.sector).unwrap_or(0);
        b[28..32].copy_from_slice(&hidden.to_le_bytes());
        raw.write(to, &b[..sector]).map_err(say("Could not write the disk"))?;
    }
    note(from.len.div_ceil(from.start.abs_diff(to).clamp(1, MIB)))?;
    disk::set_partition_start(&raw.0, from.start, to).map_err(say("The data was moved, but the partition table could not be updated. Start the same move again"))?;
    let _ = fs::remove_file(journal.path);
    raw.refresh();
    Ok(())
}

fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let w = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let ok = unsafe { MoveFileExW(w(from).as_ptr(), w(to).as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Overwrites a file's contents, then deletes it.
// shortcut: SSDs and files compressed or copied by Windows can keep old data, use a full disk wipe or secure erase for those.
pub fn shred(path: &Path, progress: Progress) -> Res<()> {
    let mut f = fs::OpenOptions::new().write(true).open(path).map_err(say("Could not open the file"))?;
    let len = f.metadata().map_err(say("Could not read the file"))?.len();
    let zero = vec![0u8; MIB as usize];
    for (at, n) in chunks(len) {
        if !progress(at, len) {
            return Err(CANCELLED.into());
        }
        f.write_all(&zero[..n]).map_err(say("Could not overwrite the file"))?;
    }
    if unsafe { FlushFileBuffers(f.as_raw_handle()) } == 0 {
        return Err(format!("Could not overwrite the file: {}", io::Error::last_os_error()));
    }
    drop(f);
    fs::remove_file(path).map_err(say("Could not delete the file"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a move in memory, crashing after every possible step and resuming from the journal.
    #[test]
    fn a_move_survives_a_crash_at_any_step() {
        for (from, to) in [(5000usize, 1000usize), (1000, 5000), (3000, 2990), (2990, 3000), (3000, 2999)] {
            let len = 300usize;
            let step = from.abs_diff(to).clamp(1, MIB as usize);
            let plan: Vec<_> = move_plan(from as u64, to as u64, len as u64).collect();
            assert_eq!(plan.len(), len.div_ceil(step));
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            for crash in 0..=plan.len() {
                let mut disk = vec![0u8; 6000];
                disk[from..from + len].copy_from_slice(&data);
                let run = |disk: &mut Vec<u8>, s: &Span| {
                    let (a, n) = (s.start as usize, s.len as usize);
                    disk.copy_within(from + a..from + a + n, to + a);
                };
                plan[..crash].iter().for_each(|s| run(&mut disk, s));
                // The journal names the start of the group that was running, so all of it runs again.
                let g = group(from as u64, to as u64) as usize;
                plan[crash.saturating_sub(1) / g * g..].iter().for_each(|s| run(&mut disk, s));
                assert_eq!(disk[to..to + len], data, "from {from} to {to}, crash {crash}");
            }
        }
    }

    /// The same, at real sizes, where many copies share a journal entry. One number stands for each megabyte.
    #[test]
    fn a_large_move_survives_a_crash_in_any_group() {
        for (from, to) in [(100u64, 97u64), (97, 100), (300, 100), (100, 300)] {
            let (len, g) = (250usize, group(from * MIB, to * MIB) as usize);
            assert!(g as u64 <= from.abs_diff(to) && g <= 64);
            let plan: Vec<usize> = move_plan(from * MIB, to * MIB, len as u64 * MIB).map(|s| (s.start / MIB) as usize).collect();
            for crash in 1..=plan.len() {
                let mut disk = vec![0usize; 700];
                (0..len).for_each(|i| disk[from as usize + i] = i + 1);
                let (done, again) = (&plan[..crash], &plan[(crash - 1) / g * g..]);
                done.iter().chain(again).for_each(|i| disk[to as usize + i] = disk[from as usize + i]);
                assert!((0..len).all(|i| disk[to as usize + i] == i + 1), "from {from} to {to}, crash {crash}");
            }
        }
    }

    #[test]
    fn a_damaged_image_is_refused() {
        let path = std::env::temp_dir().join(format!("rustydisk-test-{}.img", std::process::id()));
        let mut img = MAGIC.to_vec();
        for v in [1u32, 512, 1] {
            img.extend(v.to_le_bytes());
        }
        img.extend(512u64.to_le_bytes());
        img.push(1);
        img.extend([9u8; 512]);
        img.extend(gpt::crc32(&[9; 512]).to_le_bytes());
        fs::write(&path, &img).unwrap();
        assert!(read_image(&path, |_, _, _| Ok(()), |_, _, b| { assert_eq!(b, [9; 512]); Ok(()) }).is_ok());
        img[100] ^= 1;
        fs::write(&path, &img).unwrap();
        assert!(read_image(&path, |_, _, _| Ok(()), |_, _, _| Ok(())).unwrap_err().contains("damaged"));
        fs::remove_file(&path).unwrap();
    }
}
