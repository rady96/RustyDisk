Make bootable USBs from Windows and Linux ISOs, choose between five designs, and see how full and how healthy your drives are. Download the file for your system below.

> [!WARNING]
> **Early version.** Changing disks has only been tested on virtual disks, disk images and virtual machines. Back up first, and do not use it on a disk you cannot afford to lose.

**New**
- **Bootable USB**, under **Boot**: Windows 10 and 11 installers for new and old PCs, with options to skip Windows 11's hardware checks and the Microsoft account. Linux as an exact copy, as copied files, or as a drive that remembers your files and settings. On Windows, also a Windows that runs from the USB drive.
- **Check an ISO**, **Get an ISO** from the official pages, and **Test a USB drive** for bad spots and fake sizes.
- **Settings** with five designs: RustyDisk, Apple, Windows, Simple and Hacker. Each has its own layout. Choose light or dark, and larger text.
- **Usage circles, bars and graphs** for drives, health, temperature, junk, large files, and speed and surface tests.
- **A progress bar** for everything that runs in the background.
- **Mac installer:** open the `.dmg` and drag RustyDisk onto Applications.

**Better**
- Reading the disks no longer blocks the window.
- Converting a drive, and resizing on a Mac, try again when the system is briefly using the drive.
- The rescue USB no longer takes every Windows with a sleep file for a sleeping one, and **Repair startup files** also works while Windows is asleep.
- Converting the Windows disk to GPT is refused for a portable Windows, which would not start any more.
- Junk files are listed largest first.
- The whole window fits on small screens.

**Opening it**
- **Windows:** Windows may say the publisher is unknown, because the program is not signed. Some antivirus programs, including Microsoft Defender, flagged version 0.1.0.
- **Mac:** macOS blocks it the first time. Allow it under **System Settings > Privacy & Security > Open Anyway**.
- **Linux:** unpack it and run `./rustydisk`. It needs `pkexec` and, on X11, `libxkbcommon-x11`.
- To check that GitHub built your file from this source, run `gh attestation verify <file> --repo rady96/RustyDisk`.

**Known:** the rescue USB works in virtual machines. On the one real PC tried, an earlier version did not respond to clicks. The likely cause is fixed, but not confirmed on a real PC yet.
