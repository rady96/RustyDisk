//! Jobs that Windows' own tools do best: health, checking, BitLocker, boot repair and conversion.
use crate::{
    copy::{Res, say},
    disk::{self, Disk, Style},
    ops::EFI,
};
use std::{
    io::Write,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
};

pub fn windows_dir() -> PathBuf {
    std::env::var_os("SystemRoot").unwrap_or(r"C:\Windows".into()).into()
}

fn system32(tool: &str) -> PathBuf {
    windows_dir().join("System32").join(tool)
}

/// Running from the rescue USB. Only Windows' recovery system has this program.
pub fn in_rescue() -> bool {
    system32("winpeshl.exe").exists()
}

/// Runs a Windows tool without a console window and returns what it printed. `ok` is the highest exit code that means success.
pub(crate) fn tool(name: &str, args: &[&str], input: &str, ok: i32) -> Res<String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(system32(name)).args(args).creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(say(&format!("Could not start {name}")))?;
    if let Some(mut i) = child.stdin.take() {
        // A tool that asks nothing may close its input first, which is fine.
        let _ = i.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().map_err(say(&format!("Could not run {name}")))?;
    let clean = |b: &[u8]| String::from_utf8_lossy(b).replace('\0', "").lines().map(|l| l.rsplit('\r').next().unwrap_or("").trim_end()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
    let text = [clean(&out.stdout), clean(&out.stderr)].join("\n").trim().to_string();
    match out.status.code() {
        Some(c) if (0..=ok).contains(&c) => Ok(text),
        c => Err(format!("{name} stopped with code {}.\n{text}", c.unwrap_or(-1))),
    }
}

fn drive(letter: char) -> Res<String> {
    if letter.is_ascii_uppercase() { Ok(format!("{letter}:")) } else { Err("Pick a drive letter.".into()) }
}

/// Only for scripts built from fixed text and numbers.
pub(crate) fn powershell(script: &str) -> Res<String> {
    let strict = format!("$ErrorActionPreference = 'Stop'; {script}");
    tool(r"WindowsPowerShell\v1.0\powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &strict], "", 0)
}

pub fn health() -> Res<String> {
    let script = "Get-PhysicalDisk | ForEach-Object { $r = $_ | Get-StorageReliabilityCounter -ErrorAction SilentlyContinue; \
        \"Disk $($_.DeviceId): $($_.FriendlyName)\"; \"  Health: $($_.HealthStatus)\"; \
        foreach ($p in @(('Temperature','C'),('Wear','% used'),('PowerOnHours','hours on'),('ReadErrorsUncorrected','read errors'),('WriteErrorsUncorrected','write errors'))) { \
        $v = $r.($p[0]); if ($null -ne $v) { \"  $($p[0]): $v $($p[1])\" } else { \"  $($p[0]): not reported\" } } }";
    powershell(script)
}

/// Looks for file system errors. With `fix`, repairs them; that needs the drive to be free.
pub fn check(letter: char, fix: bool) -> Res<String> {
    let d = drive(letter)?;
    // "N" declines scheduling a check at the next start when the drive is in use.
    let args = [d.as_str(), "/F"];
    tool("chkdsk.exe", &args[..1 + fix as usize], "N\n", fix as i32)
}

/// Defragments hard disks and trims SSDs; Windows picks which.
pub fn optimize(letter: char) -> Res<String> {
    tool("Defrag.exe", &[&drive(letter)?, "/O"], "", 0)
}

pub fn schedule_optimize(on: bool) -> Res<String> {
    const NAME: &str = "RustyDisk optimize";
    if on {
        let run = format!("\"{}\" /C /O", system32("Defrag.exe").display());
        tool("schtasks.exe", &["/Create", "/F", "/RU", "SYSTEM", "/SC", "WEEKLY", "/D", "SUN", "/ST", "03:00", "/TN", NAME, "/TR", &run], "", 0)
    } else {
        tool("schtasks.exe", &["/Delete", "/F", "/TN", NAME], "", 0)
    }
}

pub fn bitlocker_status() -> Res<String> {
    tool("manage-bde.exe", &["-status"], "", 0)
}

/// Turns BitLocker on. The returned text holds the recovery key, which must be shown to the user.
pub fn bitlocker_on(letter: char) -> Res<String> {
    tool("manage-bde.exe", &["-on", &drive(letter)?, "-RecoveryPassword", "-UsedSpaceOnly"], "", 0)
}

pub fn bitlocker_off(letter: char) -> Res<String> {
    tool("manage-bde.exe", &["-off", &drive(letter)?], "", 0)
}

/// FAT32 to NTFS, keeping the files. `label` is the drive's current name, which the tool asks for.
pub fn to_ntfs(letter: char, label: &str) -> Res<String> {
    tool("convert.exe", &[&drive(letter)?, "/FS:NTFS"], &format!("{label}\nN\n"), 0)
}

/// Checks whether the Windows disk can go from MBR to GPT. Changes nothing.
pub fn can_convert_windows_disk(d: &Disk) -> Res<String> {
    if !d.system || d.style != Style::Mbr {
        return Err("This is for MBR disks that run Windows. This disk does not need it.".into());
    }
    tool("MBR2GPT.EXE", &["/validate", &format!("/disk:{}", d.index), "/allowFullOS"], "", 0)
}

/// After this the PC must be switched to UEFI in its firmware settings, or it will not start.
pub fn convert_windows_disk(d: &Disk) -> Res<String> {
    can_convert_windows_disk(d)?;
    tool("MBR2GPT.EXE", &["/convert", &format!("/disk:{}", d.index), "/allowFullOS"], "", 0)
}

/// Shrinks a partition where PowerShell is missing, as on the rescue USB.
pub fn shrink_with_diskpart(disk: u32, partition: u32, mb: u64) -> Res<()> {
    let script = std::env::temp_dir().join(format!("rustydisk-{}-{disk}.txt", std::process::id()));
    std::fs::write(&script, format!("select disk {disk}\r\nselect partition {partition}\r\nshrink desired={mb} minimum={mb}\r\n")).map_err(say("Could not prepare the change"))?;
    let result = tool("diskpart.exe", &["/s", &script.display().to_string()], "", 0);
    let _ = std::fs::remove_file(&script);
    result.map(|_| ())
}

/// Rewrites the startup files of the Windows on `letter`, on the same disk, for both old and new firmware.
/// `spare` is a free letter, because the startup partition usually has none.
pub fn repair_boot(disks: &[Disk], letter: char, spare: char) -> Res<String> {
    let windows = format!(r"{}\Windows", drive(letter)?);
    if !PathBuf::from(&windows).join(r"System32\winload.exe").exists() {
        return Err(format!("There is no Windows on {letter}:."));
    }
    let root = format!("{letter}:\\");
    let d = disks.iter().find(|d| d.parts.iter().any(|p| p.vol.as_ref().is_some_and(|v| v.mounts.contains(&root)))).ok_or("That drive is no longer connected.")?;
    let start = d.parts.iter().find(|p| if d.style == Style::Gpt { p.kind == EFI } else { p.active });
    let v = start.and_then(|p| p.vol.as_ref()).ok_or("This disk has no startup partition.")?;
    let old = v.mounts.iter().find(|m| m.len() == 3).and_then(|m| m.chars().next());
    if old.is_none() {
        disk::set_letter(v, Some(spare)).map_err(say("Could not open the startup partition"))?;
    }
    let target = format!("{}:", old.unwrap_or(spare));
    let mut result = tool("bcdboot.exe", &[&windows, "/s", &target, "/f", "ALL"], "", 0);
    if d.style == Style::Mbr {
        result = result.and_then(|a| tool("bootsect.exe", &["/nt60", &target, "/mbr"], "", 0).map(|b| format!("{a}\n{b}")));
    }
    if old.is_none() {
        let mut lettered = v.clone();
        lettered.mounts = vec![format!("{target}\\")];
        disk::set_letter(&lettered, None).map_err(say("Startup was repaired, but its temporary letter could not be removed"))?;
    }
    result
}

pub fn boot_entries() -> Res<String> {
    tool("bcdedit.exe", &["/enum", "firmware"], "", 0)
}

/// Shuts down after a minute, so there is time to stop it with `shutdown /a`.
pub fn shut_down() -> Res<String> {
    if in_rescue() {
        return tool("wpeutil.exe", &["shutdown"], "", 0);
    }
    tool("shutdown.exe", &["/s", "/t", "60", "/c", "RustyDisk has finished its work."], "", 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_tools_and_reports_failures() {
        assert!(tool("cmd.exe", &["/c", "echo hello"], "", 0).unwrap().contains("hello"));
        assert!(tool("cmd.exe", &["/c", "exit 3"], "", 0).unwrap_err().contains("code 3"));
        assert!(tool("cmd.exe", &["/c", "exit 1"], "", 1).is_ok());
        assert!(check('1', false).is_err() && repair_boot(&[], '"', 'S').is_err());
    }
}
