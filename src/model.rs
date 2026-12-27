//! What a disk looks like. The same on every system.
use crate::layout::{MIB, Span, align_down, human};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Mbr,
    Gpt,
    Raw,
}

#[derive(Clone, Debug, PartialEq)]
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

impl Partition {
    /// Enough to tell it apart in a list of changes.
    pub fn title(&self) -> String {
        let letter = self.vol.as_ref().and_then(|v| v.mounts.iter().find(|m| m.len() == 3 && m.ends_with(":\\"))).map_or("", |m| &m[..2]);
        let label = self.vol.as_ref().map_or("", |v| v.label.as_str());
        let name = [letter, label].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        if name.is_empty() { format!("partition {} ({})", self.number, human(self.span.len)) } else { format!("partition {name} ({})", human(self.span.len)) }
    }
}

#[derive(Clone, Debug, PartialEq)]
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
    /// Holds the running system.
    pub system: bool,
    /// Can be unplugged, such as a USB drive or memory card.
    pub usb: bool,
}

impl Disk {
    pub fn spans(&self) -> Vec<Span> {
        self.parts.iter().map(|p| p.span).collect()
    }

    /// Free space right behind a partition, which it can grow into, in whole megabytes.
    pub fn room_after(&self, p: &Partition) -> u64 {
        if self.extended.is_some_and(|e| p.span.start >= e.start && p.span.start < e.end()) {
            return 0;
        }
        let next = self.parts.iter().map(|o| o.span).chain(self.extended).filter(|s| s.start >= p.span.end()).map(|s| s.start).min();
        align_down(next.unwrap_or(u64::MAX).min(self.usable.end()).saturating_sub(p.span.end()), MIB)
    }

    /// Same hardware with the same partition table. Used to stop if a disk changed under us.
    pub fn same_as(&self, o: &Disk) -> bool {
        let key = |d: &Disk| d.parts.iter().map(|p| (p.number, p.span, p.kind)).collect::<Vec<_>>();
        (self.index, &self.model, &self.serial, self.size, self.sector, self.style)
            == (o.index, &o.model, &o.serial, o.size, o.sector, o.style)
            && key(self) == key(o)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    /// `\\?\Volume{guid}\` on Windows, `/dev/...` elsewhere.
    pub path: String,
    pub mounts: Vec<String>,
    pub label: String,
    pub fs: String,
    pub total: u64,
    pub free: u64,
    /// (disk index, place on that disk); more than one for spanned volumes.
    pub extents: Vec<(u32, Span)>,
}
