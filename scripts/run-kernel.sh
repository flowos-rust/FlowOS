#!/usr/bin/env bash
# Build and boot the experimental Flow Kernel (kernel/) in QEMU.
#
#   ./scripts/run-kernel.sh              # window you can type into
#   ./scripts/run-kernel.sh --nvme       # data disk on NVMe instead of AHCI
#   ./scripts/run-kernel.sh --screenshot # headless, saves screenshot-kernel.png
#   ./scripts/run-kernel.sh --nvme --screenshot
#   ./scripts/run-kernel.sh --vga        # Bochs/QEMU std VGA, Flow's VBE driver
#   ./scripts/run-kernel.sh --gop        # QXL: no Flow driver, UEFI GOP only
#
# This is a separate boot entry on its own disk image: the working
# Flow OS v1 desktop (scripts/run-qemu.sh) is never touched.
# Serial logging from the kernel goes to target/kernel-serial.log.
# Sound is ich9 HD Audio; FLOW_AUDIO_WAV=path records the guest to a
# WAV file, FLOW_AUDIO=<backend> names a QEMU audiodev (see below).
set -euo pipefail
cd "$(dirname "$0")/.."

NVME=0
SCREENSHOT=0
DISPLAY=virtio
for arg in "$@"; do
  case "$arg" in
    --nvme) NVME=1 ;;
    --ahci) NVME=0 ;;
    --screenshot) SCREENSHOT=1 ;;
    --gop) DISPLAY=gop ;;
    --vga) DISPLAY=vga ;;
    --gpu) DISPLAY=virtio ;;
    -h|--help) sed -n '2,8p' "$0"; exit 0 ;;
    *) echo "unknown argument: $arg (try --nvme, --ahci, --screenshot)" >&2; exit 2 ;;
  esac
done

EFI=kernel/target/x86_64-unknown-uefi/release/flow-kernel.efi
IMG=target/flow-kernel-disk.img
DATA=target/flow-kernel-data.img

cargo build --release --manifest-path kernel/Cargo.toml
mkdir -p target dist
cp "$EFI" dist/flow-kernel.efi

if ! command -v mcopy >/dev/null; then
  echo "mtools not found. Install it (apt install mtools) to build the FAT disk." >&2
  exit 1
fi
if [ ! -f "$IMG" ]; then
  truncate -s 64M "$IMG"
  mformat -i "$IMG" -F -v FLOWKERN ::
  mmd -i "$IMG" ::/EFI ::/EFI/BOOT
fi
mcopy -o -i "$IMG" "$EFI" ::/EFI/BOOT/BOOTX64.EFI

# The kernel's own data disk: a real GPT disk with one FAT32 partition,
# attached over AHCI below, or NVMe with --nvme. The kernel mounts
# it with its own driver
# and, because the label is FLOWDATA, may write to it through its
# guarded FAT32 writer (the boot disk is never written by the kernel).
# The files here are the test: a greeting, a subdirectory,
# a long file name, and a file far bigger than one cluster. Delete the
# image to recreate it.
if [ ! -f "$DATA" ]; then
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  printf 'Hello from disk, the author!\nFlow Kernel read this with its own disk driver,\nGPT parser and FAT32 reader. No firmware.\n' > "$TMP/HELLO.TXT"
  printf 'Next: a program loader, USB, the desktop on this kernel,\nthen Windows compatibility one honest step at a time.\n' > "$TMP/ROADMAP.TXT"
  printf 'Notes inside a subdirectory, read through the cluster chain.\n' > "$TMP/NOTES.TXT"
  printf 'A long file name, parsed from FAT32 LFN entries.\n' > "$TMP/flow-kernel-notes.txt"
  python3 -c "
lines = [f'Flow OS cluster chain test line {i:04d}\n' for i in range(400)]
open('$TMP/BIG.TXT','w').write(''.join(lines))"
  truncate -s 32M "$TMP/fat.img"
  mformat -i "$TMP/fat.img" -F -v FLOWDATA ::
  mmd -i "$TMP/fat.img" ::/DOCUMENTS
  mcopy -i "$TMP/fat.img" "$TMP/HELLO.TXT" "$TMP/BIG.TXT" "$TMP/ROADMAP.TXT" "$TMP/flow-kernel-notes.txt" ::
  mcopy -i "$TMP/fat.img" "$TMP/NOTES.TXT" ::/DOCUMENTS/
  # Wrap the FAT32 image in GPT (protective MBR, primary and backup
  # headers, CRCs) without needing sfdisk or root.
  DATA="$DATA" FAT="$TMP/fat.img" python3 - <<'PYEOF'
