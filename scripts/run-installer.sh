#!/usr/bin/env bash
# Try the Flow OS kernel installer in QEMU, on image files only.
#
#   ./scripts/run-installer.sh
#   ./scripts/run-installer.sh --source target/source.img \
#       --target target/installed.img
#   ./scripts/run-installer.sh --headless
#   ./scripts/run-installer.sh --target target/old.img --use-existing-target
#
# QEMU EXPERIMENT ONLY.  The kernel installer (kernel/src/installer.rs)
# has never run on real hardware and this script will not help it try:
# the source and the target must both be regular image files, device
# paths and block/character devices are refused, and there is no way
# to pass a real disk through here.
#
# The source (default dist/flow-os.img) is attached to AHCI port 0 and
# booted; the target (default target/flow-installed.img) is attached
# to AHCI port 1.  A target is created NEW and all zero (256 MiB by
# default, --target-mib N up to 2048), and an existing file is never
# truncated or replaced: attaching one at all takes the explicit
# --use-existing-target, and even then the kernel reads every byte of
# it and refuses it unless all of them are zero.  There is no force
# option in the script or in the kernel.
#
# Inside Flow OS, open the Terminal and type `install`.  It names the
# source and the target and writes nothing, asks the installed
# system's language (`lang ar` or `lang en`; no other language
# exists), and installing then takes two exact phrases the Terminal
# shows, each naming the target disk.  The partitions are copied
# sector for sector under a new GPT and read back whole against the
# source; only then is FLOWOS.CFG written on the target through the
# guarded writer and read back before success is reported.  Afterwards boot
# the installed image alone with:  ./scripts/run-image.sh <target>
#
# --headless runs without a window and puts the QEMU monitor on a Unix
# socket (target/flow-installer-monitor.sock, or FLOW_MONITOR_SOCKET),
# so a test can type and click through sendkey/mouse_move/screendump.
# Serial logging goes to target/flow-installer-serial.log (or
# FLOW_SERIAL_LOG); firmware variables to target/OVMF_VARS-installer.fd
# (or FLOW_OVMF_VARS), copied from the OVMF install if missing.
set -euo pipefail
cd "$(dirname "$0")/.."

SOURCE=dist/flow-os.img
TARGET=target/flow-installed.img
TARGET_MIB=256
HEADLESS=0
EXISTING=0
while [ $# -gt 0 ]; do
  case "$1" in
    --source) shift; [ $# -gt 0 ] || { echo "--source needs a path" >&2; exit 2; }; SOURCE="$1" ;;
    --target) shift; [ $# -gt 0 ] || { echo "--target needs a path" >&2; exit 2; }; TARGET="$1" ;;
    --target-mib) shift; [ $# -gt 0 ] || { echo "--target-mib needs a number" >&2; exit 2; }; TARGET_MIB="$1" ;;
    --headless) HEADLESS=1 ;;
    --use-existing-target) EXISTING=1 ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1 (try --source, --target, --target-mib, --headless)" >&2; exit 2 ;;
  esac
  shift
done

case "$TARGET_MIB" in
  *[!0-9]*|'') echo "--target-mib must be a whole number of MiB" >&2; exit 2 ;;
esac
if [ "$TARGET_MIB" -lt 64 ] || [ "$TARGET_MIB" -gt 2048 ]; then
  echo "--target-mib must be between 64 and 2048 (the kernel refuses over 2 GiB)" >&2
  exit 2
fi

