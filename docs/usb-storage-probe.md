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
- `usb ls [DIR]` lists up to 32 entries and sizes in a directory, read-only.
- `usb cat DIR/NAME.TXT` reads and previews a file of at most 2048 bytes,
  using actual USB READ(10) sectors. The Latin console
  shows non-printable and non-ASCII bytes as question marks.

Supported filesystem scope: FAT16/FAT32 over 512-byte sectors with
superfloppy BPB, primary FAT MBR partition, or CRC-checked GPT Microsoft
Basic Data partition. The reader checks capacity, geometry, FAT entry
bounds, active FAT selection, directory and file chain length and
cycles, valid VFAT ordinal/checksum/padding and UTF-16 sequences,
duplicate displayed names and maximum reads. Partial directory listings
are explicitly labeled; lookup refuses incomplete/ambiguous scans.
Long UTF-8 names up to 128 bytes are preserved; malformed, unsupported
or overlong names can only use a valid short alias, never a truncated
long name. Every directory path is re-resolved from root with a depth
limit of eight, a 192-byte GUI folder path and checked chain bounds. This implementation never executes a USB file and does not
automatically read or print a private file at boot.

Runtime bulk transactions hold a nonblocking controller-state guard
while leaving PIT interrupts enabled. Timer polling takes the same
guard, and HID completion events for other slots are handled by the
synchronous consumer during bulk reads. Each explicit filesystem
listing or preview operation has a 400 tick (~4 seconds) deadline and a
192-sector read budget. Explicit single-file copy has its own bounded
6000 tick (~60 seconds) deadline and 12,288-sector read budget. A disconnected or changed port, transport failure or
inconsistent transfer quarantines the storage slot until reboot; its
DMA page is never reused after a failed transaction.

Files now exposes a separate **USB** chip in each pane when a read-only
storage probe succeeded. A click reads the FAT root; clicking the USB
chip again refreshes it. Search and sort filter the bounded 32-entry
directory listing. Space or Enter previews text files up to 2048 bytes
as sanitized ASCII, with no rich rendering or execution. Enter or double
click enters a folder; Back/Backspace returns to the parent. The root USB
chip reopens the root. Explicit **Copy >** from USB to C: copies one
file up to 2 MiB (including binary files) with its unchanged bytes and full name,
provided the existing guarded FLOWDATA writer accepts the destination.
Read the entire validated USB file first, refusing a changed size, invalid
chain or failed read, then recheck the destination under the disk lock,
create with the NewFile door (never overwrite), and exactly compare the
size and every byte read back in 64 KiB windows. The snapshot buffer is
2 MiB and the read-back buffer is 64 KiB; source read/chain validation
finishes before any destination write. The existing guarded writer
keeps its own 2 MiB bound; this raises neither that bound nor preview limits. Copy is not enabled for folders, protected
code, files over 2 MiB, bulk selection, clipboard or drag/drop. All edit, rename, create, delete,
trash, move, archive, clipboard, program launch, drag/drop and transfers
into USB still refuse. C: and D: are not aliases for USB. If USB is
unavailable or the FAT parser refuses, go Back or switch drives.
This is **not a writable USB mount** or USB disk install target.
AHCI/NVMe mount and guarded-write behavior is unchanged. Arbitrarily
large/deep directories, files over 2 MiB, names beyond the stated
limits, FAT12, exFAT, NTFS, multiple devices, hotplug, hubs, UAS,
superspeed and physical-device validation remain unsupported/unverified.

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
For nested long-name and copy testing, create a new regular FAT16 image
with `USB-NESTED/ملف اختبار طويل.txt` exactly 600 bytes. Run
`tests/usb_nested_qemu.py` with the same arguments plus `--mcopy /path/to/mcopy`.
It uses an independent writable trial copy, verifies both original image
hashes, copies to C:/DOCUMENTS, checks duplicate refusal, then extracts the
actual copied file and compares bytes after guest shutdown.
For the bounded binary copy test, use `tests/usb_binary_copy_qemu.py`
with the same QEMU/firmware/vars/trial/output arguments, but no `--usb`:
it creates its own disposable FAT16 fixture with a 2 MiB binary file,
a deliberately corrupt linked file, a protected name and a 2,097,153-byte file, and verifies refusals and
byte-identical copy of the allowed file. The original USB/trial remain
unchanged; only a disposable trial copy is writable.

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

## Nested UTF-8 and copy-out milestone

The nine FAT host tests now additionally cover a fragmented nested FAT16
directory with an Arabic long name across sector boundaries, FAT32 nested
folders and ancestor cycles, malformed LFN checksums and unsafe path
characters. Five BOT host tests and the locked kernel release build pass.

