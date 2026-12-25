#!/usr/bin/env bash
# Boot the single Flow OS disk image (scripts/make-image.sh) in QEMU.
#
#   ./scripts/run-image.sh              # window you can type into (AHCI)
#   ./scripts/run-image.sh --nvme       # the same image as an NVMe disk
#   ./scripts/run-image.sh --screenshot # headless, saves screenshot-flow-os-image.png
#   ./scripts/run-image.sh --nvme --screenshot
#   ./scripts/run-image.sh --vga        # Bochs/QEMU std VGA, Flow's VBE driver
#   ./scripts/run-image.sh --gop        # QXL: no Flow driver, UEFI GOP only
#   ./scripts/run-image.sh path/to/other.img
#
# The SAME image file is the only disk, attached over AHCI by default
# or NVMe with --nvme: OVMF boots EFI/BOOT/BOOTX64.EFI from its ESP,
# then the kernel -- after ExitBootServices, with its own NVMe or
# AHCI/GPT/FAT32 driver -- mounts the FLOWDATA partition on that same
# disk.  The kernel tries NVMe first (FLOWDATA only) and falls back
# to AHCI; here only one disk exists, so the flag picks the driver.  Nothing here rebuilds, reseeds
# or wipes the image; files Flow OS writes stay in it between runs.
# Serial logging goes to target/flow-os-image-serial.log (override with
# FLOW_SERIAL_LOG).  Input is a USB keyboard and mouse on qemu-xhci
# (the kernel's own xHCI/HID driver), with QEMU's PS/2 devices still
# present as the fallback; the network card is an e1000 on QEMU user
# networking, same as scripts/run-kernel.sh.  Sound is ich9 HD
# Audio; FLOW_AUDIO_WAV=path records the guest, FLOW_AUDIO=<backend>
# names a QEMU audiodev (see below).
set -euo pipefail
cd "$(dirname "$0")/.."

IMG=dist/flow-os.img
SCREENSHOT=0
DISPLAY=virtio
NVME=0
for arg in "$@"; do
  case "$arg" in
    --screenshot) SCREENSHOT=1 ;;
    --gop) DISPLAY=gop ;;
    --vga) DISPLAY=vga ;;
    --gpu) DISPLAY=virtio ;;
    --nvme) NVME=1 ;;
    --ahci) NVME=0 ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    -*) echo "unknown argument: $arg" >&2; exit 2 ;;
    *) IMG="$arg" ;;
  esac
done

# The kernel writes to FLOWDATA inside whatever disk it mounts, so this
# script only ever boots a regular image file, never a real device.
case "$IMG" in
  /dev/*|dev/*) echo "refusing device path: $IMG -- image files only" >&2; exit 1 ;;
esac
if [ -b "$IMG" ] || [ -c "$IMG" ]; then
  echo "refusing device: $IMG -- image files only" >&2; exit 1
fi
if [ ! -f "$IMG" ]; then
  echo "$IMG not found. Build it first: ./scripts/make-image.sh" >&2
  exit 1
fi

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
mkdir -p target
# Our own copy of the firmware variables, kept between runs (delete it
# for a factory-fresh firmware).  It must match CODE's flash size,
# which is why it is copied from the same OVMF install.
if [ ! -f target/OVMF_VARS-image.fd ]; then
  cp "$VARS" target/OVMF_VARS-image.fd
fi
SERIAL="${FLOW_SERIAL_LOG:-target/flow-os-image-serial.log}"

QEMU="${QEMU:-qemu-system-x86_64}"
ARGS=(
  -machine q35
  -m 768
  -drive "if=pflash,format=raw,readonly=on,file=$CODE"
  -drive "if=pflash,format=raw,file=target/OVMF_VARS-image.fd"
  -netdev user,id=flownet
  -device e1000,netdev=flownet,mac=52:54:00:12:34:56
  -device qemu-xhci,id=xhci
  -device usb-kbd,bus=xhci.0
  -device usb-mouse,bus=xhci.0
  -serial "file:$SERIAL"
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

if [ "$NVME" = 1 ]; then
  ARGS+=(
    -drive "if=none,format=raw,file=$IMG,id=flowdisk"
    -device nvme,drive=flowdisk,serial=FLOWNVME1,bootindex=1
  )
  SHOT=screenshot-flow-kernel-nvme
else
  ARGS+=(
    -device ahci,id=flowahci
    -drive "if=none,format=raw,file=$IMG,id=flowdisk"
    -device ide-hd,drive=flowdisk,bus=flowahci.0,bootindex=1
  )
  SHOT=screenshot-flow-os-image
fi

if [ "$SCREENSHOT" = 1 ]; then
  { sleep 12; echo "screendump target/$SHOT.ppm"; sleep 1; echo quit; } \
    | "$QEMU" "${ARGS[@]}" -display none -monitor stdio >/dev/null
  SHOT="$SHOT" python3 - <<'PY'
import os
from PIL import Image
shot = os.environ["SHOT"]
Image.open(f"target/{shot}.ppm").save(f"{shot}.png")
print(f"wrote {shot}.png")
PY
  echo "serial log: $SERIAL"
else
  exec "$QEMU" "${ARGS[@]}"
fi
