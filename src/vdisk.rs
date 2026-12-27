//! Virtual disks (VHD and VHDX files).
use crate::{
    copy::Res,
    disk::{Handle, wide},
    layout::MIB,
};
use std::{io, path::Path, ptr};
use windows_sys::Win32::{Foundation::ERROR_SUCCESS, Storage::Vhd::*};

fn check(code: u32, what: &str) -> Res<()> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(format!("{what}: {}", io::Error::from_raw_os_error(code as i32))) }
}

fn kind(path: &Path) -> Res<(VIRTUAL_STORAGE_TYPE, Vec<u16>)> {
    let ext = path.extension().unwrap_or_default().to_ascii_lowercase();
    let id = match ext.to_str() {
        Some("vhd") => VIRTUAL_STORAGE_TYPE_DEVICE_VHD,
        Some("vhdx") => VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
        Some("iso") => VIRTUAL_STORAGE_TYPE_DEVICE_ISO,
        _ => return Err("Pick a .vhd or .vhdx file.".into()),
    };
    let name = path.to_str().ok_or("That file name cannot be used.")?;
    Ok((VIRTUAL_STORAGE_TYPE { DeviceId: id, VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT }, wide(name)))
}

fn open(path: &Path, access: i32) -> Res<Handle> {
    let (t, name) = kind(path)?;
    let mut h = ptr::null_mut();
    check(unsafe { OpenVirtualDisk(&t, name.as_ptr(), access, OPEN_VIRTUAL_DISK_FLAG_NONE, ptr::null(), &mut h) }, "Could not open the virtual disk")?;
    Ok(Handle(h))
}

/// Attaches a virtual disk and returns its disk number. It stays attached after the app closes.
pub fn attach(path: &Path) -> Res<u32> {
    let h = open(path, VIRTUAL_DISK_ACCESS_ALL)?;
    check(unsafe { AttachVirtualDisk(h.0, ptr::null_mut(), ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME, 0, ptr::null(), ptr::null()) }, "Could not attach the virtual disk")?;
    number(&h)
}

fn number(h: &Handle) -> Res<u32> {
    let mut buf = [0u16; 261];
    let mut size = 522;
    check(unsafe { GetVirtualDiskPhysicalPath(h.0, &mut size, buf.as_mut_ptr()) }, "Could not find the attached disk")?;
    let text = String::from_utf16_lossy(&buf);
    let number = text.trim_end_matches('\0').trim_start_matches(|c: char| !c.is_ascii_digit());
    number.parse().map_err(|_| "Could not find the attached disk.".into())
}

/// Opens an ISO file as a disc for as long as `f` runs. No drive letter appears.
pub(crate) fn with_iso<R>(path: &Path, f: impl FnOnce(&Path) -> Res<R>) -> Res<R> {
    let h = open(path, VIRTUAL_DISK_ACCESS_READ)?;
    check(unsafe { AttachVirtualDisk(h.0, ptr::null_mut(), ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY | ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER, 0, ptr::null(), ptr::null()) }, "Could not open the ISO")?;
    let root = format!(r"\\?\GLOBALROOT\Device\CdRom{}\", number(&h)?);
    // Windows needs a moment to look at a new disc.
    for _ in 0..50 {
        if std::fs::read_dir(&root).is_ok() {
            return f(root.as_ref());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err("Windows could not read this ISO. It may be damaged.".into())
}

/// Creates a virtual disk that grows as it fills, attaches it and returns its disk number.
pub fn create(path: &Path, mb: u64) -> Res<u32> {
    let (t, name) = kind(path)?;
    let size = mb.checked_mul(MIB).filter(|s| *s >= 3 * MIB).ok_or("Pick a size of at least 3 MB.")?;
    let mut p: CREATE_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    p.Version = CREATE_VIRTUAL_DISK_VERSION_1;
    p.Anonymous.Version1.MaximumSize = size;
    p.Anonymous.Version1.SectorSizeInBytes = 512;
    let mut h = ptr::null_mut();
    // Windows refuses to overwrite a file that exists.
    check(unsafe { CreateVirtualDisk(&t, name.as_ptr(), VIRTUAL_DISK_ACCESS_ALL, ptr::null_mut(), CREATE_VIRTUAL_DISK_FLAG_NONE, 0, &p, ptr::null(), &mut h) }, "Could not create the virtual disk")?;
    drop(Handle(h));
    attach(path)
}

pub fn detach(path: &Path) -> Res<()> {
    let h = open(path, VIRTUAL_DISK_ACCESS_ALL)?;
    check(unsafe { DetachVirtualDisk(h.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) }, "Could not detach the virtual disk")
}
