//! Reads disks, partitions and volumes from Windows.
use crate::{copy, layout::Span};
use std::{ffi::c_void, io, mem, ptr};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{IO::DeviceIoControl, Ioctl::*},
};

pub struct Handle(pub HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn from_wide(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}

/// `access` 0 is enough to query a device and works without admin rights.
pub fn open(path: &str, access: u32) -> io::Result<Handle> {
    let h = unsafe {
        CreateFileW(wide(path).as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, ptr::null(), OPEN_EXISTING, 0, ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(Handle(h)) }
}

/// Runs a control call. The buffer is u64 so the structs read from it are aligned.
pub fn query(h: &Handle, code: u32, input: &[u8], out_bytes: usize) -> io::Result<Vec<u64>> {
    let mut size = out_bytes;
    loop {
        let mut out = vec![0u64; size.div_ceil(8)];
        let mut got = 0;
        let ok = unsafe {
            DeviceIoControl(h.0, code, input.as_ptr() as *const c_void, input.len() as u32,
                out.as_mut_ptr() as *mut c_void, (out.len() * 8) as u32, &mut got, ptr::null_mut())
        };
        if ok != 0 {
            return Ok(out);
        }
        let e = io::Error::last_os_error();
        let too_small = matches!(e.raw_os_error().map(|c| c as u32), Some(ERROR_INSUFFICIENT_BUFFER | ERROR_MORE_DATA));
        if !too_small || size > 1 << 20 {
            return Err(e);
        }
        size *= 2;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Mbr,
    Gpt,
    Raw,
}

#[derive(Clone, Debug)]
pub struct Partition {
    pub number: u32,
    pub span: Span,
    /// GPT type GUID, or the MBR type byte in `data1`.
    pub kind: (u32, u16, u16, [u8; 8]),
    pub name: String,
    /// The partition old PCs start from. Always false on GPT disks.
    pub active: bool,
    pub vol: Option<Volume>,
}

#[derive(Clone, Debug)]
pub struct Disk {
    pub index: u32,
    pub model: String,
    pub serial: String,
    pub size: u64,
    pub sector: u64,
    pub style: Style,
    pub usable: Span,
    pub parts: Vec<Partition>,
    /// The MBR container that holds logical partitions.
    pub extended: Option<Span>,
    /// Holds the running copy of Windows.
    pub system: bool,
}

impl Disk {
    pub fn spans(&self) -> Vec<Span> {
        self.parts.iter().map(|p| p.span).collect()
    }

    /// Same hardware with the same partition table. Used to stop if a disk changed under us.
    pub fn same_as(&self, o: &Disk) -> bool {
        let key = |d: &Disk| d.parts.iter().map(|p| (p.number, p.span, p.kind)).collect::<Vec<_>>();
        (self.index, &self.model, &self.serial, self.size, self.sector, self.style)
            == (o.index, &o.model, &o.serial, o.size, o.sector, o.style)
            && key(self) == key(o)
    }
}

#[derive(Clone, Debug)]
pub struct Volume {
    /// `\\?\Volume{guid}\`
    pub path: String,
    pub mounts: Vec<String>,
    pub label: String,
    pub fs: String,
    pub total: u64,
    pub free: u64,
    /// (disk index, place on that disk); more than one for spanned volumes.
    pub extents: Vec<(u32, Span)>,
}

fn guid(g: &windows_sys::core::GUID) -> (u32, u16, u16, [u8; 8]) {
    (g.data1, g.data2, g.data3, g.data4)
}

fn descriptor_text(buf: &[u8], offset: u32) -> String {
    if offset == 0 || offset as usize >= buf.len() {
        return String::new();
    }
    let s = &buf[offset as usize..];
    String::from_utf8_lossy(&s[..s.iter().position(|&b| b == 0).unwrap_or(s.len())]).trim().to_string()
}

fn bytes(v: &[u64]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 8) }
}

pub fn read_disk(index: u32) -> io::Result<Disk> {
    let h = open(&format!(r"\\.\PhysicalDrive{index}"), 0)?;
    let geo = query(&h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], 256)?;
    let geo = unsafe { &*(geo.as_ptr() as *const DISK_GEOMETRY_EX) };
    let (size, sector) = (geo.DiskSize as u64, geo.Geometry.BytesPerSector as u64);

    // StorageDeviceProperty + PropertyStandardQuery are both 0.
    let desc = query(&h, IOCTL_STORAGE_QUERY_PROPERTY, &[0; 12], 4096)?;
    let d = unsafe { &*(desc.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
    let text = |o| descriptor_text(bytes(&desc), o);
    let model = format!("{} {}", text(d.VendorIdOffset), text(d.ProductIdOffset)).trim().to_string();
    let serial = text(d.SerialNumberOffset);

    let mut disk = Disk { index, model, serial, size, sector, style: Style::Raw, usable: Span { start: 0, len: 0 }, parts: vec![], extended: None, system: false };
    let buf = query(&h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[], 16 << 10)?;
    let l = unsafe { &*(buf.as_ptr() as *const DRIVE_LAYOUT_INFORMATION_EX) };
    let mbr_limit = size.min((u32::MAX as u64 + 1) * sector);
    // Windows shows a blank USB drive as one partition over the whole drive. With a file system there, it is not blank.
    let whole = l.PartitionCount > 0 && l.PartitionEntry[0].StartingOffset == 0 && l.PartitionEntry[0].PartitionLength > 0;
    if l.PartitionStyle as i32 == PARTITION_STYLE_MBR && whole {
        let mut page = copy::buffer();
        let b = &mut copy::as_bytes(&mut page)[..4096];
        if copy::Raw::disk(index, false).and_then(|r| r.read(0, b)).is_ok() && b.iter().all(|x| *x == 0) {
            return Ok(disk);
        }
    }
    (disk.style, disk.usable) = match l.PartitionStyle as i32 {
        PARTITION_STYLE_GPT => {
            let g = unsafe { l.Anonymous.Gpt };
            (Style::Gpt, Span { start: g.StartingUsableOffset as u64, len: g.UsableLength as u64 })
        }
        // Windows reports a blank disk as MBR without a signature.
        PARTITION_STYLE_MBR if unsafe { l.Anonymous.Mbr.Signature } == 0 && l.PartitionCount == 0 => return Ok(disk),
        PARTITION_STYLE_MBR => (Style::Mbr, Span { start: sector, len: mbr_limit - sector }),
        _ => return Ok(disk),
    };
    let first = mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    let stride = mem::size_of::<PARTITION_INFORMATION_EX>();
    let fit = (buf.len() * 8 - first) / stride;
    for i in 0..(l.PartitionCount as usize).min(fit) {
        let p = unsafe { &*((buf.as_ptr() as *const u8).add(first + i * stride) as *const PARTITION_INFORMATION_EX) };
        let (kind, name) = if disk.style == Style::Gpt {
            let g = unsafe { p.Anonymous.Gpt };
            let raw_name = g.Name;
            (guid(&g.PartitionType), from_wide(&raw_name))
        } else {
            ((unsafe { p.Anonymous.Mbr.PartitionType } as u32, 0, 0, [0; 8]), String::new())
        };
        // MBR tables report empty slots and the extended container; neither is a partition to show.
        let container = disk.style == Style::Mbr && matches!(kind.0, 0 | 5 | 0xF);
        let active = disk.style == Style::Mbr && unsafe { p.Anonymous.Mbr.BootIndicator } as u8 != 0;
        let span = Span { start: p.StartingOffset as u64, len: p.PartitionLength as u64 };
        // Containers inside the container describe single logical partitions, so keep the first.
        if p.PartitionLength > 0 && matches!(kind.0, 5 | 0xF) && container {
            disk.extended.get_or_insert(span);
        }
        if p.PartitionLength > 0 && !container {
            disk.parts.push(Partition { number: p.PartitionNumber, span, kind, name, active, vol: None });
        }
    }
    disk.parts.sort_by_key(|p| p.span.start);
    Ok(disk)
}

/// All disks. Numbers can have holes after a disk is removed, so probe a fixed range.
// shortcut: stops at disk 127, raise it if someone has more disks.
pub fn list_disks() -> Vec<io::Result<Disk>> {
    (0..128).map(read_disk).filter(|r| !matches!(r, Err(e) if e.kind() == io::ErrorKind::NotFound)).collect()
}

fn read_volume(path: String) -> Volume {
    let w = wide(&path);
    let mut v = Volume { path, mounts: vec![], label: String::new(), fs: String::new(), total: 0, free: 0, extents: vec![] };
    let mut names = vec![0u16; 4096];
    let mut n = 0;
    unsafe {
        if GetVolumePathNamesForVolumeNameW(w.as_ptr(), names.as_mut_ptr(), names.len() as u32, &mut n) != 0 {
            v.mounts = names[..n as usize].split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect();
        }
        let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
        if GetVolumeInformationW(w.as_ptr(), label.as_mut_ptr(), 261, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), fs.as_mut_ptr(), 261) != 0 {
            v.label = from_wide(&label);
            v.fs = from_wide(&fs);
        }
        GetDiskFreeSpaceExW(w.as_ptr(), ptr::null_mut(), &mut v.total, &mut v.free);
    }
    // Devices are opened without the trailing backslash; with it, CreateFile opens the root folder.
    if let Ok(buf) = open(v.path.trim_end_matches('\\'), 0).and_then(|h| query(&h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], 1024)) {
        let e = unsafe { &*(buf.as_ptr() as *const VOLUME_DISK_EXTENTS) };
        let first = mem::offset_of!(VOLUME_DISK_EXTENTS, Extents);
        let fit = (buf.len() * 8 - first) / mem::size_of::<DISK_EXTENT>();
        let list = unsafe { std::slice::from_raw_parts((buf.as_ptr() as *const u8).add(first) as *const DISK_EXTENT, (e.NumberOfDiskExtents as usize).min(fit)) };
        v.extents = list.iter().map(|x| (x.DiskNumber, Span { start: x.StartingOffset as u64, len: x.ExtentLength as u64 })).collect();
    }
    v
}

