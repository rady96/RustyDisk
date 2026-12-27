//! Draws the designs with Windows' own tools. A control keeps its look in its window data, so drawing never needs
//! the app's state.
use rustydisk::{
    charts::NO_SHARE,
    design::{Align, Back, Corner, Design, Face, Font, Mode, Palette, Pen, Rect, Settings, State, paint, paint_back, palette},
    disk::wide,
};
use std::{cell::{Cell, RefCell}, mem, ptr};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*, GdiPlus::*},
    System::{Registry::*, SystemInformation::GetTickCount64},
    UI::{Accessibility::*, Controls::*, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

/// Lets a label be drawn by its parent. windows-sys does not define it here.
pub const SS_OWNERDRAW: u32 = 0xD;

/// Between 0xRRGGBB and what Windows uses, in either direction.
const fn rgb(v: u32) -> COLORREF {
    (v & 0xFF) << 16 | v & 0xFF00 | v >> 16 & 0xFF
}

thread_local! {
    pub static SETTINGS: Cell<Settings> = Cell::new(Settings::default());
    pub static THEME: Cell<Palette> = Cell::new(palette(Design::Rusty, false));
    /// What is behind the controls of the main window.
    pub static BACK: RefCell<Vec<Back>> = const { RefCell::new(vec![]) };
    static FONTS: Cell<[HFONT; 7]> = const { Cell::new([ptr::null_mut(); 7]) };
    static DPI: Cell<u32> = const { Cell::new(96) };
}

/// Pixels for each unit the designs use.
pub fn scale() -> f32 {
    DPI.get() as f32 / 96.0
}

pub fn px(n: i32) -> i32 {
    n * DPI.get() as i32 / 96
}

fn load_theme(s: Settings) -> Palette {
    unsafe {
        let mut hc: HIGHCONTRASTW = mem::zeroed();
        hc.cbSize = mem::size_of::<HIGHCONTRASTW>() as u32;
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, &mut hc as *mut _ as *mut _, 0);
        if hc.dwFlags & HCF_HIGHCONTRASTON != 0 {
            let c = |i| rgb(GetSysColor(i));
            return Palette {
                back: c(COLOR_WINDOW), panel: c(COLOR_WINDOW), raised: c(COLOR_WINDOW), line: c(COLOR_WINDOWTEXT), text: c(COLOR_WINDOWTEXT), muted: c(COLOR_WINDOWTEXT),
                accent: c(COLOR_HIGHLIGHT), on_accent: c(COLOR_HIGHLIGHTTEXT), accent_ink: c(COLOR_HOTLIGHT), used: c(COLOR_HOTLIGHT), danger: c(COLOR_WINDOWTEXT), dark: false, plain: true,
            };
        }
        let (mut light, mut size) = (1u32, 4u32);
        RegGetValueW(HKEY_CURRENT_USER, wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(), wide("AppsUseLightTheme").as_ptr(),
            RRF_RT_REG_DWORD, ptr::null_mut(), &mut light as *mut _ as *mut _, &mut size);
        palette(s.design, match s.mode { Mode::System => light == 0, m => m == Mode::Dark })
    }
}

/// Reloads theme and fonts for a window, on start and when settings change.
pub fn refresh(hwnd: HWND) {
    let s = SETTINGS.get();
    unsafe {
        let real = GetDpiForWindow(hwnd);
        // Everything has to stay on the screen, however large it is asked to be.
        let mut work: RECT = mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0);
        let most = (((work.right - work.left) * 96 / 900).min((work.bottom - work.top) * 96 / 600) as u32).max(real);
        DPI.set((real * s.size / 100).min(most));
        THEME.set(load_theme(s));
        FONTS.get().iter().for_each(|f| { DeleteObject(*f); });
        // The recovery system has no regular Segoe UI.
        let font = match s.design { Design::Hacker => "Consolas", _ if rustydisk::tools::in_rescue() => "Tahoma", Design::Simple => "Arial", _ => "Segoe UI" };
        let make = |size, weight, font: &str| CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0, CLEARTYPE_QUALITY as _, 0, wide(font).as_ptr());
        // Every Windows 10 and 11, and the recovery system, has this icon font.
        let icons = "Segoe MDL2 Assets";
        let head = match s.design { Design::Apple => 26, Design::Simple => 32, Design::Hacker => 28, _ => 22 };
        let bold = if s.design == Design::Simple || s.design == Design::Hacker { 700 } else { 600 };
        FONTS.set([make(12, 400, font), make(14, 400, font), make(14, bold, font), make(16, bold, font), make(head, bold, font), make(16, 400, icons), make(20, 400, icons)]);
    }
    dark_frame(hwnd);
}

