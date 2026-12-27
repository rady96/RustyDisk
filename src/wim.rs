//! Reads Windows image files (WIM and ESD), and splits big ones into parts that fit on FAT32.
use crate::{
    copy::{Progress, Res, say},
    layout::MIB,
};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

const HEADER: usize = 208;
const ENTRY: usize = 50;
/// Marks a header whose data is spread over several files.
const SPANNED: u32 = 8;
/// Marks a resource that lists the files of one edition, and one that packs many files together.
const METADATA: u8 = 2;
const SOLID: u8 = 0x10;

fn num(b: &[u8], at: usize, len: usize) -> u64 {
    b[at..at + len].iter().rev().fold(0, |n, x| n << 8 | *x as u64)
}

/// Where something is in the file: 7 bytes of length, 1 of flags, then its place and its unpacked length.
#[derive(Clone, Copy, Debug)]
struct Place {
    at: u64,
    len: u64,
    flags: u8,
}

fn place(b: &[u8], at: usize) -> Place {
    Place { len: num(b, at, 7), flags: b[at + 7], at: num(b, at + 8, 8) }
}

fn put(b: &mut [u8], at: usize, p: Place, unpacked: u64) {
    b[at..at + 7].copy_from_slice(&p.len.to_le_bytes()[..7]);
    b[at + 7] = p.flags;
    b[at + 8..at + 16].copy_from_slice(&p.at.to_le_bytes());
    b[at + 16..at + 24].copy_from_slice(&unpacked.to_le_bytes());
}

pub struct Wim {
    file: BufReader<File>,
    header: Vec<u8>,
    size: u64,
}

const BAD: &str = "The Windows image in this ISO is damaged.";

impl Wim {
    pub fn open(path: &Path) -> Res<Wim> {
        let file = File::open(path).map_err(say("Could not read the Windows image"))?;
        let size = file.metadata().map_err(say("Could not read the Windows image"))?.len();
        let mut w = Wim { file: BufReader::with_capacity(MIB as usize, file), header: vec![], size };
        w.header = w.read(Place { at: 0, len: HEADER as u64, flags: 0 })?;
        if &w.header[..8] != b"MSWIM\0\0\0" || num(&w.header, 8, 4) != HEADER as u64 { Err(BAD.into()) } else { Ok(w) }
    }

    fn read(&mut self, p: Place) -> Res<Vec<u8>> {
        // The tables are small. Anything else is a damaged file, which must not use up all memory.
        if p.len > 256 * MIB || p.at.checked_add(p.len).is_none_or(|end| end > self.size) {
            return Err(BAD.into());
        }
        let mut b = vec![0; p.len as usize];
        self.file.seek(SeekFrom::Start(p.at)).and_then(|_| self.file.read_exact(&mut b)).map_err(say("Could not read the Windows image"))?;
        Ok(b)
    }

