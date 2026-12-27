//! The main window. `view` describes every control for the current state; `render` makes the window match.
use crate::{
    dialog::{self, Field, ask, message},
    draw::{self, px},
};
use rustydisk::{
    charts::{self, Charts, Gauge, NO_SHARE, drives, found, health, share},
    COFFEE, SOURCE,
    copy,
    design::{self, Back, Body, Button, DiskRow, Disks, Item, Options, Page, PartRow, Settings, Tools},
    disk::{Disk, Style, snapshot, wide},
    files,
    layout::{MIB, Span, gaps, human},
    maker,
    apply::{guard, unfinished},
    ops::{Job, With, Op, Queue, Step},
    recover::{self, Deleted},
    rescue,
    tools, vdisk,
};
use std::{
    cell::RefCell,
    mem,
    path::{Path, PathBuf},
    ptr,
    sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering::Relaxed},
    thread,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Gdi::*, GdiPlus::{GdiplusStartup, GdiplusStartupInput}},
    System::{Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode}, LibraryLoader::GetModuleHandleW, Registry::*},
    UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::IsUserAnAdmin, WindowsAndMessaging::*},
};

const WM_JOB_DONE: u32 = WM_APP + 1;
const FIRST_ID: i32 = 1000;
const PAGES: [&str; 6] = ["Disks", "Health", "Recover", "Clean up", "Boot", "Settings"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pick {
    Disk(u32),
    Part(u32, u64),
    Gap(u32, Span),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Page(usize), Set(Settings), Source, Coffee, Refresh, Select(Pick), Scroll(i32), Undo, UndoAll, Waiting, Apply, Cancel,
    New, Resize, Extend, Split, Move, Format, Letter, Delete, Wipe, Active, Check, ToNtfs, Open,
    SetUp, FormatDisk, Erase, Clone, Backup, Restore, Iso, ToGpt, NewVirtual, Attach, Detach,
    Health, Speed, Surface, Optimize, Weekly, BitStatus, BitOn, BitOff,
    Lost, Undelete, BringBack, SaveFiles,
    Space, Large, Duplicates, Junk, Recycle, Shred, MoveFolder, OpenFile, ShowFile,
    RepairBoot, BootEntries, MakeRescue, MakeUsb, GetIso, Sums, Prove,
}

/// The icon for an action, from Windows' own icon font.
fn icon(act: Act) -> char {
    let code: u16 = match act {
        Act::Page(0) | Act::Select(Pick::Disk(_)) => 0xEDA2,
        Act::Page(1) | Act::Health => 0xE95E,
        Act::Page(2) => 0xE81C,
        Act::Page(3) | Act::Junk | Act::Format | Act::FormatDisk => 0xEA99,
        Act::Page(4) => 0xE7E8,
        Act::Page(_) => 0xE713,
        Act::Source => 0xE774,
        Act::Coffee => 0xEC32,
        Act::Refresh => 0xE72C,
        Act::Scroll(-1) => 0xE70E,
        Act::Scroll(_) => 0xE70D,
        Act::Undo | Act::UndoAll | Act::BringBack => 0xE7A7,
        Act::Apply => 0xE73E,
        Act::Cancel => 0xE711,
        Act::New | Act::NewVirtual | Act::SetUp => 0xE710,
        Act::Resize => 0xE740,
        Act::Extend => 0xE8AA,
        Act::Open | Act::ShowFile => 0xE8B7,
        Act::OpenFile => 0xE8A7,
        Act::Split | Act::Shred => 0xE8C6,
        Act::Move | Act::ToNtfs | Act::ToGpt => 0xE8AB,
        Act::Letter => 0xE8D2,
        Act::Delete | Act::Recycle => 0xE74D,
        Act::Wipe => 0xE894,
        Act::Active => 0xE7C1,
        Act::Check | Act::Surface => 0xE9D9,
        Act::Erase => 0xE75C,
        Act::Clone | Act::Duplicates => 0xE8C8,
        Act::Backup | Act::SaveFiles => 0xE74E,
        Act::Restore => 0xE777,
        Act::Iso => 0xE958,
        Act::Attach => 0xE8CE,
        Act::Detach => 0xE8CD,
        Act::Speed => 0xEC4A,
        Act::Optimize => 0xE945,
        Act::Weekly => 0xE787,
        Act::BitStatus => 0xEA18,
        Act::BitOn => 0xE72E,
        Act::BitOff => 0xE785,
        Act::Lost => 0xE721,
        Act::Undelete => 0xE8E5,
        Act::Space => 0xEB05,
        Act::Large => 0xE8CB,
        Act::MoveFolder => 0xE8DE,
        Act::RepairBoot => 0xE90F,
        Act::BootEntries => 0xE8FD,
        Act::MakeUsb => 0xE88E,
        Act::MakeRescue => 0xE95E,
        Act::GetIso => 0xE896,
        Act::Sums => 0xE8D7,
        Act::Prove => 0xE9D9,
        Act::Set(_) | Act::Waiting | Act::Select(_) => 0,
    };
    char::from_u32(code as u32).unwrap_or_default()
}

fn dangerous(act: Act) -> bool {
    matches!(act, Act::Erase | Act::Wipe | Act::Delete | Act::Shred | Act::FormatDisk)
}

fn button(name: &'static str, act: Act) -> Button<Act> {
    (name, icon(act), act, dangerous(act))
}

enum Data {
    None,
    File(PathBuf),
    Deleted(u32, Span, Deleted),
    Lost(u32, Span),
}
/// What it says, what it is, and how large, if that is worth a bar.
type Row = (String, Data, u64);

/// What a background job hands back.
enum Out {
    Nothing,
    Text(String),
    Rows(String, Vec<Row>, Charts),
    /// The steps that did not run, and whether to shut down.
    Applied(Queue, Result<(), String>, bool),
}

struct App {
    hwnd: HWND,
    list: HWND,
    controls: Vec<(HWND, bool)>,
    specs: Vec<Item<Act>>,
    page: usize,
    scroll: usize,
    disks: Vec<Disk>,
    queue: Queue,
    pick: Option<Pick>,
    rows: Vec<Row>,
    charts: Charts,
    status: String,
    job: Option<String>,
    /// The disks were read at least once.
    started: bool,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Set once a job reports progress. Windows' own tools never do, and cannot be stopped safely.
static CAN_CANCEL: AtomicBool = AtomicBool::new(false);

/// Keep what runs inside short: Windows must not be asked to do anything that calls back into the app.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with_borrow_mut(|a| f(a.as_mut().expect("the app is running")))
}

fn progress(done: u64, total: u64) -> bool {
    DONE.store(done, Relaxed);
    TOTAL.store(total, Relaxed);
    CAN_CANCEL.store(true, Relaxed);
    !CANCEL.load(Relaxed)
}

/// Runs work in the background, one job at a time.
fn start(name: &str, work: impl FnOnce() -> Result<Out, String> + Send + 'static) {
    if with(|a| a.job.is_some()) {
        return;
    }
    progress(0, 0);
    CANCEL.store(false, Relaxed);
    CAN_CANCEL.store(false, Relaxed);
    let hwnd = with(|a| {
        a.job = Some(name.into());
        a.hwnd
    });
    unsafe { SetTimer(hwnd, 1, 60, None) };
    render();
    thread::spawn(move || {
        // Reading a slow or broken disk can take long, so that never happens where clicks are handled.
        let result: Done = (work(), snapshot());
        let result = Box::into_raw(Box::new(result));
        unsafe { PostMessageW(WINDOW.load(Relaxed) as HWND, WM_JOB_DONE, 0, result as LPARAM) };
    });
}

type Done = (Result<Out, String>, std::io::Result<Vec<Disk>>);

fn text_job(name: &str, work: impl FnOnce() -> Result<String, String> + Send + 'static) {
    start(name, || work().map(Out::Text));
}

fn finished((result, disks): Done) {
    let (hwnd, first) = with(|a| {
        a.job = None;
        match disks {
            Ok(d) => a.disks = d,
            Err(e) => a.status = format!("Could not read the disks: {e}"),
        }
        (a.hwnd, !std::mem::replace(&mut a.started, true))
    });
    unsafe { KillTimer(hwnd, 1) };
    match result {
        Ok(Out::Nothing) => {
            show();
            if first && let Some(s) = unfinished(&with(|a| a.disks.clone())) {
                let note = "A partition was being moved when the PC stopped. It cannot be used\nuntil the move is finished. Nothing is lost.";
                if ask(hwnd, "Finish the interrupted move?", note, &[], "Finish", false).is_some() && queue(s.op, s.disk) {
                    apply(hwnd);
                }
            }
        }
        Ok(Out::Text(t)) => {
            let one_line = !t.contains('\n');
            with(|a| {
                a.status = if one_line { t.clone() } else { "Done.".into() };
                if a.page > 0 {
                    a.rows = t.lines().map(|l| (l.to_string(), Data::None, 0)).collect();
                    a.charts = Charts::default();
                }
            });
            show();
            if with(|a| a.page == 0) && !one_line {
                message(hwnd, &t, false);
            }
        }
        Ok(Out::Rows(status, rows, charts)) => {
            with(|a| (a.status, a.rows, a.charts) = (status, rows, charts));
            show();
        }
        Ok(Out::Applied(queue, result, off)) => {
            let notes = queue.notes.join("\n\n");
            with(|a| {
                a.queue = queue;
                a.pick = None;
                a.status = if result.is_ok() { "All changes were made.".into() } else { "Stopped. Finished changes were removed from the list.".into() };
            });
            show();
            match result {
                Ok(()) if off => {
                    if let Err(e) = tools::shut_down() {
                        message(hwnd, &e, true);
                    }
                }
                Ok(()) => {}
                Err(e) => message(hwnd, &e, true),
            }
            if !notes.is_empty() {
                message(hwnd, &notes, false);
            }
        }
        Err(e) => {
            with(|a| a.status = "It did not finish.".into());
            show();
            message(hwnd, &e, true);
        }
    }
}

/// What was found, followed by how full every drive is.
fn with_drives(first: Gauge, disks: &[Disk]) -> Charts {
    Charts { gauges: [vec![first], drives(disks, part_name)].concat(), graph: None }
}

const READING: &str = "Reading the disks";

fn refresh() {
    start(READING, || Ok(Out::Nothing));
}

fn show() {
    fill_list();
    render();
}

fn fill_list() {
    let (list, rows) = with(|a| (a.list, a.rows.iter().map(|r| (wide(&r.0), r.2)).collect::<Vec<_>>()));
    let most = rows.iter().map(|r| r.1).max().unwrap_or(0);
    unsafe {
        SendMessageW(list, WM_SETREDRAW, 0, 0);
        SendMessageW(list, LB_RESETCONTENT, 0, 0);
        for (n, (text, bytes)) in rows.iter().enumerate() {
            SendMessageW(list, LB_ADDSTRING, 0, text.as_ptr() as LPARAM);
            SendMessageW(list, LB_SETITEMDATA, n, if most == 0 { NO_SHARE } else { share(*bytes, most) } as LPARAM);
        }
        SendMessageW(list, WM_SETREDRAW, 1, 0);
        InvalidateRect(list, ptr::null(), 1);
    }
}

fn selected_rows() -> Vec<usize> {
    let list = with(|a| a.list);
    unsafe {
        let n = SendMessageW(list, LB_GETSELCOUNT, 0, 0).max(0) as usize;
        let mut v = vec![0i32; n];
        SendMessageW(list, LB_GETSELITEMS, n, v.as_mut_ptr() as LPARAM);
        v.into_iter().map(|i| i as usize).collect()
    }
}

fn part_name(d: &Disk, at: u64) -> String {
    let Some(p) = d.parts.iter().find(|p| p.span.start == at) else { return "Partition".into() };
    let letter = p.vol.as_ref().and_then(|v| v.mounts.iter().find(|m| m.len() == 3)).map(|m| m[..2].to_string());
    let label = p.vol.as_ref().map(|v| v.label.clone()).filter(|l| !l.is_empty())
        .unwrap_or(match p.name.as_str() {
            "Basic data partition" => String::new(),
            "Microsoft reserved partition" => "Reserved".into(),
            n => n.trim_end_matches(" partition").into(),
        });
    match (letter, label.is_empty()) {
        (Some(l), true) => l,
        (Some(l), false) => format!("{l} {label}"),
        (None, false) => label,
        (None, true) => "No name".into(),
    }
}

/// What is on the page now. The design decides where it goes and how it looks.
fn page(a: &App) -> Page<Act> {
    let busy = a.job.is_some();
    let (done, total) = (DONE.load(Relaxed), TOTAL.load(Relaxed));
    let percent = (busy && total > 0).then(|| (done as u128 * 100 / total as u128).min(100) as u8);
    // The recovery system has no web browser.
    let rescue = tools::in_rescue();
    let body = match a.page {
        0 => Body::Disks(disks_body(a)),
        5 => Body::Options(Options {
            now: draw::SETTINGS.get(), change: Act::Set, links: if rescue { vec![] } else { vec![button("Open RustyDisk on GitHub", Act::Source)] },
            about: concat!("RustyDisk ", env!("CARGO_PKG_VERSION"), ". Free and open source.").into(),
        }),
        n => {
            let (note, tools) = tools_on(n);
            // The recovery system lacks what these need.
            let missing = |a: &Act| rescue && matches!(a, Act::Health | Act::Optimize | Act::Weekly | Act::MakeRescue | Act::GetIso);
            // What can be done with the results shows up along with them.
            let of = |f: fn(&Data) -> bool, b: Button<Act>| a.rows.iter().any(|r| f(&r.1)).then_some(b);
            Body::Tools(Tools {
                note, tools: tools.iter().filter(|t| !missing(&t.2)).map(|t| (t.0, t.1, icon(t.2), t.2)).collect(), results: !a.rows.is_empty(),
                // Until something was looked up, how full every drive is.
                charts: if matches!(n, 1 | 3) && a.charts == Charts::default() && a.rows.is_empty() { Charts { gauges: drives(&a.disks, part_name), graph: None } } else { a.charts.clone() },
                chosen: [
                    of(|d| matches!(d, Data::Lost(..)), button("Bring back selected partition", Act::BringBack)), of(|d| matches!(d, Data::Deleted(..)), button("Save selected files", Act::SaveFiles)),
                    of(|d| matches!(d, Data::File(_)), button("Recycle selected", Act::Recycle)),
                ].into_iter().flatten().collect(),
            })
        }
    };
    Page {
        tabs: PAGES.iter().enumerate().map(|(i, name)| (*name, icon(Act::Page(i)), Act::Page(i))).collect(), tab: a.page, tabs_on: !busy || a.job.as_deref() == Some(READING),
        coffee: (!rescue).then(|| button("Buy me a coffee", Act::Coffee)), refresh: button("Refresh", Act::Refresh), body,
        status: match (&a.job, percent) { (Some(name), Some(p)) => format!("{name}: {p}%"), (Some(name), None) if done > 0 => format!("{name}: {done} checked so far"), (Some(name), None) => format!("{name}..."), _ => a.status.clone() },
        status_icon: if busy { '\u{E9F5}' } else if a.status.is_empty() { '\0' } else { '\u{E946}' },
        busy, done: percent, moving: draw::moving(), cancel: (busy && CAN_CANCEL.load(Relaxed)).then(|| button("Cancel", Act::Cancel)),
    }
}

fn disks_body(a: &App) -> Disks<Act> {
    let disks = a.queue.result(&a.disks);
    let rows = disks.iter().map(|d| {
        // Partitions and free space, in disk order. A lone 1 MB remainder is only alignment slack.
        let mut items: Vec<(Span, bool)> = d.parts.iter().map(|p| (p.span, true)).collect();
        items.extend(gaps(d.usable, &d.spans()).into_iter().filter(|g| g.len > MIB).map(|g| (g, false)));
        items.sort_by_key(|i| i.0.start);
        let style = match d.style { Style::Gpt => "GPT", Style::Mbr => "MBR", Style::Raw => "Not set up" };
        DiskRow {
            name: format!("Disk {}", d.index), model: d.model.clone(), info: format!("{}  {style}", human(d.size)), icon: icon(Act::Page(0)), selected: a.pick == Some(Pick::Disk(d.index)), act: Act::Select(Pick::Disk(d.index)),
            parts: items.into_iter().map(|(span, real)| {
                let pick = if real { Pick::Part(d.index, span.start) } else { Pick::Gap(d.index, span) };
                let vol = d.parts.iter().find(|p| real && p.span.start == span.start).and_then(|p| p.vol.as_ref());
                let sized = vol.filter(|v| v.total > 0);
                PartRow {
                    title: if real { part_name(d, span.start) } else { "Unallocated".into() }, fs: vol.map(|v| v.fs.clone()).unwrap_or_default(), len: span.len, size: human(span.len),
                    free: sized.map(|v| format!("{} free", human(v.free))).unwrap_or_default(), full: sized.map_or(0, |v| (v.total.saturating_sub(v.free) * 100 / v.total) as u8),
                    empty: !real, selected: a.pick == Some(pick), act: Act::Select(pick),
                }
            }).collect(),
        }
    }).collect();
    let (picked, actions) = actions_for(a.pick, &disks);
    Disks {
        rows, scroll: a.scroll, earlier: button("Earlier disks", Act::Scroll(-1)), later: button("More disks", Act::Scroll(1)), picked, actions: actions.into_iter().map(|(name, act)| button(name, act)).collect(),
        waiting: if a.queue.steps.is_empty() { vec![] } else { a.queue.list() }, wait: Act::Waiting, undo: button("Undo last", Act::Undo), apply: button("Apply", Act::Apply),
    }
}

/// What a page is for, and each tool's name and what it does.
fn tools_on(page: usize) -> (&'static str, &'static [(&'static str, &'static str, Act)]) {
    match page {
        1 => ("Check drives, measure speed and manage encryption.", &[
            ("Drive health", "Temperature, wear and errors", Act::Health), ("Speed test", "How fast a disk reads", Act::Speed),
            ("Surface test", "Reads a whole disk to find bad spots", Act::Surface), ("Optimize a drive", "Defragments or trims it", Act::Optimize),
            ("Weekly optimizing", "Every drive, Sundays at 3:00", Act::Weekly), ("BitLocker status", "Which drives are encrypted", Act::BitStatus),
            ("Turn BitLocker on", "Encrypts a drive", Act::BitOn), ("Turn BitLocker off", "Removes a drive's encryption", Act::BitOff),
        ]),
        2 => ("Stop using a drive as soon as you notice something is missing. Save recovered files to a different one.", &[
            ("Find lost partitions", "Searches a disk's unallocated space", Act::Lost), ("Find deleted files", "Searches an NTFS drive", Act::Undelete),
        ]),
        3 => ("See what takes up space. Deleted files go to the Recycle Bin, except when shredded.", &[
            ("Space by folder", "What takes up the most room", Act::Space), ("Largest files", "The 200 biggest in a folder", Act::Large),
            ("Duplicate files", "Extra copies of the same file", Act::Duplicates), ("Junk files", "Temporary files over a day old", Act::Junk),
            ("Move a folder", "To another drive, leaving a link", Act::MoveFolder), ("Shred a file", "Overwrites it, then deletes it", Act::Shred),
        ]),
        _ => ("Make USB drives that a PC can start from, and repair how a PC starts.", &[
            ("Make bootable USB", "From a Windows or Linux ISO file", Act::MakeUsb), ("Get an ISO", "Official Windows and Linux downloads", Act::GetIso),
            ("Check an ISO", "Its MD5, SHA-1, SHA-256 and SHA-512", Act::Sums), ("Test a USB drive", "Finds bad spots and fake sizes", Act::Prove),
            ("Make rescue USB", "Starts a PC straight into RustyDisk", Act::MakeRescue), ("Repair startup files", "Writes them again", Act::RepairBoot),
            ("Firmware boot entries", "What this PC can start from", Act::BootEntries),
        ]),
    }
}

fn actions_for(pick: Option<Pick>, disks: &[Disk]) -> (String, Vec<(&'static str, Act)>) {
    let find = |i: u32| disks.iter().find(|d| d.index == i);
    let virtual_disks = [("New virtual disk", Act::NewVirtual), ("Attach virtual disk", Act::Attach), ("Detach virtual disk", Act::Detach)];
    match pick {
        Some(Pick::Disk(i)) => {
            let Some(d) = find(i) else { return ("Pick a disk or partition".into(), virtual_disks.into()) };
            let mut v = vec![];
            if d.style == Style::Raw && !d.system {
                v.push(("Set up", Act::SetUp));
            }
            if d.system {
                if d.style == Style::Mbr {
                    v.push(("Convert to GPT", Act::ToGpt));
                }
            } else {
                v.extend([("Clone to another disk", Act::Clone), ("Back up to a file", Act::Backup), ("Restore from a file", Act::Restore), ("Make bootable", Act::Iso), ("Format disk", Act::FormatDisk), ("Erase", Act::Erase), ("Wipe zero", Act::Wipe)]);
            }
            let why = if d.system { ".  Windows runs from here, so pick one of its partitions instead." } else { "" };
            (format!("Disk {i}  {}{why}", d.model), v)
        }
        Some(Pick::Part(i, at)) => {
            let Some((d, p)) = find(i).and_then(|d| d.parts.iter().find(|p| p.span.start == at).map(|p| (d, p))) else { return ("Pick a disk or partition".into(), vec![]) };
            let fs = p.vol.as_ref().map(|v| v.fs.as_str()).unwrap_or("");
            let mut v = vec![];
            // Leave out what would be refused anyway because Windows is running from here.
            let free = guard(d, p).is_ok();
            if fs == "NTFS" {
                v.push(("Resize", Act::Resize));
                if d.room_after(p) > 0 {
                    v.push(("Extend", Act::Extend));
                }
                v.push(("Split", Act::Split));
            }
            if free && !d.system {
                v.push(("Move", Act::Move));
            }
            if free {
                v.extend([("Format", Act::Format), ("Change letter", Act::Letter)]);
            }
            if !fs.is_empty() {
                v.push(("Check for errors", Act::Check));
            }
            if fs.starts_with("FAT") {
                v.push(("Convert to NTFS", Act::ToNtfs));
            }
            if d.style == Style::Mbr && !d.system {
                v.push(("Mark active", Act::Active));
            }
            if free {
                v.push(("Delete", Act::Delete));
            }
            if free && !d.system {
                v.push(("Wipe zero", Act::Wipe));
            }
            let space = p.vol.as_ref().filter(|v| v.total > 0).map(|v| format!(", {} used, {} free", human(v.total - v.free), human(v.free))).unwrap_or_default();
            (format!("{}   {} {fs}{space}", part_name(d, at), human(p.span.len)), v)
        }
        Some(Pick::Gap(_, s)) => (format!("Unallocated, {}", human(s.len)), vec![("New partition", Act::New)]),
        None => ("Pick a disk or partition".into(), virtual_disks.into()),
    }
}

fn render() {
    let (hwnd, list, mut controls) = with(|a| (a.hwnd, a.list, mem::take(&mut a.controls)));
    let mut r: RECT = unsafe { mem::zeroed() };
    unsafe { GetClientRect(hwnd, &mut r) };
    let scale = draw::scale();
    let pixels = |r: design::Rect| {
        let at = |v: f32| (v * scale).round() as i32;
        [at(r[0]), at(r[1]), at(r[0] + r[2]) - at(r[0]), at(r[1] + r[3]) - at(r[1])]
    };
    let v = unsafe {
        let mut pen = draw::GdiPen { dc: GetDC(hwnd), from: [0, 0] };
        let v = design::arrange(draw::SETTINGS.get().design, &with(|a| page(a)), r.right as f32 / scale, r.bottom as f32 / scale, &mut pen);
        ReleaseDC(hwnd, pen.dc);
        v
    };
    let (specs, list_at) = (v.items, v.results.map(pixels));
    let moved = draw::BACK.with_borrow_mut(|b: &mut Vec<Back>| mem::replace(b, v.back) != *b);
    unsafe {
        if moved {
            RedrawWindow(hwnd, ptr::null(), ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
        }
        for (i, s) in specs.iter().enumerate() {
            let (label, at) = (s.face.look.is_label(), pixels(s.at));
            if controls.get(i).is_some_and(|c| c.1 != label) {
                controls.drain(i..).for_each(|c| { DestroyWindow(c.0); });
            }
            if i == controls.len() {
                let style = if label { draw::SS_OWNERDRAW } else { WS_TABSTOP | BS_OWNERDRAW as u32 };
                // Arrow keys stay within the menu, or within the page.
                let group = if i == 0 || i == PAGES.len() || i == PAGES.len() + 1 { WS_GROUP } else { 0 };
                let c = dialog::child(hwnd, if label { "STATIC" } else { "BUTTON" }, "", style | group, at, FIRST_ID + i as i32);
                if !label {
                    draw::track_hover(c);
                }
                controls.push((c, label));
            }
            let c = controls[i].0;
            let look = s.face.pack() as isize;
            let mut old: RECT = mem::zeroed();
            GetWindowRect(c, &mut old);
            MapWindowPoints(ptr::null_mut(), hwnd, &mut old as *mut _ as *mut POINT, 2);
            let changed = GetWindowLongPtrW(c, GWLP_USERDATA) != look || draw::text_of(c) != s.text;
            if changed {
                SetWindowLongPtrW(c, GWLP_USERDATA, look);
                SetWindowTextW(c, wide(&s.text).as_ptr());
            }
            if (IsWindowEnabled(c) != 0) != s.on {
                EnableWindow(c, s.on as _);
            }
            if [old.left, old.top, old.right - old.left, old.bottom - old.top] != at {
                SetWindowPos(c, ptr::null_mut(), at[0], at[1], at[2], at[3], SWP_NOZORDER | SWP_NOACTIVATE);
                InvalidateRect(c, ptr::null(), 0);
            } else if changed {
                InvalidateRect(c, ptr::null(), 0);
            }
        }
        let gone: Vec<_> = controls.drain(specs.len()..).collect();
        gone.iter().for_each(|c| { DestroyWindow(c.0); });
        if let Some(p) = list_at {
            SetWindowPos(list, ptr::null_mut(), p[0], p[1], p[2], p[3], SWP_NOZORDER | SWP_NOACTIVATE);
        }
        ShowWindow(list, if list_at.is_some() { SW_SHOWNA } else { SW_HIDE });
        // Destroying or disabling the focused control would leave the keyboard nowhere.
        if GetFocus().is_null() && GetActiveWindow() == hwnd {
            SetFocus(controls[0].0);
        }
    }
    with(|a| (a.controls, a.specs) = (controls, specs));
}

fn queue(op: Op, disk: u32) -> bool {
    let r = with(|a| a.queue.add(&a.disks, Step { disk, op }));
    with(|a| a.status = if r.is_ok() { "Added. Nothing changes until you press Apply.".into() } else { String::new() });
    let hwnd = with(|a| a.hwnd);
    render();
    if let Err(e) = &r {
        message(hwnd, e, true);
    }
    r.is_ok()
}

fn mb(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok()?.checked_mul(MIB)
}

fn free_letters(disks: &[Disk]) -> Vec<String> {
    let used: Vec<char> = disks.iter().flat_map(|d| &d.parts).filter_map(|p| p.vol.as_ref()).flat_map(|v| &v.mounts).filter_map(|m| m.chars().next()).collect();
    let mut v = vec!["None".to_string()];
    v.extend(('C'..='Z').filter(|c| !used.contains(c) && !Path::new(&format!("{c}:\\")).exists()).map(|c| format!("{c}:")));
    v
}

fn letter_of(s: &str) -> Option<char> {
    if s == "None" { None } else { s.chars().next() }
}

const SYSTEMS: [&str; 3] = ["NTFS", "exFAT", "FAT32"];
fn systems() -> Vec<String> {
    SYSTEMS.map(String::from).to_vec()
}

const NO_USB: &str = "Plug in a USB drive first.\n\nTo use another kind of disk, right click it on the Disks page.";

/// Asks for an ISO and what to do with it, and queues that for one of `disks`.
fn make_usb(hwnd: HWND, disks: Vec<Disk>) {
    let Some(path) = dialog::pick_file(hwnd, ("Disc image", "*.iso;*.img"), None) else { return };
    let iso = unsafe {
        let old = SetCursor(LoadCursorW(ptr::null_mut(), IDC_WAIT));
        let iso = maker::look(&path);
        SetCursor(old);
        iso
    };
    let (iso, more) = match iso.and_then(|i| maker::questions(&i).map(|q| (i, q))) { Ok(x) => x, Err(e) => return message(hwnd, &e, true) };
    let names: Vec<String> = disks.iter().map(|d| format!("Disk {}  {}  {}", d.index, d.model, human(d.size))).collect();
    let mut fields = vec![Field::Choice("Disk", names.clone(), 0)];
    fields.extend(more);
    let note = format!("{}\nEverything on the disk will be erased once you press Apply.", path.file_name().unwrap_or_default().to_string_lossy());
    let Some(mut a) = ask(hwnd, "Make bootable USB", &note, &fields, "Add", false) else { return };
    let Some(d) = names.iter().position(|n| *n == a[0]).map(|i| &disks[i]) else { return };
    if with(|a| on_disk(a, &path, d.index)) {
        return message(hwnd, "That file is on the disk you are about to erase.", true);
    }
    a.remove(0);
    let letter = with(|a| free_letters(&a.disks)).last().and_then(|l| letter_of(l));
    match maker::decide(path, &iso, &a, letter) {
        Ok(op) => if queue(op, d.index) { to_disks() },
        Err(e) => message(hwnd, &e, true),
    }
}

/// Lets the user choose one of the disks `ok` accepts.
fn pick_disk(title: &str, note: &str, ok: impl Fn(&Disk) -> bool) -> Option<Disk> {
    let (hwnd, disks) = with(|a| (a.hwnd, a.disks.iter().filter(|d| ok(d)).cloned().collect::<Vec<_>>()));
    if disks.is_empty() {
        message(hwnd, "No suitable disk is connected.", true);
        return None;
    }
    let names: Vec<String> = disks.iter().map(|d| format!("Disk {}  {}  {}", d.index, d.model, human(d.size))).collect();
    let a = ask(hwnd, title, note, &[Field::Choice("Disk", names.clone(), 0)], "Continue", false)?;
    names.iter().position(|n| *n == a[0]).map(|i| disks[i].clone())
}

/// Lets the user choose a drive with a letter: its disk and where it starts.
fn pick_part(title: &str, note: &str) -> Option<(u32, u64)> {
    let (hwnd, disks) = with(|a| (a.hwnd, a.queue.result(&a.disks)));
    let all: Vec<(String, u32, u64)> = disks.iter().flat_map(|d| d.parts.iter().map(|p| (part_name(d, p.span.start), d.index, p.span.start))).filter(|n| n.0.as_bytes().get(1) == Some(&b':')).collect();
    if all.is_empty() {
        message(hwnd, "No drive has a letter.", true);
        return None;
    }
    let a = ask(hwnd, title, note, &[Field::Choice("Drive", all.iter().map(|n| n.0.clone()).collect(), 0)], "Add", false)?;
    all.into_iter().find(|n| n.0 == a[0]).map(|n| (n.1, n.2))
}

/// Adds a job for one of the system's own tools, and shows where it waits.
fn queue_tool(job: Job, chosen: Option<(u32, u64)>) {
    if let Some((i, at)) = chosen {
        if queue(Op::Tool { at, job }, i) {
            to_disks();
        }
    }
}

/// Shows the disks and the waiting list, keeping what the status line says.
fn to_disks() {
    with(|a| {
        a.page = 0;
        a.rows.clear();
        a.charts = Charts::default();
    });
    fill_list();
    render();
}

/// Erasing a whole disk is confirmed on its own. Cancel has the focus, so Enter alone erases nothing.
fn confirm_disk(hwnd: HWND, d: &Disk, what: &str) -> bool {
    let note = format!("{what}\nDisk {}: {}, {}\nEverything on it will be lost for good.", d.index, d.model, human(d.size));
    ask(hwnd, "Erase this disk?", &note, &[], "Confirm", true).is_some()
}

fn act(what: Act) {
    let (hwnd, pick, disks, waiting) = with(|a| (a.hwnd, a.pick, a.queue.result(&a.disks), !a.queue.steps.is_empty()));
    let disk = |i: u32| disks.iter().find(|d| d.index == i).cloned();
    // Jobs that start at once would act on the real disk, not on the planned one.
    let direct = matches!(what, Act::Backup | Act::Lost | Act::Undelete);
    if direct && waiting {
        return message(hwnd, "Apply or undo the waiting changes first.", true);
    }
    match (what, pick) {
        (Act::Coffee, _) => explorer(hwnd, COFFEE.as_ref(), false),
        (Act::Source, _) => explorer(hwnd, SOURCE.as_ref(), false),
        (Act::Set(s), _) => change_settings(hwnd, s),
        (Act::Page(p), _) => {
            with(|a| {
                a.page = p;
                a.rows.clear();
                a.charts = Charts::default();
                a.status.clear();
            });
            fill_list();
            render();
        }
        (Act::Refresh, _) => refresh(),
        (Act::Select(p), _) => {
            with(|a| a.pick = if a.pick == Some(p) { None } else { Some(p) });
            render();
        }
        (Act::Scroll(by), _) => {
            with(|a| a.scroll = a.scroll.saturating_add_signed(by as isize).min(a.disks.len().saturating_sub(1)));
            render();
        }
        (Act::Undo, _) => {
            with(|a| {
                a.queue.steps.pop();
                a.status.clear();
                a.pick = None;
            });
            render();
        }
        (Act::UndoAll, _) => {
            with(|a| {
                a.queue = Queue::default();
                a.status.clear();
                a.pick = None;
            });
            render();
        }
        (Act::Cancel, _) => CANCEL.store(true, Relaxed),
        (Act::Apply, _) => apply(hwnd),

        (Act::New, Some(Pick::Gap(i, g))) => {
            let max = g.len / MIB;
            let letters = free_letters(&disks);
            let first = 1.min(letters.len() - 1);
            let Some(a) = ask(hwnd, "New partition", &format!("Up to {max} MB."), &[
                Field::Text("Size in MB", max.to_string()), Field::Choice("File system", systems(), 0), Field::Text("Name", String::new()), Field::Choice("Letter", letters, first),
            ], "Add", false) else { return };
            let Some(len) = mb(&a[0]) else { return message(hwnd, "Type the size as a whole number.", true) };
            if queue(Op::Create { span: Span { start: g.start, len }, fs: a[1].clone(), label: a[2].clone(), letter: letter_of(&a[3]) }, i) {
                with(|a| a.pick = None);
                render();
            }
        }
        (Act::Resize, Some(Pick::Part(i, at))) => {
            let Some(d) = disk(i) else { return };
            let Some(p) = d.parts.iter().find(|p| p.span.start == at) else { return };
            let after = d.room_after(p);
            let used = p.vol.as_ref().map_or(0, |v| v.total - v.free);
            let note = format!("Now {} MB. Between {} and {} MB.\nTo use free space elsewhere, move the partition next to it first.", p.span.len / MIB, used.div_ceil(MIB), (p.span.len + after) / MIB);
            let Some(a) = ask(hwnd, "Resize", &note, &[Field::Text("New size in MB", (p.span.len / MIB).to_string())], "Add", false) else { return };
            let Some(want) = mb(&a[0]) else { return message(hwnd, "Type the size as a whole number.", true) };
            // Keep the odd bytes some partitions end with, so the change itself is whole megabytes.
            queue(Op::Resize { at, len: want + p.span.len % MIB }, i);
        }
        (Act::Extend, Some(Pick::Part(i, at))) => {
            let Some(d) = disk(i) else { return };
            let Some(p) = d.parts.iter().find(|p| p.span.start == at) else { return };
            queue(Op::Resize { at, len: p.span.len + d.room_after(p) }, i);
        }
        (Act::Split, Some(Pick::Part(i, at))) => {
            let Some(len) = disk(i).and_then(|d| d.parts.iter().find(|p| p.span.start == at).map(|p| p.span.len)) else { return };
            let Some(a) = ask(hwnd, "Split", "Your files stay in the first part. The second part starts empty.", &[
                Field::Text("Size of the new part in MB", (len / MIB / 2).to_string()), Field::Text("Name", String::new()), Field::Choice("Letter", free_letters(&disks), 1),
            ], "Add", false) else { return };
            let Some(new) = mb(&a[0]).filter(|n| *n > 0 && *n < len) else { return message(hwnd, "Pick a size smaller than the partition.", true) };
            if queue(Op::Resize { at, len: len - new }, i) {
                // An odd ending can cost the new part its last megabyte.
                let gap = disks_now(i).and_then(|d| gaps(d.usable, &d.spans()).into_iter().find(|g| g.start >= at + len - new));
                let added = gap.is_some_and(|g| queue(Op::Create { span: Span { start: g.start, len: new.min(g.len) }, fs: "NTFS".into(), label: a[1].clone(), letter: letter_of(&a[2]) }, i));
                if !added {
                    act(Act::Undo);
                }
            }
        }
        (Act::Move, Some(Pick::Part(i, at))) => {
            let Some(d) = disk(i) else { return };
            let Some(p) = d.parts.iter().find(|p| p.span.start == at) else { return };
            let others: Vec<Span> = d.spans().into_iter().filter(|s| s.start != at).collect();
            let places: Vec<Span> = gaps(d.usable, &others).into_iter().filter(|g| g.len >= p.span.len).collect();
            let choices: Vec<(String, u64)> = places.iter().flat_map(|g| {
                let end = (g.end() - p.span.len) / MIB * MIB;
                [(g.start, "start"), (end, "end")].map(|(to, side)| (format!("{side} of the space at {} MB, beginning at {} MB", g.start / MIB, to / MIB), to))
            }).filter(|c| c.1 != at).collect();
            if choices.is_empty() {
                return message(hwnd, "There is no free space to move it into.", true);
            }
            let names: Vec<String> = choices.iter().map(|c| c.0.clone()).collect();
            let Some(a) = ask(hwnd, "Move", "Moving rewrites all of its data and can take hours.\nBack up first, and keep the PC plugged in.", &[Field::Choice("New place", names.clone(), 0)], "Add", false) else { return };
            if let Some(n) = names.iter().position(|n| *n == a[0]) {
                queue(Op::Move { at, to: choices[n].1 }, i);
            }
        }
        (Act::Format, Some(Pick::Part(i, at))) => {
            let label = disk(i).and_then(|d| d.parts.iter().find(|p| p.span.start == at).and_then(|p| p.vol.as_ref().map(|v| v.label.clone()))).unwrap_or_default();
            let Some(a) = ask(hwnd, "Format", "All files on it will be deleted once you press Apply.", &[
                Field::Choice("File system", systems(), 0), Field::Text("Name", label), Field::Choice("Kind", vec!["Quick".into(), "Full, checks every sector".into()], 0),
            ], "Add", false) else { return };
            queue(Op::Format { at, fs: a[0].clone(), label: a[1].clone(), quick: a[2] == "Quick" }, i);
        }
        (Act::Letter, Some(Pick::Part(i, at))) => {
            let Some(a) = ask(hwnd, "Change letter", "Programs that use the old letter may stop finding their files.\nNone hides the partition from File Explorer.", &[Field::Choice("Letter", free_letters(&disks), 0)], "Add", false) else { return };
            queue(Op::Letter { at, letter: letter_of(&a[0]) }, i);
        }
        (Act::Delete, Some(Pick::Part(i, at))) => {
            if queue(Op::Delete { at }, i) {
                with(|a| a.pick = None);
                render();
            }
        }
        (Act::Wipe, Some(Pick::Part(i, at))) => { queue(Op::Wipe { at: Some(at) }, i); }
        (Act::Wipe, Some(Pick::Disk(i))) => { queue(Op::Wipe { at: None }, i); }
        (Act::FormatDisk, Some(Pick::Disk(i))) => {
            let letters = free_letters(&disks);
            let first = 1.min(letters.len() - 1);
            let Some(a) = ask(hwnd, "Format disk", "Erases the whole disk and makes one partition of full size.\nNothing happens until you press Apply.", &[
                Field::Choice("File system", systems(), 0), Field::Text("Name", String::new()), Field::Choice("Letter", letters, first), Field::Choice("Layout", vec!["GPT, for any recent PC".into(), "MBR, for old PCs and devices".into()], 0),
            ], "Add", false) else { return };
            let style = if a[3].starts_with("MBR") { Style::Mbr } else { Style::Gpt };
            queue(Op::FormatDisk { style, fs: a[0].clone(), label: a[1].clone(), letter: letter_of(&a[2]) }, i);
        }
        (Act::Erase, Some(Pick::Disk(i))) => { queue(Op::Erase, i); }
        (Act::Active, Some(Pick::Part(i, at))) => { queue(Op::Active { at }, i); }
        (Act::SetUp, Some(Pick::Disk(i))) => {
            let Some(a) = ask(hwnd, "Set up disk", "GPT suits every PC from the last ten years.\nMBR is for old PCs and devices, up to 2 TB.", &[Field::Choice("Layout", vec!["GPT".into(), "MBR".into()], 0)], "Add", false) else { return };
            queue(Op::Init(if a[0] == "MBR" { Style::Mbr } else { Style::Gpt }), i);
        }
        (Act::Check, Some(Pick::Part(i, at))) => {
            let Some(a) = ask(hwnd, "Check for errors", "Repairing needs the drive to be free, so close its files first.", &[Field::Choice("Mode", vec!["Only look".into(), "Look and repair".into()], 0)], "Add", false) else { return };
            queue(Op::Tool { at, job: if a[0] == "Only look" { Job::Check } else { Job::Repair } }, i);
        }
        (Act::ToNtfs, Some(Pick::Part(i, at))) => {
            if ask(hwnd, "Convert to NTFS", "Your files are kept, but this cannot be undone.\nBack up anything important first.", &[], "Add", false).is_some() {
                queue(Op::Tool { at, job: Job::ToNtfs }, i);
            }
        }
        (Act::Clone, Some(Pick::Disk(i))) => {
            let Some(from) = disk(i) else { return };
            let Some(to) = pick_disk("Clone", "Pick the disk to copy onto. Everything on it will be replaced.", |d| d.index != i && !d.system) else { return };
            queue(Op::Replace(With::Clone(Box::new(from))), to.index);
        }
        (Act::Backup, Some(Pick::Disk(i))) => {
            let Some(d) = disk(i) else { return };
            let Some(path) = dialog::pick_file(hwnd, ("RustyDisk image", "*.rdimg"), Some("backup.rdimg")) else { return };
            if with(|a| on_disk(a, &path, i)) {
                return message(hwnd, "Save the backup on a different disk.", true);
            }
            text_job("Backing up", move || copy::save_image(&d, &path, &mut progress).map(|_| "The backup was saved.".into()));
        }
        (Act::Restore, Some(Pick::Disk(i))) => {
            let Some(path) = dialog::pick_file(hwnd, ("RustyDisk image", "*.rdimg"), None) else { return };
            if with(|a| on_disk(a, &path, i)) {
                return message(hwnd, "That file is on the disk you are about to replace.", true);
            }
            queue(Op::Replace(With::Image(path)), i);
        }
        (Act::Iso, Some(Pick::Disk(i))) => {
            if let Some(d) = disk(i) {
                make_usb(hwnd, vec![d]);
            }
        }
        (Act::MakeUsb, _) => {
            let all: Vec<Disk> = disks.into_iter().filter(|d| d.usb && !d.system).collect();
            if all.is_empty() {
                return message(hwnd, NO_USB, true);
            }
            make_usb(hwnd, all);
        }
        (Act::GetIso, _) => {
            let names = maker::DOWNLOADS.iter().map(|d| d.0.to_string()).collect();
            if let Some(a) = ask(hwnd, "Get an ISO", "Opens the official download page in your browser.", &[Field::Choice("System", names, 0)], "Open", false) {
                if let Some(d) = maker::DOWNLOADS.iter().find(|d| d.0 == a[0]) {
                    explorer(hwnd, d.1.as_ref(), false);
                }
            }
        }
        (Act::Sums, _) => {
            let Some(path) = dialog::pick_file(hwnd, ("Disc image", "*.iso;*.img"), None) else { return };
            text_job("Reading the file", move || maker::checksums(&path));
        }
        (Act::Prove, _) => {
            if !disks.iter().any(|d| d.usb && !d.system) {
                return message(hwnd, NO_USB, true);
            }
            let Some(d) = pick_disk("Test a USB drive", "Fills the whole drive and reads it back, which can take hours.\nEverything on it will be erased.", |d| d.usb && !d.system) else { return };
            if queue(Op::Prove, d.index) {
                to_disks();
            }
        }
        (Act::ToGpt, Some(Pick::Disk(i))) => {
            if ask(hwnd, "Convert to GPT", "Your files are kept. Back up first.\nAfterwards, switch this PC from Legacy or CSM to UEFI in its\nfirmware settings, or Windows will not start.", &[], "Add", true).is_some() {
                queue(Op::ToGpt, i);
            }
        }
        (Act::NewVirtual, _) => {
            let Some(path) = dialog::pick_file(hwnd, ("Virtual disk", "*.vhdx"), Some("disk.vhdx")) else { return };
            let Some(a) = ask(hwnd, "New virtual disk", "The file grows as you fill it.", &[Field::Text("Largest size in MB", "10240".into())], "Create", false) else { return };
            let Ok(size) = a[0].trim().parse() else { return message(hwnd, "Type the size as a whole number.", true) };
            text_job("Creating the virtual disk", move || vdisk::create(&path, size).map(|i| format!("Disk {i} was attached.")));
        }
        (Act::Attach | Act::Detach, _) => {
            let Some(path) = dialog::pick_file(hwnd, ("Virtual disk", "*.vhdx;*.vhd"), None) else { return };
            text_job(if what == Act::Attach { "Attaching" } else { "Detaching. Windows can take up to 3 minutes" }, move || if what == Act::Attach { vdisk::attach(&path).map(|i| format!("Disk {i} was attached.")) } else { vdisk::detach(&path).map(|_| "It was detached.".into()) });
        }

        (Act::Health, _) => start("Reading drive health", || tools::health().map(|t| Out::Rows("Done.".into(), t.lines().map(|l| (l.to_string(), Data::None, 0)).collect(), Charts { gauges: health(&t), graph: None }))),
        (Act::Speed, _) => {
            let Some(d) = pick_disk("Speed test", "Takes about 6 seconds and only reads.", |_| true) else { return };
            start("Testing speed", move || copy::speed_test(&d).map(|(s, r, over_time)| Out::Rows(format!("Speed of disk {}, {}.", d.index, d.model), vec![], charts::speeds(s, r, over_time))));
        }
        (Act::Surface, _) => {
            let Some(d) = pick_disk("Surface test", "Reads the whole disk to find bad spots. It never writes.", |_| true) else { return };
            start("Testing the surface", move || copy::surface_test(&d, &mut progress).map(|(bad, speeds)| {
                let status = if bad.is_empty() { "No bad spots found.".to_string() } else { format!("{} unreadable places. Back up this disk now.", bad.len()) };
                Out::Rows(status, bad.iter().map(|b| (format!("Unreadable near {}", human(b.start)), Data::None, 0)).collect(), charts::surface(speeds, bad.len()))
            }));
        }
        (Act::Optimize, _) => queue_tool(Job::Optimize, pick_part("Optimize a drive", "Hard disks are defragmented and SSDs are trimmed.")),
        (Act::Weekly, _) => {
            if let Some(a) = ask(hwnd, "Weekly optimizing", "Optimizes every drive on Sundays at 3:00.", &[Field::Choice("Schedule", vec!["On".into(), "Off".into()], 0)], "Save", false) {
                text_job("Saving the schedule", move || tools::schedule_optimize(a[0] == "On"));
            }
        }
        (Act::BitStatus, _) => text_job("Reading BitLocker", tools::bitlocker_status),
        (Act::BitOn, _) => queue_tool(Job::Encrypt, pick_part("Turn BitLocker on", "You will get a recovery key. Save it somewhere other than this PC.\nWithout it, a locked drive cannot be opened by anyone.")),
        (Act::BitOff, _) => queue_tool(Job::Decrypt, pick_part("Turn BitLocker off", "The drive's files will no longer be protected if it is stolen.")),

        (Act::Lost, _) => {
            let Some(d) = pick_disk("Find lost partitions", "Searches the unallocated space.", |d| d.style != Style::Raw) else { return };
            start("Searching", move || recover::lost_partitions(&d, &mut progress).map(|v| {
                Out::Rows(format!("{} found.", v.len()), v.iter().map(|l| (format!("{} partition, {}, at {} MB on disk {}", l.fs, human(l.span.len), l.span.start / MIB, d.index), Data::Lost(d.index, l.span), l.span.len)).collect(), Charts::default())
            }));
        }
        (Act::BringBack, _) => {
            let found = with(|a| a.rows.iter().enumerate().filter_map(|(n, r)| if let Data::Lost(i, s) = r.1 { Some((n, i, s)) } else { None }).collect::<Vec<_>>());
            let chosen = selected_rows();
            let Some((_, i, span)) = found.into_iter().find(|f| chosen.contains(&f.0)) else { return message(hwnd, "Select a found partition first.", true) };
            if queue(Op::Create { span, fs: String::new(), label: String::new(), letter: None }, i) {
                to_disks();
            }
        }
        (Act::Undelete, _) => {
            let parts: Vec<(String, u32, Span, Disk)> = disks.iter().flat_map(|d| d.parts.iter().filter(|p| p.vol.as_ref().is_some_and(|v| v.fs == "NTFS")).map(|p| (format!("{}  ({}, disk {})", part_name(d, p.span.start), human(p.span.len), d.index), d.index, p.span, d.clone()))).collect();
            let names: Vec<String> = parts.iter().map(|p| p.0.clone()).collect();
            let Some(a) = ask(hwnd, "Find deleted files", "Works on NTFS drives. SSDs often erase deleted files for good\nwithin minutes.", &[Field::Choice("Partition", names, 0)], "Search", false) else { return };
            let Some((_, i, span, d)) = parts.into_iter().find(|p| p.0 == a[0]) else { return };
            start("Searching", move || recover::deleted_files(&d, span, &mut progress).map(|v| {
                Out::Rows(format!("{} deleted files found. Some may be damaged.", v.len()), v.into_iter().map(|f| (format!("{}  ({})", f.name, human(f.size)), Data::Deleted(i, span, f.clone()), f.size)).collect(), Charts::default())
            }));
        }
        (Act::SaveFiles, _) => {
            let chosen = selected_rows();
            let files: Vec<(u32, Span, Deleted)> = with(|a| chosen.iter().filter_map(|n| match &a.rows.get(*n)?.1 { Data::Deleted(i, s, f) => Some((*i, *s, f.clone())), _ => None }).collect());
            let Some(source) = files.first().map(|f| f.0) else { return message(hwnd, "Select some deleted files first.", true) };
            let Some(folder) = dialog::pick_folder(hwnd, "Save to a folder on a different disk") else { return };
            if with(|a| on_disk(a, &folder, source)) {
                return message(hwnd, "Pick a folder on a different disk, or saving could overwrite the files.", true);
            }
            let Some(d) = disk(source) else { return };
            text_job("Saving", move || {
                let total = files.len() as u64;
                let mut failed = 0;
                for (n, (_, span, f)) in files.iter().enumerate() {
                    if !progress(n as u64, total) {
                        return Err("Cancelled.".into());
                    }
                    // Names come from the damaged disk, so keep only what is safe in a path.
                    let name: String = f.name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
                    failed += recover::restore(&d, *span, f, &folder.join(format!("{n}-{name}"))).is_err() as usize;
                }
                Ok(format!("{} files saved, {failed} could not be recovered fully.", files.len() - failed))
            });
        }

        (Act::Space | Act::Large | Act::Duplicates, _) => {
            let Some(root) = dialog::pick_folder(hwnd, "Pick a folder or drive to look through") else { return };
            start("Looking through files", move || {
                let mut going = |n: usize| progress(n as u64, 0);
                let s = files::scan(&root, &mut going);
                let mut rows: Vec<Row> = Vec::new();
                let line = |p: &PathBuf, n: u64| format!("{:>10}   {}", human(n), p.display());
                match what {
                    Act::Space => rows.extend(files::space_map(&s, &root).into_iter().map(|(p, n)| (line(&p, n), Data::None, n))),
                    Act::Large => rows.extend(files::largest(&s, 200).into_iter().map(|(p, n)| (line(&p, n), Data::File(p), n))),
                    _ => {
                        for (n, g) in files::duplicates(&s, &mut going).into_iter().enumerate() {
                            // The first of each group stays out of reach, so one copy always survives.
                            for (k, p) in g.into_iter().enumerate() {
                                let size = std::fs::metadata(&p).map_or(0, |m| m.len());
                                rows.push(if k == 0 { (format!("Group {}, kept   {}", n + 1, p.display()), Data::None, size) } else { (format!("Group {}, copy   {}", n + 1, p.display()), Data::File(p), size) });
                            }
                        }
                    }
                }
                if CANCEL.load(Relaxed) {
                    return Err("Cancelled.".into());
                }
                let skipped = if s.skipped > 0 { format!(" {} folders could not be opened.", s.skipped) } else { String::new() };
                let total = |f: fn(&Row) -> bool| rows.iter().filter(|r| f(r)).map(|r| r.2).sum();
                let gauge = match what {
                    Act::Space => found("This folder", total(|_| true), &disks),
                    Act::Large => found("The largest files", total(|_| true), &disks),
                    _ => found("Extra copies", total(|r| matches!(r.1, Data::File(_))), &disks),
                };
                Ok(Out::Rows(format!("{} files checked.{skipped}", s.files.len()), rows, with_drives(gauge, &disks)))
            });
        }
        (Act::Junk, _) => start("Looking for junk", move || {
            let j = files::junk(&mut |n| progress(n as u64, 0));
            if CANCEL.load(Relaxed) {
                return Err("Cancelled.".into());
            }
            let total = j.iter().map(|f| f.1).sum();
            let status = format!("{} temporary files older than a day, {} in total.", j.len(), human(total));
            Ok(Out::Rows(status, j.into_iter().map(|(p, n)| (format!("{:>10}   {}", human(n), p.display()), Data::File(p), n)).collect(), with_drives(found("Junk", total, &disks), &disks)))
        }),
        (Act::Recycle, _) => {
            let chosen = selected_rows();
            let paths: Vec<PathBuf> = with(|a| chosen.iter().filter_map(|n| if let Data::File(p) = &a.rows.get(*n)?.1 { Some(p.clone()) } else { None }).collect());
            if paths.is_empty() {
                return message(hwnd, "Select some files in the list first.", true);
            }
            dialog::recycle(hwnd, &paths);
            with(|a| a.rows.retain(|r| !matches!(&r.1, Data::File(p) if !p.exists())));
            fill_list();
        }
        (Act::Shred, _) => {
            let Some(path) = dialog::pick_file(hwnd, ("All files", "*.*"), None) else { return };
            let note = format!("{}\nwill be overwritten and deleted. It cannot be recovered.\nSSDs may still keep old copies.", path.display());
            if ask(hwnd, "Shred this file?", &note, &[], "Shred file", true).is_some() {
                text_job("Shredding", move || copy::shred(&path, &mut progress).map(|_| "The file was shredded.".into()));
            }
        }
        (Act::MoveFolder, _) => {
            let Some(from) = dialog::pick_folder(hwnd, "Pick the folder to move, such as a game") else { return };
            let Some(to) = dialog::pick_folder(hwnd, "Pick where it should go") else { return };
            let Some(name) = from.file_name() else { return message(hwnd, "Pick a folder, not a drive.", true) };
            let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or(r"C:\Windows".into()));
            if from.starts_with(&root) || root.starts_with(&from) {
                return message(hwnd, "Windows needs that folder where it is.", true);
            }
            let to = to.join(name);
            let note = format!("{}\nmoves to {}\nA link stays behind, so programs still find it.", from.display(), to.display());
            if ask(hwnd, "Move folder", &note, &[], "Move", false).is_some() {
                text_job("Moving the folder", move || files::move_folder(&from, &to).map(|_| "The folder was moved.".into()));
            }
        }

        (Act::RepairBoot, _) => queue_tool(Job::RepairBoot, pick_part("Repair startup files", "Pick the drive Windows is on. Its startup files are written again.")),
        (Act::MakeRescue, _) => {
            let Some(d) = pick_disk("Make rescue USB", "Uses this PC's own recovery system, so nothing is downloaded.\nPick a USB drive. Everything on it will be erased.", |d| !d.system && d.size >= rescue::SMALLEST) else { return };
            let Some(letter) = free_letters(&disks).last().and_then(|l| letter_of(l)) else { return message(hwnd, "All drive letters are in use.", true) };
            if queue(Op::Replace(With::Rescue(letter)), d.index) {
                to_disks();
            }
        }
        (Act::Open, Some(Pick::Part(i, at))) => {
            if let Some(m) = disk(i).and_then(|d| d.parts.iter().find(|p| p.span.start == at).and_then(|p| p.vol.as_ref().and_then(|v| v.mounts.first().cloned()))) {
                explorer(hwnd, m.as_ref(), false);
            }
        }
        (Act::OpenFile | Act::ShowFile, _) => {
            let first = selected_rows().first().copied();
            let path = with(|a| match first.and_then(|n| a.rows.get(n)) { Some((_, Data::File(p), _)) => Some(p.clone()), _ => None });
            if let Some(p) = path {
                explorer(hwnd, &p, what == Act::ShowFile);
            }
        }
        (Act::BootEntries, _) => text_job("Reading boot entries", tools::boot_entries),
        _ => {}
    }
}

/// Opens an address, folder or file, or shows a file in its folder. Goes through Explorer, so what opens does not
/// get this program's administrator rights.
fn explorer(hwnd: HWND, what: &Path, show: bool) {
    use std::os::windows::process::CommandExt;
    let mut c = std::process::Command::new(tools::windows_dir().join("explorer.exe"));
    // Explorer reads its own command line, where only the path may be quoted. Paths cannot contain quotes.
    c.raw_arg(format!("{}\"{}\"", if show { "/select," } else { "" }, what.display()));
    if c.spawn().is_err() {
        message(hwnd, &format!("Could not open {}", what.display()), true);
    }
}

fn disks_now(i: u32) -> Option<Disk> {
    with(|a| a.queue.result(&a.disks).into_iter().find(|d| d.index == i))
}

/// Whether a file is on disk `i`. Unknown places, such as network folders, count as elsewhere.
fn on_disk(a: &App, path: &Path, i: u32) -> bool {
    let full = std::path::absolute(path).unwrap_or(path.into()).to_string_lossy().to_uppercase();
    let home = a.disks.iter().flat_map(|d| d.parts.iter().filter_map(|p| p.vol.as_ref()))
        .flat_map(|v| v.mounts.iter().map(move |m| (m, v))).filter(|(m, _)| full.starts_with(&m.to_uppercase())).max_by_key(|(m, _)| m.len());
    home.is_some_and(|(_, v)| v.extents.iter().any(|e| e.0 == i))
}

/// The menu for a right click, or for the menu key. `at` is where the pointer is on the screen, if that opened it.
fn context(hwnd: HWND, source: HWND, at: Option<POINT>) {
    if with(|a| a.job.is_some()) {
        return;
    }
    let list = with(|a| a.list);
    let mut items: Vec<(&str, Act)> = vec![];
    let mut place = at.unwrap_or(POINT { x: 0, y: 0 });
    unsafe {
        if at.is_none() {
            // Below whatever has the focus.
            let mut r: RECT = mem::zeroed();
            GetWindowRect(source, &mut r);
            place = POINT { x: r.left + px(8), y: if source == list { r.top + px(24) } else { r.bottom } };
        }
        if source == list {
            if at.is_some() {
                let mut p = place;
                ScreenToClient(list, &mut p);
                let hit = SendMessageW(list, LB_ITEMFROMPOINT, 0, (p.y << 16 | p.x & 0xFFFF) as LPARAM) as usize;
                // Right clicking outside the selection moves it, as in File Explorer.
                if hit >> 16 == 0 && SendMessageW(list, LB_GETSEL, hit, 0) <= 0 {
                    SendMessageW(list, LB_SETSEL, 0, -1);
                    SendMessageW(list, LB_SETSEL, 1, hit as LPARAM);
                }
            }
            let chosen = selected_rows();
            with(|a| match chosen.first().and_then(|n| a.rows.get(*n)).map(|r| &r.1) {
                Some(Data::File(_)) => items.extend([("Open", Act::OpenFile), ("Show in folder", Act::ShowFile), ("Recycle selected", Act::Recycle)]),
                Some(Data::Deleted(..)) => items.push(("Save selected files", Act::SaveFiles)),
                Some(Data::Lost(..)) => items.push(("Bring back selected partition", Act::BringBack)),
                _ => {}
            });
        } else {
            let mut p = place;
            ScreenToClient(hwnd, &mut p);
            let p = [p.x as f32 / draw::scale(), p.y as f32 / draw::scale()];
            let inside = |s: &Item<Act>| (0..2).all(|k| (s.at[k]..s.at[k] + s.at[k + 2]).contains(&p[k]));
            let hit = with(|a| match at {
                Some(_) => a.specs.iter().rev().find(|s| inside(s)).and_then(|s| s.act),
                None => a.controls.iter().position(|c| c.0 == source).and_then(|i| a.specs[i].act),
            });
            match hit {
                Some(Act::Select(pick)) => {
                    with(|a| a.pick = Some(pick));
                    render();
                    let disks = with(|a| a.queue.result(&a.disks));
                    if let Pick::Part(i, at) = pick {
                        // Not one that is only planned so far.
                        let real = with(|a| a.disks.iter().any(|d| d.index == i && d.parts.iter().any(|p| p.span.start == at && p.vol.as_ref().is_some_and(|v| !v.mounts.is_empty()))));
                        if real {
                            items.push(("Open", Act::Open));
                        }
                    }
                    items.extend(actions_for(Some(pick), &disks).1);
                    items.push(("Refresh", Act::Refresh));
                }
                Some(Act::Waiting) => items.extend([("Apply", Act::Apply), ("Undo last", Act::Undo), ("Undo all", Act::UndoAll)]),
                _ => {
                    items.push(("Refresh", Act::Refresh));
                    if with(|a| a.page == 0) {
                        items.extend(actions_for(None, &[]).1);
                    }
                    if with(|a| !a.queue.steps.is_empty()) {
                        items.extend([("Apply", Act::Apply), ("Undo last", Act::Undo), ("Undo all", Act::UndoAll)]);
                    }
                }
            }
        }
    }
    let shown: Vec<draw::Item> = items.iter().map(|(name, a)| draw::Item { icon: icon(*a), text: (*name).into(), danger: dangerous(*a) }).collect();
    if let Some(n) = draw::menu(hwnd, place, &shown) {
        act(items[n].1);
    }
}

fn apply(hwnd: HWND) {
    let (queue, disks) = with(|a| (a.queue.clone(), a.disks.clone()));
    let mut asked = Vec::new();
    for s in &queue.steps {
        if s.op.takes_disk() && !asked.contains(&s.disk) {
            let Some(d) = disks.iter().find(|d| d.index == s.disk) else { return };
            if !confirm_disk(hwnd, d, &s.describe()) {
                return;
            }
            asked.push(s.disk);
        }
    }
    let loses = queue.steps.iter().any(|s| s.op.loses_files());
    let shown: Vec<String> = queue.list().iter().take(8).enumerate().map(|(n, s)| format!("{}. {s}", n + 1)).collect();
    let more = if queue.steps.len() > 8 { format!("\nand {} more", queue.steps.len() - 8) } else { String::new() };
    let note = format!("{}{more}\n{}", shown.join("\n"), if loses { "Files on what is deleted, formatted, wiped or replaced will be lost." } else { "Your files are kept." });
    // Someone has to be there to save the recovery key.
    let stay = queue.steps.iter().any(|s| matches!(s.op, Op::Tool { job: Job::Encrypt, .. }));
    let when = [Field::Choice("When finished", vec!["Keep the PC on".into(), "Shut down".into()], 0)];
    let Some(a) = ask(hwnd, "Apply these changes?", &note, if stay { &[] } else { &when }, "Apply", loses) else { return };
    let off = a.first().is_some_and(|a| a == "Shut down");
    start("Applying", move || {
        let mut q = queue;
        let r = q.apply(&mut |_, d, t| progress(d, t));
        Ok(Out::Applied(q, r, off))
    });
}

const KEY: &str = r"Software\RustyDisk";

fn load_settings() -> Settings {
    let mut text = [0u16; 200];
    let mut size = mem::size_of_val(&text) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(KEY).as_ptr(), wide("Settings").as_ptr(), RRF_RT_REG_SZ, ptr::null_mut(), text.as_mut_ptr() as *mut _, &mut size) };
    let text = if r == 0 { String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]) } else { String::new() };
    Settings::forced().unwrap_or(Settings::read(&text))
}