import os, struct, uuid, zlib
fat = open(os.environ["FAT"], "rb").read()
start, sectors = 2048, len(fat) // 512
total = start + sectors + 2048
disk = bytearray(total * 512)
disk[start*512:(start+sectors)*512] = fat
# Protective MBR
disk[446+4] = 0xEE
struct.pack_into("<I", disk, 446+8, 1)
struct.pack_into("<I", disk, 446+12, min(total-1, 0xFFFFFFFF))
disk[510:512] = b"\x55\xaa"
entries = bytearray(128 * 128)
basic = uuid.UUID("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7")
entries[0:16] = basic.bytes_le
entries[16:32] = uuid.UUID("F10F0000-0000-4000-8000-000000000001").bytes_le
struct.pack_into("<QQQ", entries, 32, start, start + sectors - 1, 0)
name = "FlowData".encode("utf-16-le")
entries[56:56+len(name)] = name
def header(current, backup, entries_lba):
    h = bytearray(512)
    h[0:8] = b"EFI PART"
    struct.pack_into("<III", h, 8, 0x00010000, 92, 0)
    struct.pack_into("<QQQQ", h, 24, current, backup, 34, total - 34)
    h[56:72] = uuid.UUID("F10F0000-0000-4000-8000-0000000000FF").bytes_le
    struct.pack_into("<QIII", h, 72, entries_lba, 128, 128, zlib.crc32(entries))
    struct.pack_into("<I", h, 16, zlib.crc32(h[:92]))
    return h
disk[512:1024] = header(1, total-1, 2)
disk[2*512:2*512+len(entries)] = entries
disk[(total-33)*512:(total-33)*512+len(entries)] = entries
disk[(total-1)*512:] = header(total-1, 1, total-33)
open(os.environ["DATA"], "wb").write(disk)
PYEOF
fi

# HELLO.EXE and its corrupt twin, regenerated from our own PE writer
# every run, plus FILETEST.EXE (our own C source in tools/win32/,
# prebuilt in dist/ with Clang/LLD so booting needs no C compiler).
# All are refreshed in the FAT32 partition (which the block above
# always places at LBA 2048, hence mtools' byte offset).
python3 tools/make_hello_exe.py target/HELLO.EXE target/BADPE.EXE >/dev/null
mcopy -o -i "$DATA@@1048576" target/HELLO.EXE target/BADPE.EXE dist/FILETEST.EXE dist/FLOWGUI.EXE dist/CONTROLS.EXE dist/THREADS.EXE dist/UNICODE.EXE dist/FPUTEST.EXE ::
# The local Store's packages: the same six checked EXEs under
# FLOWPKG/ (vault.rs has their hashes; there is no server).
mmd -i "$DATA@@1048576" ::/FLOWPKG 2>/dev/null || true
mcopy -o -i "$DATA@@1048576" dist/FLOWGUI.EXE dist/CONTROLS.EXE dist/FILETEST.EXE dist/THREADS.EXE dist/UNICODE.EXE dist/FPUTEST.EXE ::/FLOWPKG/
# TONE.WAV, our own generated 660 Hz test sound (tools/make_tone_wav.py),
# refreshed the same way so an older data disk gains it too.
python3 tools/make_tone_wav.py target/TONE.WAV >/dev/null
mcopy -o -i "$DATA@@1048576" target/TONE.WAV ::
# WAVE.BMP and HILLS.BMP, our own drawn samples for Photos
# (tools/make_sample_bmps.py), refreshed the same way.
python3 tools/make_sample_bmps.py target >/dev/null
mcopy -o -i "$DATA@@1048576" target/WAVE.BMP target/HILLS.BMP ::
# Our Flow browser extension sample (declarative .FEX rules, no code).
mmd -i "$DATA@@1048576" ::/FLOWEXT 2>/dev/null || true
mcopy -o -i "$DATA@@1048576" tools/flowext/QUIET.FEX ::/FLOWEXT/
# Mozilla's website roots (roots.rs), refreshed only when the store
# still hashes to what this kernel was built to trust.
python3 - <<'PYEOF'
import hashlib, re, sys
store = open("tools/mozilla-roots/ROOTS.BIN", "rb").read()
rust = open("kernel/src/roots_data.rs").read()
want = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-f]{2}),", rust))
size = int(re.search(r"STORE_BYTES: usize = (\d+)", rust).group(1))
if len(store) != size or hashlib.sha256(store).digest() != want:
    sys.exit("tools/mozilla-roots/ROOTS.BIN does not match kernel/src/roots_data.rs; "
             "run tools/make_mozilla_roots.py and rebuild the kernel")
