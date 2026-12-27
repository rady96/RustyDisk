//! The window on Linux and macOS. The whole page is drawn again from `App` whenever something changes.
use eframe::egui::{self, Align2, Color32, FontId, Key, Rect, RichText, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use egui_phosphor::regular as icon;
use rustydisk::{
    COFFEE, SOURCE,
    charts::{self, Charts, Gauge, drives, found, share},
    copy,
    design::{self, Align, Body, Button, Corner, Design, DiskRow, Disks, Font, Look, Mode, Options, Palette, PartRow, Pen, Settings, State, Tools},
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
const PAGES: [(&str, &str); 6] = [("Disks", icon::HARD_DRIVE), ("Health", icon::HEARTBEAT), ("Recover", icon::CLOCK_COUNTER_CLOCKWISE), ("Clean up", icon::BROOM), ("Boot", icon::POWER), ("Settings", icon::GEAR)];

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// The colours in use, kept where every part of the window can reach them.
fn theme(ui: &Ui) -> Palette {
    ui.data(|d| d.get_temp(egui::Id::NULL)).unwrap_or(design::palette(Design::Rusty, false))
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Disk(u32),
    Part(u32, u64),
    Gap(u32, Span),
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Page(usize), Set(Settings), Source, Coffee, Select(Pick), Scroll(i32), Waiting, Cancel,
    New, Resize, Extend, Format, Check, Active, Delete, Wipe, SetUp, FormatDisk, Erase, Clone, Backup, Restore, Iso,
    Refresh, Apply, Undo, UndoAll, Open, ShowFile, Copy,
    Speed, Surface, Lost, Undelete, BringBack, SaveFiles,
    Space, Large, Duplicates, Junk, Trash, Shred, MoveFolder,
    MakeUsb, GetIso, Sums, Prove, SelectAll,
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
    /// How large it is, if that is worth a bar.
    bytes: u64,
}

fn row(text: String, data: Data, bytes: u64) -> Row {
    Row { text, data, on: false, bytes }
}

/// What was found, followed by how full every drive is.
fn with_drives(first: Gauge, disks: &[Disk]) -> Charts {
    Charts { gauges: [vec![first], drives(disks, part_name)].concat(), graph: None }
}

/// What a background job hands back.
enum Out {
    Nothing,
    Text(String),
    Rows(String, Vec<Row>, Charts),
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
    settings: Settings,
    page: usize,
    scroll: usize,
    disks: Vec<Disk>,
    queue: Queue,
    pick: Option<Pick>,
    rows: Vec<Row>,
    charts: Charts,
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

/// Where this person's settings are.
fn settings_file() -> PathBuf {
    home().join(if cfg!(target_os = "macos") { "Library/Application Support/RustyDisk/settings" } else { ".config/rustydisk/settings" })
}

/// Reads or writes as the person using the app, so a planted link cannot trick root into touching another file.
fn as_person<T: Send + 'static>(work: impl FnOnce(PathBuf) -> std::io::Result<T> + Send + 'static) -> Res<T> {
    let path = settings_file();
    thread::spawn(move || disk::as_user().and_then(|_| work(path).map_err(|e| e.to_string()))).join().unwrap_or_else(|_| Err("It stopped halfway.".into()))
}

fn load_settings() -> Settings {
    Settings::read(&as_person(std::fs::read_to_string).unwrap_or_default())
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
                self.rows = t.lines().map(|l| row(l.into(), Data::None, 0)).collect();
                self.charts = Charts::default();
            }
            Ok(Out::Rows(status, rows, charts)) => (self.status, self.rows, self.charts) = (status, rows, charts),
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
            (Act::Page(p), _) => self.go(p),
            (Act::Select(p), _) => self.pick = if self.pick == Some(p) { None } else { Some(p) },
            (Act::Scroll(by), _) => self.scroll = self.scroll.saturating_add_signed(by as isize).min(self.disks.len().saturating_sub(1)),
            (Act::Coffee, _) => self.open(COFFEE),
            (Act::Source, _) => self.open(SOURCE),
            (Act::Cancel, _) => if let Some(j) = &self.job {
                j.meter.cancel.store(true, Relaxed);
            },
            (Act::SelectAll, _) => {
                let all = self.rows.iter().all(|r| r.on);
                self.rows.iter_mut().for_each(|r| r.on = !all);
            }
            (Act::Set(s), _) => {
                self.settings = s;
                let saved = as_person(move |path| std::fs::create_dir_all(path.parent().unwrap_or(&path)).and_then(|_| std::fs::write(&path, s.write())));
                self.status = saved.err().map(|e| format!("This choice lasts until you close RustyDisk, because it could not be saved: {e}")).unwrap_or_default();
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
                a.start("Testing speed", false, move |_| copy::speed_test(&d).map(|(s, r, over_time)| Out::Rows(format!("Speed of {}, {}.", name(d.index), d.model), vec![], charts::speeds(s, r, over_time))));
            }),
            (Act::Surface, _) => self.pick_disk("Surface test", "Reads the whole disk to find bad spots. It never writes.", |_| true, |a, d| {
                a.start("Testing the surface", false, move |m| copy::surface_test(&d, &mut |d, t| m.tick(d, t)).map(|(bad, speeds)| {
                    let status = if bad.is_empty() { "No bad spots found.".to_string() } else { format!("{} unreadable places. Back up this disk now.", bad.len()) };
                    Out::Rows(status, bad.iter().map(|b| row(format!("Unreadable near {}", human(b.start)), Data::None, 0)).collect(), charts::surface(speeds, bad.len()))
                }));
            }),

            (Act::Lost, _) => self.pick_disk("Find lost partitions", "Searches the unallocated space for NTFS, exFAT and FAT32.", |d| d.style != Style::Raw && !d.system, |a, d| {
                a.start("Searching", false, move |m| recover::lost_partitions(&d, &mut |d, t| m.tick(d, t)).map(|v| {
                    Out::Rows(format!("{} found.", v.len()), v.iter().map(|l| row(format!("{} partition, {}, at {} MB on {}", l.fs, human(l.span.len), l.span.start / MIB, name(d.index)), Data::Lost(d.index, l.span), l.span.len)).collect(), Charts::default())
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
                        Out::Rows(format!("{} deleted files found. Some may be damaged.", v.len()), v.into_iter().map(|f| row(format!("{}  ({})", f.name, human(f.size)), Data::Deleted(d.index, span, f.clone()), f.size)).collect(), Charts::default())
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
                            Act::Space => files::space_map(&s, &root).into_iter().map(|(p, n)| row(line(&p, n), Data::None, n)).collect(),
                            Act::Large => files::largest(&s, 200).into_iter().map(|(p, n)| row(line(&p, n), Data::File(p), n)).collect(),
                            // The first of each group stays off the list, so one copy is always kept.
                            _ => files::duplicates(&s, going).into_iter().flat_map(|g| {
                                let first = g[0].display().to_string();
                                let size = std::fs::metadata(&g[0]).map_or(0, |m| m.len());
                                g.into_iter().skip(1).map(move |p| row(format!("{}   is the same as   {first}", p.display()), Data::File(p), size)).collect::<Vec<_>>()
                            }).collect(),
                        };
                        let skipped = if s.skipped > 0 { format!(" {} folders could not be opened.", s.skipped) } else { String::new() };
                        let title = match what { Act::Space => "This folder", Act::Large => "The largest files", _ => "Extra copies" };
                        let gauge = found(title, rows.iter().map(|r| r.bytes).sum(), &disks);
                        Ok(Out::Rows(format!("{} files looked at.{skipped}", s.files.len()), rows, with_drives(gauge, &disks)))
                    });
                });
            }
            (Act::Junk, _) => self.start("Looking for junk", true, move |m| {
                let v = files::junk(&mut |n| m.tick(n as u64, 0));
                if m.cancel.load(Relaxed) {
                    return Err("Cancelled.".into());
                }
                let total = v.iter().map(|f| f.1).sum();
                Ok(Out::Rows(format!("{} temporary files, {}.", v.len(), human(total)), v.into_iter().map(|(p, n)| row(format!("{:>10}   {}", human(n), p.display()), Data::File(p), n)).collect(), with_drives(found("Junk", total, &disks), &disks)))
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
        self.charts = Charts::default();
        self.status.clear();
    }
}

