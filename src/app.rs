//! The window on Linux and macOS. The whole page is drawn again from `App` whenever something changes.
use eframe::egui::{self, Align2, Color32, FontId, Key, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2};
use egui_phosphor::regular as icon;
use rustydisk::{
    COFFEE,
    copy,
    disk::{self, Disk, FORMATS, OS, Style, can_make, name, snapshot},
    files, glass,
    layout::{MIB, Span, gaps, human},
    maker,
    ops::{Job as Work, Op, Queue, RESIZABLE, Step, With},
    recover::{self, Deleted},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{Receiver, channel},
    },
    thread,
    time::Duration,
};

type Res<T> = Result<T, String>;

const NO_USB: &str = "To use another kind of disk, right click it on the Disks page.";

/// macOS mounts everything again by itself. Linux leaves that to the person.
const UNMOUNTS: &str = if cfg!(target_os = "macos") { "Everything on the disks involved is unmounted while this runs." } else { "Everything on the disks involved is unmounted first. Open it again in your file manager afterwards." };
const PAGES: [(&str, &str); 5] = [("Disks", icon::HARD_DRIVE), ("Health", icon::HEARTBEAT), ("Recover", icon::CLOCK_COUNTER_CLOCKWISE), ("Clean up", icon::BROOM), ("Boot", icon::POWER)];

struct Theme {
    back: Color32,
    panel: Color32,
    raised: Color32,
    line: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    /// The accent when it is a thin shape on a panel instead of a filled button.
    accent_ink: Color32,
    used: Color32,
    danger: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const LIGHT: Theme = Theme {
    back: rgb(0xF6F6F7), panel: rgb(0xFFFFFF), raised: rgb(0xEAEAED), line: rgb(0xD9D9DE), text: rgb(0x18181B), muted: rgb(0x5A5A64),
    accent: rgb(0xB93A0A), accent_ink: rgb(0xB93A0A), used: rgb(0x3A6EA5), danger: rgb(0xB3261E),
};
const DARK: Theme = Theme {
    back: rgb(0x151517), panel: rgb(0x1D1D20), raised: rgb(0x2A2A2E), line: rgb(0x3A3A40), text: rgb(0xF5F5F5), muted: rgb(0xA6A6AE),
    accent: rgb(0xC2410C), accent_ink: rgb(0xF08A5D), used: rgb(0x6FA3DB), danger: rgb(0xFF8A80),
};

fn theme(ui: &Ui) -> &'static Theme {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Disk(u32),
    Part(u32, u64),
    Gap(u32, Span),
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    New, Resize, Extend, Format, Check, Active, Delete, Wipe, SetUp, FormatDisk, Erase, Clone, Backup, Restore, Iso,
    Refresh, Apply, Undo, UndoAll, Open, ShowFile, Copy,
    Speed, Surface, Lost, Undelete, BringBack, SaveFiles,
    Space, Large, Duplicates, Junk, Trash, Shred, MoveFolder,
    MakeUsb, GetIso, Sums, Prove,
}

#[derive(Clone)]
enum Data {
    None,
    File(PathBuf),
    Deleted(u32, Span, Deleted),
    Lost(u32, Span),
}

struct Row {
    text: String,
    data: Data,
    on: bool,
}

fn row(text: String, data: Data) -> Row {
    Row { text, data, on: false }
}

/// What a background job hands back.
enum Out {
    Nothing,
    Text(String),
    Rows(String, Vec<Row>),
    /// The steps that did not run.
    Applied(Queue, Res<()>),
}

#[derive(Default)]
struct Meter {
    done: AtomicU64,
    total: AtomicU64,
    cancel: AtomicBool,
    /// Set once a job reports progress. The system's own tools never do, and cannot be stopped safely.
    can_cancel: AtomicBool,
}

impl Meter {
    fn tick(&self, done: u64, total: u64) -> bool {
        self.done.store(done, Relaxed);
        self.total.store(total, Relaxed);
        self.can_cancel.store(true, Relaxed);
        !self.cancel.load(Relaxed)
    }
}

