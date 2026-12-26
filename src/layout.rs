//! Partition arithmetic. No I/O, so all of it is testable without a disk.

pub const MIB: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub len: u64,
}

impl Span {
    pub fn end(&self) -> u64 {
        self.start + self.len
    }
}

pub fn align_up(v: u64, to: u64) -> u64 {
    v.div_ceil(to) * to
}

pub fn align_down(v: u64, to: u64) -> u64 {
    v / to * to
}

/// Unallocated gaps of at least 1 MiB, aligned to 1 MiB, inside `usable`.
pub fn gaps(usable: Span, parts: &[Span]) -> Vec<Span> {
    let mut sorted = parts.to_vec();
    sorted.sort_by_key(|p| p.start);
    let mut out = Vec::new();
    let mut at = usable.start;
    let mut push = |from: u64, to: u64| {
        let (start, end) = (align_up(from, MIB), align_down(to, MIB));
        if end > start {
            out.push(Span { start, len: end - start });
        }
    };
    for p in &sorted {
        push(at, p.start.min(usable.end()));
        at = at.max(p.end());
    }
    push(at, usable.end());
    out
}

/// Checks that `new` may replace `parts[index]` (or be added, when `index` is None).
pub fn check_fit(usable: Span, parts: &[Span], index: Option<usize>, new: Span, sector: u64) -> Result<(), String> {
    let end = new.start.checked_add(new.len).ok_or("The size is too large.")?;
    if new.len == 0 {
        return Err("The size must be larger than zero.".into());
    }
    if new.start % sector != 0 || new.len % sector != 0 {
        return Err("The partition does not line up with the disk's sectors.".into());
    }
    if new.start < usable.start || end > usable.end() {
        return Err("The partition does not fit on the disk.".into());
    }
    let clash = parts.iter().enumerate().any(|(i, p)| Some(i) != index && new.start < p.end() && p.start < end);
    if clash { Err("The partition would overlap another one.".into()) } else { Ok(()) }
}

pub fn human(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let (mut v, mut i) = (bytes as f64, 0);
    // 1023.95 would print as "1024.0", so step up a unit just before it.
    while v >= 1023.95 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", units[i]) }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DISK: Span = Span { start: MIB, len: 98 * MIB };
    fn s(start: u64, len: u64) -> Span {
        Span { start: start * MIB, len: len * MIB }
    }

    #[test]
    fn finds_gaps_around_unsorted_partitions() {
        assert_eq!(gaps(DISK, &[s(50, 10), s(1, 20)]), vec![s(21, 29), s(60, 39)]);
        assert_eq!(gaps(DISK, &[]), vec![s(1, 98)]);
        assert!(gaps(DISK, &[s(1, 98)]).is_empty());
    }

    #[test]
    fn ignores_gaps_too_small_to_use() {
        let p = Span { start: MIB, len: 20 * MIB + 512 };
        assert_eq!(gaps(DISK, &[p, s(22, 77)]), vec![]);
    }

    #[test]
    fn refuses_bad_placements() {
        let parts = [s(1, 20), s(50, 10)];
        assert!(check_fit(DISK, &parts, Some(0), s(1, 49), 512).is_ok());
        assert!(check_fit(DISK, &parts, Some(0), s(1, 50), 512).is_err());
        assert!(check_fit(DISK, &parts, None, s(90, 10), 512).is_err());
        assert!(check_fit(DISK, &parts, None, Span { start: u64::MAX - 511, len: 512 }, 512).is_err());
        let half_sector = Span { start: 30 * MIB + 512, len: MIB };
        assert!(check_fit(DISK, &parts, None, half_sector, 512).is_ok());
        assert!(check_fit(DISK, &parts, None, half_sector, 4096).is_err());
    }

    #[test]
    fn prints_sizes() {
        assert_eq!(human(512), "512 B");
        assert_eq!(human(MIB), "1.0 MB");
        assert_eq!(human(1024 * MIB - 1), "1.0 GB");
    }
}
