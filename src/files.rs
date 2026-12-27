//! Space map, large and duplicate files, junk, and moving folders to another drive.
use crate::copy::{Res, say};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::{os::windows::{fs::MetadataExt, process::CommandExt}, process::Command};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

#[derive(Default)]
pub struct Scan {
    pub files: Vec<(PathBuf, u64)>,
    /// Folders that could not be opened.
    pub skipped: usize,
}

/// Every file below `root`. Links are not followed, so nothing is counted twice.
pub fn scan(root: &Path, keep_going: &mut dyn FnMut(usize) -> bool) -> Scan {
    let mut out = Scan::default();
    let mut todo = vec![root.to_path_buf()];
    #[cfg(unix)]
    let (disk, mut seen) = (fs::metadata(root).map(|m| m.dev()).ok(), std::collections::HashSet::new());
    while let Some(dir) = todo.pop() {
        if !keep_going(out.files.len()) {
            break;
        }
        let Ok(list) = fs::read_dir(&dir) else {
            out.skipped += 1;
            continue;
        };
        for e in list.flatten() {
            let Ok(m) = e.metadata() else { continue };
            #[cfg(windows)]
            const REPARSE_POINT: u32 = 0x400;
            #[cfg(windows)]
            if m.file_attributes() & REPARSE_POINT != 0 {
                continue;
            }
            // Stay on this disk, skip links and devices, and count a file with several names once.
            #[cfg(unix)]
            if Some(m.dev()) != disk || !(m.is_dir() || m.is_file()) || (m.is_file() && m.nlink() > 1 && !seen.insert(m.ino())) {
                continue;
            }
            if m.is_dir() { todo.push(e.path()) } else { out.files.push((e.path(), m.len())) }
        }
    }
    out
}

pub fn largest(s: &Scan, n: usize) -> Vec<(PathBuf, u64)> {
    let mut f = s.files.clone();
    f.sort_by_key(|x| std::cmp::Reverse(x.1));
    f.truncate(n);
    f
}

/// Total size of each item directly inside `root`, largest first.
pub fn space_map(s: &Scan, root: &Path) -> Vec<(PathBuf, u64)> {
    let mut sums: HashMap<PathBuf, u64> = HashMap::new();
    for (p, len) in &s.files {
        if let Some(first) = p.strip_prefix(root).ok().and_then(|r| r.components().next()) {
            *sums.entry(root.join(first)).or_default() += len;
        }
    }
    let mut v: Vec<_> = sums.into_iter().collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1));
    v
}

fn same(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y)? == 0);
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// Groups of files with identical contents, compared byte by byte.
pub fn duplicates(s: &Scan, keep_going: &mut dyn FnMut(usize) -> bool) -> Vec<Vec<PathBuf>> {
    let mut by_size: HashMap<u64, Vec<&PathBuf>> = HashMap::new();
    for (p, len) in s.files.iter().filter(|f| f.1 > 0) {
        by_size.entry(*len).or_default().push(p);
    }
    let mut out = Vec::new();
    for (n, list) in by_size.into_values().filter(|l| l.len() > 1).enumerate() {
        if !keep_going(n) {
            break;
        }
        let mut groups: Vec<Vec<PathBuf>> = Vec::new();
        for p in list {
            match groups.iter_mut().find(|g| same(&g[0], p).unwrap_or(false)) {
                Some(g) => g.push(p.clone()),
                None => groups.push(vec![p.clone()]),
            }
        }
        out.extend(groups.into_iter().filter(|g| g.len() > 1));
    }
    out
}

/// Temporary files nobody touched lately, so running programs keep theirs.
pub fn junk(keep_going: &mut dyn FnMut(usize) -> bool) -> Vec<(PathBuf, u64)> {
    #[cfg(windows)]
    let (days, places) = (1, [std::env::temp_dir(), PathBuf::from(std::env::var_os("SystemRoot").unwrap_or(r"C:\Windows".into())).join("Temp")]);
    #[cfg(unix)]
    let (days, places) = (10, [PathBuf::from("/tmp"), "/var/tmp".into()].map(|p| fs::canonicalize(&p).unwrap_or(p)));
    let old = SystemTime::now() - Duration::from_secs(days * 24 * 3600);
    let mut v: Vec<_> = places.iter().flat_map(|d| scan(d, keep_going).files)
        .filter(|(p, _)| fs::metadata(p).and_then(|m| m.modified()).is_ok_and(|t| t < old)).collect();
    v.sort_by_key(|f| std::cmp::Reverse(f.1));
    v
}