struct Job {
    name: String,
    meter: Arc<Meter>,
    done: Receiver<(Res<Out>, Option<Res<Vec<Disk>>>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Browse {
    Open,
    Save,
    Folder,
}

enum Field {
    Text(&'static str, String),
    Choice(&'static str, Vec<String>, usize),
    File(&'static str, String, Browse),
    Check(&'static str, bool),
}

type Then = Box<dyn FnOnce(&mut App, Vec<String>)>;

struct Ask {
    title: String,
    note: String,
    fields: Vec<Field>,
    /// The button that goes ahead. Without one this is only a message.
    ok: Option<(&'static str, Then)>,
    danger: bool,
    fresh: bool,
    browsing: Option<(usize, Receiver<Option<String>>)>,
}

struct App {
    ctx: egui::Context,
    page: usize,
    disks: Vec<Disk>,
    queue: Queue,
    pick: Option<Pick>,
    rows: Vec<Row>,
    status: String,
    job: Option<Job>,
    ask: Option<Ask>,
}

fn part_name(d: &Disk, at: u64) -> String {
    let Some(p) = d.parts.iter().find(|p| p.span.start == at) else { return "Partition".into() };
    let label = p.vol.as_ref().map(|v| v.label.as_str()).unwrap_or_default();
    match (label, p.name.as_str()) {
        ("", "" | "Basic data partition" | "primary") if p.number == 0 => "No partitions".into(),
        ("", "" | "Basic data partition" | "primary") => format!("Partition {}", p.number),
        ("", n) => n.into(),
        (l, _) => l.into(),
    }
}

fn mb(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok()?.checked_mul(MIB)
}

fn home() -> PathBuf {
    disk::user_home().unwrap_or_else(|| "/".into())
}

/// Asks the desktop for a file or folder. Blocks, so it runs on its own thread.
fn browse(kind: Browse, start: &str) -> Option<String> {
    let run = |program: &str, args: &[&str]| {
        let o = disk::user_command(program).args(args).output().ok()?;
        let path = String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string();
        // Closing the window without choosing is an answer too.
        Some(if o.status.success() && !path.is_empty() { Some(path) } else { None })
    };
    if cfg!(target_os = "macos") {
        let what = match kind { Browse::Open => "choose file", Browse::Save => "choose file name default name \"backup.rdimg\"", Browse::Folder => "choose folder" };
        return run("osascript", &["-e", &format!("POSIX path of ({what})")])?.map(|p| if p.len() > 1 { p.trim_end_matches('/').to_string() } else { p });
    }
    let name = format!("--filename={start}");
    let zenity: &[&str] = match kind { Browse::Open => &["--file-selection", &name], Browse::Save => &["--file-selection", "--save", &name], Browse::Folder => &["--file-selection", "--directory", &name] };
    let kdialog = match kind { Browse::Open => "--getopenfilename", Browse::Save => "--getsavefilename", Browse::Folder => "--getexistingdirectory" };
    run("zenity", zenity).or_else(|| run("kdialog", &[kdialog, start])).flatten()
}

impl App {
    fn start(&mut self, title: &str, as_user: bool, work: impl FnOnce(&Meter) -> Res<Out> + Send + 'static) {
        if self.job.is_some() {
            return;
        }
        let (send, done) = channel();
        let meter = Arc::new(Meter::default());
        self.job = Some(Job { name: title.into(), meter: meter.clone(), done });
        let ctx = self.ctx.clone();
        thread::spawn(move || {
            let result = if as_user { disk::as_user().and_then(|_| work(&meter)) } else { work(&meter) };
            // A thread that gave up root cannot read the disks any more.
            let disks = (!as_user).then(|| snapshot().map_err(|e| format!("Could not read the disks: {e}")));
            let _ = send.send((result, disks));
            ctx.request_repaint();
        });
    }

    fn text_job(&mut self, title: &str, work: impl FnOnce(&Meter) -> Res<String> + Send + 'static) {
        self.start(title, false, |m| work(m).map(Out::Text));
    }

    fn message(&mut self, title: &str, note: impl Into<String>) {
        self.ask = Some(Ask { title: title.into(), note: note.into(), fields: vec![], ok: None, danger: false, fresh: true, browsing: None });
    }

    fn error(&mut self, note: impl Into<String>) {
        self.message("That did not work", note);
    }

    fn ask(&mut self, title: &str, note: impl Into<String>, fields: Vec<Field>, ok: &'static str, then: impl FnOnce(&mut App, Vec<String>) + 'static) {
        self.ask = Some(Ask { title: title.into(), note: note.into(), fields, ok: Some((ok, Box::new(then))), danger: false, fresh: true, browsing: None });
    }

    fn pick_disk(&mut self, title: &str, note: &str, ok: impl Fn(&Disk) -> bool, then: impl FnOnce(&mut App, Disk) + 'static) {
        let disks: Vec<Disk> = self.disks.iter().filter(|d| ok(d)).cloned().collect();
        if disks.is_empty() {
            return self.error("No suitable disk is connected.");
        }
        let names = disks.iter().map(|d| format!("{}  {}  {}", name(d.index), d.model, human(d.size))).collect::<Vec<_>>();
        let all = names.clone();
        self.ask(title, note, vec![Field::Choice("Disk", names, 0)], "Continue", move |a, v| {
            if let Some(i) = all.iter().position(|n| *n == v[0]) {
                then(a, disks[i].clone());
            }
        });
    }

    fn add(&mut self, op: Op, disk: u32) {
        match self.queue.add(&self.disks, Step { disk, op }) {
            Ok(()) => {
                self.status = "Added. Nothing changes until you press Apply.".into();
                self.pick = None;
            }
            Err(e) => self.error(e),
        }
    }

    fn refresh(&mut self) {
        self.start("Reading the disks", false, |_| Ok(Out::Nothing));
    }

    fn finished(&mut self, result: Res<Out>, disks: Option<Res<Vec<Disk>>>) {
        self.job = None;
        match disks {
            Some(Ok(d)) => self.disks = d,
            Some(Err(e)) => self.status = e,
            None => {}
        }
        match result {
            Ok(Out::Nothing) => {}
            Ok(Out::Text(t)) if self.page == 0 || !t.contains('\n') => self.status = t,
            Ok(Out::Text(t)) => {
                self.status = "Done.".into();
                self.rows = t.lines().map(|l| row(l.into(), Data::None)).collect();
            }
            Ok(Out::Rows(status, rows)) => (self.status, self.rows) = (status, rows),
            Ok(Out::Applied(queue, result)) => {
                self.queue = queue;
                self.pick = None;
                self.status = if result.is_ok() { "All changes were made." } else { "Stopped. Finished changes were removed from the list." }.into();
                let notes = self.queue.notes.join("\n\n");
                match result {
                    Err(e) if notes.is_empty() => self.error(e),
                    Err(e) => self.error(format!("{e}\n\n{notes}")),
                    Ok(()) if !notes.is_empty() => self.message("Finished", notes),
                    Ok(()) => {}
                }
            }
            Err(e) => {
                self.status = "It did not finish.".into();
                self.error(e);
            }
        }
    }

    fn apply(&mut self) {
        let list = self.queue.list().join("\n");
        let loses = self.queue.steps.iter().any(|s| s.op.loses_files());
        let note = format!("{list}{}\n\n{UNMOUNTS}", if loses { "\n\nThe files on what is deleted, formatted, wiped or replaced will be lost for good." } else { "" });
        self.ask("Apply these changes?", note, vec![], "Confirm", |a, _| {
            let mut queue = a.queue.clone();
            a.start("Applying", false, move |m| {
                let r = queue.apply(&mut |_, d, t| m.tick(d, t));
                Ok(Out::Applied(queue, r))
            });
        });
        self.ask.as_mut().unwrap().danger = loses;
    }

    fn act(&mut self, what: Act) {
        let disks = self.queue.result(&self.disks);
        let get = |i: u32| disks.iter().find(|d| d.index == i).cloned();
        // Jobs that start at once would act on the real disk, not on the planned one.
        let direct = matches!(what, Act::Backup | Act::Lost | Act::Undelete);
        if direct && !self.queue.steps.is_empty() {
            return self.error("Apply or undo the waiting changes first.");
        }
        let systems = || FORMATS.iter().map(|f| f.0).filter(|f| can_make(f)).map(String::from).collect::<Vec<_>>();
        let whole_number = "Type the size as a whole number.";
        match (what, self.pick) {
            (Act::New, Some(Pick::Gap(i, g))) => {
                let max = g.len / MIB;
                self.ask("New partition", format!("Up to {max} MB."), vec![
                    Field::Text("Size in MB", max.to_string()), Field::Choice("File system", systems(), 0), Field::Text("Name", String::new()),
                ], "Add", move |a, v| match mb(&v[0]) {
                    Some(len) => a.add(Op::Create { span: Span { start: g.start, len }, fs: v[1].clone(), label: v[2].clone(), letter: None }, i),
                    None => a.error(whole_number),
                });
            }
            (Act::Format, Some(Pick::Part(i, at))) => {
                let label = get(i).and_then(|d| d.parts.iter().find(|p| p.span.start == at).and_then(|p| p.vol.as_ref().map(|v| v.label.clone()))).unwrap_or_default();
                self.ask("Format", "All files on it will be deleted once you press Apply.", vec![Field::Choice("File system", systems(), 0), Field::Text("Name", label)], "Add", move |a, v| {
                    a.add(Op::Format { at, fs: v[0].clone(), label: v[1].clone(), quick: true }, i);
                });
            }
            (Act::Resize, Some(Pick::Part(i, at))) => {
                let Some(d) = get(i) else { return };
                let Some(p) = d.parts.iter().find(|p| p.span.start == at) else { return };
                let (now, most) = (p.span.len, p.span.len + d.room_after(p));
                self.ask("Resize", format!("Now {} MB. Up to {} MB. Your files are kept.\nBack up anything important first.", now / MIB, most / MIB), vec![Field::Text("New size in MB", (now / MIB).to_string())], "Add", move |a, v| match mb(&v[0]) {
                    // Keep the odd bytes some partitions end with, so the change itself is whole megabytes.
                    Some(want) => a.add(Op::Resize { at, len: want + now % MIB }, i),
                    None => a.error(whole_number),
                });
            }
            (Act::Extend, Some(Pick::Part(i, at))) => {
                if let Some(len) = get(i).and_then(|d| d.parts.iter().find(|p| p.span.start == at).map(|p| p.span.len + d.room_after(p))) {
                    self.add(Op::Resize { at, len }, i);
                }
            }
            (Act::Check, Some(Pick::Part(i, at))) => {
                self.ask("Check for errors", "Repairing changes the file system, so back up first if you can.", vec![Field::Choice("Mode", vec!["Only look".into(), "Look and repair".into()], 0)], "Add", move |a, v| {
                    a.add(Op::Tool { at, job: if v[0] == "Only look" { Work::Check } else { Work::Repair } }, i);
                });
            }
            (Act::Active, Some(Pick::Part(i, at))) => self.add(Op::Active { at }, i),
            (Act::FormatDisk, Some(Pick::Disk(i))) => {
                self.ask("Format disk", "Erases the whole disk and makes one partition of full size.\nNothing happens until you press Apply.", vec![
                    Field::Choice("File system", systems(), 0), Field::Text("Name", String::new()), Field::Choice("Layout", vec!["GPT, for any recent computer".into(), "MBR, for old computers and devices".into()], 0),
                ], "Add", move |a, v| {
                    let style = if v[2].starts_with("MBR") { Style::Mbr } else { Style::Gpt };
                    a.add(Op::FormatDisk { style, fs: v[0].clone(), label: v[1].clone(), letter: None }, i);
                });
            }
            (Act::Refresh, _) => self.refresh(),
            (Act::Apply, _) => self.apply(),
            (Act::Undo, _) => {
                self.queue.steps.pop();
                self.status.clear();
                self.pick = None;
            }
            (Act::UndoAll, _) => {
                self.queue = Queue::default();
                self.status.clear();
                self.pick = None;
            }
            (Act::Open, Some(Pick::Part(i, at))) => {
                if let Some(m) = get(i).and_then(|d| d.parts.iter().find(|p| p.span.start == at).and_then(|p| p.vol.as_ref().and_then(|v| v.mounts.first().cloned()))) {
                    self.open(&m);
                }
            }
            (Act::ShowFile, _) => {
                if let Some(Data::File(p)) = self.rows.iter().find(|r| r.on).map(|r| &r.data) && let Some(folder) = p.parent() {
                    self.open(&folder.display().to_string());
                }
            }
            (Act::Copy, _) => self.ctx.copy_text(self.rows.iter().filter(|r| r.on).map(|r| r.text.trim()).collect::<Vec<_>>().join("\n")),
            (Act::Delete, Some(Pick::Part(i, at))) => self.add(Op::Delete { at }, i),
            (Act::Wipe, Some(Pick::Part(i, at))) => self.add(Op::Wipe { at: Some(at) }, i),
            (Act::Wipe, Some(Pick::Disk(i))) => self.add(Op::Wipe { at: None }, i),
            (Act::Erase, Some(Pick::Disk(i))) => self.add(Op::Erase, i),
            (Act::SetUp, Some(Pick::Disk(i))) => {
                self.ask("Set up disk", "GPT suits every computer from the last ten years.\nMBR is for old computers and devices, up to 2 TB.", vec![Field::Choice("Layout", vec!["GPT".into(), "MBR".into()], 0)], "Add", move |a, v| {
                    a.add(Op::Init(if v[0] == "MBR" { Style::Mbr } else { Style::Gpt }), i);
                });
            }
            (Act::Clone, Some(Pick::Disk(i))) => {
                let Some(from) = get(i) else { return };
                self.pick_disk("Clone", "Pick the disk to copy onto. Everything on it will be replaced.", |d| d.index != i && !d.system, move |a, to| {
                    a.add(Op::Replace(With::Clone(Box::new(from))), to.index);
                });
            }
            (Act::Backup, Some(Pick::Disk(i))) => {
                let Some(d) = get(i) else { return };
                let to = home().join("backup.rdimg").display().to_string();
                self.ask("Back up to a file", format!("Save it on a different disk. {UNMOUNTS}"), vec![Field::File("Save as", to, Browse::Save)], "Back up", move |a, v| {
                    let path = PathBuf::from(&v[0]);
                    if disk::disks_of(&path).contains(&d.index) {
                        return a.error("Save the backup on a different disk.");
                    }
                    if !path.is_absolute() || path.exists() {
                        return a.error("Pick a new file name. An existing file is not replaced.");
                    }
                    a.text_job("Backing up", move |m| copy::save_image(&d, &path, &mut |d, t| m.tick(d, t)).map(|_| "The backup was saved.".into()));
                });
            }
            (Act::Iso, Some(Pick::Disk(i))) => {
                if let Some(d) = get(i) {
                    self.make_usb(vec![d]);
                }
            }
            (Act::MakeUsb, _) => {
                let all: Vec<Disk> = disks.into_iter().filter(|d| d.usb && !d.system).collect();
                if all.is_empty() { self.message("Plug in a USB drive first", NO_USB) } else { self.make_usb(all) }
            }
            (Act::GetIso, _) => {
                let names = maker::DOWNLOADS.iter().map(|d| d.0.to_string()).collect();
                self.ask("Get an ISO", "Opens the official download page in your browser.", vec![Field::Choice("System", names, 0)], "Open", |a, v| {
                    if let Some(d) = maker::DOWNLOADS.iter().find(|d| d.0 == v[0]) {
                        a.open(d.1);
                    }
                });
            }
            (Act::Sums, _) => self.ask("Check an ISO", "Compare the result with the one on the download page.", vec![Field::File("File", home().display().to_string() + "/", Browse::Open)], "Check", |a, v| {
                let path = PathBuf::from(&v[0]);
                a.text_job("Reading the file", move |_| maker::checksums(&path));
            }),
            (Act::Prove, _) => {
                if !disks.iter().any(|d| d.usb && !d.system) {
                    return self.message("Plug in a USB drive first", NO_USB);
                }
                self.pick_disk("Test a USB drive", "Fills the whole drive and reads it back, which can take hours. Everything on it will be erased once you press Apply.", |d| d.usb && !d.system, |a, d| {
                    a.go(0);
                    a.add(Op::Prove, d.index);
                });
            }
            (Act::Restore, Some(Pick::Disk(i))) => {
                let Some(d) = get(i) else { return };
                self.ask("Restore from a file", "Puts a RustyDisk backup back onto this disk.", vec![Field::File("File", home().display().to_string() + "/", Browse::Open)], "Continue", move |a, v| {
                    let path = PathBuf::from(&v[0]);
                    if !path.is_file() {
                        return a.error("That file does not exist.");
                    }
                    if disk::disks_of(&path).contains(&d.index) {
                        return a.error("That file is on the disk you are about to replace.");
                    }
                    a.add(Op::Replace(With::Image(path)), i);
                });
            }

            (Act::Speed, _) => self.pick_disk("Speed test", "Takes about 6 seconds and only reads.", |_| true, |a, d| {
                a.text_job("Testing speed", move |_| copy::speed_test(&d).map(|(s, r)| format!("{}\nReading in order: {s:.0} MB/s\nReading small random blocks: {r:.0} per second", d.model)));
            }),
            (Act::Surface, _) => self.pick_disk("Surface test", "Reads the whole disk to find bad spots. It never writes.", |_| true, |a, d| {
                a.start("Testing the surface", false, move |m| copy::surface_test(&d, &mut |d, t| m.tick(d, t)).map(|bad| {
                    let status = if bad.is_empty() { "No bad spots found.".to_string() } else { format!("{} unreadable places. Back up this disk now.", bad.len()) };
                    Out::Rows(status, bad.iter().map(|b| row(format!("Unreadable near {}", human(b.start)), Data::None)).collect())
                }));
            }),

            (Act::Lost, _) => self.pick_disk("Find lost partitions", "Searches the unallocated space for NTFS, exFAT and FAT32.", |d| d.style != Style::Raw && !d.system, |a, d| {
                a.start("Searching", false, move |m| recover::lost_partitions(&d, &mut |d, t| m.tick(d, t)).map(|v| {
                    Out::Rows(format!("{} found.", v.len()), v.iter().map(|l| row(format!("{} partition, {}, at {} MB on {}", l.fs, human(l.span.len), l.span.start / MIB, name(d.index)), Data::Lost(d.index, l.span))).collect())
                }));
            }),
            (Act::BringBack, _) => {
                let chosen = self.rows.iter().filter(|r| r.on).find_map(|r| if let Data::Lost(i, s) = r.data { Some((i, s)) } else { None });
                let Some((i, span)) = chosen else { return self.error("Select a found partition first.") };
                self.go(0);
                self.add(Op::Create { span, fs: String::new(), label: String::new(), letter: None }, i);
            }
            (Act::Undelete, _) => {
                let parts: Vec<(String, Span, Disk)> = disks.iter().flat_map(|d| d.parts.iter().filter(|p| p.vol.as_ref().is_some_and(|v| v.fs == "NTFS")).map(|p| (format!("{}  ({}, {})", part_name(d, p.span.start), human(p.span.len), name(d.index)), p.span, d.clone()))).collect();
                if parts.is_empty() {
                    return self.error("No NTFS drive is connected.");
                }
                let names = parts.iter().map(|p| p.0.clone()).collect();
                self.ask("Find deleted files", "Works on NTFS drives, which Windows uses. SSDs often erase deleted files for good within minutes.", vec![Field::Choice("Partition", names, 0)], "Search", move |a, v| {
                    let Some((_, span, d)) = parts.into_iter().find(|p| p.0 == v[0]) else { return };
                    a.start("Searching", false, move |m| recover::deleted_files(&d, span, &mut |d, t| m.tick(d, t)).map(|v| {
                        Out::Rows(format!("{} deleted files found. Some may be damaged.", v.len()), v.into_iter().map(|f| row(format!("{}  ({})", f.name, human(f.size)), Data::Deleted(d.index, span, f))).collect())
                    }));
                });
            }
            (Act::SaveFiles, _) => {
                let files: Vec<(u32, Span, Deleted)> = self.rows.iter().filter(|r| r.on).filter_map(|r| if let Data::Deleted(i, s, f) = &r.data { Some((*i, *s, f.clone())) } else { None }).collect();
                let Some(d) = files.first().and_then(|f| get(f.0)) else { return self.error("Select some deleted files first.") };
                self.ask("Save selected files", "Pick a folder on a different disk, or saving could overwrite the files.", vec![Field::File("Folder", home().display().to_string(), Browse::Folder)], "Save", move |a, v| {
                    let folder = PathBuf::from(&v[0]);
                    if !folder.is_dir() {
                        return a.error("That folder does not exist.");
                    }
                    if disk::disks_of(&folder).contains(&d.index) {
                        return a.error("Pick a folder on a different disk, or saving could overwrite the files.");
                    }
                    a.text_job("Saving", move |m| {
                        let mut failed = 0;
                        for (n, (_, span, f)) in files.iter().enumerate() {
                            if !m.tick(n as u64, files.len() as u64) {
                                return Err("Cancelled.".into());
                            }
                            // Names come from the damaged disk, so keep only what is safe in a path.
                            let safe: String = f.name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
                            failed += recover::restore(&d, *span, f, &folder.join(format!("{n}-{safe}"))).is_err() as usize;
                        }
                        Ok(format!("{} files saved, {failed} could not be recovered fully.", files.len() - failed))
                    });
                });
            }

            (Act::Space | Act::Large | Act::Duplicates, _) => {
                self.ask("Pick a folder", "Everything inside it is looked through.", vec![Field::File("Folder", home().display().to_string(), Browse::Folder)], "Look", move |a, v| {
                    let root = PathBuf::from(&v[0]);
                    if !root.is_dir() {
                        return a.error("That folder does not exist.");
                    }
                    a.start("Looking through files", true, move |m| {
                        let going = &mut |n: usize| m.tick(n as u64, 0);
                        let s = files::scan(&root, going);
                        let line = |p: &Path, n: u64| format!("{:>10}   {}", human(n), p.display());
                        let rows: Vec<Row> = match what {
                            Act::Space => files::space_map(&s, &root).into_iter().map(|(p, n)| row(line(&p, n), Data::None)).collect(),
                            Act::Large => files::largest(&s, 200).into_iter().map(|(p, n)| row(line(&p, n), Data::File(p))).collect(),
                            // The first of each group stays off the list, so one copy is always kept.
                            _ => files::duplicates(&s, going).into_iter().flat_map(|g| {
                                let first = g[0].display().to_string();
                                g.into_iter().skip(1).map(move |p| row(format!("{}   is the same as   {first}", p.display()), Data::File(p))).collect::<Vec<_>>()
                            }).collect(),
                        };
                        let skipped = if s.skipped > 0 { format!(" {} folders could not be opened.", s.skipped) } else { String::new() };
                        Ok(Out::Rows(format!("{} files looked at.{skipped}", s.files.len()), rows))
                    });
                });
            }
            (Act::Junk, _) => self.start("Looking for junk", true, |_| {
                let v = files::junk();
                let total = v.iter().map(|f| f.1).sum();
                Ok(Out::Rows(format!("{} temporary files, {}.", v.len(), human(total)), v.into_iter().map(|(p, n)| row(format!("{:>10}   {}", human(n), p.display()), Data::File(p))).collect()))
            }),
            (Act::Trash, _) => {
                let list: Vec<PathBuf> = self.rows.iter().filter(|r| r.on).filter_map(|r| if let Data::File(p) = &r.data { Some(p.clone()) } else { None }).collect();
                if list.is_empty() {
                    return self.error("Select some files first.");
                }
                self.ask("Move to the Trash?", format!("{} files. You can put them back from the Trash.", list.len()), vec![], "Move", move |a, _| {
                    a.rows.clear();
                    a.start("Moving to the Trash", true, move |m| {
                        let mut failed = 0;
                        for (n, p) in list.iter().enumerate() {
                            if !m.tick(n as u64, list.len() as u64) {
                                return Err("Cancelled. Some files were already moved.".into());
                            }
                            failed += disk::trash(p).is_err() as usize;
                        }
                        Ok(Out::Text(format!("{} files moved to the Trash.{}", list.len() - failed, if failed > 0 { format!(" {failed} could not be moved.") } else { String::new() })))
                    });
                });
            }
            (Act::Shred, _) => {
                self.ask("Shred a file", "Overwrites the file, then deletes it. It cannot be brought back.\nSSDs can keep old copies. To clean one fully, wipe the whole disk.", vec![Field::File("File", home().display().to_string() + "/", Browse::Open)], "Confirm", |a, v| {
                    let path = PathBuf::from(&v[0]);
                    if !path.is_file() || path.is_symlink() {
                        return a.error("That file does not exist, or it is only a link.");
                    }
                    a.start("Shredding", true, move |m| copy::shred(&path, &mut |d, t| m.tick(d, t)).map(|_| Out::Text("The file was shredded.".into())));
                });
                self.ask.as_mut().unwrap().danger = true;
            }
            (Act::MoveFolder, _) => {
                let h = home().display().to_string();
                self.ask("Move a folder", "Moves it to another disk and leaves a link, so programs still find it.", vec![Field::File("Folder", h.clone() + "/", Browse::Folder), Field::File("Move it into", h, Browse::Folder)], "Move", |a, v| {
                    let from = PathBuf::from(v[0].trim_end_matches('/'));
                    let Some(to) = from.file_name().map(|n| Path::new(&v[1]).join(n)) else { return a.error("Pick a folder, not a disk.") };
                    a.start("Moving the folder", true, move |_| files::move_folder(&from, &to).map(|_| Out::Text("The folder was moved.".into())));
                });
            }
            _ => {}
        }
    }

    /// Asks for an ISO, then what to do with it, and queues that for one of `disks`.
    fn make_usb(&mut self, disks: Vec<Disk>) {
        self.ask("Make bootable USB", "Pick an ISO file. The next step shows what can be made from it.", vec![Field::File("File", home().display().to_string() + "/", Browse::Open)], "Continue", move |a, v| {
            let path = PathBuf::from(&v[0]);
            if !path.is_file() {
                return a.error("That file does not exist.");
            }
            let (iso, more) = match maker::look(&path).and_then(|i| maker::questions(&i).map(|q| (i, q))) { Ok(x) => x, Err(e) => return a.error(e) };
            let names: Vec<String> = disks.iter().map(|d| format!("{}  {}  {}", name(d.index), d.model, human(d.size))).collect();
            let mut fields = vec![Field::Choice("Disk", names.clone(), 0)];
            fields.extend(more.into_iter().map(|f| match f {
                maker::Field::Text(l, v) => Field::Text(l, v),
                maker::Field::Choice(l, all, i) => Field::Choice(l, all, i),
                maker::Field::Check(l, on) => Field::Check(l, on),
            }));
            let note = format!("{}\nEverything on the disk will be erased once you press Apply.", path.file_name().unwrap_or_default().to_string_lossy());
            a.ask("Make bootable USB", note, fields, "Add", move |a, v| {
                let Some(d) = names.iter().position(|n| *n == v[0]).map(|i| &disks[i]) else { return };
                if disk::disks_of(&path).contains(&d.index) {
                    return a.error("That file is on the disk you are about to erase.");
                }
                match maker::decide(path, &iso, &v[1..], None) {
                    Ok(op) => {
                        a.go(0);
                        a.add(op, d.index);
                    }
                    Err(e) => a.error(e),
                }
            });
        });
    }

    fn go(&mut self, page: usize) {
        self.page = page;
        self.rows.clear();
        self.status.clear();
    }
}

fn text_at(ui: &Ui, at: egui::Pos2, text: &str, size: f32, color: Color32, width: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(at, galley, color);
}

/// A clickable area with a border that shows hover, focus and selection.
fn card(ui: &mut Ui, size: Vec2, selected: bool, fill: Color32, spoken: &str) -> (Rect, egui::Response) {
    let t = theme(ui);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    r.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, ui.is_enabled(), selected, spoken));
    let hot = r.hovered() || r.has_focus();
    let line = if selected || r.has_focus() { Stroke::new(2.0, t.accent_ink) } else { Stroke::new(1.0, if hot { t.muted } else { t.line }) };
    ui.painter().rect(rect, 8, if selected { t.raised } else { fill }, line, StrokeKind::Inside);
    (rect, r)
}

fn button(ui: &mut Ui, glyph: &str, text: &str, fill: Color32, ink: Color32) -> bool {
    ui.add(egui::Button::new(RichText::new(format!("{glyph}  {text}")).color(ink)).fill(fill).min_size(vec2(0.0, 34.0))).clicked()
}

fn glass_button(ui: &mut Ui, glyph: &str, text: &str) -> bool {
    let t = theme(ui);
    let dark = ui.visuals().dark_mode;
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), glass::HEIGHT as f32), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Button, ui.is_enabled(), text));
    let scale = ui.ctx().pixels_per_point();
    let size = [(rect.width() * scale).round() as usize, (rect.height() * scale).round() as usize];
    let look = (size, dark, r.hovered(), r.is_pointer_button_down_on());
    // Drawn once for each look, then kept.
    let id = egui::Id::unique(("glass", look));
    let kept = ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(id));
    let picture = kept.unwrap_or_else(|| {
        let pixels = glass::pill(size[0], size[1], scale, dark, look.2, look.3).iter().map(|c| Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])).collect();
        let h = ui.ctx().load_texture("glass", egui::ColorImage::new(size, pixels), egui::TextureOptions::LINEAR);
        ui.ctx().data_mut(|d| d.insert_temp(id, h.clone()));
        h
    });
    ui.painter().image(picture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    // The shadow leaves more room below the glass than above it.
    let body = rect.shrink(4.0).translate(vec2(0.0, -1.0));
    if r.has_focus() {
        ui.painter().rect_stroke(body, 18, Stroke::new(2.0, t.text), StrokeKind::Inside);
    }
    ui.painter().text(body.center(), Align2::CENTER_CENTER, format!("{glyph}  {text}"), FontId::proportional(14.0), t.text);
    r.clicked()
}

