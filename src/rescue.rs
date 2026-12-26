//! Makes a USB drive that starts Windows' own recovery system with RustyDisk in it.
use crate::{
    copy::{Progress, Res, say},
    disk::{Disk, Style, snapshot},
    layout::{MIB, Span, human},
    ops::{Op, Queue, Step},
    tools::{tool, windows_dir},
};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const LABEL: &str = "RUSTYDISK";
pub const SMALLEST: u64 = 1000 * MIB;

/// Where this PC keeps its recovery image.
fn image() -> Res<PathBuf> {
    let info = tool("ReAgentc.exe", &["/info"], "", 0).unwrap_or_default();
    // The words around it are translated, but the path always looks the same.
    let on_disk = info.split_whitespace().find(|w| w.starts_with(r"\\?\GLOBALROOT")).map(|p| Path::new(p).join("Winre.wim"));
    let spare = windows_dir().join(r"System32\Recovery\Winre.wim");
    on_disk.into_iter().chain([spare]).find(|p| fs::metadata(p).is_ok())
        .ok_or("This PC's recovery image was not found. Run \"reagentc /enable\" as administrator, then try again.".into())
}

fn copy(from: &Path, to: &Path, progress: &mut dyn FnMut(u64) -> bool) -> Res<()> {
    let what = format!("Could not copy {}", from.file_name().unwrap_or_default().to_string_lossy());
    let mut source = fs::File::open(from).map_err(say(&what))?;
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir).map_err(say(&what))?;
    }
    let mut out = fs::File::create(to).map_err(say(&what))?;
    let (mut buf, mut done) = (vec![0u8; MIB as usize], 0);
    loop {
        let n = source.read(&mut buf).map_err(say(&what))?;
        if n == 0 {
            return out.sync_all().map_err(say(&what));
        }
        out.write_all(&buf[..n]).map_err(say(&what))?;
        done += n as u64;
        if !progress(done) {
            return Err("Cancelled.".into());
        }
    }
}

/// Deletes the working folder however the work ends.
struct Work(PathBuf);
impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Puts the app into a copy of the recovery image and has it start first.
fn add_app(wim: &Path, mount: &Path, app: &Path) -> Res<()> {
    let text = |p: &Path| p.display().to_string();
    let dir = format!("/MountDir:{}", text(mount));
    fs::create_dir(mount).map_err(say("Could not prepare the recovery image"))?;
    let result = tool("Dism.exe", &["/Mount-Image", &format!("/ImageFile:{}", text(wim)), "/Index:1", &dir], "", 0).and_then(|_| {
        copy(app, &mount.join(r"RustyDisk\rustydisk.exe"), &mut |_| true)?;
        // Closing RustyDisk leads to Windows' usual recovery menu.
        let start = "[LaunchApps]\r\n%SYSTEMDRIVE%\\RustyDisk\\rustydisk.exe\r\n%SYSTEMDRIVE%\\sources\\recovery\\RecEnv.exe\r\n";
        fs::write(mount.join(r"Windows\System32\winpeshl.ini"), start).map_err(say("Could not change the recovery image"))
    });
    // Always unmount, or Windows keeps the folder locked until the next restart.
    let closed = tool("Dism.exe", &["/Unmount-Image", &dir, if result.is_ok() { "/Commit" } else { "/Discard" }], "", 0);
    result.and(closed.map(|_| ()))
}