pub fn dark_frame(hwnd: HWND) {
    let dark = THEME.get().dark as i32;
    unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as _, &dark as *const _ as *const _, 4) };
}

/// Lists have rows as high as their font needs.
pub fn style_list(hwnd: HWND) {
    style_field(hwnd, false);
    unsafe { SendMessageW(hwnd, LB_SETITEMHEIGHT, 0, px(24) as LPARAM) };
}

pub fn style_field(hwnd: HWND, combo: bool) {
    let name = match (THEME.get().dark, combo) {
        (true, true) => "DarkMode_CFD",
        (true, false) => "DarkMode_Explorer",
        _ => "Explorer",
    };
    unsafe {
        SetWindowTheme(hwnd, wide(name).as_ptr(), ptr::null());
        SendMessageW(hwnd, WM_SETFONT, FONTS.get()[1] as usize, 1);
    }
}

/// Colours for edit boxes and lists.
pub fn field_colors(dc: HDC) -> LRESULT {
    let t = THEME.get();
    unsafe {
        SetTextColor(dc, rgb(t.text));
        SetBkColor(dc, rgb(t.panel));
        SetDCBrushColor(dc, rgb(t.panel));
        GetStockObject(DC_BRUSH) as LRESULT
    }
}

fn fill(dc: HDC, r: &RECT, c: u32) {
    unsafe {
        SetDCBrushColor(dc, rgb(c));
        FillRect(dc, r, GetStockObject(DC_BRUSH) as HBRUSH);
    }
}

/// Draws on `dc`, where `from` is the pixel of the page that ends up in its corner.
pub struct GdiPen {
    pub dc: HDC,
    pub from: [i32; 2],
}

impl GdiPen {
    fn pixels(&self, r: Rect) -> RECT {
        let at = |v: f32, k: usize| (v * scale()).round() as i32 - self.from[k];
        RECT { left: at(r[0], 0), top: at(r[1], 1), right: at(r[0] + r[2], 0), bottom: at(r[1] + r[3], 1) }
    }

    fn write(&self, r: Rect, text: &[u16], font: usize, color: u32, flags: u32) {
        unsafe {
            let old = SelectObject(self.dc, FONTS.get()[font] as _);
            SetBkMode(self.dc, TRANSPARENT as _);
            SetTextColor(self.dc, rgb(color));
            DrawTextW(self.dc, text.as_ptr(), -1, &mut self.pixels(r), DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | flags);
            SelectObject(self.dc, old);
        }
    }
}

