//! What a disk looks like. The same on every system.
use crate::layout::Span;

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
    /// Holds the running system.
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