/// Erases `d` and makes it the rescue USB. `letter` must be free. Nothing is erased until the image is ready.
pub fn build(d: &Disk, app: &Path, letter: char, progress: Progress) -> Res<()> {
    if d.system || d.size < SMALLEST {
        return Err(format!("Pick a disk of at least {} that is not running Windows.", human(SMALLEST)));
    }
    let boot = windows_dir().join("Boot");
    let arm = cfg!(target_arch = "aarch64");
    let mut files = vec![
        (boot.join(r"EFI\bootmgfw.efi"), if arm { r"EFI\Boot\bootaa64.efi" } else { r"EFI\Boot\bootx64.efi" }),
        (boot.join(r"DVD\EFI\BCD"), r"EFI\Microsoft\Boot\BCD"),
        (boot.join(r"DVD\EFI\boot.sdi"), r"boot\boot.sdi"),
    ];
    if !arm {
        // Older PCs without UEFI start from these.
        files.extend([(boot.join(r"PCAT\bootmgr"), "bootmgr"), (boot.join(r"DVD\PCAT\BCD"), r"boot\BCD")]);
    }
    if let Some((p, _)) = files.iter().find(|f| !f.0.exists()) {
        return Err(format!("Windows' startup file {} is missing on this PC.", p.display()));
    }
    let source = image()?;
    let size = fs::metadata(&source).map_err(say("Could not read the recovery image"))?.len();

    // In Windows' own temporary folder, where only administrators can change what others put there.
    let work = Work(windows_dir().join("Temp").join(format!("RustyDisk-rescue-{}", std::process::id())));
    fs::create_dir(&work.0).map_err(say("Could not prepare the recovery image"))?;
    let wim = work.0.join("boot.wim");
    copy(&source, &wim, &mut |n| progress(n * 2 / 5, size))?;
    add_app(&wim, &work.0.join("mount"), app)?;
    let size = fs::metadata(&wim).map_err(say("Could not read the recovery image"))?.len();
    // FAT32 is the only file system every PC can start from, and it stops at 4 GB per file.
    if size >= u32::MAX as u64 || size + 100 * MIB > d.size {
        return Err("This PC's recovery image is too large for this disk.".into());
    }
    if !progress(size / 2, size) {
        return Err("Cancelled.".into());
    }

    let now = snapshot().map_err(say("Could not read the disks"))?;
    if !now.iter().any(|x| x.same_as(d)) {
        return Err("The disk changed in the meantime. Nothing was erased.".into());
    }
    let span = Span { start: MIB, len: (d.size / MIB - 2).min(32 * 1024) * MIB };
    let mut q = Queue::default();
    let erase = if d.style == Style::Raw { vec![] } else { vec![Op::Erase] };
    let make = [Op::Init(Style::Mbr), Op::Create { span, fs: "FAT32".into(), label: LABEL.into(), letter: Some(letter) }, Op::Active { at: MIB }];
    for op in erase.into_iter().chain(make) {
        q.add(&now, Step { disk: d.index, op })?;
    }
    q.apply(&mut |_, _, _| true)?;

    let root = PathBuf::from(format!("{letter}:\\"));
    for (from, to) in &files {
        copy(from, &root.join(to), &mut |_| true)?;
    }
    copy(&wim, &root.join(r"sources\boot.wim"), &mut |n| progress(size / 2 + n / 2, size))?;
    if !arm {
        tool("bootsect.exe", &["/nt60", &format!("{letter}:"), "/force", "/mbr"], "", 0)?;
    }
    Ok(())
}

/// The rescue USB the app was started from, as its disk number and root folder.
pub fn usb(disks: &[Disk]) -> Option<(u32, PathBuf)> {
    disks.iter().flat_map(|d| d.parts.iter().filter_map(move |p| Some((d.index, p.vol.as_ref()?))))
        .filter(|(_, v)| v.label == LABEL).map(|(i, v)| (i, PathBuf::from(&v.path))).find(|(_, p)| p.join(r"sources\boot.wim").exists())
}

/// Whether the Windows on this drive is asleep. Changing its disks then would destroy data when it wakes up,
/// because it still remembers the old contents. Fast Startup does this on every normal shutdown.
pub fn asleep(root: &Path) -> bool {
    let mut mark = [0u8; 4];
    match fs::File::open(root.join("hiberfil.sys")).and_then(|mut f| f.read_exact(&mut mark)) {
        Ok(()) => mark.eq_ignore_ascii_case(b"HIBR"),
        // An empty or missing file is fine. One that cannot be read might not be.
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::UnexpectedEof),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_a_sleeping_windows() {
        let dir = std::env::temp_dir().join(format!("rustydisk-asleep-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let work = Work(dir.clone());
        assert!(!asleep(&dir));
        for (text, expected) in [("HIBR....", true), ("hibr....", true), ("RSTR....", false), ("\0\0\0\0\0", false), ("", false)] {
            fs::write(dir.join("hiberfil.sys"), text).unwrap();
            assert_eq!(asleep(&dir), expected, "{text:?}");
        }
        drop(work);
        assert!(!dir.exists());
    }
}
