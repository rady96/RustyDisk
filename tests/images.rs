//! Changes disk images the tests make themselves, never a real disk.
//! Needs root: cargo test --test images --config "target.'cfg(unix)'.runner='sudo'" -- --ignored --test-threads=1
#![cfg(unix)]
use rustydisk::{
    copy,
    disk::{Disk, FORMATS, Style, can_make, name, part_path, snapshot},
    layout::{MIB, Span},
    ops::{Job, Op, Queue, RESIZABLE, Step, With, preview},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const MAC: bool = cfg!(target_os = "macos");

fn sh(cmd: &str) -> String {
    let o = Command::new("sh").args(["-c", cmd]).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success(), "{cmd}\n{text}");
    text
}

struct Image {
    file: PathBuf,
    dev: String,
    index: u32,
}

impl Image {
    fn new(tag: &str, mb: u64) -> Image {
        let file = std::env::temp_dir().join(format!("rustydisk-{}-{tag}.img", std::process::id()));
        fs::File::create(&file).unwrap().set_len(mb * MIB).unwrap();
        let f = file.display();
        let dev = if MAC { sh(&format!("hdiutil attach -nomount -imagekey diskimage-class=CRawDiskImage {f}")) } else { sh(&format!("losetup -fP --show {f}")) };
        let dev = dev.split_whitespace().next().unwrap().to_string();
        let index = snapshot().unwrap().iter().map(|d| d.index).find(|i| format!("/dev/{}", name(*i)) == dev).expect("the image is listed");
        Image { file, dev, index }
    }
    fn now(&self) -> Disk {
        snapshot().unwrap().into_iter().find(|d| d.index == self.index).unwrap()
    }
    fn run(&self, op: Op) -> Result<(), String> {
        let mut q = Queue::default();
        q.add(&snapshot().unwrap(), Step { disk: self.index, op })?;
        q.apply(&mut |_, _, _| true)
    }
    /// Mounts a partition, runs `f` inside it and unmounts it.
    fn inside<R>(&self, number: u32, f: impl FnOnce(&Path) -> R) -> R {
        let dir = PathBuf::from(format!("{}-{number}", self.file.display()));
        fs::create_dir_all(&dir).unwrap();
        let dev = part_path(self.index, number);
        // diskutil lists the whole disk, so keep to the line about this partition.
        // An APFS partition holds a container, whose volume is what gets mounted.
        // macOS mounts new volumes by itself, which can get in between, so check that ours is where it should be.
        let mac = format!("d={}; for i in 1 2 3 4 5; do v=$(diskutil list {dev} | awk '$NF == \"{}\"' | grep -o 'Container disk[0-9]*' | sed 's/Container //'); p=${{v:-{dev}}}${{v:+s1}}; diskutil unmount force $p; diskutil mount -mountPoint $d $p; [ $(stat -f %d $d) != $(stat -f %d $d/..) ] && exit 0; sleep 1; done; diskutil list; mount; exit 1", dir.display(), dev.trim_start_matches("/dev/"));
        sh(&if MAC { mac } else { format!("mount {dev} {}", dir.display()) });
        let r = f(&dir);
        sh(&format!("sync; {} {}", if MAC { "diskutil unmount" } else { "umount" }, dir.display()));
        let _ = fs::remove_dir(&dir);
        r
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let _ = Command::new(if MAC { "hdiutil" } else { "losetup" }).args([if MAC { "detach" } else { "-d" }, &self.dev]).output();
        let _ = fs::remove_file(&self.file);
    }
}