pub fn list_volumes() -> io::Result<Vec<Volume>> {
    let mut name = [0u16; 261];
    let mut out = Vec::new();
    unsafe {
        let find = FindFirstVolumeW(name.as_mut_ptr(), 261);
        if find == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        loop {
            out.push(read_volume(from_wide(&name)));
            if FindNextVolumeW(find, name.as_mut_ptr(), 261) == 0 {
                break;
            }
        }
        FindVolumeClose(find);
    }
    Ok(out)
}

/// Every disk with its volumes attached.
pub fn snapshot() -> io::Result<Vec<Disk>> {
    let vols = list_volumes()?;
    let win = std::env::var("SystemDrive").unwrap_or("C:".into()).to_uppercase() + "\\";
    let mut disks: Vec<Disk> = list_disks().into_iter().flatten().collect();
    for d in &mut disks {
        for v in &vols {
            for (_, s) in v.extents.iter().filter(|(i, _)| *i == d.index) {
                d.system |= v.mounts.iter().any(|m| m.to_uppercase() == win);
                if let Some(p) = d.parts.iter_mut().find(|p| p.span.start <= s.start && s.start < p.span.end()) {
                    p.vol = Some(v.clone());
                }
            }
        }
    }
    Ok(disks)
}

type Entry = PARTITION_INFORMATION_EX;

