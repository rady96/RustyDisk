//! The looks the app can take. Each one places and draws everything in its own way. The windows of the app only say
//! what is on the page, and lend a pen to draw it with.

use crate::charts::{Charts, NO_SHARE};

pub type Rect = [f32; 4];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Design {
    Rusty,
    Apple,
    Windows,
    Simple,
    Hacker,
}

impl Design {
    pub const ALL: [Design; 5] = [Design::Rusty, Design::Apple, Design::Windows, Design::Simple, Design::Hacker];

    pub fn name(self) -> &'static str {
        match self { Design::Rusty => "RustyDisk", Design::Apple => "Apple", Design::Windows => "Windows", Design::Simple => "Simple", Design::Hacker => "Hacker" }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    System,
    Light,
    Dark,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::System, Mode::Light, Mode::Dark];

    pub fn name(self) -> &'static str {
        match self { Mode::System => "Same as system", Mode::Light => "Light", Mode::Dark => "Dark" }
    }
}

pub const SIZES: [u32; 3] = [100, 115, 130];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub design: Design,
    pub mode: Mode,
    /// Size of everything, in percent.
    pub size: u32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { design: Design::Rusty, mode: Mode::System, size: 100 }
    }
}

impl Settings {
    /// Anything missing or unknown keeps its normal value.
    pub fn read(text: &str) -> Settings {
        let mut s = Settings::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match key {
                "theme" => s.design = Design::ALL.into_iter().find(|d| d.name() == value).unwrap_or(s.design),
                "appearance" => s.mode = Mode::ALL.into_iter().find(|m| m.name() == value).unwrap_or(s.mode),
                "size" => s.size = SIZES.into_iter().find(|n| n.to_string() == value).unwrap_or(s.size),
                _ => {}
            }
        }
        s
    }

    /// Lets a debug build show any theme without changing what the person chose.
    pub fn forced() -> Option<Settings> {
        if cfg!(debug_assertions) { std::env::var("RUSTYDISK_SETTINGS").ok().map(|s| Settings::read(&s)) } else { None }
    }

    pub fn write(&self) -> String {
        format!("theme={}\nappearance={}\nsize={}\n", self.design.name(), self.mode.name(), self.size)
    }
}

/// Colours as 0xRRGGBB.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub back: u32,
    pub panel: u32,
    pub raised: u32,
    pub line: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub on_accent: u32,
    /// The accent when it is a thin shape or words instead of a filled button.
    pub accent_ink: u32,
    pub used: u32,
    pub danger: u32,
    pub dark: bool,
    /// The system asks for few colours and no decoration.
    pub plain: bool,
}

pub fn palette(design: Design, dark: bool) -> Palette {
    let p = |c: [u32; 11], dark| Palette {
        back: c[0], panel: c[1], raised: c[2], line: c[3], text: c[4], muted: c[5], accent: c[6], on_accent: c[7], accent_ink: c[8], used: c[9], danger: c[10], dark, plain: false,
    };
    match (design, dark) {
        (Design::Rusty, false) => p([0xF6F6F7, 0xFFFFFF, 0xEAEAED, 0xD9D9DE, 0x18181B, 0x5A5A64, 0xB93A0A, 0xFFFFFF, 0xB93A0A, 0x3A6EA5, 0xB3261E], false),
        (Design::Rusty, true) => p([0x151517, 0x1D1D20, 0x2A2A2E, 0x3A3A40, 0xF5F5F5, 0xA6A6AE, 0xC2410C, 0xFFFFFF, 0xF08A5D, 0x6FA3DB, 0xFF8A80], true),
        (Design::Apple, false) => p([0xF2F2F5, 0xFFFFFF, 0xE5E5EA, 0xD5D5DA, 0x1D1D1F, 0x5F5F65, 0x0066CC, 0xFFFFFF, 0x0061C2, 0x0A84FF, 0xC4001A], false),
        (Design::Apple, true) => p([0x1C1C1E, 0x2A2A2D, 0x3A3A3D, 0x48484B, 0xF5F5F7, 0xB0B0B6, 0x0A69D6, 0xFFFFFF, 0x62B0FF, 0x0A84FF, 0xFF8078], true),
        (Design::Windows, false) => p([0xF3F3F3, 0xFBFBFB, 0xE6E6E6, 0xD8D8D8, 0x1A1A1A, 0x5C5C5C, 0x005FB8, 0xFFFFFF, 0x005FB8, 0x0067C0, 0xB3261E], false),
        (Design::Windows, true) => p([0x202020, 0x2B2B2B, 0x393939, 0x484848, 0xFFFFFF, 0xC5C5C5, 0x60CDFF, 0x00263D, 0x60CDFF, 0x4CA6E8, 0xFF99A4], true),
        (Design::Simple, false) => p([0xFFFFFF, 0xFFFFFF, 0xF0F0F0, 0xDEDEDE, 0x111111, 0x5E5E5E, 0x111111, 0xFFFFFF, 0x111111, 0x111111, 0xB00020], false),
        (Design::Simple, true) => p([0x101010, 0x101010, 0x232323, 0x363636, 0xF4F4F4, 0xA8A8A8, 0xF4F4F4, 0x101010, 0xF4F4F4, 0xF4F4F4, 0xFF8A80], true),
        (Design::Hacker, _) => p([0x07090B, 0x0E1418, 0x1A242B, 0x33454F, 0xEAF6F3, 0x93A9B0, 0xC6FF1A, 0x0B0F00, 0xC6FF1A, 0x1FD6E5, 0xFF6B4A], true),
    }
}

/// Which colour of the palette to use.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ink {
    Panel,
    Line,
    Accent,
    Used,
}

