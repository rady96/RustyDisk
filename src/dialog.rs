//! One small form used for every question, plus the file pickers.
use crate::draw::{self, GdiPen, px};
use rustydisk::{design::{Face, Font, Look, Pen}, disk::wide};
use std::{cell::RefCell, mem, path::PathBuf, ptr};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::{Dialogs::*, *}, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};

pub use rustydisk::maker::Field;

const CHECK: i32 = 101;

struct Form {
    fields: Vec<HWND>,
    cancel: HWND,
    /// None while open, then the answers, or no answers when cancelled.
    done: Option<Option<Vec<String>>>,
}

thread_local!(static FORM: RefCell<Option<Form>> = const { RefCell::new(None) });

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_DRAWITEM => {
                draw::draw_item(&*(lp as *const DRAWITEMSTRUCT), false);
                1
            }
            WM_ERASEBKGND => {
                draw::plain_background(h, wp as HDC);
                1
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC => draw::field_colors(wp as HDC),
            WM_NOTIFY if (*(lp as *const NMHDR)).code == NM_CUSTOMDRAW && (*(lp as *const NMHDR)).idFrom == CHECK as usize => draw::check(&*(lp as *const NMCUSTOMDRAW)),
            WM_CLOSE => finish(None),
            WM_COMMAND if matches!((wp & 0xFFFF) as i32, IDOK | IDCANCEL) && wp >> 16 == 0 => {
                // Enter arrives as OK even while Cancel has the focus.
                let cancel = FORM.with_borrow(|f| f.as_ref().is_none_or(|f| f.cancel == GetFocus()));
                if (wp & 0xFFFF) as i32 == IDCANCEL || cancel {
                    return finish(None);
                }
                let fields = FORM.with_borrow(|f| f.as_ref().map(|f| f.fields.clone()).unwrap_or_default());
                finish(Some(fields.into_iter().map(|c| match GetDlgCtrlID(c) {
                    CHECK => if SendMessageW(c, BM_GETCHECK, 0, 0) == 1 { "1".into() } else { String::new() },
                    _ => draw::text_of(c),
                }).collect()))
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

fn finish(answer: Option<Vec<String>>) -> LRESULT {
    FORM.with_borrow_mut(|f| {
        if let Some(f) = f {
            f.done = Some(answer);
        }
    });
    0
}

pub fn child(parent: HWND, class: &str, text: &str, style: u32, r: [i32; 4], id: i32) -> HWND {
    unsafe {
        CreateWindowExW(0, wide(class).as_ptr(), wide(text).as_ptr(), WS_CHILD | WS_VISIBLE | style, r[0], r[1], r[2], r[3], parent, id as usize as _, GetModuleHandleW(ptr::null()), ptr::null())
    }
}

/// Shows a form and waits. Returns the answers in order, or None if it was cancelled.
pub fn ask(parent: HWND, title: &str, note: &str, fields: &[Field], ok: &str, danger: bool) -> Option<Vec<String>> {
    unsafe {
        let class = wide("RustyDiskForm");
        let mut wc: WNDCLASSW = mem::zeroed();
        wc.lpfnWndProc = Some(proc);
        wc.hInstance = GetModuleHandleW(ptr::null());
        wc.hCursor = LoadCursorW(ptr::null_mut(), IDC_ARROW);
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc); // fails harmlessly after the first time

        let (pad, notes) = (px(20), note.lines().count() as i32);
        let mut pen = GdiPen { dc: GetDC(parent), from: [0, 0] };
        let words = note.lines().map(|l| pen.width(l, Font::Text)).fold(0.0, f32::max) + if danger { 24.0 } else { 0.0 };
        ReleaseDC(parent, pen.dc);
        // Some designs have wide letters.
        let width = px(words as i32 + 48).clamp(px(480), px(860));
        let height = pad * 2 + notes * px(20) + px(12) + fields.iter().map(|f| px(if matches!(f, Field::Check(..)) { 28 } else { 60 })).sum::<i32>() + px(42);
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let mut r = RECT { left: 0, top: 0, right: width, bottom: height };
        AdjustWindowRectExForDpi(&mut r, style, 0, 0, GetDpiForWindow(parent));
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let mut p = mem::zeroed();
        GetWindowRect(parent, &mut p);
        let hwnd = CreateWindowExW(WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT, class.as_ptr(), wide(title).as_ptr(), style | WS_CLIPCHILDREN,
            (p.left + p.right - w) / 2, ((p.top + p.bottom - h) / 2).max(0), w, h, parent, ptr::null_mut(), wc.hInstance, ptr::null());
        if hwnd.is_null() {
            return None;
        }
        draw::dark_frame(hwnd);
        let inner = width - 2 * pad;
        let look = |c: HWND, f: Face| { SetWindowLongPtrW(c, GWLP_USERDATA, f.pack() as isize); };
        let n = child(hwnd, "STATIC", note, draw::SS_OWNERDRAW, [pad, pad, inner, notes * px(20)], -1);
        // A warning sign for anything that destroys data.
        look(n, Face { selected: danger, icon: if danger { '\u{E7BA}' } else { '\0' }, ..Face::new(Look::Note) });
        let mut y = pad + notes * px(20) + px(12);
        let mut list = Vec::new();
        for f in fields {
            let name = match f {
                Field::Check(name, on) => {
                    let c = child(hwnd, "BUTTON", name, WS_TABSTOP | BS_AUTOCHECKBOX as u32, [pad, y, inner, px(26)], CHECK);
                    SendMessageW(c, BM_SETCHECK, *on as usize, 0);
                    list.push(c);
                    y += px(28);
                    continue;
                }
                Field::Text(n, _) | Field::Choice(n, ..) => *n,
            };
            look(child(hwnd, "STATIC", name, draw::SS_OWNERDRAW, [pad, y, inner, px(20)], -1), Face { selected: true, ..Face::new(Look::Note) });
            let at = [pad, y + px(22), inner, px(26)];
            let c = match f {
                Field::Text(_, v) => {
                    let c = child(hwnd, "EDIT", v, WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32, at, 100);
                    SendMessageW(c, EM_SETSEL as u32, 0, -1);
                    c
                }
                Field::Choice(_, items, pick) => {
                    let c = child(hwnd, "COMBOBOX", "", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32, [at[0], at[1], at[2], px(300)], 100);
                    for i in items {
                        SendMessageW(c, CB_ADDSTRING, 0, wide(i).as_ptr() as LPARAM);
                    }
                    SendMessageW(c, CB_SETCURSEL, *pick, 0);
                    c
                }
                Field::Check(..) => unreachable!(),
            };
            draw::style_field(c, matches!(f, Field::Choice(..)));
            list.push(c);
            y += px(60);
        }
        y += px(8);
        let (bw, bh) = (px(130), px(34));
        let b = WS_TABSTOP | BS_OWNERDRAW as u32;
        let go = child(hwnd, "BUTTON", ok, b, [width - pad - bw, y, bw, bh], IDOK);
        look(go, if danger { Face { selected: true, danger: true, ..Face::new(Look::Button) } } else { Face::new(Look::Primary) });
        let cancel = child(hwnd, "BUTTON", "Cancel", b, [width - pad - bw * 2 - px(8), y, bw, bh], IDCANCEL);
        look(cancel, Face::new(Look::Button));
        draw::track_hover(go);
        draw::track_hover(cancel);
        SetFocus(*list.first().unwrap_or(if danger { &cancel } else { &go }));
        FORM.set(Some(Form { fields: list, cancel, done: None }));
        EnableWindow(parent, 0);
        ShowWindow(hwnd, SW_SHOW);
        let mut m = mem::zeroed();
        let answer = loop {
            if let Some(a) = FORM.with_borrow_mut(|f| f.as_mut().and_then(|f| f.done.take())) {
                break a;
            }
            if GetMessageW(&mut m, ptr::null_mut(), 0, 0) <= 0 {
                PostQuitMessage(0);
                break None;
            }
            if IsDialogMessageW(hwnd, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        };
        FORM.set(None);
        // Enable the parent first, or Windows brings another program to the front.
        EnableWindow(parent, 1);
        DestroyWindow(hwnd);
        answer
    }
}

pub fn message(parent: HWND, text: &str, error: bool) {
    unsafe { MessageBoxW(parent, wide(text).as_ptr(), wide("RustyDisk").as_ptr(), if error { MB_ICONWARNING } else { MB_ICONINFORMATION }) };
}

/// `filter` is a description and a pattern, such as ("Disk image", "*.img").
pub fn pick_file(parent: HWND, filter: (&str, &str), save: Option<&str>) -> Option<PathBuf> {
    let mut path = [0u16; 1024];
    if let Some(name) = save {
        path[..name.len()].copy_from_slice(&wide(name)[..name.len()]);
    }
    let f: Vec<u16> = [wide(filter.0), wide(filter.1), vec![0]].concat();
    let ext = wide(filter.1.rsplit('.').next().unwrap_or(""));
    unsafe {
        let mut o: OPENFILENAMEW = mem::zeroed();
        o.lStructSize = mem::size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = parent;
        o.lpstrFilter = f.as_ptr();
        o.lpstrFile = path.as_mut_ptr();
        o.nMaxFile = path.len() as u32;
        o.lpstrDefExt = ext.as_ptr();
        o.Flags = OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | if save.is_some() { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST };
        let ok = if save.is_some() { GetSaveFileNameW(&mut o) } else { GetOpenFileNameW(&mut o) };
        (ok != 0).then(|| String::from_utf16_lossy(&path[..path.iter().position(|c| *c == 0).unwrap_or(0)]).into())
    }
}

pub fn pick_folder(parent: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let title = wide(title);
        let mut b: BROWSEINFOW = mem::zeroed();
        b.hwndOwner = parent;
        b.lpszTitle = title.as_ptr();
        b.ulFlags = BIF_RETURNONLYFSDIRS;
        let id = SHBrowseForFolderW(&b);
        if id.is_null() {
            return None;
        }
        let mut path = [0u16; 260];
        let ok = SHGetPathFromIDListW(id, path.as_mut_ptr());
        ILFree(id);
        (ok != 0).then(|| String::from_utf16_lossy(&path[..path.iter().position(|c| *c == 0).unwrap_or(0)]).into())
    }
}

/// Sends files to the Recycle Bin. Windows asks first.
pub fn recycle(parent: HWND, files: &[PathBuf]) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let list: Vec<u16> = files.iter().flat_map(|f| f.as_os_str().encode_wide().chain([0])).chain([0]).collect();
    unsafe {
        let mut o: SHFILEOPSTRUCTW = mem::zeroed();
        o.hwnd = parent;
        o.wFunc = FO_DELETE;
        o.pFrom = list.as_ptr();
        o.fFlags = (FOF_ALLOWUNDO | FOF_WANTNUKEWARNING) as _;
        SHFileOperationW(&mut o) == 0 && o.fAnyOperationsAborted == 0
    }
}
