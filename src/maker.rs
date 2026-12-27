//! Turns an ISO file into a USB drive that a PC can start from.
use crate::{
    copy::{self, Progress, Raw, Res, as_bytes, buffer, copy_file, lock, say},
    disk::{Disk, Style, snapshot},
    layout::{MIB, Span, human},
    ops::{Op, Queue, Step, With},
    wim::{self, Wim},
};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// FAT32 is the only file system every PC can start from. It stops one byte short of 4 GB per file.
const BIGGEST: u64 = u32::MAX as u64;
/// How large the parts of a split Windows image are. Windows' own tools suggest this size too.
const PART: u64 = 3800 * MIB;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Windows(wim::About),
    /// Ubuntu, Mint and others that start like it.
    Casper,
    /// Debian, Kali and others that start like it.
    Live,
    Other,
}

/// What an ISO holds.
#[derive(Clone, Debug)]
pub struct Iso {
    pub label: String,
    pub kind: Kind,
    /// Made to work when written to a USB drive as it is.
    pub exact: bool,
    /// Has the startup files that UEFI looks for, so copying its files is enough.
    pub uefi: bool,
}

/// Answers for Windows Setup, so that it does not ask or refuse.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setup {
    /// Installs on PCs that Windows 11 calls too old.
    pub any_pc: bool,
    /// Makes this account, without a password and without a Microsoft account.
    pub user: String,
    pub no_microsoft: bool,
    pub region: bool,
    pub private: bool,
    pub no_bitlocker: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Installer,
    /// Linux with this much space for keeping changes, or none.
    Files(u64),
    /// This edition of Windows, running from the USB drive itself.
    Portable(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Make {
    pub iso: PathBuf,
    pub what: What,
    /// MBR starts on old and new PCs, GPT only with UEFI.
    pub style: Style,
    pub label: String,
    pub letter: Option<char>,
    pub setup: Setup,
}

impl Make {
    pub fn describe(&self) -> &'static str {
        match self.what { What::Installer => "Windows installer", What::Files(0) => "bootable USB", What::Files(_) => "bootable USB that keeps changes", What::Portable(_) => "USB that Windows runs from" }
    }
}

/// One question in a form. The answer to `Check` is "1" or nothing.
pub enum Field {
    Text(&'static str, String),
    Choice(&'static str, Vec<String>, usize),
    Check(&'static str, bool),
}

const EXACT: &str = "Exact copy, which starts on the most PCs";
const KEEP: &str = "Linux that remembers your files and settings";
const FILES: &str = "Copied files, so the drive can hold other files too";
const INSTALLER: &str = "Windows installer";
const PORTABLE: &str = "Runs from the USB drive: ";

/// What to ask about an ISO before it goes on a USB drive.
pub fn questions(iso: &Iso) -> Res<Vec<Field>> {
    let name = Field::Text("Name of the USB drive", short(&iso.label));
    if let Kind::Windows(w) = &iso.kind {
        let mut make = vec![INSTALLER.to_string()];
        if cfg!(windows) {
            make.extend(w.editions.iter().map(|e| format!("{PORTABLE}{e}")));
        }
        return Ok(vec![
            Field::Choice("What to make", make, 0), Field::Choice("For", vec!["Old and new PCs (MBR)".into(), "New PCs only (GPT)".into()], 0), name,
            Field::Text("Account to create, without a password (empty: Windows asks)", String::new()),
            // Only Windows 11 has these demands, and it starts at this build.
            Field::Check("Skip Windows 11's TPM, Secure Boot and memory checks", w.build >= 22000), Field::Check("No Microsoft account needed", true),
            Field::Check("Say no to sending data to Microsoft", true), Field::Check("Do not encrypt the PC's disk without asking (BitLocker)", false),
            Field::Check("Use this PC's language, keyboard and time zone", false),
        ]);
    }
    let mut make = vec![];
    if iso.exact {
        make.push(EXACT.to_string());
    }
    if iso.uefi {
        if iso.kind != Kind::Other {
            make.push(KEEP.into());
        }
        make.push(FILES.into());
    }
    match make.len() {
        0 => Err("This ISO was not made to start from a USB drive.".into()),
        1 if !iso.uefi => Ok(vec![Field::Choice("What to make", make, 0)]),
        _ => Ok(vec![Field::Choice("What to make", make, 0), name, Field::Text("Space for remembering, in GB", "4".into())]),
    }
}

/// Turns the answers to `questions`, in the same order, into a change to queue.
pub fn decide(path: PathBuf, iso: &Iso, a: &[String], letter: Option<char>) -> Res<Op> {
    let on = |n: usize| a[n] == "1";
    let usb = |what, style, setup| Ok(Op::Replace(With::Usb(Box::new(Make { iso: path.clone(), what, style, label: a.get(if a.len() > 3 { 2 } else { 1 }).cloned().unwrap_or_default(), letter, setup }))));
    if let Kind::Windows(w) = &iso.kind {
        let what = match a[0].strip_prefix(PORTABLE) {
            Some(e) => What::Portable(w.editions.iter().position(|x| x == e).ok_or("Pick an edition.")? as u32 + 1),
            None => What::Installer,
        };
        let setup = Setup { user: a[3].trim().into(), any_pc: on(4), no_microsoft: on(5), private: on(6), no_bitlocker: on(7), region: on(8) };
        check_user(&setup.user)?;
        return usb(what, if a[1].contains("GPT") { Style::Gpt } else { Style::Mbr }, setup);
    }
    match a[0].as_str() {
        EXACT => Ok(Op::Replace(With::Iso(path))),
        // Only new PCs can start this, but they all accept MBR, and other devices read it better.
        FILES => usb(What::Files(0), Style::Mbr, Setup::default()),
        _ => {
            let gb: u64 = a[2].trim().parse().ok().filter(|n| (1..=1024).contains(n)).ok_or("Type the space as a whole number of GB.")?;
            usb(What::Files(gb << 30), Style::Mbr, Setup::default())
        }
    }
}

/// Finds a file whatever its case, because ISOs differ.
fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    path.split('/').try_fold(root.to_path_buf(), |at, name| {
        fs::read_dir(at).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)).map(|e| e.path())
    })
}

