//! Real disk changes, only ever on virtual disks created here. Needs admin:
//! cargo test --test vhd -- --ignored --nocapture
#![cfg(windows)]
use rustydisk::{
    copy,
    disk::{Disk, Style, snapshot},
    layout::{MIB, Span},
    ops::{Job, Op, Queue, Step, With},
    recover, rescue, vdisk,
};
use std::{fs, io::Write, path::PathBuf, sync::{Mutex, MutexGuard}, thread::sleep, time::{Duration, Instant}};

struct Vhd {
    path: PathBuf,
    index: u32,
    size: u64,
}

impl Vhd {
    fn new(mb: u64) -> Vhd {
        let path = std::env::temp_dir().join(format!("rustydisk-{}-{mb}.vhdx", std::process::id()));
        let index = vdisk::create(&path, mb).unwrap();
        let v = Vhd { path, index, size: mb * MIB };
        for _ in 0..20 {
            if snapshot().unwrap().iter().any(|d| d.index == index) {
                break;
            }
            sleep(Duration::from_millis(100));
        }
        v.disk();
        v
    }

    /// Every use goes through here, so a real disk can never be picked by mistake.
    fn disk(&self) -> Disk {
        let d = snapshot().unwrap().into_iter().find(|d| d.index == self.index).expect("test disk missing");
        assert!(d.model.contains("Virtual Disk") && !d.system && d.size == self.size, "refusing to touch {d:?}");
        d
    }

    fn apply(&self, ops: &[Op]) {
        self.disk();
        let mut q = Queue::default();
        let now = snapshot().unwrap();
        for op in ops {
            q.add(&now, Step { disk: self.index, op: op.clone() }).unwrap();
        }
        let t = Instant::now();
        q.apply(&mut |_, _, _| true).unwrap();
        println!("{}", q.notes.join("\n"));
        println!("ok: {:.1?} disk {}: {}", t.elapsed(), self.index, ops.iter().map(|o| Step { disk: self.index, op: o.clone() }.describe()).collect::<Vec<_>>().join(", "));
    }

    /// Folder of the volume that starts at `start`. Windows may need a moment to mount it.
    fn root(&self, start: u64) -> PathBuf {
        for _ in 0..40 {
            if let Some(v) = self.disk().parts.iter().find(|p| p.span.start == start).and_then(|p| p.vol.clone()).filter(|v| !v.fs.is_empty()) {
                return v.path.into();
            }
            sleep(Duration::from_millis(250));
        }
        panic!("no volume at {start}: {:?}", self.disk());
    }
}

impl Drop for Vhd {
    fn drop(&mut self) {
        println!("step: detaching disk {}", self.index);
        if let Err(e) = vdisk::detach(&self.path).and_then(|_| fs::remove_file(&self.path).map_err(|e| e.to_string())) {
            println!("LEFTOVER {}: {e}", self.path.display());
        }
    }
}

/// Deletes the image even when a test fails.
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn data() -> Vec<u8> {
    let mut x = 12345u64;
    (0..20 * MIB / 8).flat_map(|_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()
    }).collect()
}

fn create(start: u64, len: u64, fs: &str) -> Op {
    Op::Create { span: Span { start: start * MIB, len: len * MIB }, fs: fs.into(), label: "TEST".into(), letter: None }
}

/// Reads the test file back from the partition that starts at `at` MB.
fn intact(v: &Vhd, at: u64, data: &[u8]) -> bool {
    println!("step: reading the file on disk {}", v.index);
    fs::read(v.root(at * MIB).join("file.bin")).unwrap() == data
}

#[test]
#[ignore = "needs admin"]
fn gpt_edit() {
    edit(Style::Gpt, 500);
}

#[test]
#[ignore = "needs admin"]
fn mbr_edit() {
    edit(Style::Mbr, 501);
}

#[test]
#[ignore = "needs admin"]
fn gpt_copy() {
    copies(Style::Gpt, [340, 360, 200]);
}

#[test]
#[ignore = "needs admin"]
fn mbr_copy() {
    copies(Style::Mbr, [341, 361, 201]);
}

#[test]
#[ignore = "needs admin"]
fn gpt_formats() {
    formats(Style::Gpt, 520);
}

#[test]
#[ignore = "needs admin"]
fn mbr_formats() {
    formats(Style::Mbr, 521);
}