fn button(ui: &mut Ui, glyph: &str, text: &str, fill: u32, ink: u32) -> bool {
    ui.add(egui::Button::new(RichText::new(format!("{glyph}  {text}")).color(rgb(ink))).fill(rgb(fill)).min_size(vec2(0.0, 34.0))).clicked()
}

/// Draws the designs with egui.
struct EguiPen {
    painter: egui::Painter,
    theme: Palette,
    mono: bool,
    head: f32,
}

impl EguiPen {
    fn area(r: design::Rect) -> Rect {
        Rect::from_min_size(pos2(r[0], r[1]), vec2(r[2], r[3]))
    }

    fn font(&self, font: Font) -> FontId {
        let size = match font { Font::Small => 12.0, Font::Text | Font::Strong => 14.0, Font::Title => 16.0, Font::Head => self.head };
        if self.mono { FontId::monospace(size - 1.0) } else { FontId::proportional(size) }
    }
}

impl Pen for EguiPen {
    fn shape(&mut self, r: design::Rect, corner: Corner, fill: Option<u32>, line: Option<(u32, f32, bool)>) {
        let area = Self::area(r);
        let fill = fill.map_or(Color32::TRANSPARENT, rgb);
        let stroke = line.map_or(Stroke::NONE, |l| Stroke::new(l.1, rgb(l.0)));
        let inner = area.shrink(stroke.width / 2.0);
        match corner {
            Corner::Round(radius) if line.is_none_or(|l| !l.2) => {
                self.painter.rect(area, radius.min(area.height() / 2.0).min(area.width() / 2.0), fill, stroke, StrokeKind::Inside);
            }
            Corner::Round(radius) => {
                self.painter.rect_filled(area, radius, fill);
                let c = [inner.left_top(), inner.right_top(), inner.right_bottom(), inner.left_bottom(), inner.left_top()];
                self.painter.extend(egui::Shape::dashed_line(&c, stroke, 4.0, 3.0));
            }
            Corner::Cut(size) => {
                let c = size.min(area.width() / 2.0).min(area.height() / 2.0);
                let points = vec![inner.left_top(), inner.right_top() - vec2(c, 0.0), inner.right_top() + vec2(0.0, c), inner.right_bottom(), inner.left_bottom() + vec2(c, 0.0), inner.left_bottom() - vec2(0.0, c)];
                if line.is_some_and(|l| l.2) {
                    self.painter.add(egui::Shape::convex_polygon(points.clone(), fill, Stroke::NONE));
                    self.painter.extend(egui::Shape::dashed_line(&[points.clone(), vec![points[0]]].concat(), stroke, 4.0, 3.0));
                } else {
                    self.painter.add(egui::Shape::convex_polygon(points, fill, stroke));
                }
            }
        }
    }