impl Pen for GdiPen {
    fn shape(&mut self, r: Rect, corner: Corner, inside: Option<u32>, line: Option<(u32, f32, bool)>) {
        let r = self.pixels(r);
        if let (Corner::Round(0.0), Some(c), None) = (corner, inside, line) {
            return fill(self.dc, &r, c);
        }
        let width = line.map_or(0.0, |l| (l.1 * scale()).max(1.0));
        let (x, y) = (r.left as f32 + (width / 2.0).floor(), r.top as f32 + (width / 2.0).floor());
        let (w, h) = (((r.right - r.left - 1) as f32 - (width / 2.0).floor() * 2.0).max(1.0), ((r.bottom - r.top - 1) as f32 - (width / 2.0).floor() * 2.0).max(1.0));
        unsafe {
            let (mut g, mut path) = (ptr::null_mut(), ptr::null_mut());
            GdipCreateFromHDC(self.dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipCreatePath(FillModeAlternate, &mut path);
            match corner {
                Corner::Round(radius) => {
                    let d = (radius * scale() * 2.0).min(w).min(h).max(0.5);
                    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
                    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
                    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
                    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
                }
                Corner::Cut(size) => {
                    let c = (size * scale()).min(w / 2.0).min(h / 2.0);
                    // Lines that follow each other join up by themselves.
                    GdipAddPathLine(path, x, y, x + w - c, y);
                    GdipAddPathLine(path, x + w, y + c, x + w, y + h);
                    GdipAddPathLine(path, x + c, y + h, x, y + h - c);
                }
            }
            GdipClosePathFigure(path);
            if let Some(c) = inside {
                let mut brush = ptr::null_mut();
                GdipCreateSolidFill(0xFF00_0000 | c, &mut brush);
                GdipFillPath(g, brush as *mut _, path);
                GdipDeleteBrush(brush as *mut _);
            }
            if let Some((c, _, dashed)) = line {
                let mut pen = ptr::null_mut();
                GdipCreatePen1(0xFF00_0000 | c, width, UnitPixel, &mut pen);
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

    fn stroke(&mut self, a: [f32; 2], b: [f32; 2], color: u32, width: f32) {
        let thick = (width * scale()).round().max(1.0) as i32;
        let (p, q) = (self.pixels([a[0], a[1], 0.0, 0.0]), self.pixels([b[0], b[1], 0.0, 0.0]));
        if a[0] == b[0] || a[1] == b[1] {
            let (right, bottom) = if a[0] == b[0] { (p.left + thick, q.top) } else { (q.left, p.top + thick) };
            return fill(self.dc, &RECT { left: p.left, top: p.top, right, bottom }, color);
        }
        unsafe {
            let (mut g, mut pen) = (ptr::null_mut(), ptr::null_mut());
            GdipCreateFromHDC(self.dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipCreatePen1(0xFF00_0000 | color, width * scale(), UnitPixel, &mut pen);
            GdipDrawLine(g, pen, p.left as f32, p.top as f32, q.left as f32, q.top as f32);
            GdipDeletePen(pen);
            GdipDeleteGraphics(g);
        }
    }

    fn arc(&mut self, c: [f32; 2], radius: f32, width: f32, share: f32, round: bool, color: u32) {
        if share <= 0.0 {
            return;
        }
        let k = scale();
        unsafe {
            let (mut g, mut pen) = (ptr::null_mut(), ptr::null_mut());
            GdipCreateFromHDC(self.dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipCreatePen1(0xFF00_0000 | color, width * k, UnitPixel, &mut pen);
            if round {
                GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            }
            let (x, y, d) = ((c[0] - radius) * k - self.from[0] as f32, (c[1] - radius) * k - self.from[1] as f32, radius * 2.0 * k);
            GdipDrawArc(g, pen, x, y, d, d, -90.0, share.min(1.0) * 360.0);
            GdipDeletePen(pen);
            GdipDeleteGraphics(g);
        }
    }

    fn text(&mut self, r: Rect, text: &str, font: Font, color: u32, align: Align) {
        self.write(r, &wide(text), font as usize, color, DT_END_ELLIPSIS | match align { Align::Left => DT_LEFT, Align::Center => DT_CENTER, Align::Right => DT_RIGHT });
    }

    fn icon(&mut self, r: Rect, icon: char, big: bool, color: u32) {
        self.write(r, &wide(&icon.to_string()), if big { 6 } else { 5 }, color, DT_CENTER | DT_NOCLIP);
    }

    fn glass(&mut self, r: Rect, hot: bool, pressed: bool) {
        let (r, t) = (self.pixels(r), THEME.get());
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let pixels: Vec<u32> = rustydisk::glass::pill(w as usize, h as usize, scale(), t.dark, hot, pressed).iter().map(|c| {
            [(c[0], 16), (c[1], 8), (c[2], 0)].iter().fold(0, |all, (v, at)| all | (*v as u32 + (t.panel >> at & 0xFF) * (255 - c[3] as u32) / 255).min(255) << at)
        }).collect();
        unsafe {
            let mut info: BITMAPINFO = mem::zeroed();
            // Below zero means the first row is the top one.
            info.bmiHeader = BITMAPINFOHEADER { biSize: mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..info.bmiHeader };
            SetDIBitsToDevice(self.dc, r.left, r.top, w as u32, h as u32, 0, 0, 0, h as u32, pixels.as_ptr() as *const _, &info, DIB_RGB_COLORS);
        }
    }

    fn width(&mut self, text: &str, font: Font) -> f32 {
        unsafe {
            let old = SelectObject(self.dc, FONTS.get()[font as usize] as _);
            let (w, mut size) = (wide(text), mem::zeroed::<SIZE>());
            GetTextExtentPoint32W(self.dc, w.as_ptr(), w.len() as i32 - 1, &mut size);
            SelectObject(self.dc, old);
            size.cx as f32 / scale()
        }
    }
}

/// Draws into memory first, so nothing ever flickers.
fn buffered(dc: HDC, w: i32, h: i32, from: [i32; 2], draw: impl FnOnce(&mut GdiPen)) {
    unsafe {
        let memory = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, w, h);
        let old = SelectObject(memory, bmp as _);
        draw(&mut GdiPen { dc: memory, from });
        BitBlt(dc, 0, 0, w, h, memory, 0, 0, SRCCOPY);
        SelectObject(memory, old);
        DeleteObject(bmp as _);
        DeleteDC(memory);
    }
}

/// The main window behind its controls.
pub fn background(hwnd: HWND, dc: HDC) {
    let mut r: RECT = unsafe { mem::zeroed() };
    unsafe { GetClientRect(hwnd, &mut r) };
    if r.right > 0 && r.bottom > 0 {
        buffered(dc, r.right, r.bottom, [0, 0], |pen| BACK.with_borrow(|b| paint_back(pen, &THEME.get(), b, [0.0, 0.0, r.right as f32 / scale(), r.bottom as f32 / scale()])));
    }
}

/// A form has nothing but one colour behind its controls.
pub fn plain_background(hwnd: HWND, dc: HDC) {
    let mut r = unsafe { mem::zeroed() };
    unsafe { GetClientRect(hwnd, &mut r) };
    fill(dc, &r, THEME.get().back);
}

/// Draws a button or label. `main` says it is on the main window.
pub fn draw_item(d: &DRAWITEMSTRUCT, main: bool) {
    let (t, r) = (THEME.get(), d.rcItem);
    let face = Face::unpack(unsafe { GetWindowLongPtrW(d.hwndItem, GWLP_USERDATA) } as u64);
    let is = |bit| d.itemState & bit != 0;
    let off = !face.look.is_label() && is(ODS_DISABLED);
    let state = State { hot: HOT.get() == d.hwndItem && !off, pressed: is(ODS_SELECTED) && !face.look.is_label(), focus: is(ODS_FOCUS) && !is(ODS_NOFOCUSRECT), off };
    let mut at: RECT = unsafe { mem::zeroed() };
    unsafe {
        GetWindowRect(d.hwndItem, &mut at);
        MapWindowPoints(ptr::null_mut(), GetParent(d.hwndItem), &mut at as *mut _ as *mut POINT, 2);
    }
    let size = [r.right as f32 / scale(), r.bottom as f32 / scale()];
    buffered(d.hDC, r.right, r.bottom, [at.left, at.top], |pen| {
        let seen = [at.left as f32 / scale(), at.top as f32 / scale(), size[0] + 1.0, size[1] + 1.0];
        BACK.with_borrow(|b| paint_back(pen, &t, if main { b } else { &[] }, seen));
        pen.from = [0, -(state.pressed as i32)];
        paint(pen, SETTINGS.get().design, &t, face, &text_of(d.hwndItem), state, [0.0, 0.0, size[0], size[1]]);
    });
}

/// A line in the list of results, with a bar when it has a size.
pub fn draw_row(d: &DRAWITEMSTRUCT) {
    let (t, r, on) = (THEME.get(), d.rcItem, d.itemState & ODS_SELECTED != 0);
    if d.itemID == u32::MAX {
        return fill(d.hDC, &r, t.panel);
    }
    let text = unsafe {
        let mut b = vec![0u16; SendMessageW(d.hwndItem, LB_GETTEXTLEN, d.itemID as usize, 0).max(0) as usize + 1];
        let n = SendMessageW(d.hwndItem, LB_GETTEXT, d.itemID as usize, b.as_mut_ptr() as LPARAM).max(0) as usize;
        String::from_utf16_lossy(&b[..n])
    };
    let (w, h) = ((r.right - r.left) as f32 / scale(), (r.bottom - r.top) as f32 / scale());
    fill(d.hDC, &r, if on { t.accent } else { t.panel });
    let mut pen = GdiPen { dc: d.hDC, from: [-r.left, -r.top] };
    let mut left = 8.0;
    if d.itemData != NO_SHARE as usize {
        let sharp = matches!(SETTINGS.get().design, Design::Simple | Design::Hacker);
        let corner = Corner::Round(if sharp { 0.0 } else { 4.0 });
        pen.shape([8.0, h / 2.0 - 4.0, 90.0, 8.0], corner, Some(t.line), None);
        if d.itemData > 0 {
            pen.shape([8.0, h / 2.0 - 4.0, (d.itemData as f32 * 0.9).max(3.0), 8.0], corner, Some(if on { t.on_accent } else { t.used }), None);
        }
        left = 108.0;
    }
    pen.text([left, 0.0, w - left - 4.0, h], &text, Font::Text, if on { t.on_accent } else { t.text }, Align::Left);
    if d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0 {
        pen.shape([1.0, 1.0, w - 2.0, h - 2.0], Corner::Round(0.0), None, Some((if on { t.on_accent } else { t.text }, 1.0, false)));
    }
}

/// Where the moving part of a progress bar is now. It stands still when the person turned animations off.
pub fn moving() -> u8 {
    let mut on = 1;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut _, 0) };
    if on == 0 { 50 } else { (unsafe { GetTickCount64() } / 18 % 100) as u8 }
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
    let on = unsafe { SendMessageW(d.hdr.hwndFrom, BM_GETCHECK, 0, 0) } == 1;
    fill(d.hdc, &d.rc, t.back);
    let mut pen = GdiPen { dc: d.hdc, from: [0, 0] };
    let (w, h) = (d.rc.right as f32 / scale(), d.rc.bottom as f32 / scale());
    let corner = Corner::Round(if matches!(SETTINGS.get().design, Design::Simple | Design::Hacker) { 0.0 } else { 3.0 });
    let mark = [1.0, (h - 16.0) / 2.0, 16.0, 16.0];
    pen.shape(mark, corner, Some(if on { t.accent } else { t.panel }), Some((if on { t.accent } else { t.muted }, 1.0, false)));
    if on {
        pen.icon(mark, '\u{E73E}', false, t.on_accent);
    }
    pen.text([26.0, 0.0, w - 26.0, h], &text_of(d.hdr.hwndFrom), Font::Text, t.text, Align::Left);
    if d.uItemState & CDIS_FOCUS != 0 {
        pen.shape([0.0, 0.0, w, h], corner, None, Some((t.text, 1.0, false)));
    }
    CDRF_SKIPDEFAULT as _
}

/// A line in a right-click menu.
pub struct Item {
    pub icon: char,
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
        let brush = CreateSolidBrush(rgb(THEME.get().panel));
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
    let dc = unsafe { GetDC(hwnd) };
    let words = GdiPen { dc, from: [0, 0] }.width(&item.text, Font::Text);
    unsafe { ReleaseDC(hwnd, dc) };
    // Windows adds some room of its own for a check mark.
    (m.itemWidth, m.itemHeight) = (((words + 44.0) * scale()) as u32, px(32) as u32);
}

pub fn draw_menu(d: &DRAWITEMSTRUCT) {
    let (t, r, hot) = (THEME.get(), d.rcItem, d.itemState & ODS_SELECTED != 0);
    let item = unsafe { &*(d.itemData as *const Item) };
    let marked = hot && t.plain;
    fill(d.hDC, &r, if marked { t.accent } else if hot { t.raised } else { t.panel });
    let ink = if marked { t.on_accent } else if item.danger { t.danger } else { t.text };
    let mut pen = GdiPen { dc: d.hDC, from: [-r.left, -r.top] };
    let (w, h) = ((r.right - r.left) as f32 / scale(), (r.bottom - r.top) as f32 / scale());
    pen.icon([12.0, 0.0, 16.0, h], item.icon, false, ink);
    pen.text([40.0, 0.0, w - 40.0, h], &item.text, Font::Text, ink, Align::Left);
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
