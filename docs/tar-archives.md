# Native TAR archive preview and extraction

Files now recognizes `.tar`, `.tar.gz` and `.tgz` (case-insensitive).
On C:, select a single supported archive. Space opens its contents preview;
select the other pane's destination folder, then use **Extract TAR**.
This uses the same checked tree planning and guarded C: writer as **Extract ZIP**.
Create ZIP still creates ZIP only; this change does not add a TAR creator.

## Implemented and bounded

- Strict POSIX ustar regular files and directories, including nested/empty
  directories, empty files, ordinary UTF-8 Arabic filenames, the ustar prefix
  field, and implicit or explicit parents.
- One optional root `.` or `./` directory record is ignored, and a single
  leading `./` is removed from real entry paths. Internal dot/traversal,
  absolute paths, drive paths, backslashes, device names and invalid UTF-8
  are not accepted.
- At most 512 KiB whole input for plain or compressed archives. TAR.GZ/TGZ
  uses one member of the existing original DEFLATE/gzip decoder (CRC-32
  and ISIZE checked) into a separate 2 MiB + 32 KiB whole TAR snapshot.
  The overhead includes TAR padding, headers and end blocks.
- Up to 16 TAR header records (including the optional root), 32 planned
  extraction paths, depth 8, UTF-8 components up to 128 bytes, total
  relative path up to 256 bytes, and 2 MiB per file. Any stricter destination
  path bounds remain in force.
- Strict ASCII octal, unsigned POSIX header checksums, zero data padding,
  and at least two zero termination blocks. All trailing bytes must be zero.
  Raw TAR does **not** have a file-content CRC. An internal CRC of each
  decoded file is checked again before extraction, but cannot authenticate
  a plain TAR's original file data. Preview explicitly says no data CRC.
- The tree and all existing destination names are checked before writing.
  No filesystem permissions, owner, timestamps or links are applied.
  System/code/account write guards are unchanged; no overwrite, no
  existing folder merge, and no extracting directly from D:/USB.
  The FAT writer has no transaction journal: an I/O error or a fresh
  alias collision among new paths can still leave earlier entries, reported
  honestly rather than pretending atomic success.

PAX headers, GNU extensions including sparse/long-name records, other TAR
formats, symlinks, hard links, devices, FIFOs, encrypted archives, standalone
GZ, and concatenated gzip members are deliberately unsupported.
RAR/7z creation or extraction are not implemented by this change. This is
native Flow code, not WinRAR running.

## Regression checks

`python3 tests/tar_host.py` includes the actual Rust parser and original
gzip decoder and uses independent Python tarfile/gzip producers. It checks
three extensions, Arabic names, prefix entries, exact bytes, 2 MiB real
expanded file, 32-path refusal, 46 malformed cases and 250 mutation cases.
`python3 tests/archive_host.py` checks the existing ZIP writer/reader and
Python zipfile interoperability.

`python3 tests/tar_qemu.py --help` documents the offline QEMU Files UI
regression for a rebuilt Flow trial on its own writable copy, including
source SHA-256 verification, actual extraction buttons and independently
checked on-disk payloads and refused writes. This is a virtual guest test,
not physical hardware verification.

Individual release-kernel QEMU run: all three formats previewed and
extracted through the Files toolbar; nine independent exact payload reads
including Arabic filenames and empty files, and all empty directories were
present. Existing destination, protected EXE and bad gzip CRC were refused
before output, with every input archive unchanged. The input trial's SHA-256
remained unchanged. This did not test hardware or general TAR support.
