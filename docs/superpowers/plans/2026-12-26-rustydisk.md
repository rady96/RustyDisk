# RustyDisk Implementation Plan

**Goal:** One small Rust `.exe` covering the design's five stages.

**Architecture:** A disk engine built on Windows disk control calls, with Windows' own tools for formatting, checking and boot work. The interface is a native window using real Windows controls that we draw ourselves, so keyboard and screen reader support come from Windows.

**Tech stack:** Rust 1.100, `windows-sys` as the only dependency.

**Spec:** `docs/superpowers/specs/2026-12-26-rustydisk-design.md`

## Changes from the spec

- Windows password reset is dropped.
- Drawing uses GDI+ on native controls instead of Direct2D: less code, and accessible by default.
- No installer: a single `.exe` does not need one.

## Global constraints

- Windows 10 and 11, x64 and ARM64. Target under 2 MB.
- Nothing touches a disk before Apply.
- Re-check a disk's identity and layout immediately before each step. Stop on the first failure.
- The disk running Windows cannot be wiped, formatted or converted while in use.
- Tests write only to virtual disks the test itself created.

## Files

| File | Responsibility |
|---|---|
| `src/layout.rs` | Partition model, alignment, free space, resize and move arithmetic. No I/O. |
| `src/disk.rs` | List disks and volumes, read and write partition tables, lock volumes |
| `src/ops.rs` | The pending list: operations, validation, preview, apply |
| `src/copy.rs` | Clone, image, wipe, journaled move, surface and speed tests |
| `src/fat32.rs` | FAT32 formatter for volumes above 32 GB |
| `src/tools.rs` | Windows tools: format, check, BitLocker, boot repair, defrag |
| `src/files.rs` | Space map, large and duplicate files, junk, app mover |
| `src/recover.rs` | Lost partitions and deleted files |
| `src/ui.rs` | Window, disk map, dialogs, themes |
| `tests/vhd.rs` | End-to-end tests on throwaway virtual disks |

## Order

- [ ] Layout arithmetic, test first
- [ ] Listing disks (read-only), checked against `Get-Disk` and `Get-Partition`
- [ ] Pending list, validation and preview, test first
- [ ] Partition edits, format and resize, tested on a virtual disk
- [ ] Copy, image, wipe, move and convert, checked by file hashes
- [ ] Boot, recovery and clean-up tools
- [ ] Interface
- [ ] README, license, size report

## Review focus

- A disk is unplugged or changed between queueing and Apply: stop, write nothing.
- A volume is in use: report it, do not force it.
- A move is interrupted: resume from the journal without losing data.
- The clone target is smaller than the data: refuse before writing.
- Disks with 4096-byte sectors: all arithmetic uses the disk's sector size.
