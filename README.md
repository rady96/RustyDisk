# RustyDisk

A free, open source disk manager for Windows 10 and 11. One small `.exe`, no installer.

> **Early version.** Do not use it on disks you have not backed up.

## What it does

- **Disks:** create, delete, format, resize, split and move partitions, change letters, set up new disks, clone disks, back up to and restore from image files, write ISOs to USB, erase, and use virtual disks.
- **Health:** drive health, speed test, surface test, optimizing, and BitLocker.
- **Recover:** find lost partitions and deleted files on NTFS drives.
- **Clean up:** space by folder, largest, duplicate and junk files, file shredder, and moving folders to another drive.
- **Boot:** repair startup files, show boot entries, and convert the Windows disk from MBR to GPT.
- **Rescue USB:** start a PC from USB straight into RustyDisk, even when its Windows does not start.

Partition changes wait in a list until you press **Apply**. The disk running Windows cannot be erased, and erasing any other disk asks you to confirm first.

## Not there yet

Merging partitions, converting data disks between MBR and GPT without erasing them, NTFS to FAT32, Linux partitions, dynamic disks, editing logical partitions, moving Windows to a new drive, Windows To Go, and SSD secure erase.

## Rescue USB

**Boot > Make rescue USB** erases a USB drive of at least 1 GB and copies this PC's own Windows recovery system to it, with RustyDisk added. Nothing is downloaded. The USB contains Microsoft files from your PC, so do not share copies of it.

- **It is not usable yet.** On the one PC started from it so far, RustyDisk opened but did not respond to clicks. The cause is not known.
- Drive health, optimizing and making another rescue USB are not available there.
- RustyDisk will not change disks from the USB while a Windows on the PC is asleep. Choose **Restart** in Windows first, not **Shut down**.
- Keep the USB plugged in. The progress of partition moves is saved on it.

## Known issue

One early test run hung after a partition had been moved, and its exact cause was never proven. It has not come back in stress tests on virtual disks. Back up before moving a partition.

## Build

```
cargo build --release
```

The program is `target\release\rustydisk.exe`. It asks for administrator rights, which Windows requires for changing disks.

## Test

```
cargo test
```

The end-to-end tests change only small virtual disks they create themselves. Run them from an administrator prompt:

```
cargo test --test vhd -- --ignored --skip stress
cargo test --test vhd stress -- --ignored --test-threads=1
```

## Image format

`.rdimg` files, little endian: `RDISKIMG`, then u32 version (1), u32 sector size, u32 layout (0 MBR, 1 GPT) and u64 length. After that, one record per 1 MiB: `0` for all zeros, or `1` followed by the data and its CRC-32.

## License

MIT