/// Moves a folder to another drive and leaves a link, so programs still find it.
pub fn move_folder(from: &Path, to: &Path) -> Res<()> {
    if !from.is_dir() || to.exists() || to.starts_with(from) {
        return Err("Pick an existing folder, and a new place outside it.".into());
    }
    let aside = from.with_file_name(format!("{}.rustydisk-old", from.file_name().ok_or("Pick a folder, not a drive.")?.to_string_lossy()));
    if aside.exists() {
        return Err(format!("{} is left from an earlier move. Check it first.", aside.display()));
    }
    // Renaming first proves nothing has the folder open.
    fs::rename(from, &aside).map_err(say("The folder is in use"))?;
    let result = (|| {
        #[cfg(windows)]
        let root = std::env::var("SystemRoot").unwrap_or(r"C:\Windows".into());
        #[cfg(windows)]
        // robocopy keeps permissions and dates. Its exit codes below 8 mean success.
        let done = Command::new(format!(r"{root}\System32\robocopy.exe")).arg(&aside).arg(to)
            .args(["/E", "/COPYALL", "/DCOPY:DAT", "/XJ", "/R:1", "/W:1", "/NFL", "/NDL", "/NP"]).output().map_err(say("Could not copy the folder"))?;
        #[cfg(unix)]
        // Keeps permissions, dates and links.
        let done = crate::unix::user_command("cp").args(if cfg!(target_os = "macos") { ["-R", "-p", "--"] } else { ["-a", "-T", "--"] }).arg(&aside).arg(to).output().map_err(say("Could not copy the folder"))?;
        if if cfg!(windows) { done.status.code().is_none_or(|c| c >= 8) } else { !done.status.success() } {
            return Err("Some files could not be copied.".to_string());
        }
        let count = |p| scan(p, &mut |_| true);
        let (a, b) = (count(&aside), count(to));
        let sum = |s: &Scan| (s.files.len(), s.skipped, s.files.iter().map(|f| f.1).sum::<u64>());
        if sum(&a) != sum(&b) || a.skipped > 0 {
            return Err("The copy does not match the original.".to_string());
        }
        #[cfg(unix)]
        return std::os::unix::fs::symlink(to, from).map_err(say("Could not create the link"));
        #[cfg(windows)]
        let text = |p: &Path| p.to_str().filter(|s| !s.contains(['"', '%'])).map(str::to_string).ok_or("That folder name cannot be used.".to_string());
        #[cfg(windows)]
        let link = Command::new(format!(r"{root}\System32\cmd.exe")).raw_arg(format!("/d /c mklink /J \"{}\" \"{}\"", text(from)?, text(to)?)).output();
        #[cfg(windows)]
        if link.is_ok_and(|o| o.status.success()) { Ok(()) } else { Err("Could not create the link.".to_string()) }
    })();
    if let Err(e) = result {
        fs::rename(&aside, from).map_err(|x| format!("{e} Your files are safe in {}, but it could not be renamed back: {x}", aside.display()))?;
        return Err(format!("{e} Nothing was moved."));
    }
    fs::remove_dir_all(&aside).map_err(|e| format!("The folder was moved, but the old copy in {} could not be deleted: {e}", aside.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_duplicates_and_moves_a_folder() {
        let base = std::env::temp_dir().join(format!("rustydisk-files-{}", std::process::id()));
        let (a, b) = (base.join("a"), base.join("moved"));
        fs::create_dir_all(a.join("sub")).unwrap();
        for (name, text) in [("1.txt", "same"), ("sub/2.txt", "same"), ("3.txt", "diff"), ("4.txt", "longer")] {
            fs::write(a.join(name), text).unwrap();
        }
        let s = scan(&a, &mut |_| true);
        assert_eq!(s.files.len(), 4);
        assert_eq!(largest(&s, 1)[0].1, 6);
        assert_eq!(space_map(&s, &a).iter().find(|x| x.0 == a.join("sub")).unwrap().1, 4);
        let d = duplicates(&s, &mut |_| true);
        assert_eq!((d.len(), d[0].len()), (1, 2));

        match move_folder(&a, &b) {
            Ok(()) => assert_eq!(scan(&b, &mut |_| true).files.len(), 4),
            // Copying permissions needs admin; without it, the original must be back in place.
            Err(e) => assert!(e.contains("Nothing was moved"), "{e}"),
        }
        assert_eq!(fs::read_to_string(a.join("sub/2.txt")).unwrap(), "same");
        let _ = if cfg!(windows) { fs::remove_dir(&a) } else { fs::remove_file(&a) }; // removes only the link, if there is one
        fs::remove_dir_all(&base).unwrap();
    }
}