/// chkdsk takes a Windows snapshot, and several at once stall each other for 10 seconds or more.
fn chkdsk_turn() -> MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// Windows' own checker must find nothing wrong. No input, so a question cannot leave it waiting.
fn healthy(v: &Vhd, at: u64, _turn: MutexGuard<()>) {
    println!("step: chkdsk on disk {}", v.index);
    let root = v.root(at * MIB);
    let out = std::process::Command::new("chkdsk").arg(root.to_str().unwrap().trim_end_matches('\\')).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(out.status.success(), "chkdsk at {at}, {}: {}", out.status, String::from_utf8_lossy(&out.stdout));
}

fn edit(style: Style, size: u64) {
    let data = data();
    let a = Vhd::new(size);
    a.apply(&[Op::Init(style)]);
    // Windows may add its own reserved partition to a new GPT disk, so start past it.
    a.apply(&[create(100, 100, "NTFS")]);
    fs::write(a.root(100 * MIB).join("file.bin"), &data).unwrap();
    let d = a.disk();
    let p = d.parts.iter().find(|p| p.span.start == 100 * MIB).unwrap();
    a.apply(&[Op::Resize { at: 100 * MIB, len: p.span.len + d.room_after(p) }]);
    assert!(a.disk().parts.iter().any(|p| p.span.len > (size - 103) * MIB), "extend");
    a.apply(&[Op::Resize { at: 100 * MIB, len: 160 * MIB }]);
    a.apply(&[Op::Resize { at: 100 * MIB, len: 140 * MIB }]);
    assert!(intact(&a, 100, &data), "resize");
    // Both directions, overlapping their own old place.
    for (from, to) in [(100, 130), (130, 90)] {
        a.apply(&[Op::Move { at: from * MIB, to: to * MIB }]);
        assert!(intact(&a, to, &data), "move {from} to {to}");
    }
    healthy(&a, 90, chkdsk_turn());
}

fn formats(style: Style, size: u64) {
    let data = data();
    let a = Vhd::new(size);
    a.apply(&[Op::Init(style)]);
    a.apply(&[create(90, 140, "NTFS")]);
    fs::write(a.root(90 * MIB).join("file.bin"), &data).unwrap();
    a.apply(&[create(300, 60, "FAT32"), create(370, 60, "exFAT")]);
    assert_eq!(a.disk().parts.iter().filter(|p| p.vol.as_ref().is_some_and(|v| !v.fs.is_empty())).count(), 3);

    for at in [90, 300, 370] {
        healthy(&a, at, chkdsk_turn());
    }

    a.apply(&[Job::Check, Job::Repair, Job::Optimize].map(|job| Op::Tool { at: 90 * MIB, job }));
    fs::write(a.root(300 * MIB).join("file.bin"), &data).unwrap();
    a.apply(&[Op::Tool { at: 300 * MIB, job: Job::ToNtfs }]);
    assert!(intact(&a, 300, &data) && a.disk().parts[1].vol.as_ref().unwrap().fs == "NTFS", "converted: {:?}", a.disk());

    let file = fs::File::create(a.root(90 * MIB).join("open.txt")).unwrap();
    let mut q = Queue::default();
    q.add(&snapshot().unwrap(), Step { disk: a.index, op: Op::Delete { at: 90 * MIB } }).unwrap();
    assert!(q.apply(&mut |_, _, _| true).unwrap_err().contains("in use"));
    drop(file);
    a.apply(&[Op::Delete { at: 90 * MIB }]);
    assert!(copy::surface_test(&a.disk(), &mut |_, _| true).unwrap().0.is_empty());
    let lost = recover::lost_partitions(&a.disk(), &mut |_, _| true).unwrap();
    let hit = lost.iter().find(|l| l.span.start == 90 * MIB).expect("lost partition not found");
    a.apply(&[Op::Create { span: hit.span, fs: "".into(), label: "".into(), letter: None }]);
    assert!(intact(&a, 90, &data), "lost partition");
    for style in [Style::Gpt, Style::Mbr] {
        a.apply(&[Op::FormatDisk { style, fs: "NTFS".into(), label: "ALL".into(), letter: None }]);
        let d = a.disk();
        let p = d.parts.iter().max_by_key(|p| p.span.len).unwrap();
        assert!(d.style == style && p.span.len + 40 * MIB > d.size && d.room_after(p) == 0, "{d:?}");
        assert_eq!(p.vol.as_ref().map(|v| (v.fs.as_str(), v.label.as_str())), Some(("NTFS", "ALL")));
    }
    a.apply(&[Op::Erase]);
}

