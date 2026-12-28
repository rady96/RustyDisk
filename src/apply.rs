//! Carries out one step on Windows.
use crate::{
    copy::{self, Progress, Res, say},
    disk::{self, Disk, Partition, Style, Volume, snapshot},
    gpt::crc32,
    layout::{MIB, Span},
    ops::{BASIC, Job, Op, Step, With, find},
    rescue, tools,
};
use std::{path::PathBuf, process::Command};

/// Checked once, before the first step.
pub fn ready(disks: &[Disk], steps: &[Step]) -> Res<()> {
    // A Windows that cannot start cannot be woken up either. The repair only reads its drive, and writes to the startup partition.
    let repair = steps.iter().all(|s| matches!(s.op, Op::Tool { job: Job::RepairBoot, .. }));
    if !tools::in_rescue() || repair {
        return Ok(());
    }
    for v in disks.iter().flat_map(|d| &d.parts).filter_map(|p| p.vol.as_ref()) {
        let name = v.mounts.first().unwrap_or(&v.path);
        if rescue::asleep(v.path.as_ref()).map_err(|e| format!("Could not see whether a Windows on {name} is asleep, so nothing was changed. {e}"))? {
            return Err("Windows on this PC is asleep, not shut down, so changing its disks now could destroy files.\nStart Windows, choose Restart (not Shut down), and start from the rescue USB again. If Windows cannot start, apply only Repair startup files first. Nothing was changed.".into());
        }
    }
    Ok(())
}

/// Refuses changes that would stop the running copy of Windows from working.
pub fn guard(d: &Disk, p: &Partition) -> Res<()> {
    let drive = std::env::var("SystemDrive").unwrap_or("C:".into()).to_uppercase();
    let windows = p.vol.as_ref().is_some_and(|v| v.mounts.iter().any(|m| m.to_uppercase().starts_with(&drive)));
    if windows || (d.system && (d.style == Style::Mbr || p.kind != BASIC)) {
        return Err("Windows needs this partition to run.".into());
    }
    Ok(())
}

/// The last lines a Windows tool printed, which is where the reason is.
fn tail(what: &str, output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<_> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    format!("{what}: {}", lines[lines.len().saturating_sub(2)..].join(" "))
}

/// One journal per disk, named by its identity because disk numbers can change between runs.
fn journal_path(d: &Disk) -> Res<PathBuf> {
    let id = crc32(format!("{}|{}|{}", d.model, d.serial, d.size).as_bytes());
    let folder = if tools::in_rescue() {
        // Everything else here lives in memory and is lost with the power.
        let disks = snapshot().map_err(say("Could not read the disks"))?;
        match rescue::usb(&disks) {
            Some((i, root)) if i != d.index => root,
            Some(_) => return Err("Partitions on the rescue USB itself cannot be moved.".into()),
            None => return Err("Plug the rescue USB back in. Progress is saved on it, so a power cut cannot cost you data.".into()),
        }
    } else {
        std::env::var_os("ProgramData").unwrap_or(r"C:\ProgramData".into()).into()
    };
    Ok(folder.join(format!("RustyDisk-move-{id:08x}.journal")))
}

/// A move that was interrupted, if its disk is connected. Running it again finishes it.
pub fn unfinished(disks: &[Disk]) -> Option<Step> {
    disks.iter().find_map(|d| {
        let text = std::fs::read_to_string(journal_path(d).ok()?).ok()?;
        let mut f = text.lines().next()?.rsplit('|');
        let (to, _, at) = (f.next()?.parse().ok()?, f.next()?, f.next()?.parse().ok()?);
        d.parts.iter().any(|p| p.span.start == at).then_some(Step { disk: d.index, op: Op::Move { at, to } })
    })
}