    /// What Windows says about the editions inside.
    pub fn about(&mut self) -> Res<About> {
        let raw = self.read(place(&self.header, 72))?;
        let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).skip_while(|c| *c == 0xFEFF).collect();
        Ok(read_about(&String::from_utf16_lossy(&units)))
    }

    /// Writes `install.swm`, `install2.swm` and so on into `folder`, each at most `most` bytes.
    /// Windows Setup looks for these by itself when there is no `install.wim`.
    pub fn split(&mut self, folder: &Path, most: u64, progress: Progress) -> Res<()> {
        let table = place(&self.header, 48);
        // A packed table has never been seen in the wild, and Windows' own tools do not write one either.
        if table.flags & 4 != 0 || table.len as usize % ENTRY != 0 {
            return Err(BAD.into());
        }
        let raw = self.read(table)?;
        let mut all: Vec<(Place, &[u8])> = raw.chunks_exact(ENTRY).map(|e| (place(e, 0), e)).collect();
        if all.iter().any(|e| e.0.flags & SOLID != 0) {
            return Err("This ISO packs Windows in one piece larger than 4 GB, which cannot be split for a USB drive.".into());
        }
        // The lists of files go first, so that the first part alone shows which editions there are.
        all.sort_by_key(|e| (e.0.flags & METADATA == 0, e.0.at));
        let xml_at = place(&self.header, 72);
        let xml = self.read(xml_at)?;
        // Every part repeats the header and the description, and has a table of its own.
        let room = most.saturating_sub(HEADER as u64 + xml.len() as u64);
        let mut parts: Vec<Vec<(Place, &[u8])>> = vec![vec![]];
        let mut used = 0;
        for e in all {
            let need = e.0.len + ENTRY as u64;
            if need > room {
                return Err("One file inside this Windows image is larger than 4 GB, so it cannot be put on a USB drive.".into());
            }
            if used + need > room {
                parts.push(vec![]);
                used = 0;
            }
            used += need;
            parts.last_mut().unwrap().push(e);
        }
        let total: u64 = parts.iter().flatten().map(|e| e.0.len).sum();
        let count = parts.len() as u16;
        let (mut done, mut buf) = (0, vec![0u8; MIB as usize]);
        for (n, part) in parts.iter().enumerate() {
            let name = if n == 0 { "install.swm".into() } else { format!("install{}.swm", n + 1) };
            let fail = format!("Could not write {name}");
            let mut out = BufWriter::with_capacity(MIB as usize, File::create(folder.join(&name)).map_err(say(&fail))?);
            out.write_all(&[0; HEADER]).map_err(say(&fail))?;
            let (mut at, mut list) = (HEADER as u64, Vec::with_capacity(part.len() * ENTRY));
            for (from, entry) in part {
                if from.at.checked_add(from.len).is_none_or(|end| end > self.size) {
                    return Err(BAD.into());
                }
                self.file.seek(SeekFrom::Start(from.at)).map_err(say("Could not read the Windows image"))?;
                let mut left = from.len;
                while left > 0 {
                    let k = left.min(MIB) as usize;
                    self.file.read_exact(&mut buf[..k]).map_err(say("Could not read the Windows image"))?;
                    out.write_all(&buf[..k]).map_err(say(&fail))?;
                    left -= k as u64;
                    done += k as u64;
                    if !progress(done, total) {
                        return Err("Cancelled.".into());
                    }
                }
                let mut e = entry.to_vec();
                put(&mut e, 0, Place { at, ..*from }, num(entry, 16, 8));
                e[24..26].copy_from_slice(&(n as u16 + 1).to_le_bytes());
                list.extend(e);
                at += from.len;
            }
            out.write_all(&list).and_then(|_| out.write_all(&xml)).map_err(say(&fail))?;
            let mut h = self.header.clone();
            let flags = num(&h, 16, 4) as u32 | SPANNED;
            h[16..20].copy_from_slice(&flags.to_le_bytes());
            h[40..42].copy_from_slice(&(n as u16 + 1).to_le_bytes());
            h[42..44].copy_from_slice(&count.to_le_bytes());
            put(&mut h, 48, Place { at, len: list.len() as u64, flags: table.flags }, list.len() as u64);
            put(&mut h, 72, Place { at: at + list.len() as u64, len: xml.len() as u64, flags: xml_at.flags }, xml.len() as u64);
            // No checksum table: it is optional, and described the file as a whole.
            h[124..148].fill(0);
            (|| {
                out.seek(SeekFrom::Start(0))?;
                out.write_all(&h)?;
                out.into_inner().map_err(|e| e.into_error())?.sync_all()
            })().map_err(say(&fail))?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    /// Numbered from 1, as Windows does.
    pub editions: Vec<String>,
    pub build: u32,
    /// As answer files spell it: amd64, arm64 or x86.
    pub arch: &'static str,
}

fn between<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let from = text.find(&format!("<{tag}>"))? + tag.len() + 2;
    Some(&text[from..from + text[from..].find(&format!("</{tag}>"))?])
}

