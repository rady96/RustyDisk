<p align="center"><img src="docs/images/logo.svg" width="112" alt="RustyDisk logo"></p>

<h1 align="center">RustyDisk</h1>

<p align="center">
A free, open source disk manager for Windows, Mac and Linux.<br>
Written in Rust. No installer, and only about 700 KB on Windows.
</p>

<p align="center">
<a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-B93A0A" alt="MIT license"></a>
<img src="https://img.shields.io/badge/Windows-10%20and%2011-3A6EA5" alt="Windows 10 and 11">
<img src="https://img.shields.io/badge/macOS-11%2B-3A6EA5" alt="macOS 11 or later">
<img src="https://img.shields.io/badge/Linux-x86__64-3A6EA5" alt="Linux x86-64">
<img src="https://img.shields.io/badge/status-early%20version-6B6B75" alt="Early version">
</p>

<p align="center">
<a href="https://buymeacoffee.com/hiveledger"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/coffee-dark.png"><img src="docs/images/coffee-light.png" width="220" alt="Buy me a coffee"></picture></a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/disks-dark.png">
  <img src="docs/images/disks-light.png" alt="The Disks page: one disk with its partitions, and the actions for the selected drive C">
</picture>

> [!WARNING]
> **Early version.** Changing disks has only been tested on small virtual disks and disk images. Back up first, and do not use it on a disk you cannot afford to lose.

## What it does