/// Shares `room` between items by size, but gives each at least `least`.
fn widths(items: &[(Span, bool)], room: f32, least: f32) -> Vec<f32> {
    let least = least.min(room / items.len().max(1) as f32).max(1.0);
    let total = items.iter().map(|i| i.0.len as f64).sum::<f64>().max(1.0);
    let spare = (room - least * items.len() as f32).max(0.0) as f64;
    items.iter().map(|i| least + (spare * i.0.len as f64 / total) as f32).collect()
}

fn actions_for(pick: Option<Pick>, disks: &[Disk]) -> (String, Vec<(&'static str, &'static str, Act)>) {
    let nothing = ("Pick a disk or partition".to_string(), vec![]);
    let find = |i: u32| disks.iter().find(|d| d.index == i);
    let system = format!("{OS} is running from this disk, so it cannot be changed.");
    match pick {
        Some(Pick::Disk(i)) => {
            let Some(d) = find(i) else { return nothing };
            if d.system {
                return (system, vec![]);
            }
            let mut v = vec![];
            if d.style == Style::Raw && d.parts.is_empty() {
                v.push(("Set up", icon::PLUS, Act::SetUp));
            }
            v.extend([
                ("Clone to another disk", icon::COPY, Act::Clone), ("Back up to a file", icon::FLOPPY_DISK, Act::Backup), ("Restore from a file", icon::CLOCK_COUNTER_CLOCKWISE, Act::Restore),
                ("Make bootable", icon::USB, Act::Iso), ("Format disk", icon::BROOM, Act::FormatDisk), ("Erase", icon::TRASH, Act::Erase), ("Wipe zero", icon::ERASER, Act::Wipe),
            ]);
            (format!("{}  {}", name(i), d.model), v)
        }
        Some(Pick::Part(i, at)) => {
            let Some((d, p)) = find(i).and_then(|d| d.parts.iter().find(|p| p.span.start == at).map(|p| (d, p))) else { return nothing };
            let fs = p.vol.as_ref().map(|v| v.fs.as_str()).unwrap_or("");
            let space = p.vol.as_ref().filter(|v| v.total > 0).map(|v| format!(", {} used, {} free", human(v.total.saturating_sub(v.free)), human(v.free))).unwrap_or_default();
            let place = p.vol.as_ref().and_then(|v| v.mounts.first()).map(|m| format!(", at {m}")).unwrap_or_default();
            let title = format!("{}   {} {fs}{space}{place}", part_name(d, at), human(p.span.len));
            if d.system {
                return (format!("{title}\n{system}"), vec![]);
            }
            if d.style == Style::Raw {
                return (format!("{title}\nThis fills the disk without a partition table. Pick the disk itself to erase it."), vec![]);
            }
            let mut v = vec![];
            if RESIZABLE.contains(&fs) {
                v.push(("Resize", icon::ARROWS_HORIZONTAL, Act::Resize));
                if d.room_after(p) > 0 {
                    v.push(("Extend", icon::ARROW_LINE_RIGHT, Act::Extend));
                }
            }
            v.push(("Format", icon::BROOM, Act::Format));
            if !fs.is_empty() {
                v.push(("Check for errors", icon::FIRST_AID, Act::Check));
            }
            if d.style == Style::Mbr {
                v.push(("Mark active", icon::FLAG, Act::Active));
            }
            v.extend([("Delete", icon::TRASH, Act::Delete), ("Wipe zero", icon::ERASER, Act::Wipe)]);
            (title, v)
        }
        Some(Pick::Gap(i, s)) => {
            let title = format!("Unallocated, {}", human(s.len));
            if find(i).is_none_or(|d| d.system) { (format!("{title}\n{system}"), vec![]) } else { (title, vec![("New partition", icon::PLUS, Act::New)]) }
        }
        None => nothing,
    }
}

