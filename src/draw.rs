//! Colours, fonts and the look of every button. A button keeps its look in its window data,
//! so drawing never needs the app's state.
use rustydisk::disk::wide;
use std::{cell::Cell, mem, ptr};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*, GdiPlus::*},
    System::Registry::*,
    UI::{Accessibility::*, Controls::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum Look {
    Tab,
    Disk,
    Part,
    Gap,
    Tool,
    Button,
    Primary,
    Danger,
    Glass,
    Head,
    Title,
    Text,
    Bar,
}

impl Look {
    /// Shown only, so it cannot be pressed.
    pub fn is_label(self) -> bool {
        matches!(self, Look::Head | Look::Title | Look::Text | Look::Bar)
    }
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub back: COLORREF,
    pub panel: COLORREF,
    pub raised: COLORREF,
    pub line: COLORREF,
    pub text: COLORREF,
    pub muted: COLORREF,
    pub accent: COLORREF,
    pub on_accent: COLORREF,
    /// The accent when it is a thin shape on a panel instead of a filled button.
    pub accent_ink: COLORREF,
    pub used: COLORREF,
    pub danger: COLORREF,
    pub dark: bool,
}

/// Lets a label be drawn by its parent. windows-sys does not define it here.
pub const SS_OWNERDRAW: u32 = 0xD;

const fn rgb(v: u32) -> COLORREF {
    (v & 0xFF) << 16 | v & 0xFF00 | v >> 16
}

thread_local! {
    pub static THEME: Cell<Theme> = Cell::new(load_theme());
    pub static FONTS: Cell<[HFONT; 5]> = const { Cell::new([ptr::null_mut(); 5]) };
    pub static DPI: Cell<u32> = const { Cell::new(96) };
}

pub fn px(n: i32) -> i32 {
    n * DPI.get() as i32 / 96
}

pub fn load_theme() -> Theme {
    unsafe {
        let mut hc: HIGHCONTRASTW = mem::zeroed();
        hc.cbSize = mem::size_of::<HIGHCONTRASTW>() as u32;
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, &mut hc as *mut _ as *mut _, 0);
        if hc.dwFlags & HCF_HIGHCONTRASTON != 0 {
            let c = |i| GetSysColor(i);
            return Theme {
                back: c(COLOR_WINDOW), panel: c(COLOR_WINDOW), raised: c(COLOR_BTNFACE), line: c(COLOR_WINDOWTEXT), text: c(COLOR_WINDOWTEXT), muted: c(COLOR_WINDOWTEXT),
                accent: c(COLOR_HIGHLIGHT), on_accent: c(COLOR_HIGHLIGHTTEXT), accent_ink: c(COLOR_WINDOWTEXT), used: c(COLOR_HIGHLIGHT), danger: c(COLOR_WINDOWTEXT), dark: false,
            };
        }
        let (mut light, mut size) = (1u32, 4u32);
        RegGetValueW(HKEY_CURRENT_USER, wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(), wide("AppsUseLightTheme").as_ptr(),
            RRF_RT_REG_DWORD, ptr::null_mut(), &mut light as *mut _ as *mut _, &mut size);
        // Lets a debug build show the dark theme without changing Windows' settings.
        if light == 0 || (cfg!(debug_assertions) && std::env::var_os("RUSTYDISK_DARK").is_some()) {
            Theme {
                back: rgb(0x151517), panel: rgb(0x1D1D20), raised: rgb(0x2A2A2E), line: rgb(0x3A3A40), text: rgb(0xF5F5F5), muted: rgb(0xA6A6AE),
                accent: rgb(0xC2410C), on_accent: rgb(0xFFFFFF), accent_ink: rgb(0xF08A5D), used: rgb(0x6FA3DB), danger: rgb(0xFF8A80), dark: true,
            }
        } else {
            Theme {
                back: rgb(0xF6F6F7), panel: rgb(0xFFFFFF), raised: rgb(0xEAEAED), line: rgb(0xD9D9DE), text: rgb(0x18181B), muted: rgb(0x5A5A64),
                accent: rgb(0xB93A0A), on_accent: rgb(0xFFFFFF), accent_ink: rgb(0xB93A0A), used: rgb(0x3A6EA5), danger: rgb(0xB3261E), dark: false,
            }
        }
    }
}