/// The volume at `at`. Windows needs a moment to notice a new partition.
fn wait_for_volume(disk: u32, at: u64) -> Res<(Disk, Volume)> {
    for _ in 0..50 {
        let now = snapshot().map_err(say("Could not read the disks"))?;
        let d = now.into_iter().find(|d| d.index == disk).ok_or("That disk is no longer connected.")?;
        if let Some(v) = d.parts.iter().find(|p| p.span.start == at).and_then(|p| p.vol.clone()) {
            return Ok((d, v));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err("Windows did not recognise the partition. Unplug the disk, plug it in again and retry.".into())
}

fn mbr_type(fs: &str) -> u8 {
    match fs { "FAT32" => 0x0C, "ext4" => 0x83, _ => 7 }
}

fn format(d: &Disk, v: &Volume, span: Span, fs: &str, label: &str, quick: bool) -> Res<()> {
    if fs == "FAT32" {
        copy::format_fat32(d, span, label)?;
    } else {
        // Proves nothing is using it before Windows' formatter forces its way in.
        drop(copy::lock(d, span)?);
        let root = std::env::var("SystemRoot").unwrap_or(r"C:\Windows".into());
        let mut c = Command::new(format!(r"{root}\System32\format.com"));
        c.arg(v.path.trim_end_matches('\\')).args([&format!("/FS:{fs}"), "/V:X", "/Y"]);
        if quick {
            c.arg("/Q");
        }
        let out = c.stdin(std::process::Stdio::null()).output().map_err(say("Could not start the formatter"))?;
        if !out.status.success() {
            return Err(tail("Windows could not format it", &out.stdout));
        }
        disk::set_label(v, label).map_err(say("It was formatted, but could not be named"))?;
    }
    let raw = copy::Raw::disk(d.index, true).map_err(say("Could not open the disk"))?;
    disk::set_mbr(&raw.0, span.start, Some(mbr_type(fs)), false).map_err(say("Could not update the partition table"))
}

/// What Windows' own tools print is passed on.
fn tool(d: &Disk, p: &Partition, job: Job) -> Res<String> {
    let v = p.vol.as_ref().ok_or("Windows cannot use this partition.")?;
    let letter = v.mounts.iter().find(|m| m.len() == 3).and_then(|m| m.chars().next());
    // Most of them take a volume without a letter too.
    let drive = letter.map_or(v.path.trim_end_matches('\\').to_string(), |c| format!("{c}:"));
    match job {
        Job::Check => tools::check(&drive, false),
        Job::Repair => tools::check(&drive, true),
        Job::ToNtfs => tools::to_ntfs(&drive, &v.label),
        Job::Optimize => tools::optimize(&drive),
        Job::Encrypt => tools::bitlocker_on(&drive),
        Job::Decrypt => tools::bitlocker_off(&drive),
        Job::RepairBoot => tools::repair_boot(d, letter.ok_or("Give this partition a letter first.")?),
    }
}

pub fn run(d: &Disk, op: &Op, progress: Progress) -> Res<String> {
    match op {
        Op::Tool { at, job } => tool(d, &d.parts[find(d, *at)?], *job),
        Op::ToGpt => tools::convert_windows_disk(d),
        Op::Replace(With::Rescue(letter)) => {
            let app = std::env::current_exe().map_err(say("Could not find the app"))?;
            rescue::build(d, &app, *letter, progress).map(|_| "The rescue USB is ready. Start a PC from it and RustyDisk opens by itself.".into())
        }
        _ => change(d, op, progress).map(|_| String::new()),
    }
}

fn change(d: &Disk, op: &Op, progress: Progress) -> Res<()> {
    let whole = Span { start: 0, len: d.size };
    let table = "Could not update the partition table";
    let raw = || copy::Raw::disk(d.index, true).map_err(say("Could not open the disk"));
    let part = |at: &u64| find(d, *at).map(|i| &d.parts[i]);
    let vol = |at: &u64| part(at)?.vol.as_ref().ok_or("Windows cannot use this partition.".to_string());
    match op {
        Op::Wipe { at: None } => copy::wipe(d, whole, progress),
        Op::Wipe { at: Some(at) } => copy::wipe(d, part(at)?.span, progress),
        Op::Move { at, to } => copy::move_partition(d, part(at)?.span, *to, copy::Journal { path: &journal_path(d)? }, progress),
        Op::Erase => {
            let _locks = copy::lock(d, whole)?;
            let r = raw()?;
            copy::clear_ends(&r, whole)?;
            r.refresh();
            Ok(())
        }
        Op::Init(style) => {
            let r = raw()?;
            disk::init(&r.0, *style, copy::random_id()).map_err(say(table))?;
            r.refresh();
            Ok(())
        }
        Op::Create { span, fs, label, letter } => {
            let r = raw()?;
            if !fs.is_empty() {
                // Otherwise Windows could mount what an old partition left here.
                copy::clear_ends(&r, *span)?;
            }
            disk::add_partition(&r.0, *span, mbr_type(fs), label, copy::random_id()).map_err(say(table))?;
            r.refresh();
            drop(r);
            if fs == "ext4" {
                // Windows has no use for it, so there is no volume to wait for.
                let now = snapshot().map_err(say("Could not read the disks"))?.into_iter().find(|n| n.index == d.index).ok_or("That disk is no longer connected.")?;
                return copy::format_ext4(&now, *span, label, None);
            }
            let (d, v) = wait_for_volume(d.index, span.start)?;
            if !fs.is_empty() {
                format(&d, &v, *span, fs, label, true)?;
            }
            if letter.is_some() { disk::set_letter(&v, *letter).map_err(say("It was created, but the letter could not be used")) } else { Ok(()) }
        }
        Op::Delete { at } => {
            let _locks = copy::lock(d, part(at)?.span)?;
            let r = raw()?;
            disk::remove_partition(&r.0, *at).map_err(say(table))?;
            r.refresh();
            Ok(())
        }
        Op::Format { at, fs, label, quick } => format(d, vol(at)?, part(at)?.span, fs, label, *quick),
        Op::Resize { at, len } => {
            let p = part(at)?;
            if *len > p.span.len {
                return disk::grow(&raw()?.0, p, vol(at)?, *len, d.sector).map_err(say("Could not make the partition larger"));
            }
            if tools::in_rescue() {
                return tools::shrink_with_diskpart(d.index, p.number, (p.span.len - *len) / MIB);
            }
            // Shrinking may have to move files out of the way, which Windows' storage service does.
            // It sometimes just says "Failed" while it is busy with another disk. The size is absolute, so running it twice cannot shrink twice.
            let shrink = || tools::powershell(&format!("Update-HostStorageCache; Resize-Partition -DiskNumber {} -PartitionNumber {} -Size {len}", d.index, p.number)).map(|_| ());
            shrink().or_else(|_| {
                std::thread::sleep(std::time::Duration::from_secs(3));
                shrink()
            })
        }
        Op::Letter { at, letter } => disk::set_letter(vol(at)?, *letter).map_err(say("Could not change the letter")),
        Op::Active { at } => disk::set_mbr(&raw()?.0, *at, None, true).map_err(say(table)),
        Op::FormatDisk { .. } | Op::Prove | Op::Replace(_) | Op::ToGpt | Op::Tool { .. } => unreachable!("handled before this"),
    }
}