PYEOF
mmd -i "$DATA@@1048576" ::/FLOWCA 2>/dev/null || true
cp tools/mozilla-roots/COPYING target/LICENSE.TXT
mcopy -o -i "$DATA@@1048576" tools/mozilla-roots/ROOTS.BIN tools/mozilla-roots/MANIFEST.TXT target/LICENSE.TXT ::/FLOWCA/

CODE="" VARS=""
for dir in /usr/share/OVMF /usr/share/edk2/x64 /usr/share/qemu /usr/share/edk2-ovmf/x64; do
  for name in OVMF_CODE_4M.fd OVMF_CODE.fd; do
    [ -z "$CODE" ] && [ -f "$dir/$name" ] && CODE="$dir/$name"
  done
  for name in OVMF_VARS_4M.fd OVMF_VARS.fd; do
    [ -z "$VARS" ] && [ -f "$dir/$name" ] && VARS="$dir/$name"
  done
done
CODE="${OVMF_CODE:-$CODE}"
VARS="${OVMF_VARS:-$VARS}"
if [ -z "$CODE" ] || [ -z "$VARS" ]; then
  echo "OVMF firmware not found. Install it (apt install ovmf) or set OVMF_CODE / OVMF_VARS." >&2
  exit 1
fi
cp "$VARS" target/OVMF_VARS-kernel.fd

QEMU="${QEMU:-qemu-system-x86_64}"
ARGS=(
  -machine q35
  -m 768
  -drive "if=pflash,format=raw,readonly=on,file=$CODE"
  -drive "if=pflash,format=raw,file=target/OVMF_VARS-kernel.fd"
  -drive "format=raw,file=$IMG"
  -netdev user,id=flownet
  -device e1000,netdev=flownet,mac=52:54:00:12:34:56
  -device qemu-xhci,id=xhci
  -device usb-kbd,bus=xhci.0
  -device usb-mouse,bus=xhci.0
  -serial "file:target/kernel-serial.log"
)

# VirtIO-GPU is the default display the kernel drives itself
# (kernel/src/gpu.rs).  --vga picks the Bochs/QEMU std VGA, which
# Flow's own VBE driver sets up and presents through (CPU pixels,
# no acceleration or DirectX).  --gop picks QXL, a card Flow only
# inventories, so the UEFI GOP framebuffer fallback is what runs.
case "$DISPLAY" in
  virtio) ARGS+=(-vga none -device virtio-gpu-pci,id=gpu0) ;;
  vga) ARGS+=(-vga std) ;;
  gop) ARGS+=(-vga qxl) ;;
esac

# Sound: QEMU's ich9 HD Audio controller and an output codec, which
# the kernel drives itself (kernel/src/audio.rs).  A normal window
# uses QEMU's default host backend; screenshots stay silent and
# headless-safe.  FLOW_AUDIO_WAV=path records everything the guest
# plays to a WAV file instead (how the driver was proven), and
# FLOW_AUDIO=pa (or alsa, coreaudio, none, ...) names a backend.
ARGS+=(-device ich9-intel-hda,id=hda)
if [ -n "${FLOW_AUDIO_WAV:-}" ]; then
  ARGS+=(-audiodev "wav,id=flowaudio,path=$FLOW_AUDIO_WAV" -device hda-output,audiodev=flowaudio)
elif [ -n "${FLOW_AUDIO:-}" ]; then
  ARGS+=(-audiodev "$FLOW_AUDIO,id=flowaudio" -device hda-output,audiodev=flowaudio)
elif [ "$SCREENSHOT" = 1 ]; then
  ARGS+=(-audiodev none,id=flowaudio -device hda-output,audiodev=flowaudio)
else
  ARGS+=(-device hda-output)
fi

# The kernel tries NVMe first (FLOWDATA only) and falls back to AHCI,
# so the flag only changes which transport the data disk sits on.
if [ "$NVME" = 1 ]; then
  ARGS+=(
    -drive "if=none,format=raw,file=$DATA,id=flowdata"
    -device nvme,drive=flowdata,serial=FLOWNVME1
  )
else
  ARGS+=(
    -device ahci,id=flowahci
    -drive "if=none,format=raw,file=$DATA,id=flowdata"
    -device ide-hd,drive=flowdata,bus=flowahci.0
  )
fi

if [ "$SCREENSHOT" = 1 ]; then
  { sleep 12; echo "screendump target/screenshot-kernel.ppm"; sleep 1; echo quit; } \
    | "$QEMU" "${ARGS[@]}" -display none -monitor stdio >/dev/null
  python3 - <<'PY'
from PIL import Image
Image.open("target/screenshot-kernel.ppm").save("screenshot-kernel.png")
print("wrote screenshot-kernel.png")
PY
else
  exec "$QEMU" "${ARGS[@]}"
fi