fn read_about(xml: &str) -> About {
    let editions = xml.split("<IMAGE ").skip(1).map(|i| between(i, "DISPLAYNAME").or(between(i, "NAME")).unwrap_or("Windows").to_string()).collect();
    let arch = match between(xml, "ARCH") { Some("0") => "x86", Some("12") => "arm64", _ => "amd64" };
    About { editions, build: between(xml, "BUILD").and_then(|b| b.parse().ok()).unwrap_or(0), arch }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small image with `files` inside, laid out as Windows does.
    fn image(files: &[Vec<u8>], flags: u8) -> Vec<u8> {
        let mut b = vec![0; HEADER];
        b[..8].copy_from_slice(b"MSWIM\0\0\0");
        b[8..12].copy_from_slice(&(HEADER as u32).to_le_bytes());
        b[40..44].copy_from_slice(&[1, 0, 1, 0]);
        let mut table = vec![];
        for (n, f) in files.iter().enumerate() {
            let mut e = [0u8; ENTRY];
            // The list of files comes last in real images too.
            put(&mut e, 0, Place { at: b.len() as u64, len: f.len() as u64, flags: if n + 1 == files.len() { METADATA } else { flags } }, f.len() as u64);
            e[24] = 1;
            e[30] = n as u8;
            table.extend(e);
            b.extend(f);
        }
        let xml: Vec<u8> = "\u{FEFF}<WIM><IMAGE INDEX=\"1\"><WINDOWS><ARCH>9</ARCH><VERSION><BUILD>26200</BUILD></VERSION></WINDOWS><NAME>Home</NAME></IMAGE><IMAGE INDEX=\"2\"><NAME>x</NAME><DISPLAYNAME>Pro</DISPLAYNAME></IMAGE></WIM>".encode_utf16().flat_map(u16::to_le_bytes).collect();
        for (field, data) in [(48, table), (72, xml)] {
            let at = b.len() as u64;
            put(&mut b, field, Place { at, len: data.len() as u64, flags: 2 }, data.len() as u64);
            b.extend(data);
        }
        b
    }

    #[test]
    fn split_images_keep_every_file() {
        let dir = std::env::temp_dir().join(format!("rustydisk-wim-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let files: Vec<Vec<u8>> = (0..9u8).map(|n| vec![n; 1000 + n as usize * 700]).collect();
        let path = dir.join("install.wim");
        std::fs::write(&path, image(&files, 4)).unwrap();
        let mut w = Wim::open(&path).unwrap();
        assert_eq!(w.about().unwrap(), About { editions: vec!["Home".into(), "Pro".into()], build: 26200, arch: "amd64" });
        w.split(&dir, 12_000, &mut |_, _| true).unwrap();

        let mut seen = vec![];
        let names: Vec<_> = (1..20).map(|n| dir.join(if n == 1 { "install.swm".into() } else { format!("install{n}.swm") })).take_while(|p| p.exists()).collect();
        assert!(names.len() > 2);
        for (n, p) in names.iter().enumerate() {
            let b = std::fs::read(p).unwrap();
            assert!(b.len() <= 12_000 && num(&b, 16, 4) as u32 & SPANNED != 0);
            assert_eq!((num(&b, 40, 2), num(&b, 42, 2)), (n as u64 + 1, names.len() as u64));
            let t = place(&b, 48);
            for e in b[t.at as usize..(t.at + t.len) as usize].chunks(ENTRY) {
                let r = place(e, 0);
                assert!(b[r.at as usize..(r.at + r.len) as usize] == files[e[30] as usize] && num(e, 24, 2) == n as u64 + 1);
                assert!(n == 0 || r.flags & METADATA == 0);
                seen.push(e[30]);
            }
            assert_eq!(Wim::open(p).unwrap().about().unwrap().build, 26200);
        }
        seen.sort();
        assert_eq!(seen, (0..9).collect::<Vec<u8>>());
        assert!(Wim::open(&path).unwrap().split(&dir, 5_000, &mut |_, _| true).is_err(), "a file larger than a part");
        std::fs::write(&path, image(&files, SOLID)).unwrap();
        assert!(Wim::open(&path).unwrap().split(&dir, 12_000, &mut |_, _| true).is_err());
        std::fs::write(&path, &image(&files, 4)[..5000]).unwrap();
        assert!(Wim::open(&path).unwrap().about().is_err(), "cut short");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
