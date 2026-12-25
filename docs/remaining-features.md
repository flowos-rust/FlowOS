# Flow OS — remaining PDF requirements (25 December 2026)

Source: the six-page user-provided status PDF, especially pages 2, 5 and 6. The user later removed NanaZip from the requested app list and asked for Flow Archive instead. The PDF records several long-term engineering goals; passing a VM test or providing a desktop application built for Windows does not satisfy any hardware/Windows-compatibility goal by itself.

| Requirement | Current evidence / milestone | Acceptance requirement |
| --- | --- | --- |
| Reliable source rebuild | Rust 1.101.0 release compiled; `scripts/build-minimal-image.py` builds a fresh GPT/FAT16/FAT32 image from kernel source without seed, QEMU actual native FAT read and desktop verified. Full trial still uses original seed without modifying DATA or GPT. | Rebuild and boot in VM, then independently recover missing app generator sources for full from-source disk generation |
| Installer and actual hardware | Standalone blank-disk UEFI installer passed virtual NVMe installation and read-back and independent boot again with the newly rebuilt kernel; refused a 512 MiB target containing data and left every byte unchanged | Verify boot, install, reboot, file read/write and stability on a dedicated real test disk; never the user's Windows/data disk |
| Native Flow Archive instead of NanaZip | Native Files now creates real DEFLATE/STORE ZIPs and extracts them; QEMU round-trip preserved SHA-256 and refused overwrite; [host tests](../tests/archive_host.py) | Native ZIP now handles bounded nested/empty folders and UTF-8 long names; QEMU verified an Arabic long filename, CRC, byte-identical round-trip and duplicate refusal. Large files, RAR/7z and encryption remain. |
| RustyFiles | Official RustyFiles 1.2.2 x64 portable (ZIP and inner EXE SHA verified) attempted in isolated offline QEMU; loader correctly refused 52 import descriptors vs limit 32. Static audit (before HeapSize addition): 602/774 imported names absent from shim table, not proof of runtime semantics. HeapSize now implemented with real process-local requested-size tracking; two concurrent guest PE fixtures validated sizes, invalid and freed pointers, and LastError. Existing loader restrictions remain. [Reproducible audit](../tests/rustyfiles_compat.py). Files/WFORGE remain native substitutes. | Run an official compatible build, open folders, copy/move/delete/search, preserve data and verify APIs used by that application |
| PdfCraft | Original read-only [multi-page text and JPEG scan preview](pdf-preview.md), bounded classic incremental xref and 2MiB documents. 108 parser checks, 1000 damaged-input mutations, actual private-reference six pages rendered in native guest; separate decoder, 120 mutations. Actual QEMU text and two-page 1654×2339 JPEG navigation, visible OCR text/counters, fit page/width and both boundaries. Not full PdfCraft. | Open real PDFs, render accurately, verify actual required editing/export functions |
| Cap | Not integrated | Real screen and audio recording, saved playable video, settings and UI |
| xtool | Not integrated | Identify the exact requested project and run its actual supported workflow |
| DirectX and real graphics card | CPU-only subset, QEMU virtual graphics; no real GPU driver | GPU identification, mode set, frame presentation, acceleration and actual API conformance on target hardware |
| USB storage | [Read-only BOT/SCSI and FAT root preview](usb-storage-probe.md) verified real FAT16 USB root listing and a 600-byte file spanning two clusters through Terminal; unchanged USB/disk hashes and working HID. FAT32/MBR/GPT parser host-tested. | Native Files browses bounded nested FAT16/FAT32 directories and VFAT long UTF-8 names; QEMU verified a 600-byte long Arabic filename, explicit copy-out to C: and byte-identical extracted output, duplicate refusal and unchanged original USB/trial. No USB writes, large/bulk copies, hotplug or physical tests yet. |
| Wi-Fi and Bluetooth | Not supported on real hardware | Tested adapter enumeration, connection, reconnection and security on identified chipsets |
| Face recognition | Not implemented | Camera hardware support and privacy-preserving authentic enrollment/rejection tests, never bypass authentication |
| MP3 | [Native MP3 decoder](mp3.md) host tests and release compile passed; guest finite PCM/DMA playback validated duration and pitches for a generated MP3 with 1280 MiB RAM; low-memory oversized file was refused. Longer streaming, controls and physical audio remain to test. | Authorized test audio decoded and played, malformed data safely rejected, audio regressions tested |
| H.264 | User contribution 8120385: actual ring-3 decoder built and QEMU test passed on synthetic silent 160×120 baseline H.264 clip (10 fps, 50 frames; visual final frame 49), malformed AVC refused and normal exit confirmed. Stage the EXE using scripts/stage-flowavc.py. User a0d38fe adds finite AAC-LC preview support. At 768 MiB video continued but optional audio did not start; at 1280 MiB guest playback/pause/resume and captured audio passed (4.98s at 996Hz from a generated 997Hz tone, DMA resumed at frame 116032). User 62c05a9 built-in Video worker independently verified on integrated kernel at 1280MiB: native frame, audio start, pause/held frame, resume at DMA frame 143744, normal end; captured 4.94s at 996Hz from generated 997Hz tone. Main/High, longer streams and physical performance remain unverified. | Valid authorized H.264 clips decode and play with correct timing, invalid clips fail safely |
| JavaScript | Existing browser loads constrained pages, no JS runtime | Sandboxed JS engine, DOM integration and representative browser compatibility tests |
| Adobe / Unity / Android Studio | Not compatible | Real authorized software installations and representative workflows tested, not mockups or small custom EXEs |

## Build dependency blocker

The GitHub source snapshot contains the Rust kernel but **does not include** the old `tools/win32/` build scripts, sample media generator scripts, the sample files in `dist/`, or the original Mozilla root-store generation tools referenced by `scripts/make-image.sh`. The new `scripts/rebuild-trial.py` therefore reuses the exact authorized original trial image as a seed and replaces only the EFI boot kernel in a **new regular file**. It checks the base SHA-256, GPT geometry/checksums, kernel read-back and every byte outside the ESP; it refuses an existing output. This is a reproducible rebuild path until the original sample build sources can be restored; it is not a full source-only reconstruction.

The source-only minimal profile is separately reproducible and does not bundle legacy demo EXEs or the missing TLS root-store assets. It is not equivalent to the full trial.

```sh
cargo build --release --manifest-path kernel/Cargo.toml
python3 scripts/build-minimal-image.py kernel/target/x86_64-unknown-uefi/release/flow-kernel.efi /path/to/minimal.img
```

```sh
cargo build --release --manifest-path kernel/Cargo.toml
python3 scripts/rebuild-trial.py /path/to/original/flow-os.img kernel/target/x86_64-unknown-uefi/release/flow-kernel.efi /path/to/new-flow-test.img
```

`tools/uefi-installer/build-media.py` now builds an independent installer from a SHA-256-pinned rebuilt trial, verifying the read-back and embedding that exact image CRC. It refuses to overwrite an existing output. A newly generated installer completed a virtual NVMe installation and every source partition was identical after installation.

The trial image and device-specific tests must remain separate from personal data or the production Windows drive. A physical install is not verified by a virtual test.