fn change_settings(hwnd: HWND, s: Settings) {
    draw::SETTINGS.set(s);
    let text = wide(&s.write());
    let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, wide(KEY).as_ptr(), wide("Settings").as_ptr(), REG_SZ, text.as_ptr() as *const _, text.len() as u32 * 2) };
    with(|a| a.status = if r == 0 { String::new() } else { "This choice could not be saved, so it lasts until you close RustyDisk.".into() });
    restyle(hwnd);
    keep_size(hwnd);
}

/// Draws everything again in the current design.
fn restyle(hwnd: HWND) {
    draw::refresh(hwnd);
    draw::style_list(with(|a| a.list));
    render();
    unsafe { RedrawWindow(hwnd, ptr::null(), ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN) };
}

/// Larger text needs a larger window.
fn keep_size(hwnd: HWND) {
    unsafe {
        let mut r: RECT = mem::zeroed();
        GetWindowRect(hwnd, &mut r);
        let (w, h) = ((r.right - r.left).max(px(900)), (r.bottom - r.top).max(px(600)));
        if IsZoomed(hwnd) == 0 && [w, h] != [r.right - r.left, r.bottom - r.top] {
            SetWindowPos(hwnd, ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ready = APP.with(|a| a.try_borrow().is_ok_and(|a| a.is_some()));
    unsafe {
        match msg {
            WM_DRAWITEM => {
                let d = &*(lp as *const DRAWITEMSTRUCT);
                match d.CtlType {
                    ODT_MENU => draw::draw_menu(d),
                    ODT_LISTBOX => draw::draw_row(d),
                    _ => draw::draw_item(d, true),
                }
                1
            }
            WM_MEASUREITEM => {
                // The height of list rows is set along with the font.
                let m = &mut *(lp as *mut MEASUREITEMSTRUCT);
                if m.CtlType == ODT_MENU {
                    draw::measure_menu(h, m);
                }
                1
            }
            WM_CONTEXTMENU if ready => {
                // The menu key gives no place, which Windows says with -1.
                let at = (lp != -1).then_some(POINT { x: lp as i16 as i32, y: (lp >> 16) as i16 as i32 });
                context(h, if at.is_none() && wp as HWND == h { GetFocus() } else { wp as HWND }, at);
                0
            }
            WM_ERASEBKGND => {
                draw::background(h, wp as HDC);
                1
            }
            WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC => draw::field_colors(wp as HDC),
            WM_SIZE if ready && wp as u32 != SIZE_MINIMIZED => {
                render();
                0
            }
            WM_GETMINMAXINFO => {
                let m = &mut *(lp as *mut MINMAXINFO);
                m.ptMinTrackSize = POINT { x: px(900), y: px(600) };
                0
            }
            WM_DPICHANGED if ready => {
                restyle(h);
                let r = &*(lp as *const RECT);
                SetWindowPos(h, ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                0
            }
            WM_SETTINGCHANGE if ready => {
                restyle(h);
                0
            }
            WM_TIMER if ready => {
                // Only the progress changes while a job runs.
                if with(|a| a.job.is_some()) {
                    render();
                }
                0
            }
            WM_JOB_DONE => {
                finished(*Box::from_raw(lp as *mut Done));
                0
            }
            WM_COMMAND if ready && wp >> 16 == 0 => {
                let id = (wp & 0xFFFF) as i32;
                if id == IDOK {
                    // Enter: press whichever button has the focus.
                    let f = GetFocus();
                    if GetDlgCtrlID(f) >= FIRST_ID {
                        SendMessageW(f, BM_CLICK, 0, 0);
                    }
                } else if id >= FIRST_ID {
                    let what = with(|a| a.specs.get((id - FIRST_ID) as usize).and_then(|s| s.act));
                    if let Some(what) = what {
                        act(what);
                    }
                }
                0
            }
            WM_CLOSE if ready && with(|a| a.job.as_deref().is_some_and(|j| j != READING)) => {
                message(h, "Something is still running. Wait for it to finish, or cancel it if you can.", true);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

pub fn run() {
    unsafe {
        // Without this, an empty card reader makes Windows stop the app and ask for a disk.
        SetErrorMode(SEM_FAILCRITICALERRORS);
        let mut token = 0;
        let mut input: GdiplusStartupInput = mem::zeroed();
        input.GdiplusVersion = 1;
        GdiplusStartup(&mut token, &input, ptr::null_mut());
        let class = wide("RustyDisk");
        let mut wc: WNDCLASSW = mem::zeroed();
        wc.lpfnWndProc = Some(proc);
        wc.hInstance = GetModuleHandleW(ptr::null());
        wc.hCursor = LoadCursorW(ptr::null_mut(), IDC_ARROW);
        wc.hIcon = LoadIconW(wc.hInstance, 1 as _); // from build.rs
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        draw::SETTINGS.set(load_settings());
        let px = |n: i32| n * GetDpiForSystem() as i32 / 96;
        let hwnd = CreateWindowExW(WS_EX_CONTROLPARENT, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT, CW_USEDEFAULT, px(1160), px(720), ptr::null_mut(), ptr::null_mut(), wc.hInstance, ptr::null());
        // All of it has to be on the screen, above the taskbar, however small the screen is.
        let (mut r, mut screen): (RECT, MONITORINFO) = mem::zeroed();
        screen.cbSize = mem::size_of::<MONITORINFO>() as u32;
        GetWindowRect(hwnd, &mut r);
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut screen);
        let work = screen.rcWork;
        let (w, h) = ((r.right - r.left).min(work.right - work.left), (r.bottom - r.top).min(work.bottom - work.top));
        SetWindowPos(hwnd, ptr::null_mut(), r.left.clamp(work.left, work.right - w), r.top.clamp(work.top, work.bottom - h), w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        draw::refresh(hwnd);
        let list = dialog::child(hwnd, "LISTBOX", "Results", WS_TABSTOP | WS_VSCROLL | WS_BORDER | (LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_EXTENDEDSEL | LBS_NOINTEGRALHEIGHT | LBS_NOTIFY) as u32, [0; 4], 100);
        draw::style_list(list);
        WINDOW.store(hwnd as isize, Relaxed);
        let status = if IsUserAnAdmin() == 0 { "Not running as administrator, so disks can be viewed but not changed." } else { "" };
        APP.set(Some(App {
            hwnd, list, controls: vec![], specs: vec![], page: 0, scroll: 0, disks: vec![], queue: Queue::default(), pick: None, rows: vec![], charts: Charts::default(), status: status.into(), job: None, started: false,
        }));
        keep_size(hwnd);
        refresh();
        ShowWindow(hwnd, if tools::in_rescue() { SW_SHOWMAXIMIZED } else { SW_SHOW });
        let mut m = mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(hwnd, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}