type Choice = (&'static str, &'static str, Act);
const WAITING: [Choice; 3] = [("Apply", icon::CHECK, Act::Apply), ("Undo last", icon::ARROW_COUNTER_CLOCKWISE, Act::Undo), ("Undo all", icon::X, Act::UndoAll)];

fn dangerous(act: Act) -> bool {
    matches!(act, Act::Erase | Act::Wipe | Act::Delete | Act::FormatDisk)
}

/// A right-click menu on `r`. Returns what was picked.
fn menu(r: &egui::Response, items: &[Choice]) -> Option<Act> {
    let mut picked = None;
    if !items.is_empty() {
        r.context_menu(|ui| {
            let t = theme(ui);
            for (label, glyph, act) in items {
                let ink = if dangerous(*act) { t.danger } else { t.text };
                if ui.add(egui::Button::new(RichText::new(format!("{glyph}  {label}")).color(ink)).min_size(vec2(180.0, 30.0))).clicked() {
                    picked = Some(*act);
                    ui.close();
                }
            }
        });
    }
    picked
}

type Tool = (&'static str, &'static str, &'static str, Act);

fn tools(page: usize) -> (&'static str, &'static [Tool]) {
    match page {
        1 => ("Measure speed and look for bad spots. Both only read.", &[
            ("Speed test", "How fast a disk reads", icon::GAUGE, Act::Speed), ("Surface test", "Reads a whole disk to find bad spots", icon::PULSE, Act::Surface),
        ]),
        2 => ("Stop using a drive as soon as you notice something is missing. Save recovered files to a different one.", &[
            ("Find lost partitions", "Searches a disk's unallocated space", icon::MAGNIFYING_GLASS, Act::Lost), ("Find deleted files", "Searches an NTFS drive", icon::FILE_DASHED, Act::Undelete),
        ]),
        4 => ("Make USB drives that a PC can start from.", &[
            ("Make bootable USB", "From a Windows or Linux ISO file", icon::USB, Act::MakeUsb), ("Get an ISO", "Official Windows and Linux downloads", icon::DOWNLOAD_SIMPLE, Act::GetIso),
            ("Check an ISO", "Its MD5, SHA-1, SHA-256 and SHA-512", icon::FINGERPRINT, Act::Sums), ("Test a USB drive", "Finds bad spots and fake sizes", icon::PULSE, Act::Prove),
        ]),
        _ => ("See what takes up space. Deleted files go to the Trash, except when shredded.", &[
            ("Space by folder", "What takes up the most room", icon::CHART_PIE_SLICE, Act::Space), ("Largest files", "The 200 biggest in a folder", icon::SORT_DESCENDING, Act::Large),
            ("Duplicate files", "Extra copies of the same file", icon::FILES, Act::Duplicates), ("Junk files", "Temporary files over ten days old", icon::BROOM, Act::Junk),
            ("Move a folder", "To another drive, leaving a link", icon::FOLDER_OPEN, Act::MoveFolder), ("Shred a file", "Overwrites it, then deletes it", icon::SCISSORS, Act::Shred),
        ]),
    }
}

impl App {
    fn side(&mut self, ui: &mut Ui) {
        let t = theme(ui);
        ui.spacing_mut().item_spacing.y = 4.0;
        for (i, (label, glyph)) in PAGES.iter().enumerate() {
            let on = self.page == i;
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
            r.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, ui.is_enabled(), on, label));
            if on || r.hovered() {
                ui.painter().rect_filled(rect, 6, if on { t.raised } else { t.back });
            }
            if r.has_focus() {
                ui.painter().rect_stroke(rect, 6, Stroke::new(2.0, t.accent_ink), StrokeKind::Inside);
            }
            if on {
                ui.painter().rect_filled(Rect::from_center_size(pos2(rect.left() + 2.0, rect.center().y), vec2(3.0, 20.0)), 2, t.accent_ink);
            }
            let ink = if on { t.text } else { t.muted };
            ui.painter().text(pos2(rect.left() + 24.0, rect.center().y), Align2::CENTER_CENTER, glyph, FontId::proportional(18.0), if on { t.accent_ink } else { t.muted });
            ui.painter().text(pos2(rect.left() + 42.0, rect.center().y), Align2::LEFT_CENTER, label, FontId::proportional(15.0), ink);
            if r.clicked() {
                self.go(i);
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            if glass_button(ui, icon::COFFEE, "Buy me a coffee") {
                let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
                if disk::user_command(program).arg(COFFEE).spawn().is_err() {
                    self.message("Could not open your browser", format!("The address is {COFFEE}"));
                }
            }
        });
    }

    fn head(&mut self, ui: &mut Ui) {
        let t = theme(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new(PAGES[self.page].0).size(24.0).color(t.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, icon::ARROWS_CLOCKWISE, "Refresh", t.raised, t.text) {
                    self.refresh();
                }
            });
        });
        ui.add_space(8.0);
    }

    /// Right clicking something selects it and offers everything that can be done with it.
    fn pick_menu(&mut self, r: &egui::Response, pick: Pick, disks: &[Disk]) {
        if r.secondary_clicked() {
            self.pick = Some(pick);
        }
        let mut items = vec![];
        if let Pick::Part(i, at) = pick && disks.iter().any(|d| d.index == i && d.parts.iter().any(|p| p.span.start == at && p.vol.as_ref().is_some_and(|v| !v.mounts.is_empty()))) {
            items.push(("Open", icon::FOLDER_OPEN, Act::Open));
        }
        items.extend(actions_for(Some(pick), disks).1);
        items.push(("Refresh", icon::ARROWS_CLOCKWISE, Act::Refresh));
        if let Some(act) = menu(r, &items) {
            self.pick = Some(pick);
            self.act(act);
        }
    }

    /// Opens a folder in the file manager, as the person using the app.
    fn open(&mut self, folder: &str) {
        if disk::user_command(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(folder).spawn().is_err() {
            self.error(format!("Could not open {folder}"));
        }
    }

    fn disk_row(&mut self, ui: &mut Ui, d: &Disk, disks: &[Disk]) {
        const TALL: f32 = 88.0;
        let t = theme(ui);
        let toggle = |now: &mut Option<Pick>, p: Pick| *now = if *now == Some(p) { None } else { Some(p) };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let style = match d.style { Style::Gpt => "GPT", Style::Mbr => "MBR", Style::Raw if d.parts.is_empty() => "Not set up", Style::Raw => "No partition table" };
            let info = format!("{}  {style}", human(d.size));
            let pick = Pick::Disk(d.index);
            let (r, clicked) = card(ui, vec2(236.0, TALL), self.pick == Some(pick), t.panel, &format!("{} {} {info}", name(d.index), d.model));
            ui.painter().text(pos2(r.left() + 24.0, r.center().y), Align2::CENTER_CENTER, icon::HARD_DRIVE, FontId::proportional(24.0), t.accent_ink);
            for (n, (line, size, ink)) in [(name(d.index), 15.0, t.text), (d.model.clone(), 13.0, t.muted), (info, 13.0, t.muted)].into_iter().enumerate() {
                text_at(ui, r.min + vec2(46.0, 14.0 + 21.0 * n as f32), &line, size, ink, r.width() - 56.0);
            }
            if clicked.clicked() {
                toggle(&mut self.pick, pick);
            }
            self.pick_menu(&clicked, pick, disks);
            // Partitions and free space, in disk order. A lone 1 MB remainder is only alignment slack.
            let mut items: Vec<(Span, bool)> = d.parts.iter().map(|p| (p.span, true)).collect();
            if !(d.style == Style::Raw && !d.parts.is_empty()) {
                items.extend(gaps(d.usable, &d.spans()).into_iter().filter(|g| g.len > MIB).map(|g| (g, false)));
            }
            items.sort_by_key(|i| i.0.start);
            let room = ui.available_width() - 4.0 * items.len().saturating_sub(1) as f32;
            for ((span, real), w) in items.iter().zip(widths(&items, room, 112.0)) {
                let vol = d.parts.iter().find(|p| *real && p.span.start == span.start).and_then(|p| p.vol.as_ref());
                let pick = if *real { Pick::Part(d.index, span.start) } else { Pick::Gap(d.index, *span) };
                let title = if *real { part_name(d, span.start) } else { "Unallocated".into() };
                let size = format!("{} {}", human(span.len), vol.map_or("", |v| v.fs.as_str()));
                let free = vol.filter(|v| v.total > 0).map(|v| format!("{} free", human(v.free))).unwrap_or_default();
                let (r, clicked) = card(ui, vec2(w, TALL), self.pick == Some(pick), if *real { t.panel } else { t.back }, &format!("{title} {size} {free}"));
                for (n, (line, pt, ink)) in [(&title, 14.0, if *real { t.text } else { t.muted }), (&size, 13.0, t.muted), (&free, 13.0, t.muted)].into_iter().enumerate() {
                    text_at(ui, r.min + vec2(10.0, 10.0 + 20.0 * n as f32), line, pt, ink, r.width() - 20.0);
                }
                if let Some(v) = vol.filter(|v| v.total > 0) {
                    let bar = Rect::from_min_size(pos2(r.left() + 10.0, r.bottom() - 11.0), vec2(r.width() - 20.0, 4.0));
                    ui.painter().rect_filled(bar, 2, t.line);
                    let full = v.total.saturating_sub(v.free) as f32 / v.total as f32;
                    ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * full, 4.0)), 2, t.used);
                }
                let clicked = clicked.on_hover_text(format!("{title}\n{size}\n{free}").trim_end());
                if clicked.clicked() {
                    toggle(&mut self.pick, pick);
                }
                self.pick_menu(&clicked, pick, disks);
            }
        });
        ui.add_space(4.0);
    }

    fn disks_page(&mut self, ui: &mut Ui) {
        let t = theme(ui);
        let disks = self.queue.result(&self.disks);
        for d in &disks {
            self.disk_row(ui, d, &disks);
        }
        if disks.is_empty() && self.job.is_none() {
            ui.label(RichText::new("No disks were found.").color(t.muted));
        }
        let (title, items) = actions_for(self.pick, &disks);
        ui.add_space(6.0);
        ui.label(RichText::new(title).size(15.0).color(t.text));
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            for (label, glyph, act) in items {
                let ink = if dangerous(act) { t.danger } else { t.text };
                if button(ui, glyph, label, t.raised, ink) {
                    self.act(act);
                }
            }
        });
        // The empty space below.
        let rest = ui.allocate_response(ui.available_size().max(vec2(0.0, 24.0)), Sense::click());
        let mut items = vec![("Refresh", icon::ARROWS_CLOCKWISE, Act::Refresh)];
        if !self.queue.steps.is_empty() {
            items.extend(WAITING);
        }
        if let Some(act) = menu(&rest, &items) {
            self.act(act);
        }
    }

    fn tools_page(&mut self, ui: &mut Ui) {
        let t = theme(ui);
        let (note, items) = tools(self.page);
        ui.label(RichText::new(note).color(t.muted));
        ui.add_space(10.0);
        let gap = 10.0;
        let across = ((ui.available_width() + gap) / 270.0).floor().clamp(1.0, 3.0);
        let w = (ui.available_width() - gap * (across - 1.0)) / across;
        for line in items.chunks(across as usize) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (label, what, glyph, act) in line {
                    let (r, clicked) = card(ui, vec2(w, 66.0), false, t.panel, &format!("{label}. {what}"));
                    ui.painter().text(pos2(r.left() + 28.0, r.center().y), Align2::CENTER_CENTER, glyph, FontId::proportional(24.0), t.accent_ink);
                    text_at(ui, r.min + vec2(54.0, 13.0), label, 15.0, t.text, r.width() - 62.0);
                    text_at(ui, r.min + vec2(54.0, 35.0), what, 13.0, t.muted, r.width() - 62.0);
                    if clicked.clicked() {
                        self.act(*act);
                    }
                }
            });
            ui.add_space(4.0);
        }
        if self.rows.is_empty() {
            return;
        }
        // What can be done with the results shows up along with them.
        let has = |f: fn(&Data) -> bool| self.rows.iter().any(|r| f(&r.data));
        let action = if has(|d| matches!(d, Data::Lost(..))) {
            Some(("Bring back selected partition", icon::ARROW_COUNTER_CLOCKWISE, Act::BringBack))
        } else if has(|d| matches!(d, Data::Deleted(..))) {
            Some(("Save selected files", icon::FLOPPY_DISK, Act::SaveFiles))
        } else if has(|d| matches!(d, Data::File(_))) {
            Some(("Move selected to Trash", icon::TRASH, Act::Trash))
        } else {
            None
        };
        if let Some((label, glyph, act)) = action {
            ui.horizontal(|ui| {
                if button(ui, glyph, label, t.raised, t.text) {
                    self.act(act);
                }
                let all = self.rows.iter().all(|r| r.on);
                if act != Act::BringBack && button(ui, icon::CHECK, if all { "Select none" } else { "Select all" }, t.raised, t.text) {
                    self.rows.iter_mut().for_each(|r| r.on = !all);
                }
            });
            ui.add_space(4.0);
        }
        let mut chosen = None;
        egui::Frame::new().fill(t.panel).stroke(Stroke::new(1.0, t.line)).corner_radius(8).inner_margin(8).show(ui, |ui| {
            egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, 22.0, self.rows.len(), |ui, range| {
                for n in range {
                    let r = &mut self.rows[n];
                    let text = RichText::new(&r.text).color(t.text);
                    let (line, items): (_, &[Choice]) = match r.data {
                        Data::None => (ui.label(text), &[("Copy text", icon::COPY, Act::Copy)]),
                        Data::File(_) => (ui.checkbox(&mut r.on, text), &[("Show in folder", icon::FOLDER_OPEN, Act::ShowFile), ("Copy text", icon::COPY, Act::Copy), ("Move selected to Trash", icon::TRASH, Act::Trash)]),
                        Data::Deleted(..) => (ui.checkbox(&mut r.on, text), &[("Save selected files", icon::FLOPPY_DISK, Act::SaveFiles), ("Copy text", icon::COPY, Act::Copy)]),
                        Data::Lost(..) => (ui.checkbox(&mut r.on, text), &[("Bring back selected partition", icon::ARROW_COUNTER_CLOCKWISE, Act::BringBack)]),
                    };
                    // Right clicking outside the selection moves it, as in a file manager.
                    if line.secondary_clicked() && !self.rows[n].on {
                        self.rows.iter_mut().enumerate().for_each(|(k, r)| r.on = k == n);
                    }
                    chosen = chosen.or(menu(&line, items));
                }
            });
        });
        if let Some(act) = chosen {
            self.act(act);
        }
    }

    fn footer(&mut self, ui: &mut Ui) {
        let t = theme(ui);
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            let Some(job) = &self.job else {
                if !self.status.is_empty() {
                    ui.label(RichText::new(format!("{}  {}", icon::INFO, self.status)).color(t.muted));
                }
                return;
            };
            let (d, total) = (job.meter.done.load(Relaxed), job.meter.total.load(Relaxed));
            let part = if total > 0 { (d as f32 / total as f32).min(1.0) } else { 0.0 };
            ui.spinner();
            ui.label(RichText::new(if total > 0 { format!("{}: {:.0}%", job.name, part * 100.0) } else { format!("{}…", job.name) }).color(t.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if job.meter.can_cancel.load(Relaxed) && button(ui, icon::X, "Cancel", t.raised, t.text) {
                    job.meter.cancel.store(true, Relaxed);
                }
                if total > 0 {
                    ui.add(egui::ProgressBar::new(part).desired_width(ui.available_width()).desired_height(5.0).fill(t.used));
                }
            });
        });
    }

    fn pending(&mut self, ui: &mut Ui) {
        let t = theme(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Waiting for Apply ({})", self.queue.steps.len())).size(15.0).color(t.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, icon::CHECK, "Apply", t.accent, Color32::WHITE) {
                    self.apply();
                }
                if button(ui, icon::ARROW_COUNTER_CLOCKWISE, "Undo last", t.raised, t.text) {
                    self.act(Act::Undo);
                }
            });
        });
        let all = self.queue.list();
        let mut chosen = None;
        for s in &all[all.len().saturating_sub(4)..] {
            chosen = chosen.or(menu(&ui.add(egui::Label::new(RichText::new(s).color(t.muted)).sense(Sense::click())), &WAITING));
        }
        if let Some(act) = chosen {
            self.act(act);
        }
    }

    fn dialog(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.ask.take() else { return };
        if let Some((n, r)) = &ask.browsing && let Ok(found) = r.try_recv() {
            if let (Some(p), Some(Field::File(_, path, _))) = (found, ask.fields.get_mut(*n)) {
                *path = p;
            }
            ask.browsing = None;
        }
        let (mut go, mut close) = (false, false);
        let fresh = std::mem::take(&mut ask.fresh);
        let shown = egui::Modal::new(egui::Id::unique(("ask", &ask.title, &ask.note))).frame(egui::Frame::window(&ctx.global_style()).inner_margin(20)).show(ctx, |ui| {
            let t = theme(ui);
            ui.set_width(440.0);
            ui.label(RichText::new(&ask.title).size(19.0).color(t.text));
            ui.add_space(4.0);
            // What a checker prints can be long.
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| ui.label(RichText::new(&ask.note).color(t.muted)));
            ui.add_space(10.0);
            for (n, f) in ask.fields.iter_mut().enumerate() {
                match f {
                    Field::Check(label, on) => {
                        ui.checkbox(on, *label);
                    }
                    Field::Text(label, value) => {
                        let l = ui.label(*label);
                        let r = ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY).margin(vec2(8.0, 7.0))).labelled_by(l.id);
                        if fresh && n == 0 {
                            r.request_focus();
                        }
                    }
                    Field::Choice(label, all, i) => {
                        let l = ui.label(*label);
                        egui::ComboBox::from_id_salt(n).width(ui.available_width()).selected_text(all.get(*i).cloned().unwrap_or_default())
                            .show_ui(ui, |ui| all.iter().enumerate().for_each(|(k, v)| { ui.selectable_value(i, k, v); })).response.labelled_by(l.id);
                    }
                    Field::File(label, value, kind) => {
                        let l = ui.label(*label);
                        ui.horizontal(|ui| {
                            let r = ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width() - 110.0).margin(vec2(8.0, 7.0))).labelled_by(l.id);
                            if fresh && n == 0 {
                                r.request_focus();
                            }
                            if ui.add_enabled(ask.browsing.is_none(), egui::Button::new(format!("{}  Browse", icon::FOLDER_OPEN)).min_size(vec2(0.0, 32.0))).clicked() {
                                let (send, receive) = channel();
                                let (kind, start, ctx) = (*kind, value.clone(), ui.ctx().clone());
                                thread::spawn(move || {
                                    let _ = send.send(browse(kind, &start));
                                    ctx.request_repaint();
                                });
                                ask.browsing = Some((n, receive));
                            }
                        });
                    }
                }
                ui.add_space(6.0);
            }
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((label, _)) = &ask.ok {
                    go = button(ui, icon::CHECK, label, if ask.danger { rgb(0xB3261E) } else { t.accent }, Color32::WHITE);
                }
                let r = ui.add(egui::Button::new(RichText::new(if ask.ok.is_some() { "Cancel" } else { "OK" }).color(t.text)).min_size(vec2(84.0, 34.0)));
                if fresh && ask.fields.is_empty() {
                    r.request_focus();
                }
                close = r.clicked();
            });
            // Enter in a field goes ahead, but never with something that destroys data.
            go |= !ask.danger && !ask.fields.is_empty() && ui.memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(Key::Enter));
        });
        if go {
            let values = ask.fields.into_iter().map(|f| match f { Field::Text(_, v) | Field::File(_, v, _) => v, Field::Choice(_, all, i) => all.get(i).cloned().unwrap_or_default(), Field::Check(_, on) => if on { "1".into() } else { String::new() } }).collect();
            if let Some((_, then)) = ask.ok {
                then(self, values);
            }
        } else if !close && !(shown.should_close() && ask.fields.is_empty()) && !ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.ask = Some(ask);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if let Some(j) = &self.job {
            if let Ok((result, disks)) = j.done.try_recv() {
                self.finished(result, disks);
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        }
        let t = theme(ui);
        let frame = |fill, x, y| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(x, y));
        // Changing disks in the middle of a job is not possible, so nothing invites it.
        let free = self.job.is_none();
        egui::Panel::left("side").exact_size(184.0).resizable(false).frame(frame(t.panel, 12, 16)).show(ui, |ui| ui.add_enabled_ui(free, |ui| self.side(ui)));
        egui::Panel::bottom("status").show_separator_line(false).frame(frame(t.back, 24, 6)).show(ui, |ui| self.footer(ui));
        if self.page == 0 && !self.queue.steps.is_empty() {
            egui::Panel::bottom("waiting").frame(frame(t.back, 24, 10)).show(ui, |ui| ui.add_enabled_ui(free, |ui| self.pending(ui)));
        }
        egui::CentralPanel::default().frame(frame(t.back, 24, 16)).show(ui, |ui| {
            ui.add_enabled_ui(free, |ui| {
                self.head(ui);
                if self.page == 0 { egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.disks_page(ui)); } else { self.tools_page(ui) }
            });
        });
        let ctx = ui.ctx().clone();
        self.dialog(&ctx);
    }
}