fn check(img: &Image) {
    if MAC {
        if img.now().style == Style::Gpt {
            let out = sh(&format!("gpt -r show {}", img.dev));
            assert!(out.contains("Sec GPT table") && !out.to_lowercase().contains("invalid") && !out.contains("error"), "{out}");
        }
    } else {
        let out = sh(&format!("sfdisk --verify {} 2>&1", img.dev));
        assert!(out.contains("No errors detected"), "{out}");
    }
    for p in img.now().parts {
        let dev = part_path(img.index, p.number);
        let fs = p.vol.map(|v| v.fs).unwrap_or_default();
        match (fs.as_str(), MAC) {
            ("FAT32", true) => sh(&format!("fsck_msdos -n {dev}")),
            ("FAT32", false) => sh(&format!("fsck.fat -n {dev}")),
            ("ext4", _) => sh(&format!("e2fsck -fn {dev}")),
            ("exFAT", true) => sh(&format!("fsck_exfat -n {dev}")),
            ("exFAT", false) => sh(&format!("fsck.exfat -n {dev}")),
            ("btrfs", _) => sh(&format!("btrfs check {dev}")),
            ("NTFS", _) => sh(&format!("ntfsfix -n {dev}")),
            _ => String::new(),
        };
    }
}

fn scenario(style: Style) {
    let img = Image::new(if style == Style::Gpt { "gpt" } else { "mbr" }, 700);
    assert_eq!((img.now().style, img.now().parts.len(), img.now().system), (Style::Raw, 0, false));
    img.run(Op::Init(style)).unwrap();
    assert_eq!(img.now().style, style);

    // One partition for each file system.
    let kinds: Vec<&str> = FORMATS.iter().map(|f| f.0).filter(|f| can_make(f) && !(style == Style::Mbr && *f == "APFS")).take(if style == Style::Mbr { 4 } else { 9 }).collect();
    println!("{style:?}: {kinds:?}");
    let mut at = MIB;
    for fs in &kinds {
        let len = if matches!(*fs, "btrfs" | "APFS") { 200 } else { 100 } * MIB;
        img.run(Op::Create { span: Span { start: at, len }, fs: fs.to_string(), label: "RUSTY".into(), letter: None }).unwrap_or_else(|e| panic!("{fs}: {e}"));
        at += len;
    }
    let d = img.now();
    let found: Vec<_> = d.parts.iter().map(|p| p.vol.as_ref().map_or(("", ""), |v| (v.fs.as_str(), v.label.as_str()))).collect();
    assert_eq!(found, kinds.iter().map(|k| (*k, "RUSTY")).collect::<Vec<_>>());
    check(&img);

    // Every file system takes a file and gives it back.
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    for p in &d.parts {
        img.inside(p.number, |dir| fs::write(dir.join("a.bin"), &data).unwrap());
    }
    let holds = |img: &Image, n: u32| img.inside(n, |dir| fs::read(dir.join("a.bin")).unwrap_or_else(|e| panic!("partition {n}: {e}\n{}", sh(&format!("ls -la {0}; df {0}; mount; {1}", dir.display(), if MAC { "diskutil list" } else { "lsblk" })))) == data);
    assert!(d.parts.iter().all(|p| holds(&img, p.number)));

    // A partition in use must stop every change to its disk.
    let first = &d.parts[0];
    img.inside(first.number, |dir| {
        let _open = fs::File::open(dir.join("a.bin")).unwrap();
        for op in [Op::Delete { at: first.span.start }, Op::Erase, Op::Wipe { at: None }] {
            let e = img.run(op.clone()).unwrap_err();
            println!("in use: {e}");
        }
        assert!(copy::write_iso(&dir.join("a.bin"), &img.now(), &mut |_, _| true).is_err());
        assert_eq!(fs::read(dir.join("a.bin")).unwrap(), data);
    });
    assert!(img.now().same_as(&d));

    // Clone and back up. The copies must hold the same files.
    let copy_to = Image::new("copy", 800);
    let ok = &mut |_, _| true;
    copy_to.run(Op::Replace(With::Clone(Box::new(img.now())))).unwrap();
    let file = img.file.with_extension("rdimg");
    copy::save_image(&img.now(), &file, ok).unwrap();
    for round in ["clone", "restore"] {
        let c = copy_to.now();
        assert_eq!((c.style, c.spans()), (style, d.spans()), "{round}");
        check(&copy_to);
        assert!(c.parts.iter().filter(|p| p.vol.as_ref().unwrap().fs != "btrfs").all(|p| holds(&copy_to, p.number)), "{round}");
        if round == "clone" {
            copy_to.run(Op::Erase).unwrap();
            assert_eq!((copy_to.now().style, copy_to.now().parts.len()), (Style::Raw, 0));
            copy_to.run(Op::Replace(With::Image(file.clone()))).unwrap();
        }
    }
    fs::remove_file(&file).unwrap();
    drop(copy_to);

    // Formatting, deleting and wiping one partition leaves the others alone.
    let (one, two, last) = (&d.parts[0], &d.parts[1], d.parts.last().unwrap());
    img.run(Op::Format { at: one.span.start, fs: "FAT32".into(), label: "NEW".into(), quick: true }).unwrap();
    img.run(Op::Wipe { at: Some(two.span.start) }).unwrap();
    let after = img.now();
    assert_eq!(after.parts[0].vol.as_ref().map(|v| (v.fs.as_str(), v.label.as_str())), Some(("FAT32", "NEW")));
    assert!(after.parts[1].vol.is_none());
    assert!(holds(&img, last.number));
    img.run(Op::Delete { at: two.span.start }).unwrap();
    assert_eq!(img.now().parts.len(), d.parts.len() - 1);
    // Its number is free again, and a new partition can use it.
    img.run(Op::Create { span: two.span, fs: "exFAT".into(), label: String::new(), letter: None }).unwrap();
    assert!(holds(&img, last.number));
    check(&img);

    // A file written as is ends up on the disk as is.
    let iso = img.file.with_extension("iso");
    fs::write(&iso, &data).unwrap();
    img.run(Op::Replace(With::Iso(iso.clone()))).unwrap();
    assert_eq!(fs::read(&img.dev).unwrap()[..data.len()], data);
    fs::remove_file(&iso).unwrap();
    img.run(Op::Wipe { at: None }).unwrap();
    assert!(fs::read(&img.dev).unwrap().iter().all(|b| *b == 0));
    assert!(copy::surface_test(&img.now(), ok).unwrap().0.is_empty());
    assert!(copy::speed_test(&img.now()).unwrap().0 > 0.0);
}