/// The name of the disc, nothing if the file is no ISO, and whether it can be written as it is.
fn front(path: &Path) -> Res<(Option<String>, bool)> {
    let fail = "Could not read the ISO";
    let mut f = fs::File::open(path).map_err(say(fail))?;
    let mut first = [0u8; 512];
    f.read_exact(&mut first).map_err(say(fail))?;
    let table = first[510..] == [0x55, 0xAA] && first[446..510].chunks(16).any(|p| p[4] != 0);
    let mut volume = [0u8; 72];
    let read = f.seek(SeekFrom::Start(32768)).and_then(|_| f.read_exact(&mut volume));
    if read.is_ok() && [b"CD001", b"BEA01"].contains(&volume[1..6].try_into().unwrap()) {
        let label = String::from_utf8_lossy(&volume[40..72]).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
        Ok((Some(label), table))
    } else if table {
        Ok((None, true))
    } else {
        Err("This is not a disc or disk image that a PC can start from.".into())
    }
}

fn image(root: &Path) -> Option<PathBuf> {
    ["sources/install.wim", "sources/install.esd"].iter().find_map(|p| inside(root, p))
}

pub fn look(path: &Path) -> Res<Iso> {
    let (label, exact) = front(path)?;
    let Some(label) = label.filter(|_| !cfg!(target_os = "macos")) else {
        return if exact { Ok(Iso { label: String::new(), kind: Kind::Other, exact, uefi: false }) } else { Err("RustyDisk can only put this ISO on a USB drive from Windows or Linux.".into()) };
    };
    with_iso(path, |root| {
        let kind = if let Some(w) = image(root) {
            Kind::Windows(Wim::open(&w)?.about()?)
        } else if inside(root, "sources/boot.wim").is_some() {
            Kind::Windows(wim::About { arch: "amd64", ..Default::default() })
        } else if inside(root, "casper").is_some() {
            Kind::Casper
        } else if inside(root, "live").is_some() {
            Kind::Live
        } else {
            Kind::Other
        };
        Ok(Iso { label, kind, exact, uefi: inside(root, "EFI/BOOT").is_some() })
    })
}

/// Names on FAT32 are short and plain.
pub fn short(label: &str) -> String {
    label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_uppercase() } else { '_' }).take(11).collect::<String>().trim_matches('_').into()
}