fn look(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
    for (which, t) in [(egui::Theme::Light, &LIGHT), (egui::Theme::Dark, &DARK)] {
        ctx.style_mut_of(which, |s| {
            for f in s.text_styles.values_mut() {
                f.size = f.size.max(14.0);
            }
            s.spacing.button_padding = vec2(12.0, 6.0);
            s.spacing.item_spacing = vec2(8.0, 6.0);
            s.spacing.interact_size.y = 32.0;
            let v = &mut s.visuals;
            v.panel_fill = t.back;
            v.window_fill = t.panel;
            v.window_stroke = Stroke::new(1.0, t.line);
            v.window_corner_radius = 10.into();
            v.extreme_bg_color = t.back;
            v.selection.bg_fill = t.accent.gamma_multiply(0.35);
            v.selection.stroke = Stroke::new(2.0, t.accent_ink);
            for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.corner_radius = 6.into();
                w.fg_stroke = Stroke::new(1.0, t.text);
                w.bg_stroke = Stroke::new(1.0, t.line);
                w.weak_bg_fill = t.raised;
                w.bg_fill = t.raised;
                w.expansion = 0.0;
            }
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, t.muted);
            v.widgets.active.bg_stroke = Stroke::new(2.0, t.accent_ink);
        });
    }
}

