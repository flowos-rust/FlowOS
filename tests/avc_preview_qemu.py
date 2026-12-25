#!/usr/bin/env python3
"""Boot a disposable Flow VM and check bounded H.264 playback.

Requires Python 3, ffmpeg with libx264, QEMU, OVMF, sfdisk and mtools.
Build the kernel and FLOWAVC.EXE as described in apps/flow-avc-preview/README.md.
No third-party video, existing disk image, physical disk, or network is used.
"""
import argparse
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import time

from pe_address_wait_qemu import DEFAULT_KERNEL, ROOT, build_disk, run
from usb_fat_qemu import Qmp, regular, wait_text


def clips(directory):
    clip = directory / "CLIP.MP4"
    run("ffmpeg", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
        "testsrc2=size=160x120:rate=10:duration=5", "-c:v", "libx264",
        "-pix_fmt", "yuv420p", "-profile:v", "baseline", "-bf", "0",
        "-x264-params", "slices=1:keyint=20", "-use_editlist", "0", clip)
    original = clip.read_bytes()
    avcc = original.index(b"avcC")
    broken = directory / "BROKEN.MP4"
    broken.write_bytes(original[:avcc + 4] + b"\x00" + original[avcc + 5:])
    return clip, broken


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--qemu", default="qemu-system-x86_64")
    p.add_argument("--firmware", type=Path)
    p.add_argument("--kernel", type=Path, default=DEFAULT_KERNEL)
    p.add_argument("--player", type=Path, default=ROOT / (
        "apps/flow-avc-preview/target/x86_64-pc-windows-msvc/release/flowavc.exe"))
    for flag in ("code", "vars", "out"):
        p.add_argument(f"--{flag}", type=Path, required=True)
    args = p.parse_args()
    kernel, player, code, fw_vars = map(regular, (args.kernel, args.player, args.code, args.vars))
    if ',' in str(code):
        p.error("firmware code path must not contain a comma")
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    serial = out / "flow.serial"
    with TemporaryDirectory(prefix="flow-avc-qemu-") as tmp:
        folder = Path(tmp)
        exe = folder / "FLOWAVC.EXE"
        shutil.copyfile(player, exe)
        disk = build_disk(folder, kernel, exe, *clips(folder))
        vars_copy = folder / "vars.fd"
        shutil.copyfile(fw_vars, vars_copy)
        argv = [args.qemu]
        if args.firmware is not None:
            argv += ["-L", str(args.firmware)]
        argv += [
            "-machine", "q35,accel=tcg", "-m", "768", "-nic", "none", "-display", "none",
            "-vga", "none", "-device", "virtio-gpu-pci", "-monitor", "none", "-qmp", "stdio",
            "-no-reboot", "-serial", f"file:{serial}",
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={vars_copy}",
            "-drive", f"if=none,format=raw,snapshot=on,file={disk},id=flow",
            "-device", "nvme,drive=flow,serial=FLOWAVC,bootindex=1",
            "-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0",
        ]
        with (out / "qemu.stderr").open("wb") as stderr:
            with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=stderr) as proc:
                q = Qmp(proc)
                try:
                    q.message()
                    q.call("qmp_capabilities")
                    wait_text(serial, "desktop: System + Files open", 45)
                    q.key("meta_l", "r")
                    q.text("flowavc.exe broken.mp4")
                    wait_text(serial, "invalid MP4 AVC configuration", 20)
                    wait_text(serial, "flowavc.exe exited, code 2 ", 10)
                    q.key("meta_l", "r")
                    q.text("flowavc.exe clip.mp4")
                    wait_text(serial, "win32 gui: SetTimer id=1 ms=10", 15)
                    wait_text(serial, "win32 gui: EXE painted", 12)
                    time.sleep(1.2)
                    q.shot(out / "playing-a.ppm")
                    time.sleep(1.2)
                    q.shot(out / "playing-b.ppm")
                    wait_text(serial, "Flow AVC: playback ended", 15)
                    time.sleep(.6)
                    q.shot(out / "ended.ppm")
                    # From the initial centered cursor, move in bounded
                    # PS/2 steps to the player window's red close control.
                    for _ in range(5):
                        q.call("input-send-event", events=[
                            {"type": "rel", "data": {"axis": "x", "value": -67}},
                            {"type": "rel", "data": {"axis": "y", "value": -47}},
                        ])
                        time.sleep(.1)
                    for down in (True, False):
                        q.call("input-send-event", events=[
                            {"type": "btn", "data": {"button": "left", "down": down}},
                        ])
                        time.sleep(.15)
                    q.shot(out / "close.ppm")
                    wait_text(serial, "flowavc.exe exited, code 0 ", 10)
                finally:
                    if proc.poll() is None:
                        proc.terminate()
                        try:
                            proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            proc.kill()
    print(f"H.264 preview and invalid configuration refusal passed. Evidence: {out}")


if __name__ == "__main__":
    main()
