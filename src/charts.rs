//! Turns what the app knows about disks and files into circles, bars and graphs.
use crate::{
    layout::human,
    model::Disk,
};

/// Not a part of anything, so only the value is shown.
pub const NO_SHARE: u8 = 255;

/// A number to see at a glance.
#[derive(Clone, Debug, PartialEq)]
pub struct Gauge {
    pub title: String,
    pub value: String,
    pub note: String,
    /// How much of the circle or bar is filled, from 0 to 100, or `NO_SHARE`.
    pub full: u8,
    pub bad: bool,
}

/// Values in the order they were measured, evenly apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    pub title: String,
    pub points: Vec<f32>,
    pub unit: &'static str,
    /// What the left and right ends mean.
    pub ends: [&'static str; 2],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Charts {
    pub gauges: Vec<Gauge>,
    pub graph: Option<Graph>,
}

/// Rounded, but anything above nothing stays visible.
pub fn share(part: u64, whole: u64) -> u8 {
    if part == 0 || whole == 0 { 0 } else { ((part as f64 / whole as f64 * 100.0).round() as u8).clamp(1, 100) }
}

/// How full each drive is. `name` says what a partition is called.
pub fn drives(disks: &[Disk], name: impl Fn(&Disk, u64) -> String) -> Vec<Gauge> {
    let all = disks.iter().flat_map(|d| d.parts.iter().map(move |p| (d, p)));
    all.filter_map(|(d, p)| {
        // Startup and recovery partitions look after themselves.
        let v = p.vol.as_ref().filter(|v| v.total > 0 && !v.mounts.is_empty())?;
        let full = share(v.total.saturating_sub(v.free), v.total);
        let free = format!("{} free of {}", human(v.free), human(v.total));
        let title = name(d, p.span.start);
        Some(Gauge { title: if full >= 90 { format!("{title} is almost full") } else { title }, value: format!("{full}%"), note: free, full, bad: full >= 90 })
    }).collect()
}

/// Reads the text of `tools::health`.
pub fn health(text: &str) -> Vec<Gauge> {
    let mut out: Vec<Gauge> = vec![];
    let mut disk = "";
    for l in text.lines() {
        if let Some((name, _)) = l.split_once(": ").filter(|_| !l.starts_with(' ')) {
            disk = name;
            continue;
        }
        let Some((key, value)) = l.trim().split_once(": ") else { continue };
        let number: Option<u8> = value.split(' ').next().and_then(|n| n.parse().ok());
        match (key, number) {
            ("Health", _) => out.push(Gauge { title: disk.into(), value: value.into(), note: "What the drive says about itself".into(), full: NO_SHARE, bad: value != "Healthy" }),
            // Many drives send 0 when they do not know.
            ("Temperature", Some(n @ 1..=120)) => out.push(Gauge { title: format!("{disk} temperature"), value: format!("{n} °C"), note: if n >= 65 { "Too hot" } else { "Normal" }.into(), full: n.min(100), bad: n >= 65 }),
            ("Wear", Some(n)) => {
                let left = 100 - n.min(100);
                out.push(Gauge { title: format!("{disk} life left"), value: format!("{left}%"), note: if left <= 10 { "Replace it soon" } else { "Before it wears out" }.into(), full: left, bad: left <= 10 });
            }
            _ => {}
        }
    }
    out
}

/// What was found, next to everything the drives hold.
pub fn found(title: &str, bytes: u64, disks: &[Disk]) -> Gauge {
    let used: u64 = disks.iter().flat_map(|d| &d.parts).filter_map(|p| p.vol.as_ref()).map(|v| v.total.saturating_sub(v.free)).sum();
    let full = share(bytes, used);
    let part = if bytes > 0 && bytes < used / 100 { "Less than 1%".into() } else { format!("{full}%") };
    Gauge { title: title.into(), value: human(bytes), note: if used == 0 { "In total".into() } else { format!("{part} of all your files") }, full: if used == 0 { NO_SHARE } else { full }, bad: false }
}

pub fn speed(title: &str, points: Vec<f32>, ends: [&'static str; 2]) -> Option<Graph> {
    let (low, high) = points.iter().fold((f32::MAX, 0f32), |(a, b), p| (a.min(*p), b.max(*p)));
    (points.len() > 1 && high > 0.0).then(|| Graph { title: format!("{title}: {low:.0} to {high:.0} MB/s"), points, unit: "MB/s", ends })
}

/// The results of a speed test.
pub fn speeds(in_order: f64, random: f64, over_time: Vec<f32>) -> Charts {
    let tile = |title: &str, value, note: &str| Gauge { title: title.into(), value, note: note.into(), full: NO_SHARE, bad: false };
    Charts { gauges: vec![tile("In order", format!("{in_order:.0} MB/s"), "Large files"), tile("Random", format!("{random:.0} per second"), "Small blocks of 4 KB")], graph: speed("Reading speed", over_time, ["Start", "3 seconds later"]) }
}

/// The results of a surface test.
pub fn surface(speeds: Vec<f32>, bad: usize) -> Charts {
    let gauge = Gauge { title: "Bad spots".into(), value: bad.to_string(), note: if bad == 0 { "All of it could be read" } else { "Back up this disk now" }.into(), full: NO_SHARE, bad: bad > 0 };
    Charts { gauges: vec![gauge], graph: speed("Reading speed across the disk", speeds, ["Start of the disk", "End of the disk"]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_becomes_gauges() {
        let g = health("Disk 0: Fast: SSD\n  Health: Healthy\n  Temperature: 35 C\n  Wear: 3 % used\n  PowerOnHours: 120 hours on\nDisk 1: Old\n  Health: Warning\n  Temperature: 70 C\n  Wear: not reported");
        let short: Vec<_> = g.iter().map(|g| (g.title.as_str(), g.value.as_str(), g.full, g.bad)).collect();
        assert_eq!(short, [("Disk 0", "Healthy", NO_SHARE, false), ("Disk 0 temperature", "35 °C", 35, false), ("Disk 0 life left", "97%", 97, false), ("Disk 1", "Warning", NO_SHARE, true), ("Disk 1 temperature", "70 °C", 70, true)]);
    }

    #[test]
    fn shares_stay_between_nothing_and_everything() {
        assert_eq!([share(0, 10), share(1, 1000), share(5, 10), share(20, 10), share(1, 0)], [0, 1, 50, 100, 0]);
        assert!(speed("x", vec![1.0], ["a", "b"]).is_none());
        assert_eq!(speed("Speed", vec![100.0, 300.0], ["a", "b"]).unwrap().title, "Speed: 100 to 300 MB/s");
        assert_eq!(found("Junk", 5, &[]).full, NO_SHARE);
    }
}