/// Reloads theme and fonts for a window, on start and when Windows' settings change.
pub fn refresh(hwnd: HWND, dpi: u32) {
    DPI.set(dpi);
    THEME.set(load_theme());
    unsafe {
        FONTS.get().iter().for_each(|f| { DeleteObject(*f); });
        // The recovery system has no regular Segoe UI.
        let font = if rustydisk::tools::in_rescue() { "Tahoma" } else { "Segoe UI" };
        let make = |size, weight, font: &str| CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0, CLEARTYPE_QUALITY as _, 0, wide(font).as_ptr());
        // Every Windows 10 and 11, and the recovery system, has this icon font.
        let icons = "Segoe MDL2 Assets";
        FONTS.set([make(14, 400, font), make(14, 600, font), make(22, 600, font), make(16, 400, icons), make(20, 400, icons)]);
    }
    dark_frame(hwnd);
}

pub fn dark_frame(hwnd: HWND) {
    let dark = THEME.get().dark as i32;
    unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as _, &dark as *const _ as *const _, 4) };
}

pub fn style_field(hwnd: HWND, combo: bool) {
    let name = match (THEME.get().dark, combo) {
        (true, true) => "DarkMode_CFD",
        (true, false) => "DarkMode_Explorer",
        _ => "Explorer",
    };
    unsafe {
        SetWindowTheme(hwnd, wide(name).as_ptr(), ptr::null());
        SendMessageW(hwnd, WM_SETFONT, FONTS.get()[0] as usize, 1);
    }
}

/// Colours for edit boxes and lists.
pub fn field_colors(dc: HDC) -> LRESULT {
    let t = THEME.get();
    unsafe {
        SetTextColor(dc, t.text);
        SetBkColor(dc, t.panel);
        SetDCBrushColor(dc, t.panel);
        GetStockObject(DC_BRUSH) as LRESULT
    }
}

pub fn fill(dc: HDC, r: &RECT, c: COLORREF) {
    unsafe {
        SetDCBrushColor(dc, c);
        FillRect(dc, r, GetStockObject(DC_BRUSH) as HBRUSH);
    }
}

/// Look, whether it is selected, how full it is (0 to 100) and its icon (0 for none), packed for GWLP_USERDATA.
pub fn pack(look: Look, selected: bool, full: u8, icon: u16) -> isize {
    look as isize | (selected as isize) << 8 | (full as isize) << 16 | (icon as isize) << 32
}

fn argb(c: COLORREF) -> u32 {
    0xFF00_0000 | (c & 0xFF) << 16 | c & 0xFF00 | c >> 16 & 0xFF
}