The bounded native Files guest test on QEMU q35 booted a separate 16 MiB
FAT16 USB image with `USB-NESTED/ملف اختبار طويل.txt` (600 bytes).
It entered the nested directory using Enter, previewed its actual
content, refused Delete, copied the full long name to C:/DOCUMENTS and
read back all 600 bytes, refused a second copy without overwriting, and
returned to the USB root. After guest exit, mtools extracted this
file from the writable disposable trial copy; it matched the original USB
fixture byte-for-byte. SHA-256 of the payload:
`4e0eeedf184801fd1c2a4ea8704c11f0d2a5480ec6f3c06e9b2009b43573c25e`.
The original trial and USB image hashes remained unchanged:
`cad2658cc0ec085006e6c90a319a9b1eb5ebe65f2f772a371c1c175655ea01ab`
and `12f8d42cc07e3d3d36cec80cfebddb5f647c6c33a06891ef47ceedb71c9d44f5`.
No physical media were used. The FAT32 and malicious-name cases remain
host-fixture validation, not physical hardware validation.

## Bounded binary copy-out milestone

Fourteen FAT host tests pass, including the new 64 KiB fragmented
128-cluster FAT16 binary fixture, FAT32 fragmented copy with a partial
last sector, empty files, stale size, oversized/short output, corrupted
chain and finite copy read budget. Five BOT host tests and the locked
release kernel build pass.

Offline QEMU q35/TCG (768 MiB RAM) verified the real Files UI Copy > of
`A-BINARY-DATA-LONG.BIN` (65,536 bytes) from a disposable 16 MiB FAT16
USB image into C:/DOCUMENTS on a **different disposable trial copy**.
The guest reported full USB read, a flushed C: write and exact read-back.
A second copy was refused without replacement. Selecting a protected
`CODE.EXE` and a 65,537-byte file both refused; neither file appeared on
C:. Independently extracted binary contents matched the generated
payload byte-for-byte, SHA-256
`c8f474c3a3d78d54114c21e87a745dbfd07e3c09dd556b0ad4c4cfd8cec2f03c`.
The source USB and original trial SHA-256 remained unchanged:
`1c6ea93403bec59de90e7b08a8b12e85be3495f89c7b10ac25c901e001f40b11`
and `83f7501c7ef3557c5a7a8875da080b2d4304f1db0428e5aad48eac532da3418b`.
Physical media, writable USB, hotplug, bulk copy and files over 64 KiB
remain unverified/unsupported.

## 512 KiB copy-out expansion

At this earlier milestone, the USB Copy > limit was eight times the original 64 KiB.
Fifteen FAT host tests now pass, including a 512 KiB FAT16 file
fragmented into 1024 single-sector clusters, a late simulated transport
failure after three quarters of its bytes, a cycle at the third cluster
and the original length/bound/preview cases. Five BOT tests and the
locked release kernel build passed. Source bytes are fully read into a
512 KiB desktop-only buffer before the destination writer runs. The
existing guarded NewFile door refuses replacement and commits the
validated source; every byte is then compared off C: in 64 KiB windows.
The read budget remains finite (4096 sectors), with a 30-second USB
copy deadline; listing and preview bounds are unchanged.

Actual offline QEMU q35/TCG (768 MiB) Files Copy > of
`A-BINARY-DATA-LONG.BIN` from a disposable, read-only 16 MiB FAT16
USB image into C:/DOCUMENTS copied all 524,288 bytes, flushed, and
verified. Independently extracted output equaled the generated payload
with SHA-256
`d1c1ff828d3b6303db3e51e7e145aead6fadc841648db789f103089c8144b652`.
A repeated copy was refused; the 128 KiB `BADCHAIN.BIN` fixture with a
cyclic final FAT link was refused after source validation, and the
protected `CODE.EXE` and 524,289-byte `ZZZ-OVERSIZE.BIN` refused. None
of those three files appeared on C:. The source USB image SHA-256
`b71a016924d91d043134b9f6a86f25ff65c8b0b2165f493b022084b659c08d78`
and original trial SHA-256
`f0b8d151998f9d2ea6ef80d72683ee7cce0363fc598ca45691f7d6249e01e8f7`
remained identical before and after. The guest wrote only a disposable
copy of the trial. Physical media, writable USB, hotplug, bulk copy and
files larger than 512 KiB remain unsupported/unverified. This is not
a speed benchmark or an unbounded streaming feature.

## 2 MiB copy-out expansion

Native Files now supports one explicitly selected, unprotected USB file up to
2,097,152 bytes, the existing guarded generic create-only writer limit.
The 2 MiB source snapshot still completes validation before any write;
destination aliases, existing names and protected paths still refuse. The
64 KiB readback buffer and 2048-byte preview cap are unchanged. Explicit
copy has a separate 12,288-sector / 60-second finite budget (ordinary
listing and preview budgets are unchanged).

The 15 FAT host tests pass with the maximum-size fragmented FAT16 fixture
(4096 one-sector clusters), late transport failure, corrupt chains, stale
sizes, smaller buffers, partial final sectors and invalid names. Five BOT
tests pass. The actual offline q35/TCG guest copied the entire generated
2 MiB binary, flushed it to the disposable C: image and independently
verified the exact destination SHA-256:
`6a294183319781763adfd257958e8b13bffafdb339e060d4e253724d77baa30a`.
The duplicate, late corrupt chain, protected EXE name and 2,097,153-byte
oversize fixture all refused, none appeared on C:, and the read-only USB
and original trial image hashes were unchanged. This remains a bounded,
single-file, read-only USB feature, not a streaming or throughput claim.
