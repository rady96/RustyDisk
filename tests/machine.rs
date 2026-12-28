//! The features that change the running Windows itself. Only for the virtual machine that .github/install.py makes.
#![cfg(windows)]
use rustydisk::{
    charts,
    disk::{Disk, Style, snapshot},
    layout::{MIB, Span},
    ops::{Job, Op, Queue, Step},
    tools, vdisk,
};

/// Every test starts here, so none can run on a real PC by mistake.
fn machine() -> Vec<Disk> {
    let d = snapshot().unwrap();
    assert!(d.iter().any(|d| d.system) && d.iter().filter(|d| d.system).all(|d| d.model.contains("QEMU")), "only for the test machine: {d:?}");
    d
}

fn apply(disk: u32, op: Op) -> String {
    let mut q = Queue::default();
    q.add(&snapshot().unwrap(), Step { disk, op }).unwrap();
    q.apply(&mut |_, _, _| true).unwrap();
    println!("ok: {}", q.notes.join("\n"));
    q.notes.join("\n")
}

#[test]
#[ignore = "needs the test machine"]
fn health_checking_and_schedule() {
    let disks = machine();
    let text = tools::health().unwrap();
    println!("{text}");
    assert!(charts::health(&text).len() >= disks.len());
    for (what, text) in [("check", tools::check("C:", false)), ("optimize", tools::optimize("C:")), ("bitlocker", tools::bitlocker_status()), ("entries", tools::boot_entries())] {
        println!("{what}: {}", text.unwrap_or_else(|e| panic!("{what}: {e}")));
    }
    let task = || std::process::Command::new("schtasks").args(["/Query", "/TN", "RustyDisk optimize"]).output().unwrap().status.success();
    tools::schedule_optimize(true).unwrap();
    assert!(task());
    tools::schedule_optimize(false).unwrap();
    assert!(!task());
}

#[test]
#[ignore = "needs the test machine"]
fn bitlocker() {
    machine();
    let path = std::env::temp_dir().join("bitlocker.vhdx");
    let i = vdisk::create(&path, 400).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    apply(i, Op::Init(Style::Gpt));
    apply(i, Op::Create { span: Span { start: 20 * MIB, len: 300 * MIB }, fs: "NTFS".into(), label: "SECRET".into(), letter: Some('S') });
    std::fs::write(r"S:\a.txt", "kept").unwrap();
    let status = || tools::bitlocker_status().unwrap();
    let key = apply(i, Op::Tool { at: 20 * MIB, job: Job::Encrypt });
    assert!(key.split_whitespace().any(|w| w.split('-').count() == 8 && w.len() == 55), "no recovery key");
    // Protection starts when encrypting ends.
    for _ in 0..60 {
        if !status().contains("Encryption in Progress") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    println!("{}", status());
    assert!(status().contains("Protection On"));
    apply(i, Op::Tool { at: 20 * MIB, job: Job::Decrypt });
    assert_eq!(std::fs::read_to_string(r"S:\a.txt").unwrap(), "kept");
    vdisk::detach(&path).unwrap();
}

/// The machine must have started the old way. Afterwards it has to start the new way. A portable Windows already does,
/// and must be left as it is.
#[test]
#[ignore = "needs the test machine"]
fn to_gpt() {
    let d = machine().into_iter().find(|d| d.system).unwrap();
    assert_eq!(d.style, Style::Mbr);
    if d.parts.iter().any(|p| p.vol.as_ref().is_some_and(|v| v.label == "START")) {
        println!("refused: {}", Queue::default().add(&snapshot().unwrap(), Step { disk: d.index, op: Op::ToGpt }).unwrap_err());
        return;
    }
    apply(d.index, Op::ToGpt);
    assert_eq!(machine().into_iter().find(|d| d.system).unwrap().style, Style::Gpt);
}
