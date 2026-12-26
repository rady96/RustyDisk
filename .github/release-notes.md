RustyDisk now runs on Mac and Linux too. Download the file for your system below. There is nothing to install.

> [!WARNING]
> **Early version.** Changing disks has only been tested on small virtual disks and disk images. Back up first, and do not use it on a disk you cannot afford to lose.

**New**
- **Mac and Linux versions:** see, create, delete, format, resize, check and erase partitions, set up disks, clone, back up and restore, write ISOs, test disks, recover files and clean up. They cannot move partitions yet, and nobody has tried them on a real desktop yet, so please [report](https://github.com/rady96/RustyDisk/issues) what does not work.
- **Everything waits for Apply:** cloning, restoring, writing ISOs, checking, converting, BitLocker, startup repair and the rescue USB now go on the same list as partition changes. The list says which partition each step is about.
- **Extend** a partition into the free space behind it, and **Format disk** to turn a whole disk into one partition.
- **Right-click** disks, partitions, free space and results.
- `--help` and `--version`.
- The Windows program now shows its name, version and source in its properties.
- A **Buy me a coffee** button, if you want to support the project.

**Opening it**
- **Windows:** Windows may say the publisher is unknown, because the program is not signed. Some antivirus programs, including Microsoft Defender, flagged version 0.1.0.
- **Mac:** macOS blocks it the first time. Allow it under **System Settings > Privacy & Security > Open Anyway**.
- **Linux:** unpack it and run `./rustydisk`. It needs `pkexec` and, on X11, `libxkbcommon-x11`.
- To check that GitHub built your file from this source, run `gh attestation verify <file> --repo rady96/RustyDisk`.

**Known:** on Windows, **Make rescue USB** does not give you a usable USB yet. RustyDisk opens from it, but did not respond to clicks on the one PC tried.