pub fn run() {
    let elevated = disk::elevate();
    if elevated == Ok(true) {
        return;
    }
    let mut window = egui::ViewportBuilder::default().with_title("RustyDisk").with_app_id("rustydisk").with_inner_size([1080.0, 680.0]).with_min_inner_size([760.0, 480.0]);
    if let Ok(i) = eframe::icon_data::from_png_bytes(include_bytes!("../docs/images/icon.png")) {
        window = window.with_icon(i);
    }
    let options = eframe::NativeOptions { viewport: window, centered: true, ..Default::default() };
    let result = eframe::run_native("RustyDisk", options, Box::new(|cc| {
        look(&cc.egui_ctx);
        // Lets a debug build show the dark theme without changing the system's settings.
        let dark = cfg!(debug_assertions) && std::env::var_os("RUSTYDISK_DARK").is_some();
        cc.egui_ctx.options_mut(|o| {
            o.fallback_theme = egui::Theme::Light;
            if dark {
                o.theme_preference = egui::ThemePreference::Dark;
            }
        });
        let mut app = App { ctx: cc.egui_ctx.clone(), page: 0, disks: vec![], queue: Queue::default(), pick: None, rows: vec![], status: String::new(), job: None, ask: None };
        match elevated {
            Err(e) => app.message("RustyDisk needs administrator rights", e),
            Ok(_) => app.refresh(),
        }
        Ok(Box::new(app))
    }));
    if let Err(e) = result {
        eprintln!("RustyDisk could not open its window: {e}");
        std::process::exit(1);
    }
}