/// Grows and shrinks a partition of each kind with a file in it, next to one that must not change.
fn resizing(style: Style) {
    let data: Vec<u8> = (0..30_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let img = Image::new(if style == Style::Gpt { "gpt-size" } else { "mbr-size" }, 1000);
    let same = |n: u32| img.inside(n, |dir| fs::read(dir.join("a.bin")).unwrap() == data);
    let kinds: Vec<&str> = RESIZABLE.iter().copied().filter(|f| can_make(f) && !(style == Style::Mbr && *f == "APFS")).collect();
    for fs in kinds {
        println!("{style:?}: {fs}");
        // Works whatever was on the disk before.
        img.run(Op::FormatDisk { style, fs: "exFAT".into(), label: "ALL".into(), letter: None }).unwrap();
        let d = img.now();
        assert_eq!((d.style, d.parts.len(), d.room_after(&d.parts[0])), (style, 1, 0));
        assert!(d.parts[0].span.len >= 997 * MIB && d.parts[0].vol.as_ref().is_some_and(|v| v.fs == "exFAT" && v.label == "ALL"));
        img.run(Op::Delete { at: MIB }).unwrap();
        for (start, len, fs) in [(1, 300, fs), (700, 100, "exFAT")] {
            img.run(Op::Create { span: Span { start: start * MIB, len: len * MIB }, fs: fs.into(), label: "SIZE".into(), letter: None }).unwrap();
        }
        let (one, two) = (img.now().parts[0].number, img.now().parts[1].number);
        [one, two].iter().for_each(|n| img.inside(*n, |dir| fs::write(dir.join("a.bin"), &data).unwrap()));
        if MAC && style == Style::Mbr {
            assert!(img.run(Op::Resize { at: MIB, len: 400 * MIB }).unwrap_err().contains("GPT"));
            continue;
        }
        let d = img.now();
        assert_eq!(d.room_after(&d.parts[0]), 399 * MIB);
        for len in [699 * MIB, 350 * MIB, 400 * MIB] {
            img.run(Op::Resize { at: MIB, len }).unwrap_or_else(|e| panic!("{fs} to {}: {e}", len / MIB));
            let d = img.now();
            // diskutil rounds to what the file system likes.
            assert!(d.parts[0].span.len.abs_diff(len) < 2 * MIB, "{fs}: {} instead of {len}", d.parts[0].span.len);
            assert_eq!(d.parts[1].span, Span { start: 700 * MIB, len: 100 * MIB });
            let total: u64 = img.inside(one, |dir| sh(&format!("df -Pk {}", dir.display())).lines().nth(1).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap());
            assert!((len * 8 / 10..=len).contains(&(total * 1024)), "{fs}: {total} KB in {len}");
            assert!(same(one) && same(two), "{fs}");
        }
        assert!(img.run(Op::Resize { at: MIB, len: 5 * MIB }).is_err(), "{fs}: the file does not fit");
        assert!(same(one));
        for (n, job) in [(0, Job::Check), (0, Job::Repair), (1, Job::Check), (1, Job::Repair)] {
            let r = img.run(Op::Tool { at: img.now().parts[n].span.start, job });
            if n == 0 && fs == "btrfs" && job == Job::Repair { assert!(r.is_err()) } else { r.unwrap() }
        }
        assert!(same(one) && same(two), "{fs} after checking");
        check(&img);
    }
    if style == Style::Mbr {
        img.run(Op::Active { at: 700 * MIB }).unwrap();
        assert_eq!(img.now().parts.iter().map(|p| p.active).collect::<Vec<_>>(), [false, true]);
    }
}

#[test]
#[ignore = "needs root"]
fn gpt_sizes() {
    resizing(Style::Gpt);
}

#[test]
#[ignore = "needs root"]
fn mbr_sizes() {
    resizing(Style::Mbr);
}

#[test]
#[ignore = "needs root"]
fn gpt() {
    scenario(Style::Gpt);
}

#[test]
#[ignore = "needs root"]
fn mbr() {
    scenario(Style::Mbr);
}

#[test]
#[ignore = "needs root"]
fn the_running_system_is_protected() {
    let t = std::time::Instant::now();
    let all = snapshot().unwrap();
    println!("reading the disks took {:?}", t.elapsed());
    for d in &all {
        println!("{} {:?} {} system={} {:?}", name(d.index), d.model, d.size, d.system, d.parts.iter().map(|p| (p.number, &p.name, p.vol.as_ref().map(|v| (&v.fs, &v.mounts)))).collect::<Vec<_>>());
    }
    let system: Vec<_> = all.iter().filter(|d| d.system).collect();
    assert!(!system.is_empty());
    // LVM, encryption and snapshots put "/" on a device of their own, on top of the partitions.
    let layered = !MAC && std::fs::read_dir(format!("/sys/dev/block/{}/slaves", sh("findmnt -no MAJ:MIN /").trim())).is_ok_and(|mut s| s.next().is_some());
    if !MAC && !layered {
        assert!(system.iter().any(|d| d.parts.iter().any(|p| p.vol.as_ref().is_some_and(|v| v.mounts.iter().any(|m| m == "/")))), "the main partition must be recognised");
    }
    for d in system {
        for op in [Op::Erase, Op::Init(Style::Gpt), Op::Wipe { at: None }, Op::Delete { at: d.parts.first().map_or(0, |p| p.span.start) }] {
            assert!(preview(&mut d.clone(), &op).is_err());
        }
        assert!(copy::wipe(d, Span { start: 0, len: MIB }, &mut |_, _| true).is_err());
        // Even with the first check fooled, the system itself must refuse. Not something to try on your own computer.
        if std::env::var_os("CI").is_none() {
            continue;
        }
        let fooled = Disk { system: false, ..(*d).clone() };
        println!("refused: {}", copy::lock(&fooled, Span { start: 0, len: d.size }).err().expect("the running system must not be unmounted"));
    }
}