    fn stroke(&mut self, a: [f32; 2], b: [f32; 2], color: u32, width: f32) {
        self.painter.line_segment([pos2(a[0], a[1]), pos2(b[0], b[1])], Stroke::new(width, rgb(color)));
    }

    fn arc(&mut self, c: [f32; 2], radius: f32, width: f32, share: f32, round: bool, color: u32) {
        let at = |share: f32| pos2(c[0], c[1]) + radius * vec2((share * std::f32::consts::TAU).sin(), -(share * std::f32::consts::TAU).cos());
        let steps = (share * 72.0).ceil() as usize;
        if steps == 0 {
            return;
        }
        let line = (0..=steps).map(|n| at(share * n as f32 / steps as f32)).collect();
        self.painter.add(egui::Shape::line(line, Stroke::new(width, rgb(color))));
        if round {
            for s in [0.0, share] {
                self.painter.circle_filled(at(s), width / 2.0, rgb(color));
            }
        }
    }

    fn text(&mut self, r: design::Rect, text: &str, font: Font, color: u32, align: Align) {
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), self.font(font), rgb(color));
        job.wrap = egui::text::TextWrapping::truncate_at_width(r[2]);
        let galley = self.painter.layout_job(job);
        let left = match align { Align::Left => 0.0, Align::Center => (r[2] - galley.size().x) / 2.0, Align::Right => r[2] - galley.size().x };
        let at = pos2(r[0] + left, r[1] + (r[3] - galley.size().y) / 2.0);
        // The font has only one weight, so a second copy right beside it makes the words bolder.
        if matches!(font, Font::Strong | Font::Title | Font::Head) {
            self.painter.galley(at + vec2(0.4, 0.0), galley.clone(), rgb(color));
        }
        self.painter.galley(at, galley, rgb(color));
    }

    fn icon(&mut self, r: design::Rect, icon: char, big: bool, color: u32) {
        self.painter.text(Self::area(r).center(), Align2::CENTER_CENTER, icon, FontId::proportional(if big { 23.0 } else { 17.0 }), rgb(color));
    }

    fn glass(&mut self, r: design::Rect, hot: bool, pressed: bool) {
        let ctx = self.painter.ctx().clone();
        let scale = ctx.pixels_per_point();
        let size = [(r[2] * scale).round() as usize, (r[3] * scale).round() as usize];
        // Drawn once for each look, then kept.
        let id = egui::Id::unique(("glass", size, self.theme.dark, hot, pressed));
        let kept = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id));
        let picture = kept.unwrap_or_else(|| {
            let pixels = glass::pill(size[0], size[1], scale, self.theme.dark, hot, pressed).iter().map(|c| Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])).collect();
            let h = ctx.load_texture("glass", egui::ColorImage::new(size, pixels), egui::TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(id, h.clone()));
            h
        });
        self.painter.image(picture.id(), Self::area(r), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }

    fn width(&mut self, text: &str, font: Font) -> f32 {
        self.painter.layout_no_wrap(text.into(), self.font(font), Color32::WHITE).size().x + 1.0
    }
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