/// Reads the partition table, lets `change` edit its entries, and writes it back in one step.
fn edit_table(h: &Handle, change: impl FnOnce(&mut Vec<Entry>, Style) -> io::Result<()>) -> io::Result<()> {
    let buf = query(h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[], 64 << 10)?;
    let first = mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    let stride = mem::size_of::<Entry>();
    let head = unsafe { &*(buf.as_ptr() as *const DRIVE_LAYOUT_INFORMATION_EX) };
    let count = head.PartitionCount as usize;
    if first + count * stride > buf.len() * 8 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let start = unsafe { (buf.as_ptr() as *const u8).add(first) as *const Entry };
    let mut list: Vec<Entry> = (0..count).map(|i| unsafe { start.add(i).read() }).collect();
    change(&mut list, if head.PartitionStyle as i32 == PARTITION_STYLE_GPT { Style::Gpt } else { Style::Mbr })?;

    let size = first + list.len().max(1) * stride;
    let mut out = vec![0u64; size.div_ceil(8)];
    unsafe {
        let p = out.as_mut_ptr() as *mut u8;
        ptr::copy_nonoverlapping(buf.as_ptr() as *const u8, p, first);
        (*(p as *mut DRIVE_LAYOUT_INFORMATION_EX)).PartitionCount = list.len() as u32;
        for (i, mut e) in list.into_iter().enumerate() {
            e.RewritePartition = true as _;
            (p.add(first + i * stride) as *mut Entry).write(e);
        }
    }
    query(h, IOCTL_DISK_SET_DRIVE_LAYOUT_EX, &bytes(&out)[..size], 64 << 10).map(|_| ())
}

