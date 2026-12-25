#!/usr/bin/env bash
# Build ONE bootable UEFI disk image for Flow OS (kernel/) from scratch.
#
#   ./scripts/make-image.sh            # uses dist/flow-kernel.efi as-is
#   ./scripts/make-image.sh --build    # cargo build the kernel first
#   ./scripts/make-image.sh --force    # replace an existing image file
#   ./scripts/make-image.sh --output path/to/image.img
#
# Layout (512-byte sectors, 1 MiB aligned, real GPT with protective MBR,
# primary + backup headers and CRCs, written by the Python below so no
# sgdisk/sfdisk or root is needed; mtools formats the FAT volumes):
#
#   LBA 2048   .. 133119   ESP       64 MiB FAT16, EFI/BOOT/BOOTX64.EFI
#   LBA 133120 .. 395263   FLOWDATA 128 MiB FAT32, the kernel's data
#
# Why the ESP is FAT16 and not FAT32: history, and still a good shape.
# The kernel used to mount the first FAT32 partition it found over
# AHCI, so a FAT32 ESP placed first would have hidden FLOWDATA; since
# the installer round it inventories every AHCI disk and prefers the
# FLOWDATA label on both transports, with first-FAT32 kept only as a
# read-only fallback when no FLOWDATA exists anywhere.  A FAT16 ESP
# is fully legal for UEFI (ESP may be FAT12/16/32), older Flow kernels
# still boot this image correctly, and the installer's source proof
# names the shape it expects (FLOWESP FAT16 + FLOWDATA FAT32), so the
# builder keeps checking both BPBs below and refuses to emit anything
# else.
#
# Safety: this only ever writes a regular image FILE.  Device paths
# (/dev/... or anything that is a block/character device) are refused,
# and an existing image is not replaced without --force, because a
# rebuild wipes whatever FLOWDATA in that image had accumulated.
#
# Contents are the same test files scripts/run-kernel.sh seeds, all
# ours: HELLO.TXT, BIG.TXT, ROADMAP.TXT, flow-kernel-notes.txt,
# DOCUMENTS/NOTES.TXT, HELLO.EXE + BADPE.EXE (tools/make_hello_exe.py)
# FILETEST.EXE, FPUTEST.EXE, FLOWGUI.EXE, CONTROLS.EXE and
# THREADS.EXE (bounded real threads), UNICODE.EXE (bounded
# Unicode W functions), DLLTEST.EXE with FLOWMATH.DLL (the one
# bounded original DLL) and CRTTEST.EXE (the PEB/TEB/module/
# TLS-slot CRT foundation) and MULTIDLL.EXE with FLOWCORE/FLOWMID/
# FLOWTOP/FLOWUTIL (four DLLs, a real dependency chain) and
# GPUTEST.EXE (Flow's native VirtIO-GPU contexts and 2D resources)
# and DXTEST.EXE + DXRT.EXE + DXMAP.EXE + DXBUF.EXE + DXDRAW.EXE (the narrow original
# COM/DirectX subset over them, and its render-target, staging
# Map/Unmap, buffer/input-assembler and software-rasterizer
# tests, plus DXSTATE/DXDEPTH/DXTEX, DXCUBE/DXCLIP/DXRECT and
# DXSTENC/DXINST/DXMIP (4x4 matrix perspective, homogeneous
# clipping, draw-rectangle transfers, stencil, instancing and
# mipmaps, plus DXBC/DXMOV/DXMATH: a bounded real DXBC SM4.0
# subset decoded and executed, checksum unverified, from our own
# assembler); CPU pixels, no HLSL, VirGL, full 3D or full
# DirectX), all
# tools/win32/ prebuilt,
# plus SAMPLE.ZIP (DEFLATE and stored text files of ours, for Files'
# checked ZIP preview and extraction), plus WTASKS.EXE (a Windows
# task list over check boxes and radio buttons) and WSPEND.EXE
# (a Windows expense list over a real list box and combo boxes)
# and WCLOCK.EXE (a Windows analog clock painting with its own
# GDI pens and brushes) and WREAD.EXE (a Windows text
# reader over real GDI fonts and DrawTextA wrapping) and
# WARABIC.EXE (an Arabic Windows task list over the Unicode W
# window and control doors) and WTIMER.EXE (a Windows countdown
# timer over a real trackbar and progress bar) and WCONV.EXE (a
# Windows unit converter over a real up-down with its buddy edit
# and a three-part status bar) and WDAY.EXE (a day
# planner over a real SysTabControl32, saving its three pages)
# and WSHOP.EXE (a stock list over a real report SysListView32,
# with sortable columns and a saved file)
# and WPLAN.EXE (an outline over a real SysTreeView32, with
# roots, children, folding and a saved file) and WPOSTER.EXE (a
# poster drawn once into a GDI bitmap in a memory DC, blitted to
# the window, with undo, a saved BMP and Copy picture onto the
# system clipboard as a packed CF_DIB the picture editor pastes
# from (either clipboard door reads the other), and a Font
# button over the common ChooseFontA dialog) and WFILES.EXE (a file
# basket over CF_HDROP, Preferred DropEffect and DragQueryFile)
# and WDATE.EXE (date notes over a real SysMonthCal32, one saved
# note a day) and WGFX.EXE (the DXGI/Direct2D/DirectWrite/DWM
# and COM class-factory program, drawing its own Arabic/English
# interface) and WBIG.EXE (the large-program proof: a 10 MiB
# asset in the EXE, 12 MiB BSS, 12+12 MiB VirtualAlloc/HeapAlloc
# and a 12 MiB streamed file, every byte checked) and WTOOL.EXE
# (a quick note over a real
# ToolbarWindow32 picture-and-text toolbar over real image lists,
# with a split drop-down Save button and its states saved),
# plus
# DOCUMENTS/COPYAPP.EXE (FILETEST under another name, proving on-demand
# loading is not name-based), TONE.WAV (our own generated 660 Hz
# test sound, tools/make_tone_wav.py), and WAVE.BMP + HILLS.BMP
# (our own drawn 180x120 uncompressed BMPs for Photos,
# tools/make_sample_bmps.py), plus SUNSET.JPG (1024x640 baseline
# JPEG) and FLOW.PNG (800x500 PNG), our own arithmetic scenes from
# tools/make_sample_photos.py, so Photos shows real PNG and JPEG
# files the first time it opens, plus FLOW.AVI and FLOW.MP4 (the
# same original 12-second Motion JPEG dawn crossing with PCM sound,
# tools/make_sample_video.py) so the Video player has a real film in
# both containers it plays.  No Microsoft
# code or DLLs anywhere.  The six optional EXEs ride twice: at the
# root, installed, and under FLOWPKG/ as the local Store's checked
# packages (kernel/src/vault.rs compiles in their SHA-256 hashes,
# and this script refuses to seed bytes that do not match them).
# There is no store server; FLOWPKG on this image is the store.
# FLOWCA/ holds Mozilla's website roots (ROOTS.BIN, packed by
# tools/make_mozilla_roots.py from an official NSS source release,
# MPL-2.0), MANIFEST.TXT and LICENSE.TXT; the kernel compiles in
# the store's SHA-256 and this script refuses bytes that differ.
set -euo pipefail
cd "$(dirname "$0")/.."