fn ink(p: &Palette, i: Ink) -> u32 {
    match i { Ink::Panel => p.panel, Ink::Line => p.line, Ink::Accent => p.accent_ink, Ink::Used => p.used }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Corner {
    Round(f32),
    /// Cuts off the top right and bottom left corners.
    Cut(f32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Font {
    Small,
    Text,
    Strong,
    Title,
    Head,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Draws in the units the page is laid out in.
pub trait Pen {
    /// `line` is a colour, a width and whether it is dashed.
    fn shape(&mut self, r: Rect, corner: Corner, fill: Option<u32>, line: Option<(u32, f32, bool)>);
    fn stroke(&mut self, from: [f32; 2], to: [f32; 2], color: u32, width: f32);
    /// Part of a circle, clockwise from the top. `share` is 1 for all of it.
    fn arc(&mut self, center: [f32; 2], radius: f32, width: f32, share: f32, round: bool, color: u32);
    /// One line of text, centred from top to bottom and shortened if it does not fit.
    fn text(&mut self, r: Rect, text: &str, font: Font, color: u32, align: Align);
    fn icon(&mut self, r: Rect, icon: char, big: bool, color: u32);
    fn glass(&mut self, r: Rect, hot: bool, pressed: bool);
    fn width(&mut self, text: &str, font: Font) -> f32;
}

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum Look {
    Head,
    Title,
    Note,
    Status,
    Bar,
    Columns,
    Tab,
    Coffee,
    Button,
    Primary,
    Disk,
    /// A partition as a box, a slice of a bar, or a line in a list.
    Part,
    Slice,
    Row,
    Tool,
    Preview,
    Option,
    Gauge,
}

const LOOKS: [Look; 18] = [
    Look::Head, Look::Title, Look::Note, Look::Status, Look::Bar, Look::Columns, Look::Tab, Look::Coffee, Look::Button, Look::Primary, Look::Disk, Look::Part, Look::Slice, Look::Row,
    Look::Tool, Look::Preview, Look::Option, Look::Gauge,
];

impl Look {
    /// Shown only, so it cannot be pressed.
    pub fn is_label(self) -> bool {
        matches!(self, Look::Head | Look::Title | Look::Note | Look::Status | Look::Bar | Look::Columns | Look::Gauge)
    }
}

/// Everything about an item's looks except its words. Small enough to be kept in one number.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Face {
    pub look: Look,
    pub icon: char,
    pub selected: bool,
    pub danger: bool,
    /// Unallocated space instead of a partition, or progress that cannot be known.
    pub empty: bool,
    /// How full it is, from 0 to 100. For unknown progress, how far the moving part is.
    pub full: u8,
    /// Tells neighbours apart, and picks the design of a preview.
    pub tint: u8,
}

impl Face {
    pub fn new(look: Look) -> Face {
        Face { look, icon: '\0', selected: false, danger: false, empty: false, full: 0, tint: 0 }
    }

    pub fn pack(self) -> u64 {
        self.look as u64 | (self.selected as u64) << 8 | (self.danger as u64) << 9 | (self.empty as u64) << 10 | (self.full as u64) << 16 | (self.tint as u64) << 24 | (self.icon as u64) << 32
    }

    pub fn unpack(n: u64) -> Face {
        Face {
            look: LOOKS[(n & 0xFF) as usize % LOOKS.len()], selected: n >> 8 & 1 == 1, danger: n >> 9 & 1 == 1, empty: n >> 10 & 1 == 1, full: (n >> 16) as u8, tint: (n >> 24) as u8,
            icon: char::from_u32((n >> 32) as u32).unwrap_or('\0'),
        }
    }
}

pub struct Item<A> {
    pub face: Face,
    pub text: String,
    pub act: Option<A>,
    pub at: Rect,
    pub on: bool,
}

/// Decoration behind the items.
#[derive(Clone, PartialEq, Debug)]
pub enum Back {
    Panel(Rect, Corner, bool),
    Line([f32; 2], [f32; 2], Ink),
    /// Values from 0 to 1. The last says whether to draw them as columns.
    Graph(Rect, Vec<f32>, bool),
    /// Fine lines over the whole window, like an old monitor.
    Scan(f32, f32),
}

/// A button: its words, icon and what it does. The last says whether it destroys data.
pub type Button<A> = (&'static str, char, A, bool);

pub struct PartRow<A> {
    pub title: String,
    pub fs: String,
    pub len: u64,
    pub size: String,
    /// Such as "12 GB free", or nothing if unknown.
    pub free: String,
    pub full: u8,
    pub empty: bool,
    pub selected: bool,
    pub act: A,
}

pub struct DiskRow<A> {
    pub name: String,
    pub model: String,
    pub info: String,
    pub icon: char,
    pub selected: bool,
    pub act: A,
    pub parts: Vec<PartRow<A>>,
}

pub struct Disks<A> {
    pub rows: Vec<DiskRow<A>>,
    /// The first disk shown.
    pub scroll: usize,
    pub earlier: Button<A>,
    pub later: Button<A>,
    pub picked: String,
    pub actions: Vec<Button<A>>,
    pub waiting: Vec<String>,
    pub wait: A,
    pub undo: Button<A>,
    pub apply: Button<A>,
}

pub struct Tools<A> {
    pub note: &'static str,
    /// Name, what it does, icon and action.
    pub tools: Vec<(&'static str, &'static str, char, A)>,
    pub chosen: Vec<Button<A>>,
    pub charts: Charts,
    /// There is a list of results to show.
    pub results: bool,
}

impl<A> Tools<A> {
    /// There is more on the page than the tools, so they should not take all of it.
    fn busy(&self) -> bool {
        self.results || self.charts != Charts::default()
    }
}

pub struct Options<A> {
    pub now: Settings,
    pub change: fn(Settings) -> A,
    pub links: Vec<Button<A>>,
    pub about: String,
}

pub enum Body<A> {
    Disks(Disks<A>),
    Tools(Tools<A>),
    Options(Options<A>),
}

pub struct Page<A> {
    pub tabs: Vec<(&'static str, char, A)>,
    pub tab: usize,
    pub tabs_on: bool,
    pub coffee: Option<Button<A>>,
    pub refresh: Button<A>,
    pub body: Body<A>,
    pub status: String,
    pub status_icon: char,
    pub busy: bool,
    pub done: Option<u8>,
    /// Runs from 0 to 99 over and over, for work that cannot say how far it is.
    pub moving: u8,
    pub cancel: Option<Button<A>>,
}

pub struct View<A> {
    pub items: Vec<Item<A>>,
    pub back: Vec<Back>,
    pub results: Option<Rect>,
}

/// Shares `room` between items by size, but gives each at least `least`.
fn shares(sizes: &[u64], room: f32, least: f32) -> Vec<f32> {
    let n = sizes.len().max(1) as f32;
    let least = least.min(room / n).max(1.0);
    let total = sizes.iter().map(|s| *s as f64).sum::<f64>().max(1.0);
    let spare = (room - least * n).max(0.0) as f64;
    sizes.iter().map(|s| least + (spare * *s as f64 / total) as f32).collect()
}

struct Maker<'a, A> {
    items: Vec<Item<A>>,
    back: Vec<Back>,
    pen: &'a mut dyn Pen,
    /// Nothing can be pressed while a job runs.
    on: bool,
    design: Design,
}

impl<A: Copy> Maker<'_, A> {
    fn add(&mut self, look: Look, icon: char, text: impl Into<String>, act: Option<A>, at: Rect) -> &mut Item<A> {
        let on = self.on || look.is_label() || matches!(look, Look::Disk | Look::Part | Look::Slice | Look::Row);
        self.items.push(Item { face: Face { icon, ..Face::new(look) }, text: text.into(), act, at, on });
        self.items.last_mut().unwrap()
    }

    fn label(&mut self, look: Look, text: impl Into<String>, at: Rect) {
        self.add(look, '\0', text, None, at);
    }

    fn button(&mut self, b: &Button<A>, at: Rect) -> &mut Item<A> {
        let i = self.add(Look::Button, b.1, b.0, Some(b.2), at);
        i.face.danger = b.3;
        i
    }

    /// Room for the words, the icon and the edges.
    fn room_for(&mut self, text: &str) -> f32 {
        let words = self.pen.width(text, Font::Strong).ceil();
        match self.design { Design::Simple => words + 8.0, Design::Hacker => words + 50.0, _ => words + 52.0 }
    }

    /// Buttons that wrap onto new lines. Returns where the next thing can start.
    fn flow(&mut self, list: &[Button<A>], left: f32, right: f32, mut y: f32, tall: f32) -> f32 {
        let gap = if self.design == Design::Simple { 18.0 } else { 8.0 };
        let mut x = left;
        for b in list {
            let w = if tall > 50.0 { (self.pen.width(b.0, Font::Small).ceil() + 20.0).max(76.0) } else { self.room_for(b.0) };
            if x + w > right && x > left {
                (x, y) = (left, y + tall + 6.0);
            }
            self.button(b, [x, y, w, tall]);
            x += w + gap;
        }
        if list.is_empty() { y } else { y + tall + 6.0 }
    }

    fn part(&mut self, look: Look, p: &PartRow<A>, tint: usize, at: Rect) {
        let text = match (look, p.empty) {
            (Look::Row, _) => [p.title.as_str(), &p.size, &p.fs, &p.free].join("\n"),
            (_, true) => format!("{}\n{}", p.title, p.size),
            _ => format!("{}\n{} {}\n{}", p.title, p.size, p.fs, p.free),
        };
        let i = self.add(look, '\0', text.trim_end(), Some(p.act), at);
        i.face = Face { selected: p.selected, empty: p.empty, full: p.full, tint: tint as u8, ..i.face };
    }

    fn disk(&mut self, d: &DiskRow<A>, at: Rect) {
        let i = self.add(Look::Disk, d.icon, format!("{}\n{}\n{}", d.name, d.model, d.info), Some(d.act), at);
        i.face.selected = d.selected;
    }

    fn slices(&mut self, look: Look, d: &DiskRow<A>, at: Rect, gap: f32, least: f32) {
        let room = at[2] - gap * d.parts.len().saturating_sub(1) as f32;
        let mut x = at[0];
        for (n, (p, w)) in d.parts.iter().zip(shares(&d.parts.iter().map(|p| p.len).collect::<Vec<_>>(), room, least)).enumerate() {
            self.part(look, p, n, [x, at[1], w, at[3]]);
            x += w + gap;
        }
    }

    /// What still has to be applied. It sits above `bottom`, and says where it starts.
    fn waiting(&mut self, d: &Disks<A>, left: f32, right: f32, bottom: f32) -> f32 {
        if d.waiting.is_empty() {
            return bottom;
        }
        let shown = &d.waiting[d.waiting.len().saturating_sub(4)..];
        let tall = 50.0 + shown.len() as f32 * 20.0;
        let y = bottom - tall;
        let inside = if self.design == Design::Simple { 0.0 } else { 12.0 };
        if inside > 0.0 && self.design != Design::Rusty {
            let corner = match self.design { Design::Apple => Corner::Round(14.0), Design::Hacker => Corner::Cut(12.0), _ => Corner::Round(6.0) };
            self.back.push(Back::Panel([left, y - 4.0, right - left, tall], corner, true));
        }
        let (left, right) = if self.design == Design::Rusty { (left, right) } else { (left + inside, right - inside) };
        let (a, u) = (self.room_for(d.apply.0).max(110.0), self.room_for(d.undo.0));
        self.add(Look::Title, '\0', format!("Waiting for Apply ({})", d.waiting.len()), Some(d.wait), [left, y + 4.0, right - left - a - u - 16.0, 32.0]);
        self.button(&d.undo, [right - a - u - 8.0, y + 4.0, u, 32.0]);
        self.add(Look::Primary, d.apply.1, d.apply.0, Some(d.apply.2), [right - a, y + 4.0, a, 32.0]);
        self.add(Look::Note, '\0', shown.join("\n"), Some(d.wait), [left, y + 40.0, right - left, shown.len() as f32 * 20.0]);
        y - 10.0
    }

    /// The line that says what is going on.
    fn status(&mut self, p: &Page<A>, left: f32, right: f32, y: f32) {
        let w = p.cancel.as_ref().map_or(0.0, |c| self.room_for(c.0).max(96.0));
        if let (Some(c), true) = (&p.cancel, w > 0.0) {
            self.button(c, [right - w, y - 2.0, w, 32.0]).on = true;
        }
        let room = right - left - if w > 0.0 { w + 12.0 } else { 0.0 };
        self.add(Look::Status, p.status_icon, p.status.as_str(), None, [left, y, room, 26.0]);
        if p.busy {
            let i = self.add(Look::Bar, '\0', "", None, [left, y - 10.0, room, 8.0]);
            (i.face.full, i.face.empty) = (p.done.unwrap_or(p.moving), p.done.is_none());
        }
    }

    fn head(&mut self, p: &Page<A>, left: f32, right: f32, y: f32) {
        let w = self.room_for(p.refresh.0);
        self.label(Look::Head, p.tabs[p.tab].0, [left, y, (right - left - w - 8.0).min(360.0), 38.0]);
        self.button(&p.refresh, [right - w, y + 2.0, w, 34.0]);
    }

    fn pager(&mut self, d: &Disks<A>, left: f32, y: f32, last: usize) {
        let (a, b) = (self.room_for(d.earlier.0), self.room_for(d.later.0));
        self.button(&d.earlier, [left, y, a, 28.0]).on &= d.scroll > 0;
        self.button(&d.later, [left + a + 8.0, y, b, 28.0]).on &= last < d.rows.len();
    }

    /// What can be done with results, and where they go. Returns the list's place.
    fn results(&mut self, t: &Tools<A>, left: f32, right: f32, y: f32, bottom: f32) -> Option<Rect> {
        let mut y = self.flow(&t.chosen, left, right, y, 34.0) + 2.0;
        // The list keeps enough lines to be useful.
        let list = if t.results { 80.0 } else { 0.0 };
        let graph = t.charts.graph.as_ref().map_or(0.0, |_| 132.0);
        let tall = if bottom - y >= 92.0 + graph + list { 84.0 } else { 48.0 };
        let across = ((right - left + 10.0) / 260.0).floor().max(1.0);
        let each = ((right - left + 10.0) / across - 10.0).min(300.0);
        for line in t.charts.gauges.chunks(across as usize) {
            if y + tall > bottom - graph - list {
                break;
            }
            for (n, g) in line.iter().enumerate() {
                let i = self.add(Look::Gauge, '\0', format!("{}\n{}\n{}", g.title, g.value, g.note), None, [left + n as f32 * (each + 10.0), y, each, tall]);
                (i.face.full, i.face.danger) = (g.full, g.bad);
            }
            y += tall + 8.0;
            if t.results || graph > 0.0 {
                break;
            }
        }
        if let Some(g) = t.charts.graph.as_ref().filter(|_| bottom - y >= graph + list) {
            let tall = if t.results { graph } else { (bottom - y).min(230.0) };
            let plot = [left + 84.0, y + 28.0, right - left - 88.0, tall - 54.0];
            let high = g.points.iter().fold(0f32, |a, b| a.max(*b)).max(1.0);
            self.label(Look::Title, g.title.as_str(), [left, y, right - left, 22.0]);
            self.label(Look::Note, format!("{high:.0} {}", g.unit), [left, plot[1] - 4.0, 80.0, 20.0]);
            self.label(Look::Note, "0", [left, plot[1] + plot[3] - 14.0, 80.0, 18.0]);
            let end = self.pen.width(g.ends[1], Font::Text).ceil() + 4.0;
            self.label(Look::Note, g.ends[0], [plot[0], plot[1] + plot[3] + 4.0, 200.0, 20.0]);
            self.label(Look::Note, g.ends[1], [right - end, plot[1] + plot[3] + 4.0, end, 20.0]);
            self.back.push(Back::Graph(plot, g.points.iter().map(|p| p / high).collect(), self.design == Design::Hacker));
            y += tall + 6.0;
        }
        t.results.then_some([left, y, right - left, (bottom - y).max(48.0)])
    }

    fn options(&mut self, o: &Options<A>, left: f32, right: f32, mut y: f32) {
        let (gap, n) = (12.0, Design::ALL.len() as f32);
        let w = ((right - left - gap * (n - 1.0)) / n).min(200.0).floor();
        let choice = |m: &mut Self, look, text: &str, s: Settings, at| {
            let i = m.add(look, '\0', text, Some((o.change)(s)), at);
            i.face.selected = s == o.now;
            i.face.tint = Design::ALL.iter().position(|d| *d == s.design).unwrap() as u8;
        };
        self.label(Look::Title, "Theme", [left, y, right - left, 24.0]);
        for (i, design) in Design::ALL.into_iter().enumerate() {
            choice(self, Look::Preview, design.name(), Settings { design, ..o.now }, [left + i as f32 * (w + gap), y + 30.0, w, w * 0.62 + 30.0]);
        }
        y += w * 0.62 + 78.0;
        self.label(Look::Title, "Light or dark", [left, y, right - left, 24.0]);
        if o.now.design == Design::Hacker {
            self.label(Look::Note, "This theme is always dark.", [left, y + 30.0, right - left, 32.0]);
        } else {
            for (i, mode) in Mode::ALL.into_iter().enumerate() {
                choice(self, Look::Option, mode.name(), Settings { mode, ..o.now }, [left + i as f32 * 148.0, y + 30.0, 144.0, 32.0]);
            }
        }
        y += 78.0;
        self.label(Look::Title, "Size of text and buttons", [left, y, right - left, 24.0]);
        for (i, (size, name)) in SIZES.into_iter().zip(["Normal", "Large", "Extra large"]).enumerate() {
            choice(self, Look::Option, name, Settings { size, ..o.now }, [left + i as f32 * 148.0, y + 30.0, 144.0, 32.0]);
        }
        y += 78.0;
        self.label(Look::Title, "About", [left, y, 360.0, 24.0]);
        self.label(Look::Note, o.about.as_str(), [left, y + 26.0, 360.0, 22.0]);
        for b in &o.links {
            let w = self.room_for(b.0);
            self.button(b, [right - w, y + 8.0, w, 34.0]);
        }
    }
}

/// Places everything on a page. `w` and `h` are the size of the window.
pub fn arrange<A: Copy>(design: Design, p: &Page<A>, w: f32, h: f32, pen: &mut dyn Pen) -> View<A> {
    let mut m = Maker { items: vec![], back: vec![], pen, on: !p.busy, design };
    let results = match design {
        Design::Rusty => rusty(&mut m, p, w, h),
        Design::Apple => apple(&mut m, p, w, h),
        Design::Windows => windows(&mut m, p, w, h),
        Design::Simple => simple(&mut m, p, w, h),
        Design::Hacker => hacker(&mut m, p, w, h),
    };
    View { items: m.items, back: m.back, results }
}

fn tabs<A: Copy>(m: &mut Maker<A>, p: &Page<A>, mut at: impl FnMut(&mut Maker<A>, usize, &str) -> Rect) {
    for (i, (name, icon, act)) in p.tabs.iter().enumerate() {
        let at = at(m, i, name);
        let t = m.add(Look::Tab, *icon, *name, Some(*act), at);
        (t.face.selected, t.on) = (i == p.tab, p.tabs_on);
    }
}

fn coffee<A: Copy>(m: &mut Maker<A>, p: &Page<A>, at: Rect) {
    if let Some(c) = &p.coffee {
        m.add(Look::Coffee, c.1, c.0, Some(c.2), at).on = true;
    }
}

/// A menu on the left, and every disk as a row of boxes.
fn rusty<A: Copy>(m: &mut Maker<A>, p: &Page<A>, w: f32, h: f32) -> Option<Rect> {
    const SIDE: f32 = 184.0;
    m.back.push(Back::Panel([-1.0, -1.0, SIDE + 1.0, h + 2.0], Corner::Round(0.0), true));
    tabs(m, p, |_, i, _| [12.0, 16.0 + i as f32 * 44.0, SIDE - 24.0, 40.0]);
    coffee(m, p, [12.0, h - 58.0, SIDE - 24.0, 46.0]);
    let (left, right, bottom) = (SIDE + 24.0, w - 24.0, h - 60.0);
    m.head(p, left, right, 15.0);
    m.status(p, left, right, h - 38.0);
    match &p.body {
        Body::Disks(d) => {
            let row = 98.0;
            let top = m.waiting(d, left, right, bottom);
            // How many lines the actions take is known only after placing them, so they move down afterwards.
            let from = m.items.len();
            m.label(Look::Title, d.picked.as_str(), [left, 8.0, right - left, 24.0]);
            let room = top - 68.0 - m.flow(&d.actions, left, right, 40.0, 34.0);
            let placed = m.items.len();
            let fit = (room / row).max(1.0) as usize;
            let fit = if d.rows.len() > fit { ((room - 36.0) / row).max(1.0) as usize } else { fit };
            let first = d.scroll.min(d.rows.len().saturating_sub(fit));
            let mut y = 68.0;
            for r in d.rows.iter().skip(first).take(fit) {
                m.disk(r, [left, y, 240.0, row - 10.0]);
                m.slices(Look::Part, r, [left + 248.0, y, right - left - 248.0, row - 10.0], 4.0, 112.0);
                y += row;
            }
            if d.rows.len() > fit {
                m.pager(d, left, y, first + fit);
                y += 36.0;
            }
            m.items[from..placed].iter_mut().for_each(|i| i.at[1] += y);
            None
        }
        Body::Tools(t) => {
            m.label(Look::Note, t.note, [left, 54.0, right - left, 24.0]);
            let across = ((right - left + 10.0) / 270.0).floor().clamp(1.0, 3.0);
            let each = (right - left - 10.0 * (across - 1.0)) / across;
            let tall = if t.busy() && h < 720.0 { 46.0 } else { 66.0 };
            for (i, (name, what, icon, act)) in t.tools.iter().enumerate() {
                let (x, y) = (i % across as usize, i / across as usize);
                m.add(Look::Tool, *icon, format!("{name}\n{what}"), Some(*act), [left + x as f32 * (each + 10.0), 90.0 + y as f32 * (tall + 10.0), each, tall]);
            }
            let y = 96.0 + t.tools.len().div_ceil(across as usize) as f32 * (tall + 10.0);
            m.results(t, left, right, y, bottom)
        }
        Body::Options(o) => {
            m.options(o, left, right, 72.0);
            None
        }
    }
}

/// A floating side bar with the disks inside it, and one disk at a time with a large bar and what it means.
fn apple<A: Copy>(m: &mut Maker<A>, p: &Page<A>, w: f32, h: f32) -> Option<Rect> {
    let side = [10.0, 10.0, 226.0, h - 20.0];
    m.back.push(Back::Panel(side, Corner::Round(18.0), true));
    tabs(m, p, |_, i, _| [20.0, 22.0 + i as f32 * 33.0, 206.0, 30.0]);
    coffee(m, p, [20.0, h - 64.0, 206.0, 46.0]);
    let (left, right, bottom) = (260.0, w - 24.0, h - 52.0);
    m.head(p, left, right, 16.0);
    m.status(p, left, right, h - 36.0);
    match &p.body {
        Body::Disks(d) => {
            // The side bar lists every disk and what is on it.
            let mut y = 30.0 + p.tabs.len() as f32 * 33.0;
            m.back.push(Back::Line([24.0, y - 3.0], [222.0, y - 3.0], Ink::Line));
            m.label(Look::Note, "Disks", [28.0, y, 180.0, 22.0]);
            y += 24.0;
            let end = h - 72.0;
            let room = |y: f32, d: &[DiskRow<A>]| y + d.iter().map(|d| 27.0 * (1 + d.parts.len()) as f32).sum::<f32>() <= end;
            let first = if room(y, &d.rows) { 0 } else { d.scroll.min(d.rows.len().saturating_sub(1)) };
            let end = if room(y, &d.rows) { end } else { end - 34.0 };
            let mut last = d.rows.len();
            'all: for (n, r) in d.rows.iter().enumerate().skip(first) {
                if y + 27.0 > end {
                    last = n;
                    break;
                }
                let i = m.add(Look::Row, r.icon, r.name.as_str(), Some(r.act), [20.0, y, 206.0, 25.0]);
                i.face.selected = r.selected;
                y += 27.0;
                for q in &r.parts {
                    if y + 27.0 > end {
                        last = n + 1;
                        break 'all;
                    }
                    let i = m.add(Look::Row, '\0', q.title.as_str(), Some(q.act), [44.0, y, 182.0, 25.0]);
                    (i.face.selected, i.face.empty) = (q.selected, q.empty);
                    y += 27.0;
                }
            }
            if end < h - 72.0 {
                m.button(&d.earlier, [20.0, end + 4.0, 100.0, 28.0]).on &= first > 0;
                m.button(&d.later, [126.0, end + 4.0, 100.0, 28.0]).on &= last < d.rows.len();
            }
            // The rest of the window is about one disk.
            let top = m.waiting(d, left, right, bottom);
            let Some(r) = d.rows.iter().find(|r| r.selected || r.parts.iter().any(|q| q.selected)).or(d.rows.get(first)) else {
                m.label(Look::Title, d.picked.as_str(), [left, 72.0, right - left, 24.0]);
                m.flow(&d.actions, left, right, 104.0, 58.0);
                return None;
            };
            m.back.push(Back::Panel([left, 66.0, right - left, 152.0], Corner::Round(18.0), true));
            m.disk(r, [left + 12.0, 76.0, right - left - 24.0, 60.0]);
            m.slices(Look::Slice, r, [left + 20.0, 148.0, right - left - 40.0, 52.0], 2.0, 26.0);
            let across = ((right - left) / 230.0).floor().clamp(1.0, 4.0) as usize;
            let each = (right - left - 10.0 * (across - 1) as f32) / across as f32;
            // How many lines the actions take is known only after placing them, so they move down afterwards.
            let from = m.items.len();
            m.label(Look::Title, d.picked.as_str(), [left, 0.0, right - left, 24.0]);
            let tall = m.flow(&d.actions, left, right, 30.0, if h < 640.0 { 34.0 } else { 58.0 });
            // The side bar names them all as well, so they can make room.
            let lines = r.parts.len().div_ceil(across).min(((top - 236.0 - tall) / 62.0).max(0.0) as usize);
            m.items[from..].iter_mut().for_each(|i| i.at[1] += 236.0 + lines as f32 * 62.0);
            for (n, q) in r.parts.iter().enumerate().take(lines * across) {
                m.part(Look::Part, q, n, [left + (n % across) as f32 * (each + 10.0), 228.0 + (n / across) as f32 * 62.0, each, 56.0]);
            }
            None
        }
        Body::Tools(t) => {
            m.label(Look::Note, t.note, [left, 54.0, right - left, 24.0]);
            // Results need the room, so then the list becomes two columns.
            let across = if t.busy() || t.tools.len() as f32 * 54.0 > bottom - 90.0 { 2 } else { 1 };
            let (each, lines) = ((right - left) / across as f32, t.tools.len().div_ceil(across));
            m.back.push(Back::Panel([left, 88.0, right - left, lines as f32 * 54.0], Corner::Round(14.0), true));
            for (i, (name, what, icon, act)) in t.tools.iter().enumerate() {
                let (x, y) = (left + (i % across) as f32 * each, 88.0 + (i / across) as f32 * 54.0);
                m.add(Look::Tool, *icon, format!("{name}\n{what}"), Some(*act), [x + 5.0, y + 3.0, each - 10.0, 48.0]).face.tint = i as u8;
                if i / across > 0 {
                    m.back.push(Back::Line([x + 58.0, y], [x + each - 12.0, y], Ink::Line));
                }
            }
            m.results(t, left, right, 100.0 + lines as f32 * 54.0, bottom)
        }
        Body::Options(o) => {
            m.back.push(Back::Panel([left, 62.0, right - left, h - 62.0 - 48.0], Corner::Round(18.0), true));
            m.options(o, left + 20.0, right - 20.0, 76.0);
            None
        }
    }
}

/// A narrow rail, a command bar, a table of volumes and the map of the disks below it.
fn windows<A: Copy>(m: &mut Maker<A>, p: &Page<A>, w: f32, h: f32) -> Option<Rect> {
    const RAIL: f32 = 80.0;
    tabs(m, p, |_, i, _| [6.0, 10.0 + i as f32 * 62.0, RAIL - 12.0, 58.0]);
    m.back.push(Back::Panel([RAIL, 8.0, w - RAIL + 12.0, h], Corner::Round(8.0), true));
    let (left, right, bottom) = (RAIL + 20.0, w - 20.0, h - 50.0);
    let c = if p.coffee.is_some() { 190.0 } else { 0.0 };
    coffee(m, p, [right - c, 18.0, c, 34.0]);
    m.head(p, left, right - if c > 0.0 { c + 8.0 } else { 0.0 }, 16.0);
    m.status(p, left, right, h - 34.0);
    match &p.body {
        Body::Disks(d) => {
            m.label(Look::Title, d.picked.as_str(), [left, 60.0, right - left, 24.0]);
            let y = m.flow(&d.actions, left - 4.0, right, 88.0, 34.0) + 2.0;
            m.back.push(Back::Line([left, y], [right, y], Ink::Line));
            let y = y + 8.0;
            let top = m.waiting(d, left, right, bottom);
            // Room for at least one line of the table and one disk.
            let (line, row) = (28.0, 82.0);
            let volumes = |from: usize| d.rows.iter().skip(from).flat_map(|r| r.parts.iter().map(move |q| (r, q))).filter(|q| !q.1.empty);
            let all = volumes(0).count();
            let map = ((d.rows.len() as f32 * row).min((top - y) * 0.6)).max(row);
            let lines = (((top - y - map - 26.0 - 8.0) / line).max(0.0) as usize).min(all);
            let mut at = y;
            if lines > 0 {
                m.label(Look::Columns, "Volume\nDisk\nFile system\nSize\nFree space\nUsed", [left, at, right - left, 26.0]);
                at += 26.0;
                for (r, q) in volumes(if all > lines { d.scroll.min(d.rows.len().saturating_sub(1)) } else { 0 }).take(lines) {
                    let i = m.add(Look::Row, '\0', [q.title.as_str(), &r.name, &q.fs, &q.size, q.free.trim_end_matches(" free"), ""].join("\n"), Some(q.act), [left, at, right - left, line - 1.0]);
                    (i.face.selected, i.face.full) = (q.selected, q.full);
                    m.back.push(Back::Line([left, at + line - 0.5], [right, at + line - 0.5], Ink::Line));
                    at += line;
                }
                at += 10.0;
            }
            let fit = ((top - at) / row).max(1.0) as usize;
            let fit = if d.rows.len() > fit { ((top - at - 34.0) / row).max(1.0) as usize } else { fit };
            let first = d.scroll.min(d.rows.len().saturating_sub(fit));
            for r in d.rows.iter().skip(first).take(fit) {
                m.disk(r, [left, at, 150.0, row - 8.0]);
                m.slices(Look::Part, r, [left + 152.0, at, right - left - 152.0, row - 8.0], 2.0, 96.0);
                at += row;
            }
            if d.rows.len() > fit {
                m.pager(d, left, at, first + fit);
            }
            None
        }
        Body::Tools(t) => {
            m.label(Look::Note, t.note, [left, 56.0, right - left, 24.0]);
            let (wide, tall) = if t.busy() && h < 800.0 { (246.0, 58.0) } else { (174.0, 130.0) };
            let across = ((right - left + 8.0) / (wide + 8.0)).floor().max(1.0) as usize;
            for (i, (name, what, icon, act)) in t.tools.iter().enumerate() {
                m.add(Look::Tool, *icon, format!("{name}\n{what}"), Some(*act), [left + (i % across) as f32 * (wide + 8.0), 90.0 + (i / across) as f32 * (tall + 8.0), wide, tall]);
            }
            m.results(t, left, right, 94.0 + t.tools.len().div_ceil(across) as f32 * (tall + 8.0), bottom)
        }
        Body::Options(o) => {
            m.options(o, left, right, 68.0);
            None
        }
    }
}

/// One column of words and thin lines.
fn simple<A: Copy>(m: &mut Maker<A>, p: &Page<A>, w: f32, h: f32) -> Option<Rect> {
    let room = (w - 64.0).min(820.0);
    let (left, right, bottom) = (((w - room) / 2.0).floor(), ((w + room) / 2.0).floor(), h - 52.0);
    let mut x = left;
    tabs(m, p, |m, _, name| {
        let w = m.pen.width(name, Font::Strong).ceil() + 8.0;
        x += w + 16.0;
        [x - w - 16.0, 18.0, w, 32.0]
    });
    let c = m.room_for("Buy me a coffee");
    coffee(m, p, [right - c, h - 36.0, c, 28.0]);
    m.head(p, left, right, 66.0);
    m.status(p, left, right - c - 16.0, h - 36.0);
    match &p.body {
        Body::Disks(d) => {
            let end = m.waiting(d, left, right, bottom);
            // How many lines the words take is known only after placing them, so they move down afterwards.
            let from = m.items.len();
            m.label(Look::Title, d.picked.as_str(), [left, 8.0, right - left, 24.0]);
            let top = end - m.flow(&d.actions, left, right, 36.0, 28.0) - 4.0;
            m.items[from..].iter_mut().for_each(|i| i.at[1] += top);
            m.back.push(Back::Line([left, top], [right, top], Ink::Line));
            let mut y = 122.0;
            let full = |d: &DiskRow<A>| 58.0 + d.parts.len() as f32 * 28.0 + 18.0;
            let first = if y + d.rows.iter().map(full).sum::<f32>() <= top { 0 } else { d.scroll.min(d.rows.len().saturating_sub(1)) };
            let mut last = d.rows.len();
            'all: for (n, r) in d.rows.iter().enumerate().skip(first) {
                if n > first && y + 58.0 > top - 40.0 {
                    last = n;
                    break;
                }
                m.disk(r, [left, y, right - left, 32.0]);
                m.slices(Look::Slice, r, [left, y + 36.0, right - left, 12.0], 2.0, 8.0);
                y += 54.0;
                for (k, q) in r.parts.iter().enumerate() {
                    if y + 28.0 > top - if first > 0 || n + 1 < d.rows.len() { 36.0 } else { 0.0 } {
                        last = n + 1;
                        break 'all;
                    }
                    m.part(Look::Row, q, k, [left, y, right - left, 27.0]);
                    m.back.push(Back::Line([left, y + 27.5], [right, y + 27.5], Ink::Line));
                    y += 28.0;
                }
                y += 22.0;
            }
            if first > 0 || last < d.rows.len() {
                m.pager(d, left, top - 32.0, last);
            }
            None
        }
        Body::Tools(t) => {
            m.label(Look::Note, t.note, [left, 104.0, right - left, 24.0]);
            let across = if t.busy() || t.tools.len() as f32 * 52.0 > bottom - 140.0 { 2 } else { 1 };
            let each = (right - left - 24.0 * (across - 1) as f32) / across as f32;
            for (i, (name, what, icon, act)) in t.tools.iter().enumerate() {
                let (x, y) = (left + (i % across) as f32 * (each + 24.0), 138.0 + (i / across) as f32 * 52.0);
                m.add(Look::Tool, *icon, format!("{name}\n{what}"), Some(*act), [x, y, each, 50.0]);
                m.back.push(Back::Line([x, y + 51.0], [x + each, y + 51.0], Ink::Line));
            }
            m.results(t, left, right, 148.0 + t.tools.len().div_ceil(across) as f32 * 52.0, bottom)
        }
        Body::Options(o) => {
            m.options(o, left, right, 116.0);
            None
        }
    }
}

/// Disks as points in a network, the chosen one in a panel of its own, and the menu at the bottom.
fn hacker<A: Copy>(m: &mut Maker<A>, p: &Page<A>, w: f32, h: f32) -> Option<Rect> {
    const PANEL: f32 = 286.0;
    m.back.push(Back::Scan(w, h));
    let bar = h - 58.0;
    let c = if p.coffee.is_some() { 206.0 } else { 0.0 };
    let each = ((w - 48.0 - c) / p.tabs.len() as f32).floor();
    tabs(m, p, |_, i, _| [24.0 + i as f32 * each, bar, each - 6.0, 42.0]);
    coffee(m, p, [w - 24.0 - c + 6.0, bar, c - 6.0, 42.0]);
    m.back.push(Back::Line([24.0, bar - 8.0], [w - 24.0, bar - 8.0], Ink::Line));
    let (left, right, bottom) = (24.0, w - 24.0, bar - 50.0);
    m.head(p, left, right, 14.0);
    m.status(p, left, right, bar - 38.0);
    m.back.push(Back::Line([left, 58.0], [right, 58.0], Ink::Accent));
    match &p.body {
        Body::Disks(d) => {
            let side = right - PANEL;
            m.back.push(Back::Panel([side, 70.0, PANEL, bottom - 70.0], Corner::Cut(18.0), true));
            // Two spaces part the name from the rest, which gets a line for each fact.
            let mut words: Vec<&str> = d.picked.split("  ").flat_map(|s| s.split(", ")).flat_map(str::lines).map(str::trim).filter(|s| !s.is_empty()).collect();
            words.truncate(5);
            let mut y = 82.0;
            m.label(Look::Title, words.first().copied().unwrap_or(""), [side + 16.0, y, PANEL - 32.0, 26.0]);
            for l in words.iter().skip(1) {
                m.label(Look::Note, *l, [side + 16.0, y + 26.0, PANEL - 32.0, 20.0]);
                y += 20.0;
            }
            y += 38.0;
            let tall = ((bottom - 10.0 - y) / d.actions.len().max(1) as f32).min(34.0);
            for b in &d.actions {
                m.button(b, [side + 12.0, y, PANEL - 24.0, tall - 4.0]);
                y += tall;
            }

            let top = m.waiting(d, left, side - 16.0, bottom);
            let (node, room) = (168.0, side - 16.0 - left - 168.0 - 28.0);
            let across = ((room + 14.0) / 128.0).floor().max(1.0) as usize;
            let each = ((room + 14.0) / across as f32 - 14.0).floor();
            let tall = |r: &DiskRow<A>| r.parts.len().div_ceil(across).max(1) as f32 * 74.0 + 14.0;
            let all = 76.0 + d.rows.iter().map(tall).sum::<f32>() <= top;
            let first = if all { 0 } else { d.scroll.min(d.rows.len().saturating_sub(1)) };
            let limit = if all { top } else { top - 34.0 };
            let (mut y, mut last) = (76.0, d.rows.len());
            for (n, r) in d.rows.iter().enumerate().skip(first) {
                if n > first && y + tall(r) > limit {
                    last = n;
                    break;
                }
                m.disk(r, [left, y, node, 64.0]);
                let trunk = left + node + 14.0;
                let shown = r.parts.chunks(across).take((((limit - y) / 74.0) as usize).max(1));
                for (k, line) in shown.enumerate() {
                    let at = y + k as f32 * 74.0;
                    m.back.push(Back::Line([if k == 0 { left + node } else { trunk }, at + 32.0], [trunk + 14.0 + line.len() as f32 * (each + 14.0) - 14.0, at + 32.0], Ink::Used));
                    if k > 0 {
                        m.back.push(Back::Line([trunk, at + 32.0 - 74.0], [trunk, at + 32.0], Ink::Used));
                    }
                    for (x, q) in line.iter().enumerate() {
                        m.part(Look::Part, q, k * across + x, [trunk + 14.0 + x as f32 * (each + 14.0), at, each, 64.0]);
                    }
                }
                y += tall(r);
            }
            if !all {
                m.pager(d, left, top - 30.0, last);
            }
            None
        }
        Body::Tools(t) => {
            m.label(Look::Note, t.note, [left, 64.0, right - left, 24.0]);
            let across = ((right - left + 16.0) / 236.0).floor().max(1.0) as usize;
            let each = ((right - left + 16.0) / across as f32 - 16.0).floor();
            // Results need the room.
            let tall = if t.results || t.busy() && h < 660.0 { 60.0 } else { 86.0 };
            for (i, (name, what, icon, act)) in t.tools.iter().enumerate() {
                let (x, y) = (left + (i % across) as f32 * (each + 16.0), 98.0 + (i / across) as f32 * (tall + 14.0));
                m.add(Look::Tool, *icon, format!("{name}\n{what}"), Some(*act), [x, y, each, tall]).face.tint = i as u8 + 1;
                if i % across > 0 {
                    m.back.push(Back::Line([x - 16.0, y + tall / 2.0], [x, y + tall / 2.0], Ink::Used));
                } else if i > 0 {
                    m.back.push(Back::Line([x + 30.0, y - 14.0], [x + 30.0, y], Ink::Used));
                }
            }
            m.results(t, left, right, 100.0 + t.tools.len().div_ceil(across) as f32 * (tall + 14.0), bottom)
        }
        Body::Options(o) => {
            m.options(o, left, right, 74.0);
            None
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct State {
    pub hot: bool,
    pub pressed: bool,
    pub focus: bool,
    pub off: bool,
}

/// Draws what is behind the items, for the part of the window at `seen`.
pub fn paint_back(pen: &mut dyn Pen, p: &Palette, back: &[Back], seen: Rect) {
    pen.shape(seen, Corner::Round(0.0), Some(p.back), None);
    for b in back {
        match b {
            Back::Panel(r, corner, line) => {
                let apart = r[0] > seen[0] + seen[2] || r[0] + r[2] < seen[0] || r[1] > seen[1] + seen[3] || r[1] + r[3] < seen[1];
                if !apart {
                    pen.shape(*r, *corner, Some(p.panel), line.then_some((p.line, 1.0, false)));
                }
            }
            Back::Line(a, b, i) => pen.stroke(*a, *b, ink(p, *i), 1.0),
            Back::Graph(r, points, columns) => {
                let [x, y, w, h] = *r;
                for n in 0..3 {
                    let at = y + h * n as f32 / 2.0;
                    pen.stroke([x, at], [x + w, at], p.line, 1.0);
                }
                let each = w / if *columns { points.len() } else { points.len().saturating_sub(1) }.max(1) as f32;
                for (n, v) in points.iter().enumerate() {
                    let left = x + n as f32 * each;
                    if *columns {
                        pen.shape([left, y + h - (h * v).max(1.0), (each - 2.0).max(1.0), (h * v).max(1.0)], Corner::Round(0.0), Some(p.used), None);
                    } else if let Some(next) = points.get(n + 1) {
                        pen.stroke([left, y + h - h * v], [left + each, y + h - h * next], p.used, 2.0);
                    }
                }
            }
            Back::Scan(w, h) if !p.plain => {
                let mut y = (seen[1] / 4.0).floor() * 4.0;
                while y < (seen[1] + seen[3]).min(*h) {
                    pen.stroke([seen[0], y], [(seen[0] + seen[2]).min(*w), y], 0x0C1114, 1.0);
                    y += 4.0;
                }
            }
            Back::Scan(..) => {}
        }
    }
}

/// Tells neighbours apart in a bar.
const TINTS: [u32; 6] = [0x0A84FF, 0x30B0A8, 0xFF9F0A, 0x34C759, 0xFF6B57, 0x8E8E93];

fn mix(a: u32, b: u32, part: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, s| {
        let (x, y) = ((a >> s & 0xFF) as f32, (b >> s & 0xFF) as f32);
        all | ((x + (y - x) * part).round() as u32) << s
    })
}

fn inset(r: Rect, by: f32) -> Rect {
    [r[0] + by, r[1] + by, r[2] - 2.0 * by, r[3] - 2.0 * by]
}

/// Draws one item. What is behind it has been drawn already.
pub fn paint(pen: &mut dyn Pen, design: Design, p: &Palette, f: Face, text: &str, s: State, r: Rect) {
    use Design::*;
    let lines: Vec<&str> = text.lines().collect();
    let line = |n: usize| lines.get(n).copied().unwrap_or("");
    let [x, y, w, h] = r;
    let hot = s.hot && !s.off;
    let upper = |t: &str| if design == Hacker { t.to_uppercase() } else { t.to_string() };
    let body = if s.off { p.muted } else if f.danger { p.danger } else { p.text };
    let corner = match design { Rusty => Corner::Round(6.0), Apple => Corner::Round(h.min(36.0) / 2.0), Windows => Corner::Round(4.0), Simple => Corner::Round(0.0), Hacker => Corner::Cut(8.0) };
    let card = match design { Rusty => Corner::Round(8.0), Apple => Corner::Round(12.0), Windows => Corner::Round(4.0), Simple => Corner::Round(0.0), Hacker => Corner::Cut(12.0) };
    // An icon and words side by side, centred as one.
    let beside = |pen: &mut dyn Pen, r: Rect, icon: char, text: &str, font: Font, color: u32| {
        let i = if icon == '\0' { 0.0 } else { 24.0 };
        let wide = pen.width(text, font).min(r[2] - i);
        let left = r[0] + ((r[2] - wide - i) / 2.0).max(4.0);
        if i > 0.0 {
            pen.icon([left, r[1], 16.0, r[3]], icon, false, color);
        }
        pen.text([left + i, r[1], r[0] + r[2] - left - i, r[3]], text, font, color, Align::Left);
    };
    let meter = |pen: &mut dyn Pen, r: Rect, full: u8, color: u32| {
        pen.shape(r, Corner::Round(r[3] / 2.0), Some(p.line), None);
        if full > 0 {
            pen.shape([r[0], r[1], (r[2] * full as f32 / 100.0).max(r[3]), r[3]], Corner::Round(r[3] / 2.0), Some(color), None);
        }
    };
    // The same as ten blocks.
    let blocks = |pen: &mut dyn Pen, r: Rect, full: u8, color: u32| {
        let each = r[2] / 10.0;
        for n in 0..10 {
            let on = full as usize > n * 10;
            pen.shape([r[0] + n as f32 * each, r[1], each - 2.0, r[3]], Corner::Round(0.0), Some(if on { color } else { p.line }), None);
        }
    };
    let used = if f.full >= 90 { p.danger } else { p.used };
    match f.look {
        Look::Head => {
            let t = upper(line(0));
            if design == Hacker && !p.plain {
                // The picture of a bad signal.
                pen.text([x - 1.0, y + 1.0, w, h], &t, Font::Head, p.used, Align::Left);
                pen.text([x + 1.5, y - 1.0, w, h], &t, Font::Head, p.danger, Align::Left);
            }
            pen.text(r, &t, Font::Head, p.text, Align::Left);
        }
        Look::Title => pen.text(r, &upper(line(0)), if design == Simple { Font::Strong } else { Font::Title }, p.text, Align::Left),
        Look::Note | Look::Status => {
            let ink = if f.selected { p.text } else { p.muted };
            let left = if f.icon == '\0' { 0.0 } else { 24.0 };
            let tall = 20.0_f32.min(h);
            let top = y + (h - tall * lines.len() as f32).max(0.0) / 2.0;
            if left > 0.0 {
                pen.icon([x, top, 16.0, tall], f.icon, false, if f.selected { p.danger } else { p.muted });
            }
            for (n, l) in lines.iter().enumerate() {
                let l = if design == Hacker && f.look == Look::Status { format!("> {l}") } else { l.to_string() };
                pen.text([x + left, top + n as f32 * tall, w - left, tall], &l, Font::Text, ink, Align::Left);
            }
        }
        // Work that cannot say how far it is: a piece that moves along.
        Look::Bar if f.empty => {
            let (from, to) = (f.full as f32 * 1.3 - 30.0, f.full as f32 * 1.3);
            if design == Hacker {
                let each = w / 10.0;
                for n in 0..10 {
                    let on = (from..to).contains(&(n as f32 * 10.0 + 5.0));
                    pen.shape([x + n as f32 * each, y, each - 2.0, h], Corner::Round(0.0), Some(if on { p.accent } else { p.line }), None);
                }
            } else {
                pen.shape(r, Corner::Round(h / 2.0), Some(p.line), None);
                let (a, b) = (from.max(0.0) / 100.0 * w, to.min(100.0) / 100.0 * w);
                if b - a > h {
                    pen.shape([x + a, y, b - a, h], Corner::Round(h / 2.0), Some(p.accent_ink), None);
                }
            }
        }
        Look::Bar if design == Hacker => blocks(pen, r, f.full, p.accent),
        Look::Bar => meter(pen, r, f.full, p.accent_ink),
        Look::Gauge => {
            let color = if f.danger { p.danger } else { p.used };
            let part = (f.full != NO_SHARE).then_some(f.full);
            let small = h < 60.0;
            let value = if f.danger { p.danger } else { p.text };
            match design {
                Windows => pen.shape(r, card, Some(p.back), Some((p.line, 1.0, false))),
                Simple => pen.stroke([x, y + h - 1.0], [x + w, y + h - 1.0], p.line, 1.0),
                Hacker => pen.shape(r, card, Some(p.panel), Some((p.line, 1.0, false))),
                Rusty | Apple => pen.shape(r, card, Some(p.panel), Some((p.line, 1.0, false))),
            }
            if matches!(design, Windows | Simple) || part.is_none() {
                // Words with a bar below them.
                let (edge, bar) = (if design == Simple { 0.0 } else { 12.0 }, part.is_some());
                let wide = pen.width(line(1), Font::Title).ceil().min(w / 2.0) + 2.0;
                if small {
                    pen.text([x + edge, y + 4.0, w - 2.0 * edge - wide - 6.0, 20.0], &upper(line(0)), Font::Strong, p.text, Align::Left);
                    pen.text([x + w - edge - wide, y + 4.0, wide, 20.0], line(1), Font::Title, value, Align::Right);
                    if let Some(n) = part { meter(pen, [x + edge, y + 32.0, w - 2.0 * edge, 6.0], n, color) } else { pen.text([x + edge, y + 25.0, w - 2.0 * edge, 18.0], line(2), Font::Small, p.muted, Align::Left) }
                    return;
                }
                pen.text([x + edge, y + 8.0, w - 2.0 * edge - wide - 6.0, 22.0], &upper(line(0)), Font::Strong, p.text, Align::Left);
                pen.text([x + w - edge - wide, y + 8.0, wide, 22.0], line(1), Font::Title, value, Align::Right);
                if let Some(n) = part {
                    let thick = if design == Simple { 4.0 } else { 10.0 };
                    meter(pen, [x + edge, y + 42.0 - thick / 2.0, w - 2.0 * edge, thick], n, color);
                }
                pen.text([x + edge, y + if bar { 54.0 } else { 36.0 }, w - 2.0 * edge, 20.0], line(2), Font::Small, p.muted, Align::Left);
                return;
            }
            // A circle with the words beside it.
            let (full, d) = (f.full as f32 / 100.0, if small { 34.0 } else { 62.0 });
            let thick = match (design, small) { (Apple, false) => 10.0, (_, false) => 7.0, _ => 5.0 };
            let c = [x + 12.0 + d / 2.0, y + h / 2.0];
            let radius = (d - thick) / 2.0;
            if design == Hacker {
                for n in 0..24 {
                    let (sin, cos) = (std::f32::consts::TAU * n as f32 / 24.0).sin_cos();
                    let on = full * 24.0 > n as f32;
                    pen.stroke([c[0] + sin * (radius - thick / 2.0), c[1] - cos * (radius - thick / 2.0)], [c[0] + sin * (radius + thick / 2.0), c[1] - cos * (radius + thick / 2.0)], if on { color } else { p.line }, 3.0);
                }
            } else {
                pen.arc(c, radius, thick, 1.0, false, p.line);
                pen.arc(c, radius, thick, full, design == Apple, color);
            }
            let left = x + d + 22.0;
            let room = w - d - 28.0;
            if small {
                pen.text([left, y + 5.0, room, 20.0], &format!("{}  {}", line(1), upper(line(0))), Font::Strong, value, Align::Left);
                pen.text([left, y + 25.0, room, 18.0], line(2), Font::Small, p.muted, Align::Left);
            } else if pen.width(line(1), Font::Strong) <= d - 2.0 * thick - 2.0 {
                pen.text([c[0] - d / 2.0, c[1] - 11.0, d, 22.0], line(1), Font::Strong, value, Align::Center);
                pen.text([left, y + 21.0, room, 22.0], &upper(line(0)), Font::Strong, p.text, Align::Left);
                pen.text([left, y + 43.0, room, 18.0], line(2), Font::Small, p.muted, Align::Left);
            } else {
                pen.text([left, y + 11.0, room, 20.0], &upper(line(0)), Font::Small, p.muted, Align::Left);
                pen.text([left, y + 30.0, room, 24.0], line(1), Font::Title, value, Align::Left);
                pen.text([left, y + 55.0, room, 18.0], line(2), Font::Small, p.muted, Align::Left);
            }
        }
        Look::Columns | Look::Row if design == Windows => {
            const COLUMNS: [f32; 6] = [0.28, 0.14, 0.14, 0.14, 0.14, 0.16];
            let head = f.look == Look::Columns;
            if f.selected || hot {
                pen.shape(r, Corner::Round(4.0), Some(if f.selected { mix(p.panel, p.accent, 0.18) } else { p.raised }), None);
            }
            let mut left = x + 8.0;
            for (n, part) in COLUMNS.iter().enumerate() {
                let wide = (w - 16.0) * part;
                pen.text([left, y, wide - 8.0, h], line(n), if head { Font::Small } else { Font::Text }, if head || n > 0 { p.muted } else { p.text }, Align::Left);
                if n == 5 && !head && f.full > 0 {
                    meter(pen, [left, y + h / 2.0 - 3.0, wide - 8.0, 6.0], f.full, used);
                }
                left += wide;
            }
        }
        Look::Row if design == Apple => {
            let on = f.selected;
            if on || hot {
                pen.shape(r, Corner::Round(7.0), Some(if on { p.accent } else { p.raised }), None);
            }
            let ink = if on { p.on_accent } else if f.empty { p.muted } else { p.text };
            let left = if f.icon == '\0' { 10.0 } else {
                pen.icon([x + 6.0, y, 18.0, h], f.icon, false, if on { p.on_accent } else { p.accent_ink });
                30.0
            };
            pen.text([x + left, y, w - left - 6.0, h], line(0), if f.icon == '\0' { Font::Text } else { Font::Strong }, ink, Align::Left);
        }
        Look::Columns | Look::Row => {
            if f.selected || hot {
                pen.shape(r, corner, Some(p.raised), None);
            }
            let ink = if f.empty { p.muted } else { p.text };
            pen.text([x + 4.0, y, w * 0.4, h], line(0), if f.selected { Font::Strong } else { Font::Text }, ink, Align::Left);
            pen.text([x + w * 0.42, y, w * 0.16, h], line(2), Font::Text, p.muted, Align::Left);
            pen.text([x + w * 0.58, y, w * 0.2, h], line(3), Font::Text, p.muted, Align::Right);
            pen.text([x + w * 0.8, y, w * 0.2 - 4.0, h], line(1), Font::Text, ink, Align::Right);
        }
        Look::Tab => {
            let ink = if s.off { p.muted } else if f.selected || hot { p.text } else { p.muted };
            let t = upper(line(0));
            match design {
                Rusty => {
                    if f.selected || hot {
                        pen.shape(r, corner, Some(p.raised), None);
                    }
                    if f.selected {
                        pen.shape([x, y + h / 4.0, 4.0, h / 2.0], Corner::Round(2.0), Some(p.accent_ink), None);
                    }
                    pen.icon([x + 14.0, y, 18.0, h], f.icon, false, if f.selected { p.accent_ink } else { ink });
                    pen.text([x + 42.0, y, w - 46.0, h], &t, if f.selected { Font::Strong } else { Font::Text }, ink, Align::Left);
                }
                Apple => {
                    if f.selected || hot {
                        pen.shape(r, Corner::Round(8.0), Some(p.raised), None);
                    }
                    pen.icon([x + 8.0, y, 18.0, h], f.icon, false, if s.off { p.muted } else { p.accent_ink });
                    pen.text([x + 34.0, y, w - 38.0, h], &t, if f.selected { Font::Strong } else { Font::Text }, if s.off { p.muted } else { p.text }, Align::Left);
                }
                Windows => {
                    if f.selected || hot {
                        pen.shape(r, Corner::Round(6.0), Some(p.raised), None);
                    }
                    if f.selected {
                        pen.shape([x, y + h / 2.0 - 10.0, 3.0, 20.0], Corner::Round(1.5), Some(p.accent_ink), None);
                    }
                    pen.icon([x, y + 6.0, w, 26.0], f.icon, true, if f.selected { p.accent_ink } else { ink });
                    pen.text([x + 2.0, y + 34.0, w - 4.0, 18.0], &t, Font::Small, ink, Align::Center);
                }
                Simple => {
                    pen.text([x, y, w, h - 4.0], &t, if f.selected { Font::Strong } else { Font::Text }, ink, Align::Left);
                    if f.selected {
                        pen.stroke([x, y + h - 2.0], [x + w - 8.0, y + h - 2.0], p.text, 2.0);
                    }
                }
                Hacker => {
                    pen.shape(r, Corner::Cut(10.0), Some(if f.selected { p.accent } else if hot { p.raised } else { p.panel }), Some((if f.selected || hot { p.accent } else { p.line }, 1.0, false)));
                    beside(pen, r, f.icon, &t, if f.selected { Font::Strong } else { Font::Text }, if f.selected { p.on_accent } else { ink });
                }
            }
        }
        Look::Coffee => match design {
            Rusty | Apple if !p.plain => {
                pen.glass(r, hot, s.pressed);
                beside(pen, [x + 6.0, y, w - 12.0, h - 4.0], f.icon, line(0), Font::Strong, p.text);
            }
            Simple => {
                pen.text(r, line(0), Font::Text, p.text, Align::Right);
                pen.stroke([x + 8.0, y + h - 4.0], [x + w, y + h - 4.0], if hot { p.text } else { p.line }, 1.0);
            }
            _ => {
                pen.shape(r, corner, Some(if hot { p.raised } else { p.panel }), Some((if design == Hacker { p.used } else { p.line }, 1.0, false)));
                beside(pen, r, f.icon, &upper(line(0)), Font::Strong, if design == Hacker { p.used } else { p.text });
            }
        },
        Look::Primary => {
            pen.shape(r, corner, Some(if s.off { p.raised } else if hot { mix(p.accent, p.text, 0.12) } else { p.accent }), None);
            beside(pen, r, if design == Simple { '\0' } else { f.icon }, &upper(line(0)), Font::Strong, if s.off { p.muted } else { p.on_accent });
        }
        Look::Button => match design {
            // A symbol above its name, as in a tool bar.
            Apple if h > 50.0 => {
                pen.shape(r, Corner::Round(14.0), Some(if s.pressed { p.line } else if hot { p.raised } else { p.panel }), Some((p.line, 1.0, false)));
                pen.icon([x, y + 7.0, w, 24.0], f.icon, true, if s.off { p.muted } else if f.danger { p.danger } else { p.accent_ink });
                pen.text([x + 4.0, y + 34.0, w - 8.0, 18.0], line(0), Font::Small, body, Align::Center);
            }
            Windows => {
                if f.selected || hot {
                    pen.shape(r, corner, Some(if f.selected { p.danger } else { p.raised }), None);
                }
                beside(pen, r, f.icon, line(0), Font::Text, if f.selected { p.back } else { body });
            }
            Simple if !f.selected => {
                let ink = body;
                pen.text([x, y, w, h - 4.0], line(0), if hot { Font::Strong } else { Font::Text }, ink, Align::Left);
                let wide = pen.width(line(0), Font::Text).min(w);
                pen.stroke([x, y + h - 5.0], [x + wide, y + h - 5.0], if s.off { p.line } else { ink }, 1.0);
            }
            Hacker => {
                let go = if f.danger || f.selected { p.danger } else { p.accent };
                let fill = if (hot || f.selected) && !s.off { go } else { p.raised };
                let ink = if s.off { p.muted } else if hot || f.selected { p.on_accent } else if f.danger { p.danger } else { p.text };
                pen.shape(r, Corner::Cut(7.0), Some(fill), None);
                pen.shape([x, y, 3.0, h - 7.0], Corner::Round(0.0), Some(if s.off { p.line } else { go }), None);
                let t = upper(line(0));
                if w > 240.0 {
                    pen.icon([x + 12.0, y, 16.0, h], f.icon, false, ink);
                    pen.text([x + 38.0, y, w - 42.0, h], &t, Font::Text, ink, Align::Left);
                } else {
                    beside(pen, r, f.icon, &t, Font::Text, ink);
                }
            }
            _ => {
                pen.shape(r, corner, Some(if f.selected { p.danger } else if hot { p.line } else { p.raised }), None);
                beside(pen, r, f.icon, line(0), if f.selected { Font::Strong } else { Font::Text }, if f.selected { p.back } else { body });
            }
        },
        Look::Option => {
            let ink = if f.selected { p.on_accent } else if s.off { p.muted } else { p.text };
            match design {
                Simple => {
                    pen.text([x, y, w, h - 4.0], line(0), if f.selected { Font::Strong } else { Font::Text }, if s.off { p.muted } else { p.text }, Align::Left);
                    if f.selected {
                        let wide = pen.width(line(0), Font::Strong);
                        pen.stroke([x, y + h - 3.0], [x + wide, y + h - 3.0], p.text, 2.0);
                    }
                }
                _ => {
                    pen.shape(r, corner, Some(if f.selected { p.accent } else if hot { p.line } else { p.raised }), None);
                    beside(pen, r, '\0', &upper(line(0)), if f.selected { Font::Strong } else { Font::Text }, ink);
                }
            }
        }
        Look::Disk => match design {
            Rusty | Hacker => {
                let edge = if f.selected { (p.accent_ink, 2.0, false) } else { (if design == Hacker { p.used } else { p.line }, 1.0, false) };
                pen.shape(r, card, Some(if hot || f.selected { p.raised } else { p.panel }), Some(edge));
                pen.icon([x + 12.0, y, 24.0, h], f.icon, true, if design == Hacker { p.used } else { p.accent_ink });
                let top = y + (h - 60.0) / 2.0;
                for n in 0..3 {
                    let (font, ink) = if n == 0 { (Font::Strong, p.text) } else { (if design == Hacker { Font::Small } else { Font::Text }, p.muted) };
                    pen.text([x + 46.0, top + n as f32 * 20.0, w - 54.0, 20.0], &if n == 0 { upper(line(n)) } else { line(n).to_string() }, font, ink, Align::Left);
                }
            }
            Apple => {
                if hot || f.selected {
                    pen.shape(r, card, Some(p.raised), None);
                }
                pen.shape([x + 8.0, y + 8.0, 44.0, 44.0], Corner::Round(11.0), Some(p.accent), None);
                pen.icon([x + 8.0, y + 8.0, 44.0, 44.0], f.icon, true, p.on_accent);
                pen.text([x + 64.0, y + 8.0, w - 72.0, 24.0], if line(1).is_empty() { line(0) } else { line(1) }, Font::Title, p.text, Align::Left);
                pen.text([x + 64.0, y + 32.0, w - 72.0, 20.0], &format!("{}, {}", line(0), line(2)), Font::Text, p.muted, Align::Left);
            }
            Windows => {
                pen.shape(r, card, Some(if hot || f.selected { p.line } else { p.raised }), Some(if f.selected { (p.accent_ink, 2.0, false) } else { (p.line, 1.0, false) }));
                pen.icon([x + 8.0, y + 6.0, 18.0, 20.0], f.icon, false, p.text);
                pen.text([x + 32.0, y + 6.0, w - 38.0, 20.0], line(0), Font::Strong, p.text, Align::Left);
                pen.text([x + 10.0, y + 27.0, w - 16.0, 18.0], line(1), Font::Small, p.muted, Align::Left);
                pen.text([x + 10.0, y + 46.0, w - 16.0, 18.0], line(2), Font::Small, p.muted, Align::Left);
            }
            Simple => {
                if hot || f.selected {
                    pen.shape(r, card, Some(p.raised), None);
                }
                let name = pen.width(line(0), Font::Strong);
                pen.text([x + 4.0, y, name + 4.0, h], line(0), Font::Strong, p.text, Align::Left);
                pen.text([x + 16.0 + name, y, w * 0.62 - name, h], line(1), Font::Text, p.muted, Align::Left);
                pen.text([x + w * 0.66, y, w * 0.34 - 4.0, h], line(2), Font::Text, p.text, Align::Right);
            }
        },
        Look::Slice => {
            let tint = if f.empty { p.line } else if design == Simple { p.used } else { TINTS[f.tint as usize % TINTS.len()] };
            let round = Corner::Round(if design == Simple { 0.0 } else { 8.0 });
            // Pale where it is free, full colour where it is used.
            pen.shape(r, round, Some(if f.empty { p.raised } else { mix(p.panel, tint, if design == Simple { 0.25 } else { 0.35 }) }), None);
            if f.full > 0 && !f.empty {
                pen.shape([x, y, (w * f.full as f32 / 100.0).max(4.0), h], round, Some(tint), None);
            }
            if f.selected || hot {
                pen.shape(r, round, None, Some((p.text, if f.selected { 2.0 } else { 1.0 }, false)));
            }
        }
        Look::Part => {
            let edge = if f.selected { (p.accent_ink, 2.0, false) } else { (if f.empty { p.muted } else { p.line }, 1.0, f.empty) };
            let fill = if hot || f.selected { Some(p.raised) } else if f.empty { None } else { Some(p.panel) };
            let ink = if f.empty { p.muted } else { p.text };
            match design {
                Apple => {
                    pen.shape(r, card, fill, Some(edge));
                    let tint = if f.empty { p.muted } else { TINTS[f.tint as usize % TINTS.len()] };
                    pen.shape([x + 12.0, y + 14.0, 10.0, 10.0], Corner::Round(5.0), Some(tint), None);
                    pen.text([x + 30.0, y + 8.0, w - 38.0, 20.0], line(0), Font::Strong, ink, Align::Left);
                    pen.text([x + 30.0, y + 28.0, w - 38.0, 18.0], lines[1.min(lines.len())..].join(", ").trim_end_matches(", "), Font::Small, p.muted, Align::Left);
                }
                Windows => {
                    pen.shape(r, Corner::Round(2.0), fill, Some(edge));
                    // The coloured strip that says what kind of space it is.
                    pen.shape([x + 1.0, y + 1.0, w - 2.0, 8.0], Corner::Round(0.0), Some(if f.empty { p.muted } else { p.used }), None);
                    pen.text([x + 8.0, y + 12.0, w - 14.0, 20.0], line(0), Font::Strong, ink, Align::Left);
                    pen.text([x + 8.0, y + 31.0, w - 14.0, 18.0], line(1), Font::Small, p.muted, Align::Left);
                    pen.text([x + 8.0, y + 49.0, w - 14.0, 18.0], line(2), Font::Small, p.muted, Align::Left);
                }
                Hacker => {
                    pen.shape(r, Corner::Cut(10.0), Some(fill.unwrap_or(p.back)), Some(edge));
                    pen.text([x + 8.0, y + 5.0, w - 20.0, 19.0], &upper(line(0)), Font::Strong, ink, Align::Left);
                    pen.text([x + 8.0, y + 24.0, w - 14.0, 17.0], line(1), Font::Small, p.muted, Align::Left);
                    if f.full > 0 {
                        blocks(pen, [x + 12.0, y + 48.0, w - 22.0, 6.0], f.full, used);
                    }
                }
                _ => {
                    pen.shape(r, card, fill, Some(edge));
                    let room = if f.full > 0 { h - 14.0 } else { h };
                    let top = y + (room - 20.0 * lines.len() as f32).max(0.0) / 2.0;
                    for (n, l) in lines.iter().enumerate() {
                        pen.text([x + 10.0, top + 20.0 * n as f32, w - 18.0, 20.0], l, if n == 0 { Font::Strong } else { Font::Text }, if n == 0 { ink } else { p.muted }, Align::Left);
                    }
                    if f.full > 0 {
                        meter(pen, [x + 10.0, y + h - 14.0, w - 20.0, 4.0], f.full, used);
                    }
                }
            }
        }
        Look::Tool => {
            let icon = if s.off { p.muted } else { p.accent_ink };
            let name = if s.off { p.muted } else { p.text };
            match design {
                Rusty => {
                    pen.shape(r, card, Some(if hot { p.raised } else { p.panel }), Some((p.line, 1.0, false)));
                    pen.icon([x + 14.0, y, 24.0, h], f.icon, true, icon);
                    pen.text([x + 52.0, y + h / 2.0 - 20.0, w - 60.0, 20.0], line(0), Font::Strong, name, Align::Left);
                    pen.text([x + 52.0, y + h / 2.0, w - 60.0, 20.0], line(1), Font::Text, p.muted, Align::Left);
                }
                Apple => {
                    if hot {
                        pen.shape(r, Corner::Round(10.0), Some(p.raised), None);
                    }
                    let tint = if s.off { p.muted } else { mix(TINTS[f.tint as usize % TINTS.len()], 0, 0.28) };
                    pen.shape([x + 8.0, y + 8.0, 32.0, 32.0], Corner::Round(8.0), Some(tint), None);
                    pen.icon([x + 8.0, y + 8.0, 32.0, 32.0], f.icon, false, 0xFFFFFF);
                    pen.text([x + 52.0, y + 5.0, w - 78.0, 20.0], line(0), Font::Strong, name, Align::Left);
                    pen.text([x + 52.0, y + 24.0, w - 78.0, 18.0], line(1), Font::Small, p.muted, Align::Left);
                    let (a, b) = (x + w - 16.0, y + h / 2.0);
                    pen.stroke([a - 4.0, b - 5.0], [a + 1.0, b], p.muted, 1.5);
                    pen.stroke([a + 1.0, b], [a - 4.0, b + 5.0], p.muted, 1.5);
                }
                Windows if h < 100.0 => {
                    pen.shape(r, card, Some(if hot { p.raised } else { p.back }), Some((p.line, 1.0, false)));
                    pen.icon([x + 12.0, y, 24.0, h], f.icon, true, icon);
                    pen.text([x + 46.0, y + h / 2.0 - 20.0, w - 52.0, 20.0], line(0), Font::Strong, name, Align::Left);
                    pen.text([x + 46.0, y + h / 2.0, w - 52.0, 18.0], line(1), Font::Small, p.muted, Align::Left);
                }
                Windows => {
                    pen.shape(r, card, Some(if hot { p.raised } else { p.back }), Some((p.line, 1.0, false)));
                    pen.icon([x + 14.0, y + 14.0, 24.0, 28.0], f.icon, true, icon);
                    pen.text([x + 14.0, y + 52.0, w - 20.0, 20.0], line(0), Font::Strong, name, Align::Left);
                    // Two short lines instead of one that does not fit.
                    let (mut a, mut b) = (String::new(), String::new());
                    for word in line(1).split(' ') {
                        let longer = format!("{a}{}{word}", if a.is_empty() { "" } else { " " });
                        if b.is_empty() && pen.width(&longer, Font::Small) <= w - 24.0 { a = longer } else { b += if b.is_empty() { "" } else { " " }; b += word }
                    }
                    pen.text([x + 14.0, y + 76.0, w - 20.0, 18.0], &a, Font::Small, p.muted, Align::Left);
                    pen.text([x + 14.0, y + 94.0, w - 20.0, 18.0], &b, Font::Small, p.muted, Align::Left);
                }
                Simple => {
                    if hot {
                        pen.shape(r, card, Some(p.raised), None);
                    }
                    pen.text([x + 4.0, y + 4.0, w - 8.0, 22.0], line(0), Font::Strong, name, Align::Left);
                    pen.text([x + 4.0, y + 25.0, w - 8.0, 20.0], line(1), Font::Text, p.muted, Align::Left);
                }
                Hacker => {
                    pen.shape(r, Corner::Cut(14.0), Some(if hot { p.raised } else { p.panel }), Some((if hot { p.accent } else { p.line }, 1.0, false)));
                    if h < 80.0 {
                        pen.icon([x + 12.0, y, 24.0, h], f.icon, true, icon);
                        pen.text([x + 46.0, y + h / 2.0 - 20.0, w - 58.0, 20.0], &upper(line(0)), Font::Strong, name, Align::Left);
                        pen.text([x + 46.0, y + h / 2.0 + 1.0, w - 50.0, 18.0], line(1), Font::Small, p.muted, Align::Left);
                    } else {
                        pen.icon([x + 12.0, y + 10.0, 24.0, 26.0], f.icon, true, icon);
                        pen.text([x + w - 60.0, y + 8.0, 34.0, 18.0], &format!("{:02}", f.tint), Font::Small, p.muted, Align::Right);
                        pen.text([x + 14.0, y + 38.0, w - 22.0, 20.0], &upper(line(0)), Font::Strong, name, Align::Left);
                        pen.text([x + 14.0, y + 59.0, w - 22.0, 18.0], line(1), Font::Small, p.muted, Align::Left);
                    }
                }
            }
        }
        Look::Preview => {
            let of = Design::ALL[f.tint as usize % Design::ALL.len()];
            let picture = [x + 4.0, y + 4.0, w - 8.0, h - 34.0];
            if f.selected || hot {
                pen.shape(r, card, Some(p.raised), Some((if f.selected { p.accent_ink } else { p.line }, if f.selected { 2.0 } else { 1.0 }, false)));
            }
            preview(pen, of, picture, p.dark);
            if f.selected {
                // A tick as well, so the choice does not depend on seeing the colour.
                let (a, b) = (x + 12.0, y + h - 16.0);
                pen.stroke([a, b], [a + 4.0, b + 4.0], p.accent_ink, 2.0);
                pen.stroke([a + 4.0, b + 4.0], [a + 12.0, b - 5.0], p.accent_ink, 2.0);
            }
            pen.text([x + 4.0, y + h - 28.0, w - 8.0, 24.0], line(0), if f.selected { Font::Strong } else { Font::Text }, p.text, Align::Center);
        }
    }
    if s.focus && !f.look.is_label() {
        let (ring, by) = if f.look == Look::Primary || (f.look == Look::Tab && design == Hacker && f.selected) || (f.look == Look::Option && f.selected) { (p.on_accent, 3.0) } else { (p.text, if h < 20.0 { 0.0 } else { 2.0 }) };
        pen.shape(inset(r, by), if design == Hacker { Corner::Cut(6.0) } else { corner }, None, Some((ring, 1.5, false)));
    }
}

/// A small picture of a design, drawn with its own colours and layout.
fn preview(pen: &mut dyn Pen, design: Design, r: Rect, dark: bool) {
    let p = palette(design, dark);
    let [x, y, w, h] = r;
    let mut bar = |a: f32, b: f32, c: f32, d: f32, corner: Corner, ink: u32| pen.shape([x + a * w, y + b * h, c * w, d * h], corner, Some(ink), None);
    let (sharp, soft) = (Corner::Round(0.0), Corner::Round(3.0));
    bar(0.0, 0.0, 1.0, 1.0, soft, p.back);
    match design {
        Design::Rusty => {
            bar(0.0, 0.0, 0.22, 1.0, soft, p.panel);
            bar(0.03, 0.08, 0.16, 0.1, soft, p.raised);
            bar(0.03, 0.24, 0.13, 0.05, soft, p.line);
            bar(0.03, 0.36, 0.13, 0.05, soft, p.line);
            for n in 0..3 {
                let t = 0.1 + 0.24 * n as f32;
                bar(0.27, t, 0.2, 0.19, soft, p.panel);
                bar(0.49, t, 0.28, 0.19, soft, p.panel);
                bar(0.79, t, 0.17, 0.19, soft, p.panel);
                bar(0.51, t + 0.13, 0.18, 0.03, sharp, p.used);
            }
            bar(0.27, 0.85, 0.2, 0.09, soft, p.accent);
        }
        Design::Apple => {
            bar(0.03, 0.05, 0.25, 0.9, Corner::Round(6.0), p.panel);
            bar(0.05, 0.12, 0.21, 0.09, soft, p.accent);
            for n in 0..5 {
                bar(0.07, 0.29 + 0.11 * n as f32, 0.15, 0.04, soft, p.line);
            }
            bar(0.32, 0.08, 0.65, 0.42, Corner::Round(6.0), p.panel);
            for (n, (a, c)) in [(0.35, 0.28), (0.64, 0.16), (0.81, 0.13)].into_iter().enumerate() {
                bar(a, 0.28, c, 0.15, soft, TINTS[n]);
            }
            for n in 0..4 {
                bar(0.32 + 0.165 * n as f32, 0.62, 0.14, 0.26, Corner::Round(5.0), p.panel);
            }
        }
        Design::Windows => {
            bar(0.1, 0.0, 0.9, 1.0, soft, p.panel);
            for n in 0..4 {
                bar(0.03, 0.08 + 0.17 * n as f32, 0.05, 0.08, sharp, if n == 0 { p.accent } else { p.line });
            }
            for n in 0..4 {
                bar(0.14, 0.12 + 0.1 * n as f32, 0.8, 0.04, sharp, if n == 0 { p.accent_ink } else { p.line });
            }
            for n in 0..2 {
                let t = 0.56 + 0.2 * n as f32;
                bar(0.14, t, 0.17, 0.16, sharp, p.raised);
                bar(0.32, t, 0.38, 0.04, sharp, p.used);
                bar(0.71, t, 0.23, 0.04, sharp, p.muted);
                bar(0.32, t + 0.04, 0.38, 0.12, sharp, p.raised);
                bar(0.71, t + 0.04, 0.23, 0.12, sharp, p.raised);
            }
        }
        Design::Simple => {
            for n in 0..4 {
                bar(0.14 + 0.13 * n as f32, 0.1, 0.09, 0.04, sharp, if n == 0 { p.text } else { p.line });
            }
            for n in 0..2 {
                let t = 0.28 + 0.34 * n as f32;
                bar(0.14, t, 0.3, 0.05, sharp, p.text);
                bar(0.14, t + 0.09, 0.44, 0.04, sharp, p.text);
                bar(0.6, t + 0.09, 0.26, 0.04, sharp, p.line);
                bar(0.14, t + 0.19, 0.72, 0.012, sharp, p.line);
                bar(0.14, t + 0.25, 0.72, 0.012, sharp, p.line);
            }
        }
        Design::Hacker => {
            bar(0.04, 0.08, 0.3, 0.07, sharp, p.text);
            bar(0.04, 0.19, 0.92, 0.012, sharp, p.accent);
            for n in 0..2 {
                let t = 0.27 + 0.26 * n as f32;
                bar(0.2, t + 0.08, 0.42, 0.012, sharp, p.used);
                bar(0.04, t, 0.16, 0.18, Corner::Cut(4.0), p.used);
                bar(0.25, t, 0.16, 0.18, Corner::Cut(4.0), p.raised);
                bar(0.45, t, 0.16, 0.18, Corner::Cut(4.0), p.raised);
            }
            bar(0.68, 0.26, 0.28, 0.48, Corner::Cut(6.0), p.raised);
            for n in 0..3 {
                bar(0.71, 0.36 + 0.11 * n as f32, 0.2, 0.05, sharp, if n == 0 { p.accent } else { p.line });
            }
            for n in 0..5 {
                bar(0.04 + 0.186 * n as f32, 0.84, 0.17, 0.1, Corner::Cut(4.0), if n == 0 { p.accent } else { p.raised });
            }
        }
    }
    let edge = palette(design, dark).line;
    pen.shape(r, soft, None, Some((edge, 1.0, false)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::charts::{Gauge, speed};

    struct NoPen;
    impl Pen for NoPen {
        fn shape(&mut self, r: Rect, _: Corner, _: Option<u32>, _: Option<(u32, f32, bool)>) {
            assert!(r[2] > 0.0 && r[3] > 0.0, "{r:?}");
        }
        fn stroke(&mut self, _: [f32; 2], _: [f32; 2], _: u32, _: f32) {}
        fn arc(&mut self, _: [f32; 2], radius: f32, _: f32, share: f32, _: bool, _: u32) {
            assert!(radius > 0.0 && (0.0..=1.0).contains(&share));
        }
        fn text(&mut self, r: Rect, t: &str, _: Font, _: u32, _: Align) {
            assert!(r[2] > 0.0 && r[3] > 0.0 || t.is_empty(), "{t} {r:?}");
        }
        fn icon(&mut self, _: Rect, _: char, _: bool, _: u32) {}
        fn glass(&mut self, _: Rect, _: bool, _: bool) {}
        fn width(&mut self, t: &str, _: Font) -> f32 {
            t.chars().count() as f32 * 7.7
        }
    }

    /// Every action is a number here, so that lost ones are noticed.
    fn page(body: Body<u32>, busy: bool) -> Page<u32> {
        let tabs = ["Disks", "Health", "Recover", "Clean up", "Boot", "Settings"];
        Page {
            tabs: tabs.iter().enumerate().map(|(i, t)| (*t, 'x', i as u32)).collect(), tab: 0, tabs_on: !busy, coffee: Some(("Buy me a coffee", 'x', 10, false)), refresh: ("Refresh", 'x', 11, false), body,
            status: "Working".into(), status_icon: 'x', busy, done: None, moving: 40, cancel: busy.then_some(("Cancel", 'x', 12, false)),
        }
    }

    fn disks(count: usize, parts: usize, pick: Option<(usize, Option<usize>)>, waiting: usize) -> Body<u32> {
        let rows = (0..count).map(|n| DiskRow {
            name: format!("Disk {n}"), model: "Samsung SSD 970 EVO Plus 1TB".into(), info: "931.5 GB  GPT".into(), icon: 'x', selected: pick == Some((n, None)), act: 100 + n as u32 * 20,
            parts: (0..parts).map(|k| PartRow {
                title: format!("{k}: Data"), fs: "NTFS".into(), len: 1 << (30 + k), size: "100 GB".into(), free: "40 GB free".into(), full: 60, empty: k == 1, selected: pick == Some((n, Some(k))), act: 101 + n as u32 * 20 + k as u32,
            }).collect(),
        }).collect();
        let names = ["Resize", "Extend", "Split", "Move", "Format", "Change letter", "Check for errors", "Mark active", "Delete", "Wipe zero"];
        Body::Disks(Disks {
            rows, scroll: 0, earlier: ("Earlier disks", 'x', 13, false), later: ("More disks", 'x', 14, false), picked: "C: Windows   100 GB NTFS, 60 GB used".into(),
            actions: names.iter().enumerate().map(|(i, n)| (*n, 'x', 20 + i as u32, i > 7)).collect(), waiting: vec!["Delete it".into(); waiting], wait: 15, undo: ("Undo last", 'x', 16, false), apply: ("Apply", 'x', 17, false),
        })
    }

    #[test]
    fn nothing_overlaps_or_gets_lost_in_any_design() {
        let mut bodies: Vec<(Body<u32>, Vec<u32>)> = vec![];
        for (count, parts, pick, waiting) in [(0, 0, None, 0), (1, 4, None, 0), (1, 4, Some((0, Some(2))), 2), (2, 3, Some((0, None)), 0), (3, 5, Some((1, Some(0))), 5), (9, 6, Some((0, Some(0))), 1)] {
            let mut must: Vec<u32> = (20..30).collect();
            must.extend(if waiting > 0 { vec![16, 17] } else { vec![] });
            bodies.push((disks(count, parts, pick, waiting), must));
        }
        let gauge = |n: u32| Gauge { title: format!("Disk {n} temperature"), value: "35 °C".into(), note: "120 GB free of 931.5 GB".into(), full: [35, 0, 100, NO_SHARE][n as usize % 4], bad: n == 1 };
        for (n, results, gauges, graph) in [(1, false, 0, false), (8, false, 0, false), (8, true, 0, false), (4, true, 0, false), (8, false, 6, false), (6, true, 3, false), (8, true, 1, true), (8, false, 2, true)] {
            let charts = Charts { gauges: (0..gauges).map(gauge).collect(), graph: graph.then(|| speed("Reading speed", vec![100.0, 0.0, 500.0], ["Start of the disk", "End"])).flatten() };
            let tools = (0..n).map(|i| ("Find lost partitions", "Searches a disk's unallocated space", 'x', 40 + i)).collect();
            bodies.push((Body::Tools(Tools { note: "What this is for.", tools, chosen: if results { vec![("Save selected files", 'x', 60, false)] } else { vec![] }, charts, results }), (40..40 + n).collect()));
        }
        for design in Design::ALL {
            let now = Settings { design, ..Default::default() };
            let change = |s: Settings| 1000 + s.size + s.mode as u32 * 1000 + s.design as u32 * 10000;
            bodies.push((Body::Options(Options { now, change, links: vec![("What is new", 'x', 70, false)], about: "RustyDisk".into() }), vec![70, change(Settings { size: 130, ..now })]));
        }
        for (body, must) in bodies {
            let mut p = page(body, true);
            for busy in [true, false] {
                if !busy {
                    (p.busy, p.tabs_on, p.done, p.cancel) = (false, true, None, None);
                }
                for design in Design::ALL {
                    if matches!(&p.body, Body::Options(o) if o.now.design != design) {
                        continue;
                    }
                    for (w, h) in [(880.0, 560.0), (1144.0, 681.0), (1920.0, 1040.0)] {
                        let v = arrange(design, &p, w, h, &mut NoPen);
                        let what = format!("{design:?} {w}x{h} busy {busy}");
                        for (i, a) in v.items.iter().enumerate() {
                            assert!(a.at[0] >= 0.0 && a.at[1] >= 0.0 && a.at[0] + a.at[2] <= w + 0.5, "{what}: {} at {:?}", a.text, a.at);
                            assert!(a.at[1] + a.at[3] <= h + 0.5, "{what}: {} at {:?}", a.text, a.at);
                            assert!(a.act.is_none() || a.at[2] >= 8.0 && a.at[3] >= 10.0, "{what}: {} is tiny, {:?}", a.text, a.at);
                            for b in &v.items[i + 1..] {
                                let over = |k: usize| a.at[k] + a.at[k + 2] > b.at[k] + 0.5 && b.at[k] + b.at[k + 2] > a.at[k] + 0.5;
                                assert!(!(over(0) && over(1)), "{what}: {:?} {:?} and {:?} {:?}", a.text, a.at, b.text, b.at);
                            }
                            paint(&mut NoPen, design, &palette(design, true), a.face, &a.text, State::default(), a.at);
                            assert_eq!(Face::unpack(a.face.pack()), a.face);
                        }
                        paint_back(&mut NoPen, &palette(design, true), &v.back, [0.0, 0.0, w, h]);
                        for m in must.iter().chain(&[0, 5, 10, 11]).chain(if busy { &[12][..] } else { &[] }) {
                            assert!(v.items.iter().any(|i| i.act == Some(*m)), "{what}: {m} is missing");
                        }
                        if let Body::Tools(t) = &p.body {
                            let shown = v.items.iter().filter(|i| i.face.look == Look::Gauge).count();
                            let graph = v.back.iter().any(|b| matches!(b, Back::Graph(..)));
                            // With a graph and a list as well, one of the two can be missing in a small window.
                            let all = !(t.results || h < 600.0);
                            assert!(t.charts.gauges.is_empty() || shown > 0 || !all && (graph || t.charts.graph.is_some() && h < 600.0), "{what}: no gauges");
                            assert!(t.charts.graph.is_none() || graph || !all, "{what}: no graph");
                        }
                        if let Some(r) = v.results {
                            assert!(r[1] + r[3] <= h && r[3] >= 60.0, "{what}: results at {r:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn words_are_readable_on_every_palette() {
        let light = |c: u32| [(16, 0.2126), (8, 0.7152), (0, 0.0722)].iter().map(|(s, k)| {
            let v = (c >> s & 0xFF) as f64 / 255.0;
            k * if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        }).sum::<f64>();
        let contrast = |a, b| { let (a, b) = (light(a), light(b)); (a.max(b) + 0.05) / (a.min(b) + 0.05) };
        for design in Design::ALL {
            for dark in [false, true] {
                let p = palette(design, dark);
                // Shapes need less than words.
                assert!(contrast(p.used, p.panel) >= 3.0 && contrast(p.accent_ink, p.panel) >= 3.0, "{design:?} dark {dark}");
                for (ink, on) in [(p.text, p.back), (p.text, p.panel), (p.text, p.raised), (p.muted, p.back), (p.muted, p.panel), (p.muted, p.raised), (p.on_accent, p.accent), (p.danger, p.back), (p.danger, p.panel), (p.danger, p.raised), (p.accent_ink, p.panel)] {
                    assert!(contrast(ink, on) >= 4.5, "{design:?} dark {dark}: {ink:06X} on {on:06X} is {:.2}", contrast(ink, on));
                }
            }
        }
    }

    #[test]
    fn settings_survive_a_restart() {
        for design in Design::ALL {
            let s = Settings { design, mode: Mode::Dark, size: 130 };
            assert_eq!(Settings::read(&s.write()), s);
        }
        assert_eq!(Settings::read("theme=Nonsense\nsize=9\n\nrubbish"), Settings::default());
    }
}