fn copies(style: Style, sizes: [u64; 3]) {
    let data = data();
    let [a, b, small] = sizes.map(Vhd::new);
    a.apply(&[Op::Init(style)]);
    a.apply(&[create(100, 100, "NTFS"), create(210, 60, "FAT32")]);
    fs::write(a.root(100 * MIB).join("file.bin"), &data).unwrap();
    a.root(210 * MIB);
    assert!(copy::clone_disk(&a.disk(), &small.disk(), &mut |_, _| true).unwrap_err().contains("too small"));

    b.apply(&[Op::Replace(With::Clone(Box::new(a.disk())))]);
    assert!(intact(&b, 100, &data), "clone");

    let img = Temp(std::env::temp_dir().join(format!("rustydisk-{}-{style:?}.img", std::process::id())));
    copy::save_image(&a.disk(), &img.0, &mut |_, _| true).unwrap();
    b.apply(&[Op::Wipe { at: None }]);
    assert!(b.disk().parts.is_empty());
    b.apply(&[Op::Replace(With::Image(img.0.clone()))]);
    assert!(intact(&b, 100, &data), "image");

    // Windows reuses the first free slot in its file list, so give it others to take before the one that matters.
    let root = b.root(100 * MIB);
    fs::remove_file(root.join("file.bin")).unwrap();
    let extra = |n| root.join(format!("extra-{n}.txt"));
    (0..20).for_each(|n| fs::write(extra(n), [b'x'; 3000]).unwrap());
    // Written all the way out: a file deleted while still in memory never reaches the disk.
    let mut late = fs::File::create(root.join("late.bin")).unwrap();
    late.write_all(&data).and_then(|_| late.sync_all()).unwrap();
    drop(late);
    (0..20).for_each(|n| fs::remove_file(extra(n)).unwrap());
    fs::remove_file(root.join("late.bin")).unwrap();
    drop(copy::lock(&b.disk(), Span { start: 0, len: b.size }).unwrap()); // makes Windows write its changes out
    let part = Span { start: 100 * MIB, len: 100 * MIB };
    let files = recover::deleted_files(&b.disk(), part, &mut |_, _| true).unwrap();
    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    println!("undelete {style:?}: {} of 20 extras listed, file.bin listed: {}", names.iter().filter(|n| n.starts_with("extra-")).count(), names.contains(&"file.bin"));
    let f = files.iter().find(|f| f.name == "late.bin").unwrap_or_else(|| panic!("deleted file not found in {names:?}"));
    let saved = Temp(img.0.with_extension("bin"));
    recover::restore(&b.disk(), part, f, &saved.0).unwrap();
    assert!(fs::read(&saved.0).unwrap() == data, "undelete");
}

#[test]
#[ignore = "needs admin"]
fn stress_moves() {
    stress(false, 170);
}

#[test]
#[ignore = "needs admin"]
fn stress_moves_and_chkdsk() {
    stress(true, 180);
}

/// Moves partitions back and forth on several disks at once and names any step that stalls.
fn stress(checking: bool, size: u64) {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    const STALL: Duration = Duration::from_secs(10);
    let steps: Vec<Mutex<(&str, Instant)>> = (0..6).map(|_| Mutex::new(("starting", Instant::now()))).collect();
    let (stop, moves, longest) = (AtomicBool::new(false), AtomicU32::new(0), Mutex::new(Vec::<(Duration, &str)>::new()));
    let data = &data()[..5 << 20];
    let begin = Instant::now();
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..6usize).map(|n| {
            let (steps, moves, longest) = (&steps, &moves, &longest);
            s.spawn(move || {
                let step = |name: &'static str| {
                    let mut now = steps[n].lock().unwrap();
                    longest.lock().unwrap().push((now.1.elapsed(), now.0));
                    *now = (name, Instant::now());
                };
                let a = Vhd::new(size + n as u64);
                a.apply(&[Op::Init(if n % 2 == 0 { Style::Gpt } else { Style::Mbr })]);
                a.apply(&[create(20, 60, "NTFS")]);
                fs::write(a.root(20 * MIB).join("file.bin"), data).unwrap();
                let mut at = 20;
                while begin.elapsed() < Duration::from_secs(14) {
                    let to = if at == 20 { 50 } else { 20 };
                    step("move");
                    a.apply(&[Op::Move { at: at * MIB, to: to * MIB }]);
                    at = to;
                    step("find the volume");
                    let root = a.root(at * MIB);
                    step("open the file");
                    let mut f = fs::File::open(root.join("file.bin")).unwrap();
                    step("read the file");
                    let mut got = Vec::new();
                    std::io::Read::read_to_end(&mut f, &mut got).unwrap();
                    assert!(got == data, "the file changed");
                    step("close the file");
                    drop(f);
                    if checking {
                        step("queue");
                        let turn = chkdsk_turn();
                        step("chkdsk");
                        healthy(&a, at, turn);
                    }
                    moves.fetch_add(1, Relaxed);
                }
                step("detach");
                drop(a);
                step("finished");
            })
        }).collect();
        s.spawn(|| {
            let mut told = [""; 6];
            while !stop.load(Relaxed) {
                sleep(Duration::from_millis(500));
                for (n, m) in steps.iter().enumerate() {
                    let (name, since) = *m.lock().unwrap();
                    if !matches!(name, "finished" | "queue") && since.elapsed() > STALL && told[n] != name {
                        told[n] = name;
                        println!("STALL at {:.0?}: worker {n} ({}) in \"{name}\"", begin.elapsed(), if n % 2 == 0 { "GPT" } else { "MBR" });
                    }
                }
            }
        });
        let failed = workers.into_iter().map(|w| w.join().is_err()).filter(|f| *f).count();
        stop.store(true, Relaxed);
        let mut all = longest.lock().unwrap().clone();
        all.retain(|x| !matches!(x.1, "finished" | "queue"));
        all.sort_by(|a, b| b.cmp(a));
        println!("stress, chkdsk {checking}: {} moves, {failed} workers failed. Slowest: {:.1?}", moves.load(Relaxed), &all[..all.len().min(6)]);
        // Windows itself sometimes takes 180 seconds to detach a virtual disk, whatever is done before it.
        assert!(failed == 0 && all.iter().all(|x| x.0 < STALL || x.1 == "detach"));
    });
}

