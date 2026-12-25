# Read-only USB storage and FAT root preview

Flow's xHCI driver recognizes a USB Mass Storage transparent-SCSI
Bulk-Only Transport interface (class 08, subclass 06, protocol 50, LUN 0,
alternate setting zero, USB 2.0 full/high speed). It configures separate
bulk IN/OUT rings before arming the HID keyboard/mouse interrupt rings.

The boot probe uses only read-only SCSI commands: INQUIRY, READ
CAPACITY(10), optional REQUEST SENSE plus one bounded capacity retry,
and READ(10), one logical 512-byte sector at LBA 0. It verifies CBW/CSW
transaction identity, residue, transfer length and successful status.
No WRITE CDB is expressible. Boot content is never printed.

## Using the feature

The first successfully probed disk stays available for explicit
Terminal commands:

- `usb` displays controller and read-only USB disk status.
- `usb ls` lists up to 32 short root entries and sizes, read-only.
- `usb cat NAME.TXT` reads and previews a root short-name file of at
  most 2048 bytes, using actual USB READ(10) sectors. The Latin console
  shows non-printable and non-ASCII bytes as question marks.

Supported filesystem scope: FAT16/FAT32 over 512-byte sectors with
superfloppy BPB, primary FAT MBR partition, or CRC-checked GPT Microsoft
Basic Data partition. The reader checks capacity, geometry, FAT entry
bounds, active FAT selection, directory and file chain length and
cycles, short names, duplicate names and maximum reads. Partial root
listings are explicitly labeled; lookup refuses incomplete/ambiguous
root scans. This implementation never executes a USB file and does not
automatically read or print a private file at boot.

Runtime bulk transactions hold a nonblocking controller-state guard
while leaving PIT interrupts enabled. Timer polling takes the same
guard, and HID completion events for other slots are handled by the
synchronous consumer during bulk reads. Each explicit filesystem
operation has a 400 tick (~4 seconds) deadline and a 192-sector read
budget. A disconnected or changed port, transport failure or
inconsistent transfer quarantines the storage slot until reboot; its
DMA page is never reused after a failed transaction.

Files now exposes a separate **USB** chip in each pane when a read-only
storage probe succeeded. A click reads the FAT root; clicking the USB
chip again refreshes it. Search and sort filter the bounded 32-entry
root listing. Space or Enter previews root text files up to 2048 bytes
as sanitized ASCII, with no rich rendering or execution. Subfolders are
listed but cannot be entered. All edit, rename, create, delete, trash,
move, copy, archive, clipboard, program launch and drag/drop paths
refuse USB; C: and D: are not aliases for USB. When a storage slot is
unavailable or the FAT parser refuses the media, Files reports an
error and remains on the USB pane until the user switches back.
This is **not a writable USB mount**, USB disk install target,
copy/write capability, or a replacement for FLOWDATA. AHCI/NVMe mount
and guarded-write behavior is unchanged. Long filenames, recursive
directories, FAT12, exFAT, NTFS, larger files, multiple USB storage
devices, hotplug, hubs, UAS, superspeed and physical-device validation
are not yet supported/verified.

## Tests

Host:
```
rustc --test --edition 2021 kernel/src/usb_mass.rs -o /tmp/flow-usb-mass-tests
/tmp/flow-usb-mass-tests
rustc --test --edition 2021 kernel/src/usb_fat.rs -o /tmp/flow-usb-fat-tests
/tmp/flow-usb-fat-tests
cargo build --locked --release --manifest-path kernel/Cargo.toml
```

QEMU smoke test: make a **new regular-file** FAT16 image, containing a
known 600-byte root `FLOWTEST.TXT`, and use a separately rebuilt regular
trial image; **do not use real physical disks**. The test script runs
with snapshot mode and attaches the USB image read-only, checks both
image SHA-256 digests before/after, types the actual Terminal commands,
and saves screenshots and a QEMU BOT trace. With appropriate local
QEMU/OVMF paths:
```
python3 tests/usb_fat_qemu.py \
  --qemu /usr/bin/qemu-system-x86_64 --firmware /usr/share/qemu \
  --code /usr/share/OVMF/OVMF_CODE_4M.fd --vars /usr/share/OVMF/OVMF_VARS_4M.fd \
  --trial /path/to/rebuilt-trial.img --usb /path/to/disposable-usb.img \
  --out /path/to/new-test-output-directory
```

The corresponding native Files UI test uses the same inputs and
separately verifies the USB chip, actual text preview, refusal of
destructive/transfer actions, and returning to C:. Run the command
above using `tests/usb_files_qemu.py` instead, with a new output directory.
It expects the standard 1280x800 trial window layout and one USB file.

## Verified results

Previous transport-only milestone passed real QEMU 10.0.13 INQUIRY,
READ CAPACITY(10) and asynchronous READ(10) LBA 0 on the read-only 8 MiB
USB fixture with one keyboard/one mouse retained.

The next runtime FAT milestone rebuilt the release kernel and booted in
QEMU 10.0.13 (q35/TCG, 768 MiB RAM, VGA, separate AHCI Flow disk and
USB2 HID + 16 MiB FAT16 USB media). Typed commands using the actual USB
keyboard reached the following serial outcomes:

```
USB BOT read-only probe passed: INQUIRY, READ CAPACITY(10), READ(10) LBA 0; sectors=32768 (read-only Terminal access, not mounted)
USB xHCI running: ports=4 keyboards=1 mice=1 storage detected=1 read probe passed=1 (PS/2 still live)
USB FAT root listing passed (read only), entries=1
USB FAT file preview read passed, bytes=600
```

The real `usb ls` screenshot showed `FLOWTEST.TXT 600 bytes`.
The `usb cat flowtest.txt` screenshot showed the known first marker
`FLOW USB REAL FILE TEST` and second-cluster marker
`SECOND CLUSTER OK`. QEMU trace confirmed successful actual asynchronous
SCSI READ(10) commands at nonzero FAT/root/data LBAs. The USB keyboard
continued reporting events and the guest remained responsive.
No physical devices were involved.

The disposable USB disk SHA-256 was identical before/after:
`99b0a9c1ca04e0f2ad824300c7f6af1d5cf51d4d35b5c0959749f6d534af98c5`.
The rebuilt Flow trial was unchanged too:
`13e6d5b924f74aac9ee8517ab97d28630b7ab0b22014327094fb2ae6382e8a06`.

Five BOT and six FAT host tests passed, including FAT16 superfloppy,
MBR FAT32 chained root, GPT CRC, fragmented file, invalid geometry,
duplicate names, cyclic chains and read-budget refusal. The release
build passed. FAT32/GPT/MBR parsing was verified at host-test level;
only FAT16 superfloppy was exercised end-to-end in this QEMU milestone.