fn choice(c: &Choice) -> Button<Act> {
    (c.0, glyph(c.1), c.2, dangerous(c.2))
}

/// The icon font gives each icon as a short text.
fn glyph(icon: &str) -> char {
    icon.chars().next().unwrap_or_default()
}

fn dangerous(act: Act) -> bool {
    matches!(act, Act::Erase | Act::Wipe | Act::Delete | Act::FormatDisk | Act::Shred)
}

/// A right-click menu on `r`. Returns what was picked.
fn menu(r: &egui::Response, items: &[Choice]) -> Option<Act> {
    let mut picked = None;
    if !items.is_empty() {
        r.context_menu(|ui| {
            let t = theme(ui);
            for (label, glyph, act) in items {
                let ink = if dangerous(*act) { t.danger } else { t.text };
                if ui.add(egui::Button::new(RichText::new(format!("{glyph}  {label}")).color(rgb(ink))).min_size(vec2(180.0, 30.0))).clicked() {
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

    /// What is on the page now. The design decides where it goes and how it looks.
    fn view(&self, disks: &[Disk]) -> design::Page<Act> {
        let busy = self.job.is_some();
        let (done, total, can_cancel) = self.job.as_ref().map_or((0, 0, false), |j| (j.meter.done.load(Relaxed), j.meter.total.load(Relaxed), j.meter.can_cancel.load(Relaxed)));
        let percent = (total > 0).then(|| (done as u128 * 100 / total as u128).min(100) as u8);
        let body = match self.page {
            0 => Body::Disks(self.disks_body(disks)),
            5 => Body::Options(Options {
                now: self.settings, change: Act::Set, links: vec![choice(&("Open RustyDisk on GitHub", icon::GLOBE, Act::Source))], about: concat!("RustyDisk ", env!("CARGO_PKG_VERSION"), ". Free and open source.").into(),
            }),
            n => {
                let (note, all) = tools(n);
                // What can be done with the results shows up along with them.
                let has = |f: fn(&Data) -> bool| self.rows.iter().any(|r| f(&r.data));
                let mut chosen = vec![];
                if has(|d| matches!(d, Data::Lost(..))) {
                    chosen.push(("Bring back selected partition", icon::ARROW_COUNTER_CLOCKWISE, Act::BringBack));
                } else if has(|d| matches!(d, Data::Deleted(..))) {
                    chosen.push(("Save selected files", icon::FLOPPY_DISK, Act::SaveFiles));
                } else if has(|d| matches!(d, Data::File(_))) {
                    chosen.push(("Move selected to Trash", icon::TRASH, Act::Trash));
                }
                if chosen.first().is_some_and(|c| c.2 != Act::BringBack) {
                    chosen.push((if self.rows.iter().all(|r| r.on) { "Select none" } else { "Select all" }, icon::CHECK, Act::SelectAll));
                }
                Body::Tools(Tools { note, tools: all.iter().map(|t| (t.0, t.1, glyph(t.2), t.3)).collect(), chosen: chosen.iter().map(choice).collect(), results: !self.rows.is_empty(),
                    // Until something was looked up, how full every drive is.
                    charts: if matches!(n, 1 | 3) && self.charts == Charts::default() && self.rows.is_empty() { Charts { gauges: drives(&self.disks, part_name), graph: None } } else { self.charts.clone() },
                })
            }
        };
        design::Page {
            tabs: PAGES.iter().enumerate().map(|(i, p)| (p.0, glyph(p.1), Act::Page(i))).collect(), tab: self.page, tabs_on: !busy,
            coffee: Some(choice(&("Buy me a coffee", icon::COFFEE, Act::Coffee))), refresh: choice(&("Refresh", icon::ARROWS_CLOCKWISE, Act::Refresh)), body,
            status: match (&self.job, percent) { (Some(j), Some(p)) => format!("{}: {p}%", j.name), (Some(j), None) if done > 0 => format!("{}: {done} checked so far", j.name), (Some(j), None) => format!("{}…", j.name), _ => self.status.clone() },
            status_icon: if busy { glyph(icon::GEAR) } else if self.status.is_empty() { '\0' } else { glyph(icon::INFO) },
            busy, done: percent, moving: (self.ctx.input(|i| i.time) / 1.8 * 100.0 % 100.0) as u8, cancel: can_cancel.then(|| choice(&("Cancel", icon::X, Act::Cancel))),
        }
    }

    fn disks_body(&self, disks: &[Disk]) -> Disks<Act> {
        let rows = disks.iter().map(|d| {
            // Partitions and free space, in disk order. A lone 1 MB remainder is only alignment slack.
            let mut items: Vec<(Span, bool)> = d.parts.iter().map(|p| (p.span, true)).collect();
            if !(d.style == Style::Raw && !d.parts.is_empty()) {
                items.extend(gaps(d.usable, &d.spans()).into_iter().filter(|g| g.len > MIB).map(|g| (g, false)));
            }
            items.sort_by_key(|i| i.0.start);
            let style = match d.style { Style::Gpt => "GPT", Style::Mbr => "MBR", Style::Raw if d.parts.is_empty() => "Not set up", Style::Raw => "No partition table" };
            DiskRow {
                name: name(d.index), model: d.model.clone(), info: format!("{}  {style}", human(d.size)), icon: glyph(icon::HARD_DRIVE), selected: self.pick == Some(Pick::Disk(d.index)), act: Act::Select(Pick::Disk(d.index)),
                parts: items.into_iter().map(|(span, real)| {
                    let pick = if real { Pick::Part(d.index, span.start) } else { Pick::Gap(d.index, span) };
                    let vol = d.parts.iter().find(|p| real && p.span.start == span.start).and_then(|p| p.vol.as_ref());
                    let sized = vol.filter(|v| v.total > 0);
                    PartRow {
                        title: if real { part_name(d, span.start) } else { "Unallocated".into() }, fs: vol.map(|v| v.fs.clone()).unwrap_or_default(), len: span.len, size: human(span.len),
                        free: sized.map(|v| format!("{} free", human(v.free))).unwrap_or_default(), full: sized.map_or(0, |v| (v.total.saturating_sub(v.free) * 100 / v.total) as u8),
                        empty: !real, selected: self.pick == Some(pick), act: Act::Select(pick),
                    }
                }).collect(),
            }
        }).collect();
        let (mut picked, actions) = actions_for(self.pick, disks);
        if disks.is_empty() && self.job.is_none() {
            picked = "No disks were found".into();
        }
        Disks {
            rows, scroll: self.scroll, earlier: choice(&("Earlier disks", icon::CARET_UP, Act::Scroll(-1))), later: choice(&("More disks", icon::CARET_DOWN, Act::Scroll(1))), picked, actions: actions.iter().map(choice).collect(),
            waiting: if self.queue.steps.is_empty() { vec![] } else { self.queue.list() }, wait: Act::Waiting, undo: choice(&WAITING[1]), apply: choice(&WAITING[0]),
        }
    }

    /// Draws the page, and does what was clicked.
    fn show(&mut self, ui: &mut Ui) {
        let (t, now) = (theme(ui), self.settings.design);
        let disks = self.queue.result(&self.disks);
        let page = self.view(&disks);
        let room = ui.max_rect();
        let mut pen = EguiPen { painter: ui.painter().clone(), theme: t, mono: now == Design::Hacker, head: match now { Design::Apple => 26.0, Design::Simple => 32.0, Design::Hacker => 28.0, _ => 22.0 } };
        let v = design::arrange(now, &page, room.width(), room.height(), &mut pen);
        design::paint_back(&mut pen, &t, &v.back, [0.0, 0.0, room.width(), room.height()]);
        let mut clicked = None;
        // The empty space, below everything else. The keyboard skips it.
        let rest = ui.interact(room, egui::Id::unique("rest"), Sense::CLICK);
        if self.job.is_none() {
            let mut items = vec![("Refresh", icon::ARROWS_CLOCKWISE, Act::Refresh)];
            if self.page == 0 && !self.queue.steps.is_empty() {
                items.extend(WAITING);
            }
            clicked = menu(&rest, &items);
        }
        for i in &v.items {
            let area = EguiPen::area(i.at);
            let spoken = i.text.replace('\n', ", ");
            let Some(act) = i.act else {
                if !i.text.is_empty() {
                    ui.allocate_rect(area, Sense::hover()).widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Label, true, &spoken));
                }
                design::paint(&mut pen, now, &t, i.face, &i.text, State::default(), i.at);
                continue;
            };
            if i.face.look.is_label() {
                // The list of waiting changes, which only has a menu.
                let r = ui.allocate_rect(area, Sense::CLICK);
                r.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Label, true, &spoken));
                design::paint(&mut pen, now, &t, i.face, &i.text, State::default(), i.at);
                clicked = clicked.or(if self.job.is_none() { menu(&r, &WAITING) } else { None });
                continue;
            }
            let r = ui.add_enabled_ui(i.on, |ui| ui.allocate_rect(area, Sense::click())).inner;
            r.widget_info(|| WidgetInfo::selected(egui::accesskit::Role::Button, i.on, i.face.selected, &spoken));
            let state = State { hot: r.hovered(), pressed: r.is_pointer_button_down_on(), focus: r.has_focus(), off: !i.on };
            design::paint(&mut pen, now, &t, i.face, &i.text, state, i.at);
            let r = if matches!(i.face.look, Look::Part | Look::Slice | Look::Row | Look::Tool) { r.on_hover_text(&i.text) } else { r };
            if r.clicked() {
                clicked = Some(act);
            }
            if let Act::Select(pick) = act && self.job.is_none() {
                self.pick_menu(&r, pick, &disks);
            }
        }
        if let Some(r) = v.results {
            ui.scope_builder(egui::UiBuilder::new().max_rect(EguiPen::area(r)), |ui| self.results(ui));
        }
        if let Some(act) = clicked {
            self.act(act);
        }
    }

    fn results(&mut self, ui: &mut Ui) {
        let t = theme(ui);
        let mut chosen = None;
        let most = self.rows.iter().map(|r| r.bytes).max().unwrap_or(0);
        egui::Frame::new().fill(rgb(t.panel)).stroke(Stroke::new(1.0, rgb(t.line))).corner_radius(if matches!(self.settings.design, Design::Simple | Design::Hacker) { 0 } else { 8 }).inner_margin(8).show(ui, |ui| {
            egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, 22.0, self.rows.len(), |ui, range| {
                for n in range {
                    let r = &mut self.rows[n];
                    let text = RichText::new(&r.text).color(rgb(t.text));
                    let bar = |ui: &mut Ui| if most > 0 {
                        let area = ui.allocate_exact_size(vec2(90.0, 8.0), Sense::hover()).0;
                        ui.painter().rect_filled(area, 3.0, rgb(t.line));
                        ui.painter().rect_filled(Rect::from_min_size(area.min, vec2(share(r.bytes, most) as f32 * 0.9, 8.0)), 3.0, rgb(t.used));
                    };
                    let (line, items) = ui.horizontal(|ui| -> (_, &[Choice]) { bar(ui); match r.data {
                        Data::None => (ui.label(text), &[("Copy text", icon::COPY, Act::Copy)]),
                        Data::File(_) => (ui.checkbox(&mut r.on, text), &[("Show in folder", icon::FOLDER_OPEN, Act::ShowFile), ("Copy text", icon::COPY, Act::Copy), ("Move selected to Trash", icon::TRASH, Act::Trash)]),
                        Data::Deleted(..) => (ui.checkbox(&mut r.on, text), &[("Save selected files", icon::FLOPPY_DISK, Act::SaveFiles), ("Copy text", icon::COPY, Act::Copy)]),
                        Data::Lost(..) => (ui.checkbox(&mut r.on, text), &[("Bring back selected partition", icon::ARROW_COUNTER_CLOCKWISE, Act::BringBack)]),
                    } }).inner;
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
            ui.label(RichText::new(&ask.title).size(19.0).color(rgb(t.text)));
            ui.add_space(4.0);
            // What a checker prints can be long.
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| ui.label(RichText::new(&ask.note).color(rgb(t.muted))));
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
                    go = button(ui, icon::CHECK, label, if ask.danger { t.danger } else { t.accent }, if ask.danger { t.back } else { t.on_accent });
                }
                let r = ui.add(egui::Button::new(RichText::new(if ask.ok.is_some() { "Cancel" } else { "OK" }).color(rgb(t.text))).min_size(vec2(84.0, 34.0)));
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

impl App {
    /// Colours, shapes and sizes for the parts egui draws by itself, whenever they have to change.
    fn style(&mut self, ctx: &egui::Context) {
        let s = self.settings;
        let dark = match s.mode { Mode::System => ctx.system_theme() == Some(egui::Theme::Dark), m => m == Mode::Dark };
        // The layouts need this much room, so a small window limits how large everything can get.
        let window = ctx.content_rect().size() * ctx.zoom_factor();
        ctx.set_zoom_factor((s.size as f32 / 100.0).min((window.x / 880.0).min(window.y / 560.0)).max(0.8));
        let id = egui::Id::NULL.with("style");
        if ctx.data(|d| d.get_temp(id)) == Some((s, dark)) {
            return;
        }
        let t = design::palette(s.design, dark);
        ctx.data_mut(|d| {
            d.insert_temp(id, (s, dark));
            d.insert_temp(egui::Id::NULL, t);
        });
        ctx.set_theme(if t.dark { egui::Theme::Dark } else { egui::Theme::Light });
        let round = match s.design { Design::Simple | Design::Hacker => 0, Design::Windows => 4, Design::Rusty => 6, Design::Apple => 10 };
        ctx.all_styles_mut(|style| {
            let family = if s.design == Design::Hacker { egui::FontFamily::Monospace } else { egui::FontFamily::Proportional };
            for (kind, f) in style.text_styles.iter_mut() {
                f.size = 14.0;
                if *kind != egui::TextStyle::Monospace {
                    f.family = family.clone();
                }
            }
            style.spacing.button_padding = vec2(12.0, 6.0);
            style.spacing.item_spacing = vec2(8.0, 6.0);
            style.spacing.interact_size.y = 32.0;
            let v = &mut style.visuals;
            v.panel_fill = rgb(t.back);
            v.window_fill = rgb(t.panel);
            v.window_stroke = Stroke::new(1.0, rgb(t.line));
            v.window_corner_radius = (round * 2).into();
            v.menu_corner_radius = round.into();
            v.extreme_bg_color = rgb(t.back);
            v.selection.bg_fill = rgb(t.accent).gamma_multiply(0.35);
            v.selection.stroke = Stroke::new(2.0, rgb(t.accent_ink));
            for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.corner_radius = round.into();
                w.fg_stroke = Stroke::new(1.0, rgb(t.text));
                w.bg_stroke = Stroke::new(1.0, rgb(t.line));
                w.weak_bg_fill = rgb(t.raised);
                w.bg_fill = rgb(t.raised);
                w.expansion = 0.0;
            }
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, rgb(t.muted));
            v.widgets.active.bg_stroke = Stroke::new(2.0, rgb(t.accent_ink));
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if let Some(j) = &self.job {
            if let Ok((result, disks)) = j.done.try_recv() {
                self.finished(result, disks);
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(40));
            }
        }
        self.style(ui.ctx());
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| self.show(ui));
        let ctx = ui.ctx().clone();
        self.dialog(&ctx);
    }
}

pub fn run() {
    let elevated = disk::elevate();
    if elevated == Ok(true) {
        return;
    }
    let mut window = egui::ViewportBuilder::default().with_title("RustyDisk").with_app_id("rustydisk").with_inner_size([1080.0, 680.0]).with_min_inner_size([880.0, 560.0]);
    if let Ok(i) = eframe::icon_data::from_png_bytes(include_bytes!("../docs/images/icon.png")) {
        window = window.with_icon(i);
    }
    let options = eframe::NativeOptions { viewport: window, centered: true, ..Default::default() };
    let result = eframe::run_native("RustyDisk", options, Box::new(|cc| {
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        // The same for icons between wide letters.
        if let Some(icons) = fonts.families[&egui::FontFamily::Proportional].get(1).cloned() {
            fonts.families.entry(egui::FontFamily::Monospace).or_default().push(icons);
        }
        cc.egui_ctx.set_fonts(fonts);
        let mut app = App { ctx: cc.egui_ctx.clone(), settings: Settings::forced().unwrap_or(load_settings()), page: 0, scroll: 0, disks: vec![], queue: Queue::default(), pick: None, rows: vec![], charts: Charts::default(), status: String::new(), job: None, ask: None };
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
