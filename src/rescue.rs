//! Makes a USB drive that starts Windows' own recovery system with RustyDisk in it.
use crate::{
    copy::{Progress, Res, copy_file, say},
    disk::{Disk, Style, snapshot},
    layout::{MIB, Span, human},
    ops::{Op, Queue, Step},
    tools::{tool, windows_dir},
};
use std::{
    fs,
    io::{self, Read},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_UNRECOGNIZED_VOLUME, LUID},
    Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_BACKUP_NAME, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES},
    Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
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
        copy_file(app, &mount.join(r"RustyDisk\rustydisk.exe"), &mut |_| true)?;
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
    copy_file(&source, &wim, &mut |n| progress(n * 2 / 5, size))?;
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
        copy_file(from, &root.join(to), &mut |_| true)?;
    }
    copy_file(&wim, &root.join(r"sources\boot.wim"), &mut |n| progress(size / 2 + n / 2, size))?;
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

/// Lets this program read files that their permissions keep from everyone, as backup programs do. Needs an administrator.
fn read_everything() {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token) == 0 {
            return;
        }
        let mut id = LUID::default();
        if LookupPrivilegeValueW(std::ptr::null(), SE_BACKUP_NAME, &mut id) != 0 {
            let new = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED }] };
            AdjustTokenPrivileges(token, 0, &new, 0, std::ptr::null_mut(), std::ptr::null_mut());
        }
        CloseHandle(token);
    }
}

/// Whether the Windows on this drive is asleep. Changing its disks then would destroy data when it wakes up,
/// because it still remembers the old contents. Fast Startup does this on every normal shutdown.
pub fn asleep(root: &Path) -> io::Result<bool> {
    let mut mark = [0u8; 4];
    // Windows lets nobody read this file, not even itself.
    read_everything();
    match fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(root.join("hiberfil.sys")).and_then(|mut f| f.read_exact(&mut mark)) {
        Ok(()) => Ok(mark.eq_ignore_ascii_case(b"HIBR")),
        // An empty or missing file is fine, and so is a partition that Windows cannot read, as those of Linux.
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof) || e.raw_os_error() == Some(ERROR_UNRECOGNIZED_VOLUME as i32) => Ok(false),
        Err(e) => Err(e),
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
        // The permissions that Windows gives this file: everyone may delete it, nobody may read it.
        let file = dir.join("hiberfil.sys");
        fs::write(&file, "HIBR").unwrap();
        tool("icacls.exe", &[&file.display().to_string(), "/inheritance:r", "/grant:r", "*S-1-1-0:(DE)"], "", 0).unwrap();
        let admin = unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() } != 0;
        // GitHub's administrator reads it anyway. The real case is tested in the virtual machines.
        assert!(admin || fs::read(&file).is_err());
        assert_eq!(asleep(&dir).ok(), admin.then_some(true));
        fs::remove_file(&file).unwrap();
        assert!(!asleep(&dir).unwrap());
        for (text, expected) in [("HIBR....", true), ("hibr....", true), ("RSTR....", false), ("\0\0\0\0\0", false), ("", false)] {
            fs::write(dir.join("hiberfil.sys"), text).unwrap();
            assert_eq!(asleep(&dir).unwrap(), expected, "{text:?}");
        }
        drop(work);
        assert!(!dir.exists());
    }
}