OUT=dist/flow-os.img
KERNEL=dist/flow-kernel.efi
BUILD=0
FORCE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --build) BUILD=1 ;;
    --force) FORCE=1 ;;
    --output) shift; [ $# -gt 0 ] || { echo "--output needs a path" >&2; exit 2; }; OUT="$1" ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1 (try --build, --force, --output PATH)" >&2; exit 2 ;;
  esac
  shift
done

# Never a real disk.  /dev paths are refused by name, and an existing
# target must be a plain regular file (a block device reached through
# a symlink is still a block device to test -b).
case "$OUT" in
  /dev/*|dev/*) echo "refusing device path: $OUT -- this script only writes image files" >&2; exit 1 ;;
esac
if [ -b "$OUT" ] || [ -c "$OUT" ]; then
  echo "refusing device: $OUT -- this script only writes image files" >&2; exit 1
fi
if [ -e "$OUT" ] && [ ! -f "$OUT" ]; then
  echo "refusing non-regular target: $OUT" >&2; exit 1
fi
if [ -e "$OUT" ] && [ "$FORCE" != 1 ]; then
  echo "$OUT already exists. Rebuilding wipes its FLOWDATA files;" >&2
  echo "pass --force if that is really what you want." >&2
  exit 1
fi

if ! command -v mformat >/dev/null || ! command -v mcopy >/dev/null; then
  echo "mtools not found. Install it (apt install mtools) to build the FAT volumes." >&2
  exit 1
fi

if [ "$BUILD" = 1 ]; then
  cargo build --release --manifest-path kernel/Cargo.toml
  mkdir -p dist
  cp kernel/target/x86_64-unknown-uefi/release/flow-kernel.efi "$KERNEL"
fi
[ -f "$KERNEL" ] || { echo "$KERNEL not found; run with --build first." >&2; exit 1; }
[ -f dist/FILETEST.EXE ] || { echo "dist/FILETEST.EXE not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/FPUTEST.EXE ] || { echo "dist/FPUTEST.EXE not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/FLOWGUI.EXE ] || { echo "dist/FLOWGUI.EXE not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/CONTROLS.EXE ] || { echo "dist/CONTROLS.EXE not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/THREADS.EXE ] || { echo "dist/THREADS.EXE not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/UNICODE.EXE ] || { echo "dist/UNICODE.EXE not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/DLLTEST.EXE ] || { echo "dist/DLLTEST.EXE not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/FLOWMATH.DLL ] || { echo "dist/FLOWMATH.DLL not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/CRTTEST.EXE ] || { echo "dist/CRTTEST.EXE not found (see tools/win32/)." >&2; exit 1; }
[ -f dist/GPUTEST.EXE ] || { echo "dist/GPUTEST.EXE not found (see tools/win32/build_gpu.sh)." >&2; exit 1; }
[ -f dist/DXTEST.EXE ] || { echo "dist/DXTEST.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXRT.EXE ] || { echo "dist/DXRT.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXMAP.EXE ] || { echo "dist/DXMAP.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXBUF.EXE ] || { echo "dist/DXBUF.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXDRAW.EXE ] || { echo "dist/DXDRAW.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXSTATE.EXE ] || { echo "dist/DXSTATE.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXDEPTH.EXE ] || { echo "dist/DXDEPTH.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXTEX.EXE ] || { echo "dist/DXTEX.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXCUBE.EXE ] || { echo "dist/DXCUBE.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXCLIP.EXE ] || { echo "dist/DXCLIP.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXRECT.EXE ] || { echo "dist/DXRECT.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXSTENC.EXE ] || { echo "dist/DXSTENC.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXINST.EXE ] || { echo "dist/DXINST.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXMIP.EXE ] || { echo "dist/DXMIP.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXGEN.EXE ] || { echo "dist/DXGEN.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXBC.EXE ] || { echo "dist/DXBC.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXMOV.EXE ] || { echo "dist/DXMOV.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXMATH.EXE ] || { echo "dist/DXMATH.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXCALC.EXE ] || { echo "dist/DXCALC.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXCMP.EXE ] || { echo "dist/DXCMP.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXEXP.EXE ] || { echo "dist/DXEXP.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXDISC.EXE ] || { echo "dist/DXDISC.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXLOOP.EXE ] || { echo "dist/DXLOOP.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXIF.EXE ] || { echo "dist/DXIF.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXUV.EXE ] || { echo "dist/DXUV.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXSAMP.EXE ] || { echo "dist/DXSAMP.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXSIN.EXE ] || { echo "dist/DXSIN.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXSW.EXE ] || { echo "dist/DXSW.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXRET.EXE ] || { echo "dist/DXRET.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/WCALC.EXE ] || { echo "dist/WCALC.EXE not found (see tools/win32/build_gui.sh)." >&2; exit 1; }
[ -f dist/BOUNCE.EXE ] || { echo "dist/BOUNCE.EXE not found (see tools/win32/build_gui.sh)." >&2; exit 1; }
[ -f dist/WNOTES.EXE ] || { echo "dist/WNOTES.EXE not found (see tools/win32/build_gui.sh)." >&2; exit 1; }
[ -f dist/WPAINT.EXE ] || { echo "dist/WPAINT.EXE not found (see tools/win32/build_gui.sh)." >&2; exit 1; }
[ -f dist/WDIR.EXE ] || { echo "dist/WDIR.EXE not found (see tools/win32/build_wdir.sh)." >&2; exit 1; }
[ -f dist/WTASKS.EXE ] || { echo "dist/WTASKS.EXE not found (see tools/win32/build_wtasks.sh)." >&2; exit 1; }
[ -f dist/WSPEND.EXE ] || { echo "dist/WSPEND.EXE not found (see tools/win32/build_wspend.sh)." >&2; exit 1; }
[ -f dist/WCLOCK.EXE ] || { echo "dist/WCLOCK.EXE not found (see tools/win32/build_wclock.sh)." >&2; exit 1; }
[ -f dist/WREAD.EXE ] || { echo "dist/WREAD.EXE not found (see tools/win32/build_wread.sh)." >&2; exit 1; }
[ -f dist/WARABIC.EXE ] || { echo "dist/WARABIC.EXE not found (see tools/win32/build_warabic.sh)." >&2; exit 1; }
[ -f dist/WTIMER.EXE ] || { echo "dist/WTIMER.EXE not found (see tools/win32/build_wtimer.sh)." >&2; exit 1; }
[ -f dist/WCONV.EXE ] || { echo "dist/WCONV.EXE not found (see tools/win32/build_wconv.sh)." >&2; exit 1; }
[ -f dist/WDAY.EXE ] || { echo "dist/WDAY.EXE not found (see tools/win32/build_wday.sh)." >&2; exit 1; }
[ -f dist/WSHOP.EXE ] || { echo "dist/WSHOP.EXE not found (see tools/win32/build_wshop.sh)." >&2; exit 1; }
[ -f dist/WPLAN.EXE ] || { echo "dist/WPLAN.EXE not found (see tools/win32/build_wplan.sh)." >&2; exit 1; }
[ -f dist/WPOSTER.EXE ] || { echo "dist/WPOSTER.EXE not found (see tools/win32/build_wposter.sh)." >&2; exit 1; }
[ -f dist/WFILES.EXE ] || { echo "dist/WFILES.EXE not found (see tools/win32/build_wfiles.sh)." >&2; exit 1; }
[ -f dist/WDATE.EXE ] || { echo "dist/WDATE.EXE not found (see tools/win32/build_wdate.sh)." >&2; exit 1; }
[ -f dist/WTOOL.EXE ] || { echo "dist/WTOOL.EXE not found (see tools/win32/build_wtool.sh)." >&2; exit 1; }
[ -f dist/WLOAD.EXE ] || { echo "dist/WLOAD.EXE not found (see tools/win32/build_wload.sh)." >&2; exit 1; }
[ -f dist/WBIG.EXE ] || { echo "dist/WBIG.EXE not found (see tools/win32/build_wbig.sh)." >&2; exit 1; }
[ -f dist/WREG.EXE ] || { echo "dist/WREG.EXE not found (see tools/win32/build_wreg.sh)." >&2; exit 1; }
[ -f dist/WGFX.EXE ] || { echo "dist/WGFX.EXE not found (see tools/win32/build_wgfx.sh)." >&2; exit 1; }
[ -f dist/WDROP.EXE ] || { echo "dist/WDROP.EXE not found (see tools/win32/build_wdrop.sh)." >&2; exit 1; }
[ -f dist/WNTFS.EXE ] || { echo "dist/WNTFS.EXE not found (see tools/win32/build_wntfs.sh)." >&2; exit 1; }
[ -f dist/WLONG.EXE ] || { echo "dist/WLONG.EXE not found (see tools/win32/build_wlong.sh)." >&2; exit 1; }
[ -f dist/WSCENE.EXE ] || { echo "dist/WSCENE.EXE not found (see tools/win32/build_wscene.sh)." >&2; exit 1; }
[ -f dist/WBOARD.EXE ] || { echo "dist/WBOARD.EXE not found (see tools/win32/build_wboard.sh)." >&2; exit 1; }
[ -f dist/WGUARD.EXE ] || { echo "dist/WGUARD.EXE not found (see tools/win32/build_wguard.sh)." >&2; exit 1; }
[ -f dist/WFORGE.EXE ] || { echo "dist/WFORGE.EXE not found (see tools/win32/build_wforge.sh)." >&2; exit 1; }
[ -f dist/WANVIL.EXE ] || { echo "dist/WANVIL.EXE not found (see tools/win32/build_wanvil.sh)." >&2; exit 1; }
[ -f dist/WPDF.EXE ] || { echo "dist/WPDF.EXE not found (see tools/win32/build_wpdf.sh)." >&2; exit 1; }
[ -f dist/FLOW.PDF ] || { echo "dist/FLOW.PDF not found (see tools/make_sample_pdf.py)." >&2; exit 1; }
for f in WLOADER.EXE FLW01.DLL FLW02.DLL FLW03.DLL FLW04.DLL FLW05.DLL FLW06.DLL FLW07.DLL FLW08.DLL FLWTLS.DLL FLWDELAY.DLL FLWDEEP.DLL FLWRUN.DLL FLWRUN2.DLL FLWRUN3.DLL; do
  [ -f "dist/$f" ] || { echo "dist/$f not found (see tools/win32/build_wloader.sh)." >&2; exit 1; }
done
for f in MSVCRT.DLL WCOUNT.EXE CLIBTST.EXE; do
  [ -f "dist/$f" ] || { echo "dist/$f not found (see tools/win32/build_crt_runtime.sh)." >&2; exit 1; }
done
[ -f dist/DXLODL.EXE ] || { echo "dist/DXLODL.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
[ -f dist/DXCB1.EXE ] || { echo "dist/DXCB1.EXE not found (see tools/win32/build_directx.sh)." >&2; exit 1; }
for f in MULTIDLL.EXE FLOWCORE.DLL FLOWMID.DLL FLOWTOP.DLL FLOWUTIL.DLL; do
  [ -f "dist/$f" ] || { echo "dist/$f not found (see tools/win32/build_multidll.sh)." >&2; exit 1; }
done

# The Store catalogue, exactly as vault.rs has it: a rebuilt EXE
# with different bytes must update the kernel first, or the image
# would ship a package the Store rightly calls damaged.
python3 - <<'PYEOF'
import hashlib, sys
catalogue = {
    "FLOWGUI.EXE": "6a1cb27584cf3667b848dfcd6918404bd84a7d36f827263c4031c94a6d1fb638",
    "CONTROLS.EXE": "d7b5efb5c6912da88beaed0b3677ea15aa10f314a3b479d716da5353ceec4f3c",
    "FILETEST.EXE": "905363ecf461575569a89fe488bff1b75f97851d9df9428a7c71af176ea06d00",
    "THREADS.EXE": "8e266396b5a95992f1906e256b1b8b0a4079f9050d4158f06f75f5a2c1516e7a",
    "UNICODE.EXE": "798d14d5399b4162fc692158d603d48e947bd476b3acca8c318159e9f07d7e9f",
    "FPUTEST.EXE": "07e8718c4b0240411907894118d6502a67d0f1ffd0ce9cb6b18c08479b3fe0cb",
}
for name, want in catalogue.items():
    got = hashlib.sha256(open(f"dist/{name}", "rb").read()).hexdigest()
    if got != want:
        sys.exit(f"dist/{name} hashes {got}, catalogue says {want}; "
                 "update kernel/src/vault.rs and this script together")
PYEOF

# Mozilla's roots, exactly the store this kernel was built to trust.
for f in ROOTS.BIN MANIFEST.TXT COPYING; do
  [ -f "tools/mozilla-roots/$f" ] || { echo "tools/mozilla-roots/$f not found (see tools/make_mozilla_roots.py)." >&2; exit 1; }
done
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

mkdir -p "$(dirname "$OUT")"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# Deterministic where we control it: fixed FAT timestamps for the files
# we seed, fixed volume serials, fixed GPT GUIDs (below).  Same kernel
# binary in, same image out.
export TZ=UTC
export SOURCE_DATE_EPOCH=1797120000   # 2026-12-13T00:00:00Z
STAMP=202612130000.00

# ---- ESP: 64 MiB FAT16, label FLOWESP -----------------------------------
cp "$KERNEL" "$TMP/BOOTX64.EFI"
truncate -s 64M "$TMP/esp.img"
# No -F: that is exactly what keeps this FAT16 (see header comment).
mformat -i "$TMP/esp.img" -v FLOWESP -N 464c4f57 ::
mmd -i "$TMP/esp.img" ::/EFI ::/EFI/BOOT
touch -t "$STAMP" "$TMP/BOOTX64.EFI"
mcopy -m -i "$TMP/esp.img" "$TMP/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI

# ---- FLOWDATA: 128 MiB FAT32 --------------------------------------------
printf 'Hello from disk, the author!\nFlow Kernel read this with its own disk driver,\nGPT parser and FAT32 reader. No firmware.\n' > "$TMP/HELLO.TXT"
printf 'Next: a program loader, USB, the desktop on this kernel,\nthen Windows compatibility one honest step at a time.\n' > "$TMP/ROADMAP.TXT"
printf 'Notes inside a subdirectory, read through the cluster chain.\n' > "$TMP/NOTES.TXT"
# An Arabic note WREAD.EXE opens as shipped: plain UTF-8, our own
# words, shaped by the kernel when a Windows program paints it.
cat > "$TMP/ARABIC.TXT" <<'FLOWEOF'
سلام عليكم، هاد نظام فلو.

النظام الصغير المكتوب بلغة راست صار يقرأ الكلمات العربية ويصل الحروف بعضها ببعض ويرتب السطر من اليمين إلى اليسار، جوّا برنامج ويندوز حقيقي بيطلب خطه بنفسه وبيقيس كل حرف قبل ما يرسم السطر.

كبّر الخط من زر Bigger وشوف الكلمات بتتوزع من جديد على قد النافذة، وجرّب الخط العريض وقلّب الصفحات. كل سطر هون التف من عرض الحروف المشكّلة نفسها، مش صورة جاهزة ولا كلام مرسوم بالإيد.

في سنة 2026 صار النظام يفتح الملفات والمجلدات والسلة، ويشغّل برامج ويندوز صغيرة بقوائمها وأزرارها، ويتصفح صفحات حقيقية بصورها وألوانها. الطريق لسا طويلة قدام البرامج الكبيرة، بس كل خطوة بتنعمل بتنثبت بجد قبل ما ينحكى عنها.

العربي هون حروف متصلة بجد: لا إله إلا الله، وكلمات مثل المدرسة والكتاب والسلام بتتشكل متل ما بتنكتب. والأرقام 42 وكلمة Flow بتضل بمكانها الصح جوّا السطر العربي.
FLOWEOF
printf 'A long file name, parsed from FAT32 LFN entries.\n' > "$TMP/flow-kernel-notes.txt"
python3 -c "
lines = [f'Flow OS cluster chain test line {i:04d}\n' for i in range(400)]
open('$TMP/BIG.TXT','w').write(''.join(lines))"
python3 tools/make_hello_exe.py "$TMP/HELLO.EXE" "$TMP/BADPE.EXE" >/dev/null
cp dist/BOUNCE.EXE "$TMP/BOUNCE.EXE"
cp dist/WCALC.EXE "$TMP/WCALC.EXE"
cp dist/WNOTES.EXE "$TMP/WNOTES.EXE"
cp dist/WPAINT.EXE "$TMP/WPAINT.EXE"
cp dist/WDIR.EXE "$TMP/WDIR.EXE"
cp dist/WTASKS.EXE "$TMP/WTASKS.EXE"
cp dist/WSPEND.EXE "$TMP/WSPEND.EXE"
cp dist/WCLOCK.EXE "$TMP/WCLOCK.EXE"
cp dist/WREAD.EXE "$TMP/WREAD.EXE"
cp dist/WARABIC.EXE "$TMP/WARABIC.EXE"
cp dist/WTIMER.EXE "$TMP/WTIMER.EXE"
cp dist/WCONV.EXE "$TMP/WCONV.EXE"
cp dist/WDAY.EXE "$TMP/WDAY.EXE"
cp dist/WSHOP.EXE "$TMP/WSHOP.EXE"
cp dist/WPLAN.EXE "$TMP/WPLAN.EXE"
cp dist/WPOSTER.EXE "$TMP/WPOSTER.EXE"
cp dist/WFILES.EXE "$TMP/WFILES.EXE"
cp dist/WDATE.EXE "$TMP/WDATE.EXE"
cp dist/WTOOL.EXE "$TMP/WTOOL.EXE"
cp dist/WLOAD.EXE "$TMP/WLOAD.EXE"
cp dist/WBIG.EXE "$TMP/WBIG.EXE"
cp dist/WREG.EXE "$TMP/WREG.EXE"
cp dist/WGFX.EXE "$TMP/WGFX.EXE"
cp dist/WDROP.EXE "$TMP/WDROP.EXE"
cp dist/WNTFS.EXE "$TMP/WNTFS.EXE"
cp dist/WLONG.EXE "$TMP/WLONG.EXE"
cp dist/WSCENE.EXE "$TMP/WSCENE.EXE"
cp dist/WBOARD.EXE "$TMP/WBOARD.EXE"
cp dist/WGUARD.EXE "$TMP/WGUARD.EXE"
cp dist/WFORGE.EXE "$TMP/WFORGE.EXE"
cp dist/WANVIL.EXE "$TMP/WANVIL.EXE"
cp dist/WPDF.EXE "$TMP/WPDF.EXE"
cp dist/FLOW.PDF "$TMP/FLOW.PDF"
for f in WLOADER.EXE FLW01.DLL FLW02.DLL FLW03.DLL FLW04.DLL FLW05.DLL FLW06.DLL FLW07.DLL FLW08.DLL FLWTLS.DLL FLWDELAY.DLL FLWDEEP.DLL FLWRUN.DLL FLWRUN2.DLL FLWRUN3.DLL; do
  cp "dist/$f" "$TMP/$f"
done
cp dist/MSVCRT.DLL "$TMP/MSVCRT.DLL"
cp dist/WCOUNT.EXE "$TMP/WCOUNT.EXE"
cp dist/CLIBTST.EXE "$TMP/CLIBTST.EXE"
cp dist/FILETEST.EXE "$TMP/FILETEST.EXE"
cp dist/FILETEST.EXE "$TMP/COPYAPP.EXE"
cp dist/FPUTEST.EXE "$TMP/FPUTEST.EXE"
cp dist/FLOWGUI.EXE "$TMP/FLOWGUI.EXE"
cp dist/CONTROLS.EXE "$TMP/CONTROLS.EXE"
cp dist/THREADS.EXE "$TMP/THREADS.EXE"
cp dist/UNICODE.EXE "$TMP/UNICODE.EXE"
cp dist/DLLTEST.EXE "$TMP/DLLTEST.EXE"
cp dist/FLOWMATH.DLL "$TMP/FLOWMATH.DLL"
cp dist/CRTTEST.EXE "$TMP/CRTTEST.EXE"
cp dist/MULTIDLL.EXE "$TMP/MULTIDLL.EXE"
cp dist/FLOWCORE.DLL "$TMP/FLOWCORE.DLL"
cp dist/FLOWMID.DLL "$TMP/FLOWMID.DLL"
cp dist/FLOWTOP.DLL "$TMP/FLOWTOP.DLL"
cp dist/FLOWUTIL.DLL "$TMP/FLOWUTIL.DLL"
cp dist/GPUTEST.EXE "$TMP/GPUTEST.EXE"
cp dist/DXTEST.EXE "$TMP/DXTEST.EXE"
cp dist/DXRT.EXE "$TMP/DXRT.EXE"
cp dist/DXMAP.EXE "$TMP/DXMAP.EXE"
cp dist/DXBUF.EXE "$TMP/DXBUF.EXE"
cp dist/DXDRAW.EXE "$TMP/DXDRAW.EXE"
cp dist/DXSTATE.EXE "$TMP/DXSTATE.EXE"
cp dist/DXDEPTH.EXE "$TMP/DXDEPTH.EXE"
cp dist/DXTEX.EXE "$TMP/DXTEX.EXE"
cp dist/DXRECT.EXE "$TMP/DXRECT.EXE"
cp dist/DXCLIP.EXE "$TMP/DXCLIP.EXE"
cp dist/DXCUBE.EXE "$TMP/DXCUBE.EXE"
cp dist/DXMIP.EXE "$TMP/DXMIP.EXE"
cp dist/DXGEN.EXE "$TMP/DXGEN.EXE"
cp dist/DXBC.EXE "$TMP/DXBC.EXE"
cp dist/DXINST.EXE "$TMP/DXINST.EXE"
cp dist/DXSTENC.EXE "$TMP/DXSTENC.EXE"
cp dist/DXMOV.EXE "$TMP/DXMOV.EXE"
cp dist/DXMATH.EXE "$TMP/DXMATH.EXE"
cp dist/DXCALC.EXE "$TMP/DXCALC.EXE"
cp dist/DXCMP.EXE "$TMP/DXCMP.EXE"
cp dist/DXEXP.EXE "$TMP/DXEXP.EXE"
cp dist/DXDISC.EXE "$TMP/DXDISC.EXE"
cp dist/DXLOOP.EXE "$TMP/DXLOOP.EXE"
cp dist/DXIF.EXE "$TMP/DXIF.EXE"
cp dist/DXUV.EXE "$TMP/DXUV.EXE"
cp dist/DXSAMP.EXE "$TMP/DXSAMP.EXE"
cp dist/DXSIN.EXE "$TMP/DXSIN.EXE"
cp dist/DXSW.EXE "$TMP/DXSW.EXE"
cp dist/DXRET.EXE "$TMP/DXRET.EXE"
cp dist/DXLODL.EXE "$TMP/DXLODL.EXE"
cp dist/DXCB1.EXE "$TMP/DXCB1.EXE"
# Our own ZIP: fixed dates, DEFLATE and stored entries together, no
# extra fields or comments, inside the shape kernel/src/archive.rs
# checks whole (plain 8.3 names, every CRC-32 proved).
TMP="$TMP" python3 - <<'PYEOF'
import os, zipfile
guide = b"".join(
    b"Flow OS guide line %04d: files, programs and the browser, "
    b"checked whole before anything is written.\n" % i
    for i in range(400))
files = [
    ("FLOWNOTE.TXT",
     b"Extracted by Flow OS itself.\n"
     b"The archive was checked whole first: every entry\n"
     b"decompressed, plain 8.3 names and every CRC-32 matching.\n",
     zipfile.ZIP_DEFLATED),
    ("GUIDE.TXT", guide, zipfile.ZIP_DEFLATED),
    ("WAVES.TXT",
     b"Tabs, two panes, Space preview, search and sorting,\n"
     b"written in Rust inside the Flow kernel.\n",
     zipfile.ZIP_STORED),
]
with zipfile.ZipFile(os.path.join(os.environ["TMP"], "SAMPLE.ZIP"), "w") as z:
    for name, data, method in files:
        info = zipfile.ZipInfo(name, (2026, 12, 13, 0, 0, 0))
        info.create_system = 3
        info.external_attr = 0o100644 << 16
        info.compress_type = method
        z.writestr(info, data)
PYEOF
python3 tools/make_tone_wav.py "$TMP/TONE.WAV" >/dev/null
python3 tools/make_sample_bmps.py "$TMP" >/dev/null
for f in SUNSET.JPG FLOW.PNG; do
  [ -f "tools/$f" ] || { echo "tools/$f not found (see tools/make_sample_photos.py)." >&2; exit 1; }
  cp "tools/$f" "$TMP/$f"
done
for f in FLOW.AVI FLOW.MP4; do
  [ -f "tools/$f" ] || { echo "tools/$f not found (see tools/make_sample_video.py)." >&2; exit 1; }
  cp "tools/$f" "$TMP/$f"
done
touch -t "$STAMP" "$TMP/MSVCRT.DLL" "$TMP/WCOUNT.EXE" "$TMP/CLIBTST.EXE" "$TMP/BOUNCE.EXE" "$TMP/WCALC.EXE" "$TMP/WNOTES.EXE" "$TMP/WPAINT.EXE" "$TMP/WDIR.EXE" "$TMP/WTASKS.EXE" "$TMP/WSPEND.EXE" "$TMP/WCLOCK.EXE" "$TMP/WREAD.EXE" "$TMP/WARABIC.EXE" "$TMP/WTIMER.EXE" "$TMP/WCONV.EXE" "$TMP/WDAY.EXE" "$TMP/WSHOP.EXE" "$TMP/WPLAN.EXE" "$TMP/WPOSTER.EXE" "$TMP/WFILES.EXE" "$TMP/WDATE.EXE" "$TMP/WTOOL.EXE" "$TMP/WLOAD.EXE" "$TMP/WBIG.EXE" "$TMP/WREG.EXE" "$TMP/WGFX.EXE" "$TMP/WDROP.EXE" "$TMP/WNTFS.EXE" "$TMP/WLONG.EXE" "$TMP/WSCENE.EXE" "$TMP/WBOARD.EXE" "$TMP/WGUARD.EXE" "$TMP/WFORGE.EXE" "$TMP/WANVIL.EXE" "$TMP/WPDF.EXE" "$TMP/FLOW.PDF" "$TMP/WLOADER.EXE" "$TMP/FLW01.DLL" "$TMP/FLW02.DLL" "$TMP/FLW03.DLL" "$TMP/FLW04.DLL" "$TMP/FLW05.DLL" "$TMP/FLW06.DLL" "$TMP/FLW07.DLL" "$TMP/FLW08.DLL" "$TMP/FLWTLS.DLL" "$TMP/FLWDELAY.DLL" "$TMP/FLWDEEP.DLL" "$TMP/FLWRUN.DLL" "$TMP/FLWRUN2.DLL" "$TMP/FLWRUN3.DLL" "$TMP/ARABIC.TXT" "$TMP/HELLO.TXT" "$TMP/ROADMAP.TXT" "$TMP/NOTES.TXT" \
  "$TMP/flow-kernel-notes.txt" "$TMP/BIG.TXT" "$TMP/HELLO.EXE" \
  "$TMP/BADPE.EXE" "$TMP/FILETEST.EXE" "$TMP/COPYAPP.EXE" "$TMP/FPUTEST.EXE" "$TMP/FLOWGUI.EXE" "$TMP/CONTROLS.EXE" "$TMP/THREADS.EXE" "$TMP/UNICODE.EXE" "$TMP/DLLTEST.EXE" "$TMP/FLOWMATH.DLL" "$TMP/CRTTEST.EXE" "$TMP/MULTIDLL.EXE" "$TMP/FLOWCORE.DLL" "$TMP/FLOWMID.DLL" "$TMP/FLOWTOP.DLL" "$TMP/FLOWUTIL.DLL" "$TMP/GPUTEST.EXE" "$TMP/DXTEST.EXE" "$TMP/DXRT.EXE" "$TMP/DXMAP.EXE" "$TMP/DXBUF.EXE" "$TMP/DXDRAW.EXE" "$TMP/DXSTATE.EXE" "$TMP/DXDEPTH.EXE" "$TMP/DXTEX.EXE" "$TMP/DXCUBE.EXE" "$TMP/DXCLIP.EXE" "$TMP/DXRECT.EXE" "$TMP/DXSTENC.EXE" "$TMP/DXINST.EXE" "$TMP/DXMIP.EXE" "$TMP/DXGEN.EXE" "$TMP/DXBC.EXE" "$TMP/DXMOV.EXE" "$TMP/DXMATH.EXE" "$TMP/DXCALC.EXE" "$TMP/DXCMP.EXE" "$TMP/DXEXP.EXE" "$TMP/DXDISC.EXE" "$TMP/DXLOOP.EXE" "$TMP/DXIF.EXE" "$TMP/DXUV.EXE" "$TMP/DXSAMP.EXE" "$TMP/DXSIN.EXE" "$TMP/DXSW.EXE" "$TMP/DXRET.EXE" "$TMP/DXLODL.EXE" "$TMP/DXCB1.EXE" "$TMP/SAMPLE.ZIP" "$TMP/TONE.WAV" "$TMP/WAVE.BMP" "$TMP/HILLS.BMP" "$TMP/SUNSET.JPG" "$TMP/FLOW.PNG" "$TMP/FLOW.AVI" "$TMP/FLOW.MP4"
truncate -s 128M "$TMP/data.img"
mformat -i "$TMP/data.img" -F -v FLOWDATA -N 464c4f58 ::
mmd -i "$TMP/data.img" ::/DOCUMENTS ::/FLOWPKG ::/FLOWEXT ::/FLOWCA
mcopy -m -i "$TMP/data.img" "$TMP/MSVCRT.DLL" "$TMP/WCOUNT.EXE" "$TMP/CLIBTST.EXE" "$TMP/HELLO.TXT" "$TMP/BOUNCE.EXE" "$TMP/WCALC.EXE" "$TMP/WNOTES.EXE" "$TMP/WPAINT.EXE" "$TMP/WDIR.EXE" "$TMP/WTASKS.EXE" "$TMP/WSPEND.EXE" "$TMP/WCLOCK.EXE" "$TMP/WREAD.EXE" "$TMP/WARABIC.EXE" "$TMP/WTIMER.EXE" "$TMP/WCONV.EXE" "$TMP/WDAY.EXE" "$TMP/WSHOP.EXE" "$TMP/WPLAN.EXE" "$TMP/WPOSTER.EXE" "$TMP/WFILES.EXE" "$TMP/WDATE.EXE" "$TMP/WTOOL.EXE" "$TMP/WLOAD.EXE" "$TMP/WBIG.EXE" "$TMP/WREG.EXE" "$TMP/WGFX.EXE" "$TMP/WDROP.EXE" "$TMP/WNTFS.EXE" "$TMP/WLONG.EXE" "$TMP/WSCENE.EXE" "$TMP/WBOARD.EXE" "$TMP/WGUARD.EXE" "$TMP/WFORGE.EXE" "$TMP/WANVIL.EXE" "$TMP/WPDF.EXE" "$TMP/FLOW.PDF" "$TMP/WLOADER.EXE" "$TMP/FLW01.DLL" "$TMP/FLW02.DLL" "$TMP/FLW03.DLL" "$TMP/FLW04.DLL" "$TMP/FLW05.DLL" "$TMP/FLW06.DLL" "$TMP/FLW07.DLL" "$TMP/FLW08.DLL" "$TMP/FLWTLS.DLL" "$TMP/FLWDELAY.DLL" "$TMP/FLWDEEP.DLL" "$TMP/FLWRUN.DLL" "$TMP/FLWRUN2.DLL" "$TMP/FLWRUN3.DLL" "$TMP/ARABIC.TXT" "$TMP/BIG.TXT" "$TMP/ROADMAP.TXT" \
  "$TMP/flow-kernel-notes.txt" "$TMP/HELLO.EXE" "$TMP/BADPE.EXE" "$TMP/FILETEST.EXE" "$TMP/FPUTEST.EXE" "$TMP/FLOWGUI.EXE" "$TMP/CONTROLS.EXE" "$TMP/THREADS.EXE" "$TMP/UNICODE.EXE" "$TMP/DLLTEST.EXE" "$TMP/FLOWMATH.DLL" "$TMP/CRTTEST.EXE" "$TMP/MULTIDLL.EXE" "$TMP/FLOWCORE.DLL" "$TMP/FLOWMID.DLL" "$TMP/FLOWTOP.DLL" "$TMP/FLOWUTIL.DLL" "$TMP/GPUTEST.EXE" "$TMP/DXTEST.EXE" "$TMP/DXRT.EXE" "$TMP/DXMAP.EXE" "$TMP/DXBUF.EXE" "$TMP/DXDRAW.EXE" "$TMP/DXSTATE.EXE" "$TMP/DXDEPTH.EXE" "$TMP/DXTEX.EXE" "$TMP/DXCUBE.EXE" "$TMP/DXCLIP.EXE" "$TMP/DXRECT.EXE" "$TMP/DXSTENC.EXE" "$TMP/DXINST.EXE" "$TMP/DXMIP.EXE" "$TMP/DXGEN.EXE" "$TMP/DXBC.EXE" "$TMP/DXMOV.EXE" "$TMP/DXMATH.EXE" "$TMP/DXCALC.EXE" "$TMP/DXCMP.EXE" "$TMP/DXEXP.EXE" "$TMP/DXDISC.EXE" "$TMP/DXLOOP.EXE" "$TMP/DXIF.EXE" "$TMP/DXUV.EXE" "$TMP/DXSAMP.EXE" "$TMP/DXSIN.EXE" "$TMP/DXSW.EXE" "$TMP/DXRET.EXE" "$TMP/DXLODL.EXE" "$TMP/DXCB1.EXE" "$TMP/SAMPLE.ZIP" "$TMP/TONE.WAV" "$TMP/WAVE.BMP" "$TMP/HILLS.BMP" "$TMP/SUNSET.JPG" "$TMP/FLOW.PNG" "$TMP/FLOW.AVI" "$TMP/FLOW.MP4" ::
mcopy -m -i "$TMP/data.img" "$TMP/NOTES.TXT" "$TMP/COPYAPP.EXE" ::/DOCUMENTS/
# Our own Flow browser extension (declarative .FEX rules, no code;
# kernel/src/browser.rs has the format and limits).
cp tools/flowext/QUIET.FEX "$TMP/QUIET.FEX"
touch -t "$STAMP" "$TMP/QUIET.FEX"
mcopy -m -i "$TMP/data.img" "$TMP/QUIET.FEX" ::/FLOWEXT/
# Mozilla's website roots on disk (roots.rs): the packed store the
# kernel hashes whole and loads one root from, its manifest, and
# the Mozilla Public License 2.0 they came under.
cp tools/mozilla-roots/ROOTS.BIN "$TMP/ROOTS.BIN"
cp tools/mozilla-roots/MANIFEST.TXT "$TMP/MANIFEST.TXT"
cp tools/mozilla-roots/COPYING "$TMP/LICENSE.TXT"
touch -t "$STAMP" "$TMP/ROOTS.BIN" "$TMP/MANIFEST.TXT" "$TMP/LICENSE.TXT"
mcopy -m -i "$TMP/data.img" "$TMP/ROOTS.BIN" "$TMP/MANIFEST.TXT" "$TMP/LICENSE.TXT" ::/FLOWCA/
mcopy -m -i "$TMP/data.img" "$TMP/FLOWGUI.EXE" "$TMP/CONTROLS.EXE" "$TMP/FILETEST.EXE" "$TMP/THREADS.EXE" "$TMP/UNICODE.EXE" "$TMP/FPUTEST.EXE" ::/FLOWPKG/

# ---- Assemble the GPT disk ----------------------------------------------
# Written to a temp file in the output directory and moved into place,
# so a failed build never leaves a half image behind (and --force only
# replaces the old image once the new one is complete and checked).
OUT="$OUT" ESP="$TMP/esp.img" DATA="$TMP/data.img" python3 - <<'PYEOF'
import os, struct, sys, uuid, zlib

SECTOR = 512
ESP_START, DATA_START = 2048, 133120          # 1 MiB, 65 MiB
esp = open(os.environ["ESP"], "rb").read()
data = open(os.environ["DATA"], "rb").read()
esp_sectors, data_sectors = len(esp) // SECTOR, len(data) // SECTOR
assert ESP_START + esp_sectors == DATA_START, "ESP size changed; fix the layout"
total = DATA_START + data_sectors + 2048      # backup GPT + alignment

def check(name, img, want_fat32, label_at, label):
    b = img[:512]
    u16 = lambda at: struct.unpack_from("<H", b, at)[0]
    u32 = lambda at: struct.unpack_from("<I", b, at)[0]
    if b[510:512] != b"\x55\xaa" or u16(11) != 512:
        sys.exit(f"{name}: not a 512-byte-sector FAT boot sector")
    fat32_shape = u16(17) == 0 and u32(36) != 0   # the kernel's probe
    if fat32_shape != want_fat32:
        sys.exit(f"{name}: FAT32 shape is {fat32_shape}, expected {want_fat32}. "
                 "The ESP must stay FAT16 and FLOWDATA FAT32, the shape the "
                 "kernel and its installer prove (see script header).")
    if b[label_at:label_at + 11] != label:
        sys.exit(f"{name}: label {b[label_at:label_at+11]!r}, expected {label!r}")
    total_sectors = u16(19) or u32(32)
    if total_sectors != len(img) // SECTOR:
        sys.exit(f"{name}: BPB says {total_sectors} sectors, file has {len(img)//SECTOR}")
    # Hidden sectors: mtools formats a bare file, so patch in where the
    # partition really starts.  The kernel ignores this field, but host
    # tools and firmware are happier when it is true.
    return bytearray(img)

esp = check("ESP", esp, False, 43, b"FLOWESP    ")
data = check("FLOWDATA", data, True, 71, b"FLOWDATA   ")
if data[66] != 0x29 or struct.unpack_from("<H", data, 40)[0] & 0x80:
    sys.exit("FLOWDATA: no extended boot signature or FAT mirroring off; "
             "the kernel would mount it read-only")
struct.pack_into("<I", esp, 28, ESP_START)
struct.pack_into("<I", data, 28, DATA_START)
# FAT32 backup boot sector (sector 6) must carry the same patch.
backup = struct.unpack_from("<H", data, 50)[0]
if backup:
    struct.pack_into("<I", data, backup * SECTOR + 28, DATA_START)

out = os.environ["OUT"]
tmp_out = out + ".tmp"
with open(tmp_out, "wb") as disk:
    disk.truncate(total * SECTOR)
    # Protective MBR: one 0xEE entry covering the disk.
    mbr = bytearray(512)
    mbr[446 + 4] = 0xEE
    mbr[446 + 1:446 + 4] = b"\x00\x02\x00"
    mbr[446 + 5:446 + 8] = b"\xff\xff\xff"
    struct.pack_into("<I", mbr, 446 + 8, 1)
    struct.pack_into("<I", mbr, 446 + 12, min(total - 1, 0xFFFFFFFF))
    mbr[510:512] = b"\x55\xaa"
    disk.write(mbr)

    entries = bytearray(128 * 128)
    def entry(index, type_guid, unique, start, sectors, name):
        at = index * 128
        entries[at:at+16] = uuid.UUID(type_guid).bytes_le
        entries[at+16:at+32] = uuid.UUID(unique).bytes_le
        struct.pack_into("<QQQ", entries, at + 32, start, start + sectors - 1, 0)
        encoded = name.encode("utf-16-le")
        entries[at+56:at+56+len(encoded)] = encoded
    # EFI System Partition, then Microsoft basic data (the generic
    # "a FAT data partition" type every host tool recognises).
    entry(0, "C12A7328-F81F-11D2-BA4B-00A0C93EC93B",
             "F10F0000-0000-4000-8000-0000000000E5", ESP_START, esp_sectors, "FlowESP")
    entry(1, "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7",
             "F10F0000-0000-4000-8000-000000000001", DATA_START, data_sectors, "FlowData")

    def header(current, backup_lba, entries_lba):
        h = bytearray(512)
        h[0:8] = b"EFI PART"
        struct.pack_into("<III", h, 8, 0x00010000, 92, 0)
        struct.pack_into("<QQQQ", h, 24, current, backup_lba, 34, total - 34)
        h[56:72] = uuid.UUID("F10F0000-0000-4000-8000-0000000000FF").bytes_le
        struct.pack_into("<QIII", h, 72, entries_lba, 128, 128, zlib.crc32(entries))
        struct.pack_into("<I", h, 16, zlib.crc32(h[:92]))
        return h

    disk.seek(1 * SECTOR);            disk.write(header(1, total - 1, 2))
    disk.seek(2 * SECTOR);            disk.write(entries)
    disk.seek(ESP_START * SECTOR);    disk.write(esp)
    disk.seek(DATA_START * SECTOR);   disk.write(data)
    disk.seek((total - 33) * SECTOR); disk.write(entries)
    disk.seek((total - 1) * SECTOR);  disk.write(header(total - 1, 1, total - 33))
os.replace(tmp_out, out)
print(f"wrote {out}: {total * SECTOR} bytes ({total} sectors), "
      f"ESP LBA {ESP_START}..{ESP_START+esp_sectors-1} FAT16, "
      f"FLOWDATA LBA {DATA_START}..{DATA_START+data_sectors-1} FAT32")
PYEOF

if command -v sha256sum >/dev/null; then
  sha256sum "$KERNEL" "$OUT"
fi
echo "Boot it with: ./scripts/run-image.sh   (or --nvme for the NVMe driver)"
