# RustyDisk design

Status: draft, waiting for approval.

## Intent

A free, open source (MIT) replacement for Windows Disk Management, written in Rust, that does everything you need to do with disks, looks good, and is a very small download. It should match the features of AOMEI Partition Assistant (all editions) with nothing behind a paywall.

Feature source: AOMEI's home, comparison, Standard and Professional pages, read 2026-12-26. Those pages are marketing copy, so the exact behaviour of each feature is our own design.

## Goals

- One portable `.exe`, no installer, no bundled browser or runtime. Target: under 2 MB with every stage in. This is a target, not a measurement.
- Windows 10 and 11, x64 and ARM64.
- Nothing touches a disk until the user presses Apply.

## Non-goals

- Windows 7 and 8 (current Rust does not support them), Linux, macOS.
- Storage Spaces.
- AOMEI's license tiers.

A failure even if it works: losing someone's data without a clear warning, or growing into a bloated suite.

## Approaches

**Disk engine**
1. *Windows' own storage features for whatever they support, our own code for the rest.* Smallest and safest: Microsoft's code does the risky everyday work. **Proposed.**
2. Our own code for everything. Full control, but far more code that can destroy data.
3. Drive `diskpart` and PowerShell for everything. Quick to write, but slow, with fragile text parsing and poor errors.

**Interface**
1. *Native Win32 window, drawn by us with Direct2D.* Tiny file, full control of the look, more drawing code. **Proposed.** Keyboard and screen reader support must be built in.
2. A Rust GUI library such as egui or Slint. Less code, larger file.
3. A web view (Tauri). Easiest styling, but depends on WebView2, which is missing in the rescue environment.

Option 1 also runs from the rescue USB in stage 4, so one program covers both.

## Interface

```
+ RustyDisk ---------------------------------------+
| Disks | Health | Recover | Clean up | Rescue     |
+--------------------------------------------------+
| Disk 0  SanDisk 256 GB   GPT   Healthy           |
| [EFI][ C: Windows ########......][Recovery]      |
| Disk 1  USB 64 GB        MBR   Healthy           |
| [ E: Photos ###... ][ Unallocated              ] |
+--------------------------------------------------+
| E: Photos   Resize  Format  Letter  Delete  More |
+--------------------------------------------------+
| Pending: 1. Shrink E: to 40 GB    [Undo] [Apply] |
+--------------------------------------------------+
```

- Partition bars are to scale, with a minimum width so small partitions stay clickable. Drag an edge to resize, or type a size.
- Light and dark themes follow Windows. Full keyboard use, high contrast, reduced motion, screen reader names.
- Interaction patterns are taken from Open UI references, never their assets or branding.
- A tab appears only once its stage ships.

## Safety rules

- Changes wait in a list, with a before and after preview. Undo works until Apply.
- Right before each step, the disk's identity (serial, size, layout) is checked again. If anything changed, stop.
- Volumes are locked and dismounted before raw writes. If the lock fails, stop.
- The first failed step stops the list and reports what was and was not done.
- The running Windows disk cannot be wiped, formatted or converted from inside itself. Work that needs it offline goes through the rescue environment.
- Erasing a whole disk asks for confirmation, naming the disk and its size.
- A partition table backup is saved to a file on another disk before the table is changed.
- Moving a partition writes a journal so an interrupted move can resume. The app still recommends a backup first.

## Stages

Each stage is a usable release with its own plan and tests.

### Stage 1: Disk manager
Create, delete, format (NTFS, FAT32 including above 32 GB, exFAT, ReFS where Windows allows it), quick partition, shrink and extend, label, drive letter, hide and unhide, set active, partition type ID, check and repair, initialize, MBR/GPT conversion of empty disks, online/offline, create/attach/detach VHD and VHDX, pending list with preview, optional shutdown when finished.

### Stage 2: Copy, test and protect
Clone disk or partition (including smaller to larger, or to a smaller disk when the data fits), image backup and restore, write ISO to USB, wipe disk or partition, shred files and folders, health and live temperature, surface test, speed test (sequential and random), defrag and scheduled defrag, BitLocker on/off/unlock.

### Stage 3: Move and convert
Move partitions, merge, split, allocate free space between partitions, one-click space adjustment, 4K alignment, MBR/GPT conversion that keeps data, FAT32 to NTFS and NTFS to FAT32, primary/logical conversion, volume serial number, FAT12/16, Ext2/3/4 (create, format, check, copy), basic/dynamic conversion, dynamic volumes (simple, spanned, striped, mirrored, RAID-5).

### Stage 4: Boot and rescue
Rescue USB and ISO built from the PC's own Windows recovery image, adding RustyDisk to the recovery menu, moving and resizing the Windows partition offline, Windows migration to a new drive, system disk MBR/GPT conversion, boot file repair, rebuild MBR, UEFI boot entry manager, Windows To Go, SSD secure erase, Windows password reset.

### Stage 5: Recover and clean up
Recover lost partitions, recover deleted files (fast and full scan), junk cleaner, large files, duplicate finder, disk space map, app and folder mover.

## Limits set by Windows or hardware

- Turning BitLocker on needs a Pro or higher Windows edition.
- RAID-5 dynamic volumes need Windows Server. Dynamic disks are deprecated by Microsoft.
- NTFS to FAT32 cannot keep files over 4 GB, permissions, or encrypted and compressed attributes. The app checks first and refuses if data would be lost.
- Files deleted from an SSD are often unrecoverable, because the drive clears them itself.
- Some SSDs and USB adapters refuse the secure erase command.
- Password reset covers local accounts only, runs only from the rescue USB, and needs the BitLocker recovery key on encrypted drives. It warns that files encrypted with Windows EFS become unreadable.
- Registry cleaning is limited to leftover uninstall entries. Broader cleaning breaks things and gains nothing.

## Testing

- Layout arithmetic, the pending list, file system writers and parsers get automated tests that need no disk.
- Every destructive action is tested only on throwaway virtual disks, never on a physical disk of the developer's PC. Test code refuses any disk that is not a virtual disk it created.
- Moves are tested by interrupting them midway and checking file hashes after resuming.
- Stage 4 is tested in a virtual machine. Health, secure erase and USB booting also need volunteers with real hardware, and stay marked experimental until then.
- The build reports the `.exe` size.

## Left to the builder

Module layout, exact colours, wording, icon, and image file format (must be documented and checksummed).