fn entry_at(list: &mut [Entry], at: u64) -> io::Result<&mut Entry> {
    list.iter_mut().find(|p| p.PartitionLength > 0 && p.StartingOffset as u64 == at).ok_or(io::ErrorKind::NotFound.into())
}

/// Points a partition's table entry at a new place, keeping its ids, type and name.
pub fn set_partition_start(h: &Handle, from: u64, to: u64) -> io::Result<()> {
    edit_table(h, |list, _| {
        entry_at(list, from)?.StartingOffset = to as i64;
        Ok(())
    })
}

/// Grows a partition into the free space after it, then its file system to match. Works while it is in use.
pub fn grow(disk: &Handle, p: &Partition, v: &Volume, len: u64, sector: u64) -> io::Result<()> {
    let g = DISK_GROW_PARTITION { PartitionNumber: p.number, BytesToGrow: (len - p.span.len) as i64 };
    let input = unsafe { std::slice::from_raw_parts(&g as *const _ as *const u8, mem::size_of::<DISK_GROW_PARTITION>()) };
    query(disk, IOCTL_DISK_GROW_PARTITION, input, 8)?;
    query(disk, IOCTL_DISK_UPDATE_PROPERTIES, &[], 8)?;
    let h = open(v.path.trim_end_matches('\\'), GENERIC_READ | GENERIC_WRITE)?;
    query(&h, FSCTL_EXTEND_VOLUME, &((len / sector) as i64).to_le_bytes(), 8).map(|_| ())
}

/// Adds a partition without touching its contents.
pub fn add_partition(h: &Handle, span: Span, mbr_type: u8, name: &str, id: [u8; 16]) -> io::Result<()> {
    edit_table(h, |list, style| {
        let mut e: Entry = unsafe { mem::zeroed() };
        e.StartingOffset = span.start as i64;
        e.PartitionLength = span.len as i64;
        if style == Style::Gpt {
            e.PartitionStyle = PARTITION_STYLE_GPT as _;
            let mut g: PARTITION_INFORMATION_GPT = unsafe { mem::zeroed() };
            let (a, b, c, d) = crate::ops::BASIC;
            g.PartitionType = windows_sys::core::GUID { data1: a, data2: b, data3: c, data4: d };
            g.PartitionId = new_guid(id);
            for (slot, c) in g.Name.iter_mut().zip(name.encode_utf16().take(35)) {
                *slot = c;
            }
            e.Anonymous.Gpt = g;
            list.push(e);
            return Ok(());
        }
        e.PartitionStyle = PARTITION_STYLE_MBR as _;
        e.Anonymous.Mbr = PARTITION_INFORMATION_MBR { PartitionType: mbr_type, RecognizedPartition: true as _, ..unsafe { mem::zeroed() } };
        // The first four slots are the primary partitions.
        let free = list.iter().take(4).position(|p| unsafe { p.Anonymous.Mbr.PartitionType } == 0);
        match free {
            Some(i) => list[i] = e,
            None if list.len() < 4 => list.push(e),
            None => return Err(io::Error::other("an MBR disk can hold four primary partitions")),
        }
        list.resize_with(list.len().next_multiple_of(4), || {
            let mut e: Entry = unsafe { mem::zeroed() };
            e.PartitionStyle = PARTITION_STYLE_MBR as _;
            e
        });
        Ok(())
    })
}