/// Makes a rescue USB on a disk already in use, then opens the result to check it. It is not started.
#[test]
#[ignore = "needs admin"]
fn rescue_usb() {
    let v = Vhd::new(1500);
    v.apply(&[Op::Init(Style::Gpt)]);
    v.apply(&[create(20, 60, "NTFS")]);
    let app = PathBuf::from(env!("CARGO_BIN_EXE_rustydisk"));
    let letter = ('D'..='Z').rev().find(|c| !PathBuf::from(format!("{c}:\\")).exists()).unwrap();
    let mut last = 0;
    let t = Instant::now();
    rescue::build(&v.disk(), &app, letter, &mut |done, total| {
        assert!(done >= last * total / 1000 && done <= total, "progress went from {last} to {done} of {total}");
        last = done * 1000 / total;
        true
    }).unwrap();
    println!("ok: rescue USB made in {:.0?}", t.elapsed());

    let d = v.disk();
    assert!(d.style == Style::Mbr && d.parts.len() == 1 && d.parts[0].active, "{d:?}");
    let vol = d.parts[0].vol.as_ref().unwrap();
    assert_eq!((vol.fs.as_str(), vol.label.as_str()), ("FAT32", rescue::LABEL));
    let (found, root) = rescue::usb(&snapshot().unwrap()).unwrap();
    assert_eq!(found, v.index);
    let boot = PathBuf::from(r"C:\Windows\Boot");
    for (from, to) in [(r"EFI\bootmgfw.efi", r"EFI\Boot\bootx64.efi"), (r"DVD\EFI\BCD", r"EFI\Microsoft\Boot\BCD"), (r"DVD\EFI\boot.sdi", r"boot\boot.sdi"), (r"PCAT\bootmgr", "bootmgr"), (r"DVD\PCAT\BCD", r"boot\BCD")] {
        assert!(fs::read(boot.join(from)).unwrap() == fs::read(root.join(to)).unwrap(), "{to} differs");
    }

    // Look inside the finished image, read-only.
    let mount = std::env::temp_dir().join(format!("rustydisk-{}-mount", std::process::id()));
    fs::create_dir(&mount).unwrap();
    let dism = |args: &[String]| {
        let o = std::process::Command::new("dism").args(args).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    };
    let dir = format!("/MountDir:{}", mount.display());
    dism(&["/Mount-Image".into(), format!(r"/ImageFile:{letter}:\sources\boot.wim"), "/Index:1".into(), dir.clone(), "/ReadOnly".into()]);
    let same = fs::read(mount.join(r"RustyDisk\rustydisk.exe")).ok() == fs::read(&app).ok();
    let start = fs::read_to_string(mount.join(r"Windows\System32\winpeshl.ini")).unwrap_or_default();
    let menu = mount.join(r"sources\recovery\RecEnv.exe").exists();
    dism(&["/Unmount-Image".into(), dir, "/Discard".into()]);
    fs::remove_dir(&mount).unwrap();
    assert!(same && menu && start.contains(r"\RustyDisk\rustydisk.exe"), "app {same}, menu {menu}, start {start:?}");
}