# Image files only, both of them.  /dev paths are refused by name, an
# existing path must be a plain regular file (a device reached through
# a symlink is still a device to test -b), and a symlink is never a
# target, dangling or not.
for path in "$SOURCE" "$TARGET"; do
  case "$path" in
    /dev/*|dev/*) echo "refusing device path: $path -- image files only" >&2; exit 1 ;;
  esac
  if [ -b "$path" ] || [ -c "$path" ]; then
    echo "refusing device: $path -- image files only" >&2; exit 1
  fi
done
if [ ! -f "$SOURCE" ]; then
  echo "$SOURCE not found. Build the image first: ./scripts/make-image.sh" >&2
  exit 1
fi
if [ -L "$TARGET" ]; then
  echo "refusing a symlink as the target: $TARGET" >&2; exit 1
fi
if [ -e "$TARGET" ] && [ ! -f "$TARGET" ]; then
  echo "refusing non-regular target: $TARGET" >&2; exit 1
fi
if [ -e "$TARGET" ] && [ "$SOURCE" -ef "$TARGET" ]; then
  echo "the target is the source file itself: $TARGET" >&2; exit 1
fi

mkdir -p target "$(dirname "$TARGET")"
if [ -e "$TARGET" ]; then
  if [ "$EXISTING" != 1 ]; then
    echo "$TARGET already exists and will not be replaced or truncated." >&2
    echo "Choose another --target, or pass --use-existing-target to attach it" >&2
    echo "as it is (the kernel still refuses it unless every byte is zero)." >&2
    exit 1
  fi
  echo "attaching the existing target file as it is: $TARGET"
else
  if [ "$EXISTING" = 1 ]; then
    echo "--use-existing-target, but $TARGET does not exist" >&2; exit 1
  fi
  # New, all zero, and created without clobbering anything that
  # appeared since the check above.
  ( set -o noclobber; : > "$TARGET" )
  truncate -s "${TARGET_MIB}M" "$TARGET"
  echo "created a new blank target: $TARGET (${TARGET_MIB} MiB, all zero)"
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
MYVARS="${FLOW_OVMF_VARS:-target/OVMF_VARS-installer.fd}"
if [ ! -f "$MYVARS" ]; then
  cp "$VARS" "$MYVARS"
fi
SERIAL="${FLOW_SERIAL_LOG:-target/flow-installer-serial.log}"

QEMU="${QEMU:-qemu-system-x86_64}"
ARGS=(
  -machine q35
  -m 768
  -drive "if=pflash,format=raw,readonly=on,file=$CODE"
  -drive "if=pflash,format=raw,file=$MYVARS"
  -vga std
  -netdev user,id=flownet
  -device e1000,netdev=flownet,mac=52:54:00:12:34:56
  -device qemu-xhci,id=xhci
  -device usb-kbd,bus=xhci.0
  -device usb-mouse,bus=xhci.0
  -serial "file:$SERIAL"
  # One AHCI controller, two clearly named ports.  The model strings
  # are only so the Terminal is easy to read; the kernel trusts the
  # PCI address, the port, the GPT and the blank read, never a name.
  -device ahci,id=flowahci
  -drive "if=none,format=raw,file=$SOURCE,id=flowsource"
  -device ide-hd,drive=flowsource,bus=flowahci.0,bootindex=1,model="FLOW SOURCE",serial=FLOWSRC1
  -drive "if=none,format=raw,file=$TARGET,id=flowtarget"
  -device ide-hd,drive=flowtarget,bus=flowahci.1,model="FLOW TARGET",serial=FLOWTGT1
)
ARGS+=(-device ich9-intel-hda,id=hda)
if [ "$HEADLESS" = 1 ]; then
  ARGS+=(-audiodev none,id=flowaudio -device hda-output,audiodev=flowaudio)
else
  ARGS+=(-device hda-output)
fi

echo "QEMU only.  Source AHCI port 0: $SOURCE"
echo "            Target AHCI port 1: $TARGET"
echo "In Flow OS, open the Terminal and type: install"
echo "Serial log: $SERIAL"
if [ "$HEADLESS" = 1 ]; then
  MONITOR="${FLOW_MONITOR_SOCKET:-target/flow-installer-monitor.sock}"
  if [ -e "$MONITOR" ]; then
    echo "monitor socket already exists: $MONITOR (remove it or set FLOW_MONITOR_SOCKET)" >&2
    exit 1
  fi
  echo "Headless; QEMU monitor socket: $MONITOR"
  exec "$QEMU" "${ARGS[@]}" -display none -monitor "unix:$MONITOR,server,nowait"
else
  exec "$QEMU" "${ARGS[@]}"
fi