/// Every file with its size, relative to `root`. FAT32 has no links, so linked folders are left out.
fn walk(root: &Path) -> Res<Vec<(PathBuf, u64)>> {
    let (mut out, mut todo) = (vec![], vec![PathBuf::new()]);
    while let Some(dir) = todo.pop() {
        for e in fs::read_dir(root.join(&dir)).map_err(say("Could not read the ISO"))? {
            let e = e.map_err(say("Could not read the ISO"))?;
            let (rel, kind) = (dir.join(e.file_name()), e.file_type().map_err(say("Could not read the ISO"))?);
            if kind.is_dir() {
                todo.push(rel);
            } else if let Ok(m) = fs::metadata(e.path()) && m.is_file() {
                out.push((rel, m.len()));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The code old PCs start with: 440 bytes for the disk and 3 sectors for the partition. Comes from Microsoft's own
/// tool, which is on every Windows ISO, so nothing of theirs has to be part of this app.
fn boot_code(tool: &[u8]) -> Option<(&[u8], &[u8])> {
    const DISK: &[u8] = &[0x33, 0xC0, 0x8E, 0xD0, 0xBC, 0x00, 0x7C, 0x8E, 0xC0, 0x8E, 0xD8, 0xBE, 0x00, 0x7C, 0xBF, 0x00, 0x06];
    let ends = |at: usize, sectors: usize| (1..=sectors).all(|n| tool.get(at + n * 512 - 2..at + n * 512) == Some(&[0x55, 0xAA]));
    let disk = tool.windows(DISK.len()).position(|w| w == DISK).filter(|at| ends(*at, 1))?;
    let part = (0..tool.len().saturating_sub(1536)).find(|at| {
        tool[*at..].starts_with(&[0xEB, 0x58, 0x90]) && &tool[at + 82..at + 90] == b"FAT32   " && ends(*at, 3) && tool[*at..at + 512].windows(7).any(|w| w == b"BOOTMGR")
    })?;
    Some((&tool[disk..disk + 440], &tool[part..part + 1536]))
}

/// Puts the code for old PCs on the disk and on the FAT32 partition at `at`, and keeps everything else there.
fn write_boot_code(d: &Disk, at: u64, (disk, part): (&[u8], &[u8])) -> Res<()> {
    let fail = "Could not write the startup code";
    let _locks = lock(d, Span { start: 0, len: d.size })?;
    let raw = Raw::disk(d.index, true).map_err(say(fail))?;
    let mut page = buffer();
    let b = &mut as_bytes(&mut page)[..16 * 512];
    (|| {
        raw.read(at, b)?;
        b[..3].copy_from_slice(&part[..3]);
        b[90..510].copy_from_slice(&part[90..510]);
        b[12 * 512..13 * 512].copy_from_slice(&part[1024..]);
        // The spare first sector has to match, or checkers complain.
        b.copy_within(..512, 6 * 512);
        raw.write(at, b)?;
        raw.read(0, &mut b[..4096])?;
        b[..440].copy_from_slice(disk);
        raw.write(0, &b[..4096])?;
        raw.flush()
    })().map_err(say::<std::io::Error>(fail))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Windows' rules for account names.
pub fn check_user(name: &str) -> Res<()> {
    let taken = ["administrator", "guest", "defaultaccount", "system", "none"];
    if name.chars().count() > 20 || name.ends_with('.') || name != name.trim() || taken.contains(&name.to_lowercase().as_str()) || name.chars().any(|c| c.is_control() || "\"/\\[]:;|=,+*?<>@%".contains(c)) {
        return Err("Windows does not allow that account name. Use up to 20 letters, numbers and spaces.".into());
    }
    Ok(())
}

/// Language, keyboard and time zone as Windows names them. Unknown ones are left for Setup to ask.
#[derive(Default)]
struct Region {
    locale: String,
    keyboard: String,
    zone: String,
}

/// The answer file. `portable` leaves out the part for the installer itself.
fn answers(s: &Setup, arch: &str, region: &Region, portable: bool) -> String {
    let part = |name: &str, body: String| format!("<component name=\"{name}\" processorArchitecture=\"{arch}\" publicKeyToken=\"31bf3856ad364e35\" language=\"neutral\" versionScope=\"nonSxS\">{body}</component>");
    let pass = |name: &str, body: String| if body.is_empty() { body } else { format!("<settings pass=\"{name}\">{body}</settings>\n") };
    let commands = |list: Vec<String>| list.iter().enumerate().map(|(n, c)| format!("<RunSynchronousCommand wcm:action=\"add\"><Order>{}</Order><Path>{}</Path></RunSynchronousCommand>", n + 1, escape(c))).collect::<String>();
    let set = |key: &str, name: &str| format!("reg add \"HKLM\\{key}\" /v {name} /t REG_DWORD /d 1 /f");
    let tag = |name: &str, value: &str| if value.is_empty() { String::new() } else { format!("<{name}>{}</{name}>", escape(value)) };

    let mut setup = String::new();
    if s.any_pc && !portable {
        let list = ["BypassTPMCheck", "BypassSecureBootCheck", "BypassRAMCheck", "BypassCPUCheck", "BypassStorageCheck"].map(|n| set("SYSTEM\\Setup\\LabConfig", n)).to_vec();
        // Setup wants a key entry as soon as this part exists. An empty one makes it ask as usual.
        setup = part("Microsoft-Windows-Setup", format!("<UserData><ProductKey><Key></Key></ProductKey></UserData><RunSynchronous>{}</RunSynchronous>", commands(list)));
    }
    let mut early = vec![];
    if s.no_microsoft || !s.user.is_empty() {
        early.push(set("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\OOBE", "BypassNRO"));
    }
    if s.no_bitlocker {
        early.push(set("SYSTEM\\CurrentControlSet\\Control\\BitLocker", "PreventDeviceEncryption"));
    }
    let early = if early.is_empty() { String::new() } else { part("Microsoft-Windows-Deployment", format!("<RunSynchronous>{}</RunSynchronous>", commands(early))) };

    let mut first = String::new();
    if s.private || !s.user.is_empty() {
        first = format!("<OOBE>{}{}</OOBE>", if s.user.is_empty() { "" } else { "<HideOnlineAccountScreens>true</HideOnlineAccountScreens>" }, if s.private { "<ProtectYourPC>3</ProtectYourPC>" } else { "" });
    }
    if !s.user.is_empty() {
        let name = escape(&s.user);
        // This is how answer files spell an empty password.
        first += &format!("<UserAccounts><LocalAccounts><LocalAccount wcm:action=\"add\"><Name>{name}</Name><DisplayName>{name}</DisplayName><Group>Administrators</Group><Password><Value>UABhAHMAcwB3AG8AcgBkAA==</Value><PlainText>false</PlainText></Password></LocalAccount></LocalAccounts></UserAccounts>");
    }
    let mut last = String::new();
    if s.region {
        first += &tag("TimeZone", &region.zone);
        let words = [tag("InputLocale", &region.keyboard), tag("SystemLocale", &region.locale), tag("UserLocale", &region.locale)].concat();
        if !words.is_empty() {
            last = part("Microsoft-Windows-International-Core", words);
        }
    }
    if !first.is_empty() {
        last += &part("Microsoft-Windows-Shell-Setup", first);
    }
    let body = [pass("windowsPE", setup), pass("specialize", early), pass("oobeSystem", last)].concat();
    if body.is_empty() {
        return body;
    }
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<unattend xmlns=\"urn:schemas-microsoft-com:unattend\" xmlns:wcm=\"http://schemas.microsoft.com/WMIConfig/2002/State\">\n{body}</unattend>\n")
}

/// Changes the start menu of a Linux ISO: the disc's new name, and `word` for every entry that starts it.
fn patch(text: &str, old: &str, new: &str, word: Option<&str>) -> String {
    let mut out = String::with_capacity(text.len() + 256);
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        let mut words = start.split_whitespace();
        let (first, second) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        let starts = first.starts_with("linux") || first.eq_ignore_ascii_case("append");
        match word.filter(|w| starts && (start.contains("/casper/") || start.contains("boot=casper") || start.contains("boot=live")) && !words.any(|x| x == *w)) {
            Some(w) => {
                // Right after the kernel, because what follows "---" is only for the installed system.
                let cut = if first.starts_with("linux") { second.as_ptr() as usize + second.len() } else { first.as_ptr() as usize + first.len() } - line.as_ptr() as usize;
                out.extend([&line[..cut], " ", w, &line[cut..]]);
            }
            None => out.push_str(line),
        }
    }
    if old.len() > 3 && old != new {
        // Menus also write a space as \x20.
        out = out.replace(old, new).replace(&old.replace(' ', "\\x20"), new);
    }
    out
}

fn is_menu(path: &Path, size: u64) -> bool {
    size < 256 << 10 && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cfg") || e.eq_ignore_ascii_case("conf"))
}

/// The fallback program of Linux ISOs adds entries to the PC's own startup list, and does not start on every PC.
/// The starter beside it opens GRUB itself when this is missing.
fn leave_out(files: &mut Vec<(PathBuf, u64)>) {
    let name = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    if files.iter().any(|f| name(&f.0).starts_with("efi/boot/grub") && name(&f.0).ends_with(".efi")) {
        files.retain(|f| !(name(&f.0).starts_with("efi/boot/fb") && name(&f.0).ends_with(".efi")));
    }
}

/// Erases `d` and makes the USB drive. Everything that can be checked is checked before that.
pub fn build(d: &Disk, m: &Make, progress: Progress) -> Res<String> {
    let old = front(&m.iso)?.0.unwrap_or_default();
    check_user(&m.setup.user)?;
    let label = short(&m.label);
    with_iso(&m.iso, |root| {
        let wim = image(root);
        let about = match &wim { Some(w) => Wim::open(w)?.about()?, None => Default::default() };
        // Old PCs are only worth the trouble for Windows. Linux ISOs that support them can be written as they are.
        let tool = inside(root, "boot/bootsect.exe").filter(|_| m.style == Style::Mbr).and_then(|p| fs::read(p).ok());
        let code = tool.as_deref().and_then(boot_code);
        let region = if m.setup.region { region() } else { Region::default() };
        let answers = answers(&m.setup, if about.arch.is_empty() { "amd64" } else { about.arch }, &region, matches!(m.what, What::Portable(_)));
        if let What::Portable(edition) = m.what {
            let wim = wim.ok_or("There is no Windows in this ISO.")?;
            return portable(d, m, &wim, edition, &answers, code, progress);
        }
        let mut files = walk(root)?;
        leave_out(&mut files);
        let split = |p: &Path, size: u64| size > BIGGEST && wim.as_ref().is_some_and(|w| *w == root.join(p));
        if let Some((p, _)) = files.iter().find(|(p, size)| *size > BIGGEST && !split(p, *size)) {
            return Err(format!("{} is larger than 4 GB, which this kind of USB drive cannot hold. Write the ISO as an exact copy instead.", p.display()));
        }
        let keep = if let What::Files(n) = m.what { n / MIB * MIB } else { 0 };
        let total: u64 = files.iter().map(|f| f.1).sum::<u64>().max(1);
        // Each file rounds up to a cluster of up to 32 KB.
        let need = total + files.len() as u64 * 32768 + 64 * MIB;
        let limit = if m.style == Style::Mbr { d.size.min((u32::MAX as u64 + 1) * d.sector) } else { d.size - MIB };
        let room = (limit / MIB * MIB).saturating_sub(2 * MIB + keep);
        if room < need {
            return Err(format!("This needs a USB drive of at least {}.", human(need + keep + 2 * MIB)));
        }
        if keep > 0 && keep < crate::ext4::SMALLEST {
            return Err(format!("Pick at least {} for keeping changes.", human(crate::ext4::SMALLEST)));
        }

        let span = Span { start: MIB, len: room.min(2047 << 30) };
        let mut steps = vec![Op::Init(m.style), Op::Create { span, fs: "FAT32".into(), label: label.clone(), letter: m.letter }];
        if m.style == Style::Mbr {
            steps.push(Op::Active { at: MIB });
        }
        prepare(d, steps)?;

        let casper = inside(root, "casper").is_some();
        let word = (keep > 0).then_some(if casper { "persistent" } else { "persistence" });
        with_part(d, MIB, |to| {
            let mut done = 0;
            for (path, size) in &files {
                let (from, to) = (root.join(path), to.join(path));
                if split(path, *size) {
                    let folder = to.parent().unwrap_or(&to);
                    fs::create_dir_all(folder).map_err(say("Could not write to the USB drive"))?;
                    Wim::open(&from)?.split(folder, PART, &mut |n, _| progress(done + n.min(*size), total))?;
                } else if is_menu(path, *size) && !matches!(m.what, What::Installer) && let Ok(text) = fs::read_to_string(&from) {
                    if let Some(folder) = to.parent() {
                        fs::create_dir_all(folder).map_err(say("Could not write to the USB drive"))?;
                    }
                    fs::write(&to, patch(&text, &old, &label, word)).map_err(say("Could not write to the USB drive"))?;
                } else {
                    copy_file(&from, &to, &mut |n| progress(done + n, total))?;
                }
                done += size;
            }
            if !answers.is_empty() && matches!(m.what, What::Installer) {
                fs::write(to.join("autounattend.xml"), &answers).map_err(say("Could not write to the USB drive"))?;
            }
            Ok(())
        })?;
        if keep > 0 {
            let now = again(d)?;
            let span = Span { start: span.end(), len: keep };
            add(&now, Op::Create { span, fs: "ext4".into(), label: String::new(), letter: None })?;
            let name = if casper { "writable" } else { "persistence" };
            copy::format_ext4(&again(d)?, span, name, (!casper).then_some(("persistence.conf", b"/ union\n")))?;
        }
        if let Some(code) = code {
            write_boot_code(&again(d)?, MIB, code)?;
        }
        Ok(format!("The {} is ready. To start from it, plug it in, turn the PC on and pick it in the boot menu, often with F12, F11, F9 or Esc.", m.describe()))
    })
}

/// The disk as it is now. Its partitions change along the way.
fn again(d: &Disk) -> Res<Disk> {
    snapshot().map_err(say("Could not read the disks"))?.into_iter().find(|n| n.index == d.index).ok_or("That disk is no longer connected.".into())
}

fn add(d: &Disk, op: Op) -> Res<()> {
    let mut q = Queue::default();
    q.add(std::slice::from_ref(d), Step { disk: d.index, op })?;
    q.apply(&mut |_, _, _| true)
}

/// Erases the disk and runs `steps` on it.
fn prepare(d: &Disk, steps: Vec<Op>) -> Res<()> {
    add(d, Op::Erase)?;
    steps.into_iter().try_for_each(|op| add(&again(d)?, op))
}

#[cfg(windows)]
use crate::vdisk::with_iso;
#[cfg(target_os = "linux")]
fn with_iso<R>(path: &Path, f: impl FnOnce(&Path) -> Res<R>) -> Res<R> {
    crate::linux::mounted(path.to_str().ok_or("That file name cannot be used.")?, "ro,loop", |at| f(at.as_ref()))
}
#[cfg(target_os = "macos")]
fn with_iso<R>(_: &Path, _: impl FnOnce(&Path) -> Res<R>) -> Res<R> {
    Err("This is not available on macOS yet. Use Write ISO instead.".into())
}

/// Opens the partition that starts at `at`, and makes sure everything is written before it returns.
#[cfg(windows)]
fn with_part<R>(d: &Disk, at: u64, f: impl FnOnce(&Path) -> Res<R>) -> Res<R> {
    let v = again(d)?.parts.into_iter().find(|p| p.span.start == at).and_then(|p| p.vol).ok_or("Windows did not recognise the new partition.")?;
    let r = f(Path::new(&v.path))?;
    let volume = crate::disk::open(v.path.trim_end_matches('\\'), windows_sys::Win32::Foundation::GENERIC_READ | windows_sys::Win32::Foundation::GENERIC_WRITE).map_err(say("Could not finish writing"))?;
    if unsafe { windows_sys::Win32::Storage::FileSystem::FlushFileBuffers(volume.0) } == 0 {
        return Err(say("Could not finish writing")(std::io::Error::last_os_error()));
    }
    Ok(r)
}
#[cfg(target_os = "linux")]
fn with_part<R>(d: &Disk, at: u64, f: impl FnOnce(&Path) -> Res<R>) -> Res<R> {
    let p = again(d)?.parts.into_iter().find(|p| p.span.start == at).ok_or("The new partition did not appear.")?;
    crate::linux::mounted(&crate::linux::part_path(d.index, p.number), "utf8=1", |at| f(at.as_ref()))
}
#[cfg(target_os = "macos")]
fn with_part<R>(_: &Disk, _: u64, _: impl FnOnce(&Path) -> Res<R>) -> Res<R> {
    unreachable!("ISOs cannot be opened here")
}

/// What this PC uses.
#[cfg(windows)]
fn region() -> Region {
    let read = |key: &str, name: &str| {
        let text = crate::tools::tool("reg.exe", &["query", key, "/v", name], "", 0).unwrap_or_default();
        text.split_once("REG_SZ").map(|t| t.1.lines().next().unwrap_or("").trim().to_string()).unwrap_or_default()
    };
    let keyboard = read(r"HKCU\Keyboard Layout\Preload", "1");
    Region {
        locale: read(r"HKCU\Control Panel\International", "LocaleName"),
        // Such as 0409:00000409, the language and then the layout.
        keyboard: if keyboard.len() == 8 { format!("{}:{keyboard}", &keyboard[4..]) } else { String::new() },
        zone: read(r"HKLM\SYSTEM\CurrentControlSet\Control\TimeZoneInformation", "TimeZoneKeyName"),
    }
}
/// Windows names time zones its own way, so that one is left for Setup.
#[cfg(unix)]
fn region() -> Region {
    let locale = std::env::var("LANG").ok().and_then(|l| l.split('.').next().map(|l| l.replace('_', "-"))).filter(|l| l.len() == 5).unwrap_or_default();
    Region { keyboard: locale.clone(), locale, zone: String::new() }
}

/// Puts Windows itself on the USB drive: a small partition to start from, and one for Windows.
#[cfg(windows)]
fn portable(d: &Disk, m: &Make, wim: &Path, edition: u32, answers: &str, code: Option<(&[u8], &[u8])>, progress: Progress) -> Res<String> {
    use crate::tools::tool;
    const START: u64 = 350 * MIB;
    if d.size < 28 << 30 {
        return Err("Windows needs a USB drive of at least 32 GB to run from.".into());
    }
    let letter = m.letter.ok_or("Pick a drive letter. Windows' own tools need one.")?;
    let spare = ('D'..='Z').rev().find(|c| *c != letter && !Path::new(&format!("{c}:\\")).exists()).ok_or("All drive letters are in use.")?;
    let end = d.size.min((u32::MAX as u64 + 1) * d.sector) / MIB * MIB - MIB;
    let windows = Span { start: MIB + START, len: end - MIB - START };
    // MBR, because then both old and new PCs can start it.
    prepare(d, vec![
        Op::Init(Style::Mbr), Op::Create { span: Span { start: MIB, len: START }, fs: "FAT32".into(), label: "START".into(), letter: Some(spare) },
        Op::Create { span: windows, fs: "NTFS".into(), label: short(&m.label), letter: Some(letter) }, Op::Active { at: MIB },
    ])?;
    progress(0, 0);
    let to = format!("{letter}:\\");
    tool("Dism.exe", &["/Apply-Image", &format!("/ImageFile:{}", wim.display()), &format!("/Index:{edition}"), &format!("/ApplyDir:{to}")], "", 0)?;
    tool("bcdboot.exe", &[&format!("{to}Windows"), "/s", &format!("{spare}:"), "/f", "ALL"], "", 0)?;
    // Tells Windows that it travels, and to leave the disks of the PCs it visits alone.
    const HIVE: &str = r"HKLM\RustyDiskToGo";
    tool("reg.exe", &["load", HIVE, &format!(r"{to}Windows\System32\config\SYSTEM")], "", 0)?;
    let set = [(r"\ControlSet001\Control", "PortableOperatingSystem", "1"), (r"\ControlSet001\Services\partmgr\Parameters", "SanPolicy", "4")]
        .iter().try_for_each(|(key, name, v)| tool("reg.exe", &["add", &format!("{HIVE}{key}"), "/v", name, "/t", "REG_DWORD", "/d", v, "/f"], "", 0).map(|_| ()));
    tool("reg.exe", &["unload", HIVE], "", 0)?;
    set?;
    if !answers.is_empty() {
        let folder = PathBuf::from(format!(r"{to}Windows\Panther"));
        fs::create_dir_all(&folder).and_then(|_| fs::write(folder.join("unattend.xml"), answers)).map_err(say("Could not write to the USB drive"))?;
    }
    add(&again(d)?, Op::Letter { at: MIB, letter: None })?;
    if let Some(code) = code {
        write_boot_code(&again(d)?, MIB, code)?;
    }
    Ok("Windows is ready on the USB drive. The first start takes a while, because Windows sets itself up.".into())
}
#[cfg(unix)]
fn portable(_: &Disk, _: &Make, _: &Path, _: u32, _: &str, _: Option<(&[u8], &[u8])>, _: Progress) -> Res<String> {
    Err("Only the Windows version of RustyDisk can make this.".into())
}

/// Fingerprints of a file, to compare with the ones on the download page. All four are worked out at the same time.
pub fn checksums(path: &Path) -> Res<String> {
    let one = |kind: &'static str| {
        #[cfg(windows)]
        let text = crate::tools::tool("certutil.exe", &["-hashfile", &path.display().to_string(), kind], "", 0).map(|t| t.lines().nth(1).unwrap_or("").replace(' ', ""));
        #[cfg(target_os = "linux")]
        let text = crate::unix::tool("Could not read the file", &format!("{}sum", kind.to_lowercase()), &["--", &path.display().to_string()]).map(|t| t.trim_start_matches('\\').split_whitespace().next().unwrap_or("").to_string());
        #[cfg(target_os = "macos")]
        let text = crate::unix::tool("Could not read the file", "openssl", &["dgst", &format!("-{}", kind.to_lowercase()), &path.display().to_string()]).map(|t| t.trim().rsplit(' ').next().unwrap_or("").to_string());
        text.map(|t| format!("{kind}: {t}"))
    };
    std::thread::scope(|s| {
        let all = ["MD5", "SHA1", "SHA256", "SHA512"].map(|k| s.spawn(move || one(k)));
        all.into_iter().map(|t| t.join().unwrap_or(Err("Could not read the file".into()))).collect::<Res<Vec<_>>>().map(|v| v.join("\n"))
    })
}

/// Official places to download from.
pub const DOWNLOADS: &[(&str, &str)] = &[
    ("Windows 11", "https://www.microsoft.com/software-download/windows11"),
    ("Windows 10", "https://www.microsoft.com/software-download/windows10ISO"),
    ("Ubuntu", "https://ubuntu.com/download/desktop"),
    ("Linux Mint", "https://linuxmint.com/download.php"),
    ("Debian", "https://www.debian.org/CD/live/"),
    ("Fedora", "https://fedoraproject.org/workstation/download"),
    ("FreeDOS", "https://www.freedos.org/download/"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fallback_program_stays_behind_only_if_grub_is_there() {
        let left = |names: &[&str]| {
            let mut v: Vec<_> = names.iter().map(|n| (PathBuf::from(n), 1)).collect();
            leave_out(&mut v);
            v.len()
        };
        assert_eq!(left(&["EFI/BOOT/BOOTX64.EFI", "EFI/BOOT/fbx64.efi", "EFI/BOOT/grubx64.efi", "EFI/fedora/fbx64.efi"]), 3);
        assert_eq!(left(&["EFI/BOOT/BOOTX64.EFI", "EFI/BOOT/fbx64.efi", "EFI/BOOT/grub.cfg"]), 3);
    }

    #[test]
    fn linux_menus_keep_changes_and_find_the_new_name() {
        let menu = "menuentry \"Try\" {\n\tlinux\t/casper/vmlinuz  --- quiet splash\n\tinitrd\t/casper/initrd\n}\n";
        assert!(patch(menu, "Ubuntu 24.04 LTS", "UBUNTU_24_0", Some("persistent")).contains("linux\t/casper/vmlinuz persistent  --- quiet splash\n\tinitrd\t/casper/initrd\n"));
        assert_eq!(patch(menu, "", "", None), menu);
        let old = "  append boot=live components quiet\n  APPEND initrd=/casper/initrd boot=casper\n  append other\n";
        assert_eq!(patch(old, "", "", Some("persistence")), "  append persistence boot=live components quiet\n  APPEND persistence initrd=/casper/initrd boot=casper\n  append other\n");
        let twice = patch(menu, "", "", Some("persistent"));
        assert_eq!(patch(&twice, "", "", Some("persistent")), twice);
        assert_eq!(patch("root=live:CDLABEL=My\\x20Disc set='My Disc'", "My Disc", "MY_DISC", None), "root=live:CDLABEL=MY_DISC set='MY_DISC'");
        assert_eq!((short("CCCOMA_X64FRE_EN-US_DV9").as_str(), short("Fedora 41 é").as_str()), ("CCCOMA_X64F", "FEDORA_41"));
    }

    #[test]
    fn answer_files_only_say_what_was_asked_for() {
        assert_eq!(answers(&Setup::default(), "amd64", &Region::default(), false), "");
        let all = Setup { any_pc: true, user: "Ana & Bo".into(), no_microsoft: true, region: true, private: true, no_bitlocker: true };
        let region = Region { locale: "nl-NL".into(), keyboard: "0413:00020409".into(), zone: "W. Europe Standard Time".into() };
        let xml = answers(&all, "arm64", &region, false);
        for part in ["BypassTPMCheck", "BypassNRO", "PreventDeviceEncryption", "Ana &amp; Bo", "<ProtectYourPC>3<", "<UserLocale>nl-NL<", "<TimeZone>W. Europe", "\"arm64\"", "windowsPE"] {
            assert!(xml.contains(part), "{part} in {xml}");
        }
        for tag in ["component", "settings", "OOBE", "RunSynchronous", "unattend"] {
            assert_eq!(xml.matches(&format!("<{tag}")).count() - if tag == "RunSynchronous" { xml.matches("<RunSynchronousCommand").count() } else { 0 }, xml.matches(&format!("</{tag}>")).count(), "{tag}");
        }
        assert!(!answers(&all, "amd64", &region, true).contains("windowsPE"));
        assert!(check_user("Ana").is_ok() && check_user("").is_ok() && check_user("a/b").is_err() && check_user("Administrator").is_err());
    }

    #[test]
    fn answers_become_the_right_change() {
        let pick = |iso: &Iso, change: &dyn Fn(&mut Vec<String>)| {
            let mut a: Vec<String> = questions(iso).unwrap().into_iter().map(|f| match f { Field::Text(_, t) => t, Field::Choice(_, all, i) => all[i].clone(), Field::Check(_, on) => if on { "1".into() } else { String::new() } }).collect();
            change(&mut a);
            decide("a.iso".into(), iso, &a, None)
        };
        let ubuntu = Iso { label: "Ubuntu 24.04".into(), kind: Kind::Casper, exact: true, uefi: true };
        assert_eq!(pick(&ubuntu, &|_| ()).unwrap(), Op::Replace(With::Iso("a.iso".into())));
        let Op::Replace(With::Usb(m)) = pick(&ubuntu, &|a| a[0] = KEEP.into()).unwrap() else { panic!() };
        assert_eq!((m.what, m.label.as_str()), (What::Files(4 << 30), "UBUNTU_24_0"));
        assert!(pick(&ubuntu, &|a| { a[0] = KEEP.into(); a[2] = "x".into() }).is_err());
        let about = wim::About { editions: vec!["Windows 11 Home".into(), "Windows 11 Pro".into()], build: 26200, arch: "amd64" };
        let windows = Iso { label: "CCCOMA".into(), kind: Kind::Windows(about), exact: false, uefi: true };
        let Op::Replace(With::Usb(m)) = pick(&windows, &|a| { a[0] = format!("{PORTABLE}Windows 11 Pro"); a[1] = "New PCs only (GPT)".into(); a[3] = " Ana ".into() }).unwrap() else { panic!() };
        assert_eq!((m.what, m.style, m.label.as_str(), m.setup), (What::Portable(2), Style::Gpt, "CCCOMA", Setup { any_pc: true, user: "Ana".into(), no_microsoft: true, region: false, private: true, no_bitlocker: false }));
        assert!(questions(&Iso { label: "x".into(), kind: Kind::Other, exact: false, uefi: false }).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn finds_the_startup_code_in_windows_own_tool() {
        let tool = fs::read(crate::tools::windows_dir().join(r"System32\bootsect.exe")).unwrap();
        let (disk, part) = boot_code(&tool).unwrap();
        assert!(disk.windows(9).any(|w| w == b"partition") && part.len() == 1536);
        assert!(boot_code(&tool[..tool.len() / 2]).is_none());
    }
}
