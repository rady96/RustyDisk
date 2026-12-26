//! Raw access to a disk on Windows.
use crate::{
    copy::{Res, say},
    disk::{Disk, Handle, open, query, wide},
    layout::Span,
};
use std::{io, ptr};
use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*, System::Ioctl::*};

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

    pub(crate) fn write(&self, at: u64, buf: &[u8]) -> io::Result<()> {
        self.seek(at)?;
        let mut n = 0;
        if unsafe { WriteFile(self.0.0, buf.as_ptr(), buf.len() as u32, &mut n, ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if n as usize == buf.len() { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
    }

    pub(crate) fn flush(&self) -> io::Result<()> {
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
