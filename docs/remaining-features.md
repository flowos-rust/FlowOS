# Flow OS — remaining PDF requirements (25 December 2026)

Source: the six-page user-provided status PDF, especially pages 2, 5 and 6. The user later removed NanaZip from the requested app list and asked for Flow Archive instead. The PDF records several long-term engineering goals; passing a VM test or providing a desktop application built for Windows does not satisfy any hardware/Windows-compatibility goal by itself.

| Requirement | Current evidence / milestone | Acceptance requirement |
| --- | --- | --- |
| Reliable source rebuild | Rust 1.101.0 release compiled and reached the real desktop in QEMU; original data image was reused without modifying DATA or GPT | Rebuild and boot in VM, then independently recover missing app generator sources for full from-source disk generation |
| Installer and actual hardware | Standalone blank-disk UEFI installer passed virtual NVMe installation and read-back and independent boot again with the newly rebuilt kernel; refused a 512 MiB target containing data and left every byte unchanged | Verify boot, install, reboot, file read/write and stability on a dedicated real test disk; never the user's Windows/data disk |
| Native Flow Archive instead of NanaZip | Native Files now creates real DEFLATE/STORE ZIPs and extracts them; QEMU round-trip preserved SHA-256 and refused overwrite; [host tests](../tests/archive_host.py) | Native ZIP now handles bounded nested/empty folders and UTF-8 long names; QEMU verified an Arabic long filename, CRC, byte-identical round-trip and duplicate refusal. Large files, RAR/7z and encryption remain. |
| RustyFiles | Current Files/WFORGE are limited native substitutes, not the real app | Run an official compatible build, open folders, copy/move/delete/search, preserve data and verify APIs used by that application |
| PdfCraft | Original read-only [multi-page text preview](pdf-preview.md) parses bounded classic PDF page trees; 68 host checks including two genuine ReportLab-generated pages and 600 mutations; three-page classic and genuine two-page ReportLab ASCII85+Flate guest navigation with OCR-verified text/counters and both page boundaries. Not the real PdfCraft. | Open real PDFs, render accurately, verify actual required editing/export functions |
| Cap | Not integrated | Real screen and audio recording, saved playable video, settings and UI |
| xtool | Not integrated | Identify the exact requested project and run its actual supported workflow |
| DirectX and real graphics card | CPU-only subset, QEMU virtual graphics; no real GPU driver | GPU identification, mode set, frame presentation, acceleration and actual API conformance on target hardware |
| USB storage | [Read-only BOT/SCSI and FAT root preview](usb-storage-probe.md) verified real FAT16 USB root listing and a 600-byte file spanning two clusters through Terminal; unchanged USB/disk hashes and working HID. FAT32/MBR/GPT parser host-tested. | Native Files now exposes a separate read-only USB FAT root; QEMU verified real 600-byte text across two clusters, write/clipboard/transfer refusals and unmodified trial/USB hashes. Nested folders, long names, safe writes, hotplug and physical tests remain. |
| Wi-Fi and Bluetooth | Not supported on real hardware | Tested adapter enumeration, connection, reconnection and security on identified chipsets |
| Face recognition | Not implemented | Camera hardware support and privacy-preserving authentic enrollment/rejection tests, never bypass authentication |
| MP3 | [Native MP3 decoder](mp3.md) host tests and release compile passed; guest finite PCM/DMA playback validated duration and pitches for a generated MP3 with 1280 MiB RAM; low-memory oversized file was refused. Longer streaming, controls and physical audio remain to test. | Authorized test audio decoded and played, malformed data safely rejected, audio regressions tested |
| H.264 | User contribution 8120385: actual ring-3 decoder built and QEMU test passed on synthetic silent 160×120 baseline H.264 clip (10 fps, 50 frames; visual final frame 49), malformed AVC refused and normal exit confirmed. Stage the EXE using scripts/stage-flowavc.py. Main/High, audio, streaming, larger representative clips and physical performance remain unverified. | Valid authorized H.264 clips decode and play with correct timing, invalid clips fail safely |
| JavaScript | Existing browser loads constrained pages, no JS runtime | Sandboxed JS engine, DOM integration and representative browser compatibility tests |
| Adobe / Unity / Android Studio | Not compatible | Real authorized software installations and representative workflows tested, not mockups or small custom EXEs |

## Build dependency blocker

The GitHub source snapshot contains the Rust kernel but **does not include** the old `tools/win32/` build scripts, sample media generator scripts, the sample files in `dist/`, or the original Mozilla root-store generation tools referenced by `scripts/make-image.sh`. The new `scripts/rebuild-trial.py` therefore reuses the exact authorized original trial image as a seed and replaces only the EFI boot kernel in a **new regular file**. It checks the base SHA-256, GPT geometry/checksums, kernel read-back and every byte outside the ESP; it refuses an existing output. This is a reproducible rebuild path until the original sample build sources can be restored; it is not a full source-only reconstruction.

```sh
cargo build --release --manifest-path kernel/Cargo.toml
python3 scripts/rebuild-trial.py /path/to/original/flow-os.img kernel/target/x86_64-unknown-uefi/release/flow-kernel.efi /path/to/new-flow-test.img
```

`tools/uefi-installer/build-media.py` now builds an independent installer from a SHA-256-pinned rebuilt trial, verifying the read-back and embedding that exact image CRC. It refuses to overwrite an existing output. A newly generated installer completed a virtual NVMe installation and every source partition was identical after installation.

The trial image and device-specific tests must remain separate from personal data or the production Windows drive. A physical install is not verified by a virtual test.
