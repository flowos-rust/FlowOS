#!/usr/bin/env bash
# Build Flow OS and boot it in QEMU with OVMF (UEFI firmware).
#
#   ./scripts/run-qemu.sh              # window you can type into
#   ./scripts/run-qemu.sh --screenshot # headless, saves screenshot.png
#
# Needs: cargo + x86_64-unknown-uefi target, qemu-system-x86_64, OVMF,
# and mtools (to build the real FAT disk image).
# On Ubuntu/Debian:  sudo apt install qemu-system-x86 ovmf mtools
set -euo pipefail
cd "$(dirname "$0")/.."

EFI=target/x86_64-unknown-uefi/release/flowos.efi
IMG=target/flowos-disk.img

cargo build --release

# A real FAT32 disk image, created once and then kept: files you save
# inside Flow OS (documents, settings) are still there next boot.
# QEMU's fat:rw: directory trick was dropped on purpose -- it silently
# throws away files the guest creates, which we proved the hard way.
# Only the bootloader is refreshed on every run; nothing else on the
# disk is touched. Delete the image if you want a factory-fresh disk.
if ! command -v mcopy >/dev/null; then
  echo "mtools not found. Install it (apt install mtools) to build the FAT disk." >&2
  exit 1
fi
if [ ! -f "$IMG" ]; then
  truncate -s 128M "$IMG"
  mformat -i "$IMG" -F -v FLOWOS ::
  mmd -i "$IMG" ::/EFI ::/EFI/BOOT ::/Documents
  SAMPLES="$(mktemp -d)"
  cat > "$SAMPLES/README.txt" <<'TXT'
Welcome to Flow OS
==================

This file is real: it lives on the FAT disk Flow OS booted from.
Open it in Files and press Edit -- what you save is still here
after a reboot. The EFI folder is protected and cannot be changed.

Try this:
  - Files: New file, type a name, write something, Save.
  - Settings: change the wallpaper, reboot, it stays.
  - Press F2 to switch the whole interface to Arabic.
TXT
  cat > "$SAMPLES/hello.txt" <<'TXT'
Hello from the disk, the author.

Flow OS read this file through the UEFI Simple File System
protocol: directories, sizes and contents are all real, and
now saving is real too -- edit me and reboot.

Next milestones: a kernel of our own, then Windows apps,
one honest step at a time.
TXT
  cat > "$SAMPLES/arabic.txt" <<'TXT'
مرحبا المؤلف، هذا ملف عربي حقيقي على القرص.
Flow OS يشكل الحروف ويرتبها من اليمين إلى اليسار بنفسه.
الملفات والمحرر والإعدادات تعمل، والخطوة القادمة هي النواة.
TXT
  cat > "$SAMPLES/roadmap.txt" <<'TXT'
Flow OS roadmap
1. Boot and desktop            done
2. Mouse and windows           done
3. Terminal and real files     done
4. Arabic and English          done for the interface
5. Apps and safe writing       done in v1
6. A real kernel               next
7. Windows applications        step by step
TXT
  mcopy -i "$IMG" "$SAMPLES/README.txt" ::/README.txt
  mcopy -i "$IMG" "$SAMPLES/hello.txt" ::/Documents/hello.txt
  mcopy -i "$IMG" "$SAMPLES/arabic.txt" ::/Documents/arabic.txt
  mcopy -i "$IMG" "$SAMPLES/roadmap.txt" ::/Documents/roadmap.txt
  rm -rf "$SAMPLES"
fi
# Refresh only the bootloader, at the exact path UEFI looks for.
mmd -i "$IMG" ::/EFI 2>/dev/null || true
mmd -i "$IMG" ::/EFI/BOOT 2>/dev/null || true
mcopy -o -i "$IMG" "$EFI" ::/EFI/BOOT/BOOTX64.EFI

# OVMF file names differ between distributions and releases.
CODE="" VARS=""
for dir in /usr/share/OVMF /usr/share/edk2/x64 /usr/share/qemu /usr/share/edk2-ovmf/x64; do
  for name in OVMF_CODE_4M.fd OVMF_CODE.fd; do
    [ -z "$CODE" ] && [ -f "$dir/$name" ] && CODE="$dir/$name"
  done
  for name in OVMF_VARS_4M.fd OVMF_VARS.fd; do
    [ -z "$VARS" ] && [ -f "$dir/$name" ] && VARS="$dir/$name"
  done
done
# Allow a local/user-space copy to win.
CODE="${OVMF_CODE:-$CODE}"
VARS="${OVMF_VARS:-$VARS}"
if [ -z "$CODE" ] || [ -z "$VARS" ]; then
  echo "OVMF firmware not found. Install it (apt install ovmf) or set OVMF_CODE / OVMF_VARS." >&2
  exit 1
fi
# VARS must be writable and ours alone.
cp "$VARS" target/OVMF_VARS.fd

QEMU="${QEMU:-qemu-system-x86_64}"
ARGS=(
  -machine q35
  -m 256
  -drive "if=pflash,format=raw,readonly=on,file=$CODE"
  -drive "if=pflash,format=raw,file=target/OVMF_VARS.fd"
  -drive "format=raw,file=$IMG"
  -vga std
  -net none
)

if [ "${1:-}" = "--screenshot" ]; then
  # Boot headless, ask the QEMU monitor for a framebuffer dump, quit.
  { sleep 12; echo "screendump target/screenshot.ppm"; sleep 1; echo quit; } \
    | "$QEMU" "${ARGS[@]}" -display none -monitor stdio >/dev/null
  python3 - <<'PY'
from PIL import Image
Image.open("target/screenshot.ppm").save("screenshot.png")
print("wrote screenshot.png")
PY
else
  exec "$QEMU" "${ARGS[@]}"
fi