fn new_guid(id: [u8; 16]) -> windows_sys::core::GUID {
    windows_sys::core::GUID::from_u128(u128::from_le_bytes(id))
}

pub fn remove_partition(h: &Handle, at: u64) -> io::Result<()> {
    edit_table(h, |list, style| {
        let e = entry_at(list, at)?;
        if style == Style::Mbr {
            *e = unsafe { mem::zeroed() };
            e.PartitionStyle = PARTITION_STYLE_MBR as _;
        } else {
            list.retain(|p| p.StartingOffset as u64 != at);
        }
        Ok(())
    })
}

/// Sets the type byte of an MBR partition, or marks it as the active one. Does nothing on GPT disks.
pub fn set_mbr(h: &Handle, at: u64, kind: Option<u8>, active: bool) -> io::Result<()> {
    edit_table(h, |list, style| {
        if style == Style::Gpt {
            return Ok(());
        }
        if active {
            for p in list.iter_mut() {
                p.Anonymous.Mbr.BootIndicator = false as _;
            }
        }
        let e = entry_at(list, at)?;
        if active {
            e.Anonymous.Mbr.BootIndicator = true as _;
        }
        if let Some(k) = kind {
            e.Anonymous.Mbr.PartitionType = k;
        }
        Ok(())
    })
}

/// Writes an empty partition table.
pub fn init(h: &Handle, style: Style, id: [u8; 16]) -> io::Result<()> {
    let mut c: CREATE_DISK = unsafe { mem::zeroed() };
    if style == Style::Gpt {
        c.PartitionStyle = PARTITION_STYLE_GPT as _;
        c.Anonymous.Gpt = CREATE_DISK_GPT { DiskId: new_guid(id), MaxPartitionCount: 128 };
    } else {
        c.PartitionStyle = PARTITION_STYLE_MBR as _;
        c.Anonymous.Mbr = CREATE_DISK_MBR { Signature: u32::from_le_bytes([id[0], id[1], id[2], id[3] | 1]) };
    }
    let input = unsafe { std::slice::from_raw_parts(&c as *const _ as *const u8, mem::size_of::<CREATE_DISK>()) };
    query(h, IOCTL_DISK_CREATE_DISK, input, 8).map(|_| ())
}

pub fn set_label(v: &Volume, label: &str) -> io::Result<()> {
    if unsafe { SetVolumeLabelW(wide(&v.path).as_ptr(), wide(label).as_ptr()) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Changes or removes the drive letter. Puts the old one back if the new one cannot be used.
pub fn set_letter(v: &Volume, letter: Option<char>) -> io::Result<()> {
    let set = |root: &str| if unsafe { SetVolumeMountPointW(wide(root).as_ptr(), wide(&v.path).as_ptr()) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
    let old = v.mounts.iter().find(|m| m.len() == 3);
    let new = letter.map(|c| format!("{c}:\\"));
    if old == new.as_ref() {
        return Ok(());
    }
    if let Some(o) = old {
        if unsafe { DeleteVolumeMountPointW(wide(o).as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let Some(n) = new else { return Ok(()) };
    set(&n).inspect_err(|_| {
        if let Some(o) = old {
            let _ = set(o);
        }
    })
}