/// A smooth rounded rectangle; `clip` limits how much of its width is filled.
fn round(dc: HDC, r: &RECT, radius: i32, inside: Option<(COLORREF, i32)>, line: Option<(COLORREF, i32, bool)>) {
    unsafe {
        let (mut g, mut path) = (ptr::null_mut(), ptr::null_mut());
        GdipCreateFromHDC(dc, &mut g);
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipCreatePath(FillModeAlternate, &mut path);
        let inset = line.map_or(0, |l| l.1 / 2);
        let (x, y) = (r.left + inset, r.top + inset);
        let (w, h) = ((r.right - r.left - 1 - 2 * inset).max(1), (r.bottom - r.top - 1 - 2 * inset).max(1));
        let d = (radius * 2).min(w).min(h).max(1);
        GdipAddPathArcI(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArcI(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArcI(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArcI(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        if let Some((c, width)) = inside {
            let mut brush = ptr::null_mut();
            GdipCreateSolidFill(argb(c), &mut brush);
            GdipSetClipRectI(g, r.left, r.top, width, r.bottom - r.top, CombineModeReplace);
            GdipFillPath(g, brush as *mut _, path);
            GdipResetClip(g);
            GdipDeleteBrush(brush as *mut _);
        }
        if let Some((c, width, dashed)) = line {
            let mut pen = ptr::null_mut();
            GdipCreatePen1(argb(c), width as f32, UnitPixel, &mut pen);
            if dashed {
                GdipSetPenDashStyle(pen, DashStyleDash);
            }
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeletePath(path);
        GdipDeleteGraphics(g);
    }
}

/// Puts the glass button over the menu's colour.
fn glass(dc: HDC, r: &RECT, hot: bool, pressed: bool, t: &Theme) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let under = argb(t.panel);
    let pixels: Vec<u32> = rustydisk::glass::pill(w as usize, h as usize, DPI.get() as f32 / 96.0, t.dark, hot, pressed).iter().map(|c| {
        [(c[0], 16), (c[1], 8), (c[2], 0)].iter().fold(0, |all, (v, at)| all | (*v as u32 + (under >> at & 0xFF) * (255 - c[3] as u32) / 255).min(255) << at)
    }).collect();
    unsafe {
        let mut info: BITMAPINFO = mem::zeroed();
        // Below zero means the first row is the top one.
        info.bmiHeader = BITMAPINFOHEADER { biSize: mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..info.bmiHeader };
        SetDIBitsToDevice(dc, r.left, r.top, w as u32, h as u32, 0, 0, 0, h as u32, pixels.as_ptr() as *const _, &info, DIB_RGB_COLORS);
    }
}

pub fn text_of(hwnd: HWND) -> String {
    unsafe {
        let mut b = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
        let n = GetWindowTextW(hwnd, b.as_mut_ptr(), b.len() as i32);
        String::from_utf16_lossy(&b[..n as usize])
    }
}

/// Draws a check box in this app's colours, which Windows does not offer in the dark theme.
pub fn check(d: &NMCUSTOMDRAW) -> LRESULT {
    if d.dwDrawStage != CDDS_PREPAINT {
        return CDRF_DODEFAULT as _;
    }
    let t = THEME.get();
    unsafe {
        let on = SendMessageW(d.hdr.hwndFrom, BM_GETCHECK, 0, 0) == 1;
        let mut r = d.rc;
        fill(d.hdc, &r, t.back);
        SetBkMode(d.hdc, TRANSPARENT as _);
        if on {
            round(d.hdc, &RECT { left: r.left + 1, top: (r.top + r.bottom) / 2 - px(8), right: r.left + 1 + px(16), bottom: (r.top + r.bottom) / 2 + px(8) }, px(3), Some((t.accent, px(16))), None);
        }
        let mut part = |font: usize, text: &[u16], left: i32, c| {
            SelectObject(d.hdc, FONTS.get()[font] as _);
            SetTextColor(d.hdc, c);
            r.left = d.rc.left + left;
            DrawTextW(d.hdc, text.as_ptr(), -1, &mut r, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
        };
        if on { part(3, &[0xE73E, 0], 1, t.on_accent) } else { part(3, &[0xE739, 0], 1, t.muted) }
        part(0, &wide(&text_of(d.hdr.hwndFrom)), px(26), t.text);
        if d.uItemState & CDIS_FOCUS != 0 {
            round(d.hdc, &d.rc, px(4), None, Some((t.text, 1, false)));
        }
    }
    CDRF_SKIPDEFAULT as _
}

/// Draws a button or label into memory first, so it never flickers.
pub fn draw_item(d: &DRAWITEMSTRUCT) {
    use Look::*;
    let t = THEME.get();
    let data = unsafe { GetWindowLongPtrW(d.hwndItem, GWLP_USERDATA) };
    let look = [Tab, Disk, Part, Gap, Tool, Button, Primary, Danger, Glass, Head, Title, Text, Bar][(data & 0xFF) as usize % 13];
    let (selected, full, glyph) = (data >> 8 & 1 == 1, (data >> 16 & 0xFF) as i32, (data >> 32) as u16);
    let label = look.is_label();
    let (pressed, off) = (d.itemState & ODS_SELECTED != 0, !label && d.itemState & ODS_DISABLED != 0);
    let focus = d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0;
    let hot = HOT.get() == d.hwndItem && !off;
    let r = d.rcItem;
    let width = r.right - r.left;
    unsafe {
        let dc = CreateCompatibleDC(d.hDC);
        let bmp = CreateCompatibleBitmap(d.hDC, width, r.bottom);
        let old = SelectObject(dc, bmp as _);
        fill(dc, &r, if matches!(look, Tab | Glass) { t.panel } else { t.back });
        let card = if hot || selected { t.raised } else { t.panel };
        let button = if hot { t.line } else { t.raised };
        let (inside, ink) = match look {
            Tab => ((selected || hot).then_some(t.raised), if selected || hot { t.text } else { t.muted }),
            Disk | Part | Tool => (Some(card), t.text),
            Gap => (hot.then_some(t.raised), t.muted),
            Button | Glass => (Some(button), t.text),
            Danger if selected => (Some(t.danger), t.back),
            Danger => (Some(button), t.danger),
            Primary => (Some(t.accent), t.on_accent),
            Head | Title | Bar => (None, t.text),
            Text => (None, if selected { t.danger } else { t.muted }),
        };
        let framed = matches!(look, Disk | Part | Gap | Tool);
        let radius = px(if framed { 8 } else { 6 });
        // High contrast themes use one colour behind everything, and get a plain button.
        let glassy = look == Glass && t.back != t.panel;
        if glassy {
            glass(dc, &r, hot, pressed, &t);
            if focus {
                let g = px(4);
                round(dc, &RECT { left: r.left + g, top: r.top + g - px(1), right: r.right - g, bottom: r.bottom - g - px(1) }, px(99), None, Some((t.text, px(2), false)));
            }
        } else if !label {
            round(dc, &r, radius, inside.map(|c| (c, width)), framed.then_some((if look == Gap { t.muted } else { t.line }, 1, look == Gap)));
            if framed && selected {
                round(dc, &r, radius, None, Some((t.accent, px(2), false)));
            }
            if look == Tab && selected {
                let h = r.bottom - r.top;
                round(dc, &RECT { left: r.left, top: r.top + h / 4, right: r.left + px(4), bottom: r.bottom - h / 4 }, px(2), Some((t.accent, px(4))), None);
            }
            if focus {
                let g = px(3);
                round(dc, &RECT { left: r.left + g, top: r.top + g, right: r.right - g, bottom: r.bottom - g }, radius - px(2), None, Some((ink, 1, false)));
            }
        }
        let bar = |b: RECT, c| {
            let w = b.right - b.left;
            round(dc, &b, px(2), Some((t.line, w)), None);
            if full > 0 {
                round(dc, &b, px(2), Some((c, (w * full / 100).max(px(3)))), None);
            }
        };
        let mut bottom = r.bottom;
        if look == Bar {
            bar(r, t.accent);
        } else if look == Part && full > 0 {
            bottom -= px(14);
            bar(RECT { left: r.left + px(10), top: bottom, right: r.right - px(10), bottom: bottom + px(4) }, if full >= 90 { t.danger } else { t.used });
        }
        SetBkMode(dc, TRANSPARENT as _);
        let text = text_of(d.hwndItem);
        let lines: Vec<&str> = text.lines().collect();
        let line = px(if look == Head { 32 } else { 20 });
        let bottom = if glassy { bottom - px(4) } else { bottom };
        let mut y = r.top + ((bottom - r.top - line * lines.len() as i32) / 2).max(0) + pressed as i32 * px(1);
        let big = matches!(look, Disk | Tool);
        let fonts = FONTS.get();
        let size = px(if big { 20 } else { 16 });
        let mut left = r.left + match look { Tab | Tool | Disk => px(14), Part | Gap => px(10), _ => 0 };
        if matches!(look, Button | Primary | Danger | Glass) {
            // Icon and words are centred as one.
            SelectObject(dc, fonts[(matches!(look, Primary | Glass) || selected) as usize] as _);
            let (w, mut n) = (wide(&text), mem::zeroed::<SIZE>());
            GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32 - 1, &mut n);
            left += ((width - n.cx - if glyph > 0 { size + px(8) } else { 0 }) / 2).max(px(6));
        }
        if glyph > 0 {
            SelectObject(dc, fonts[if big { 4 } else { 3 }] as _);
            SetTextColor(dc, if off { t.muted } else if big || (look == Tab && selected) { t.accent_ink } else { ink });
            let height = if big { bottom - r.top } else { line };
            let mut b = RECT { left, top: if big { r.top } else { y }, right: left + size + px(2), bottom: if big { bottom } else { y + height } };
            DrawTextW(dc, [glyph, 0].as_ptr(), 1, &mut b, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_NOCLIP);
            left += size + px(if big || look == Tab { 12 } else { 8 });
        }
        for (i, l) in lines.iter().enumerate() {
            let strong = matches!(look, Title | Primary | Glass) || (i == 0 && framed) || (selected && matches!(look, Tab | Danger));
            SelectObject(dc, fonts[if look == Head { 2 } else { strong as usize }] as _);
            // Beside an error mark, the words themselves stay easy to read.
            let ink = if look == Text && selected { t.text } else { ink };
            SetTextColor(dc, if off || (i > 0 && framed) { t.muted } else { ink });
            let mut b = RECT { left, top: y, right: r.right - if label { 0 } else { px(8) }, bottom: y + line };
            let w = wide(l);
            DrawTextW(dc, w.as_ptr(), -1, &mut b, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
            y += line;
        }
        BitBlt(d.hDC, 0, 0, width, r.bottom, dc, 0, 0, SRCCOPY);
        SelectObject(dc, old);
        DeleteObject(bmp as _);
        DeleteDC(dc);
    }
}

/// A line in a right-click menu.
pub struct Item {
    pub icon: u16,
    pub text: String,
    pub danger: bool,
}

/// Shows a menu and waits for a choice.
pub fn menu(hwnd: HWND, at: POINT, items: &[Item]) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    unsafe {
        let m = CreatePopupMenu();
        let brush = CreateSolidBrush(THEME.get().panel);
        SetMenuInfo(m, &MENUINFO { cbSize: mem::size_of::<MENUINFO>() as u32, fMask: MIM_BACKGROUND, hbrBack: brush, ..mem::zeroed() });
        for (n, i) in items.iter().enumerate() {
            let mut text = wide(&i.text);
            // Drawn here, but the text goes along for screen readers.
            let info = MENUITEMINFOW {
                cbSize: mem::size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_FTYPE | MIIM_ID | MIIM_DATA | MIIM_STRING, fType: MFT_OWNERDRAW,
                wID: n as u32 + 1, dwItemData: i as *const Item as usize, dwTypeData: text.as_mut_ptr(), ..mem::zeroed()
            };
            InsertMenuItemW(m, n as u32, 1, &info);
        }
        let chosen = TrackPopupMenuEx(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, hwnd, ptr::null());
        DestroyMenu(m);
        DeleteObject(brush as _);
        (chosen > 0).then(|| chosen as usize - 1)
    }
}

pub fn measure_menu(hwnd: HWND, m: &mut MEASUREITEMSTRUCT) {
    let item = unsafe { &*(m.itemData as *const Item) };
    // Windows adds some room of its own for a check mark.
    (m.itemWidth, m.itemHeight) = ((text_width(hwnd, &item.text) + px(44)) as u32, px(32) as u32);
}

pub fn draw_menu(d: &DRAWITEMSTRUCT) {
    let t = THEME.get();
    let (item, mut r, hot) = (unsafe { &*(d.itemData as *const Item) }, d.rcItem, d.itemState & ODS_SELECTED != 0);
    fill(d.hDC, &r, if hot { t.raised } else { t.panel });
    unsafe {
        SetBkMode(d.hDC, TRANSPARENT as _);
        SetTextColor(d.hDC, if item.danger { t.danger } else { t.text });
        let old = SelectObject(d.hDC, FONTS.get()[3] as _);
        r.left += px(12);
        DrawTextW(d.hDC, [item.icon, 0].as_ptr(), 1, &mut r, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        SelectObject(d.hDC, FONTS.get()[0] as _);
        r.left += px(28);
        DrawTextW(d.hDC, wide(&item.text).as_ptr(), -1, &mut r, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        SelectObject(d.hDC, old);
    }
}

thread_local! {
    static HOT: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
    static BUTTON: Cell<isize> = const { Cell::new(0) };
}

unsafe extern "system" fn hover(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if (msg == WM_MOUSEMOVE && HOT.get() != h) || (msg == WM_MOUSELEAVE && HOT.get() == h) {
            let old = HOT.replace(if msg == WM_MOUSEMOVE { h } else { ptr::null_mut() });
            // No window at all would mean the whole screen.
            if !old.is_null() {
                InvalidateRect(old, ptr::null(), 0);
            }
            if msg == WM_MOUSEMOVE {
                InvalidateRect(h, ptr::null(), 0);
                TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 });
            }
        }
        CallWindowProcW(mem::transmute::<isize, WNDPROC>(BUTTON.get()), h, msg, wp, lp)
    }
}

/// Lets a button light up under the pointer. Owner-drawn buttons do not do that by themselves.
pub fn track_hover(button: HWND) {
    BUTTON.set(unsafe { SetWindowLongPtrW(button, GWLP_WNDPROC, hover as *const () as isize) });
}

pub fn text_width(hwnd: HWND, s: &str) -> i32 {
    unsafe {
        let dc = GetDC(hwnd);
        let old = SelectObject(dc, FONTS.get()[1] as _);
        let mut size: SIZE = mem::zeroed();
        let w = wide(s);
        GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32 - 1, &mut size);
        SelectObject(dc, old);
        ReleaseDC(hwnd, dc);
        size.cx
    }
}