This is the Windows version. Mac and Linux have [most of it](#windows-mac-and-linux).

<table>
<tr>
<td width="56" align="center"><img src="docs/images/icons/disks.svg" width="30" alt=""></td>
<td><b>Disks</b><br>Create, delete, format, resize, extend, split and move partitions. Change letters, check and repair, and convert FAT32 to NTFS. Set up or format whole disks, clone them, back them up to a file and restore them, write ISOs to USB, erase, wipe with zeros, and use virtual disks.</td>
</tr>
<tr>
<td width="56" align="center"><img src="docs/images/icons/health.svg" width="30" alt=""></td>
<td><b>Health</b><br>Drive health, speed test, surface test, optimizing and BitLocker.</td>
</tr>
<tr>
<td width="56" align="center"><img src="docs/images/icons/recover.svg" width="30" alt=""></td>
<td><b>Recover</b><br>Find lost partitions, and deleted files on NTFS drives.</td>
</tr>
<tr>
<td width="56" align="center"><img src="docs/images/icons/cleanup.svg" width="30" alt=""></td>
<td><b>Clean up</b><br>Space by folder, largest, duplicate and junk files, a file shredder, and moving folders to another drive.</td>
</tr>
<tr>
<td width="56" align="center"><img src="docs/images/icons/boot.svg" width="30" alt=""></td>
<td><b>Boot</b><br>Repair startup files, show boot entries, and convert the Windows disk from MBR to GPT.</td>
</tr>
<tr>
<td width="56" align="center"><img src="docs/images/icons/usb.svg" width="30" alt=""></td>
<td><b>Rescue USB</b><br>Start a PC from USB straight into RustyDisk. <b>Not usable yet</b>, see <a href="#rescue-usb">below</a>.</td>
</tr>
</table>

Everything that changes a disk waits in a list until you press **Apply**, and you can undo it until then. Right-click a disk, a partition, free space or a result to see what you can do with it. The disk running Windows cannot be erased, and replacing everything on any other disk asks you to confirm first.

## Screenshots

**Health**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/health-dark.png">
  <img src="docs/images/health-light.png" alt="The Health page, with a card for each tool">
</picture>

**Clean up**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/cleanup-dark.png">
  <img src="docs/images/cleanup-light.png" alt="The Clean up page, with a card for each tool">
</picture>

**Boot**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/boot-dark.png">
  <img src="docs/images/boot-light.png" alt="The Boot page, with a card for each tool">
</picture>

## Windows, Mac and Linux

The Mac and Linux versions are new in 0.2.0 and do less than the Windows one:

| | Windows | Mac | Linux |
|---|---|---|---|
| Create, delete, format and erase, set up disks | Yes | Yes | Yes |
| Clone, back up and restore disks, write ISOs | Yes | Yes | Yes |
| Speed and surface tests, recovery, clean-up tools | Yes | Yes | Yes |
| New partitions can be | NTFS, exFAT, FAT32 | APFS, HFS+, exFAT, FAT32 | ext4, btrfs, NTFS, exFAT, FAT32 |
| Format a whole disk, check and repair partitions | Yes | Yes | Yes |
| Resize and extend | NTFS | APFS, HFS+ (GPT disks) | ext4, btrfs, NTFS |
| Split and move partitions, drive letters | Yes | No | No |
| Virtual disks, BitLocker, drive health, Boot and Rescue USB | Yes | No | No |

On Mac and Linux, the disk running the system cannot be changed at all. These versions were tested on GitHub's machines with disk images, and nobody has tried them on a real desktop yet. If something does not work, please [open an issue](https://github.com/rady96/RustyDisk/issues).

## Get it

**[Download RustyDisk](https://github.com/rady96/RustyDisk/releases/latest)**. It is one file, with nothing to install.

- **Windows 10 and 11, 64-bit:** open the `.exe`. Windows may say the publisher is unknown, because the program is not signed.
- **Mac, macOS 11 or later:** unzip and open RustyDisk. macOS blocks it the first time, because it is not signed by a registered developer. Allow it under **System Settings > Privacy & Security > Open Anyway**.
- **Linux, 64-bit Intel or AMD:** unpack it and run `./rustydisk`. It needs `pkexec` to ask for your password and, on X11, `libxkbcommon-x11`. Most desktops have both. Formatting uses the tools of each file system, such as `btrfs-progs` or `exfatprogs`.

RustyDisk asks for administrator rights, because changing disks needs them.

**If your antivirus warns you:** some scanners, including Microsoft Defender, have flagged the unsigned Windows program of version 0.1.0. GitHub builds every download from the source here, and you can check that yours is one of them:

```
gh attestation verify <file> --repo rady96/RustyDisk
```

Or, with [Rust](https://rustup.rs) installed, build it yourself:

```
cargo build --release
```

The program is then in `target/release`.

## Not there yet

Merging partitions, converting data disks between MBR and GPT without erasing them, NTFS to FAT32, dynamic disks, editing logical partitions, moving Windows to a new drive, Windows To Go, and SSD secure erase. On Mac and Linux, also moving partitions. On Windows, also formatting for Linux.

## Rescue USB

**Boot > Make rescue USB** erases a USB drive of at least 1 GB and copies this PC's own Windows recovery system to it, with RustyDisk added. Nothing is downloaded. The USB contains Microsoft files from your PC, so do not share copies of it.

- **It is not usable yet.** On the one PC started from it so far, RustyDisk opened but did not respond to clicks. The cause is not known.
- Drive health, optimizing and making another rescue USB are not available there.
- RustyDisk will not change disks from the USB while a Windows on the PC is asleep. Choose **Restart** in Windows first, not **Shut down**.
- Keep the USB plugged in. The progress of partition moves is saved on it.

## Known issue

After its partitions were changed, Windows sometimes takes 3 minutes to detach a virtual disk. In stress tests this happened in roughly one of six runs. It finished by itself every time, with all files intact. RustyDisk can only wait for it. This may also be the hang seen in one early test, which was never fully explained.

## Test

```
cargo test
```

The end-to-end tests change only small virtual disks they create themselves. Run them from an administrator prompt:

```
cargo test --test vhd -- --ignored --skip stress
cargo test --test vhd stress -- --ignored --test-threads=1
```

On Mac and Linux they change only disk images they create, and need `sudo`:

```
cargo test --test images --config "target.'cfg(unix)'.runner='sudo'" -- --ignored --test-threads=1
```

## Image format

`.rdimg` files, little endian: `RDISKIMG`, then u32 version (1), u32 sector size, u32 layout (0 MBR, 1 GPT) and u64 length. After that, one record per 1 MiB: `0` for all zeros, or `1` followed by the data and its CRC-32.

## License

[MIT](LICENSE)
