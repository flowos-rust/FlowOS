#!/usr/bin/env python3
"""Boot a disposable Flow VM and check bounded H.264/AAC playback.

Requires Python 3, ffmpeg with libx264, QEMU, OVMF, sfdisk and mtools.
Build the kernel and FLOWAVC.EXE as described in apps/flow-avc-preview/README.md.
No third-party video, existing disk image, physical disk, or network is used.
"""
import argparse
from pathlib import Path
import re
import runpy
import shutil
import struct
import subprocess
from tempfile import TemporaryDirectory
import time
import wave

from pe_address_wait_qemu import DEFAULT_KERNEL, ROOT, build_disk, run
from usb_fat_qemu import Qmp, regular, wait_text, digest


def clips(directory):
    clip = directory / "CLIP.MP4"
    run("ffmpeg", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
        "testsrc2=size=160x120:rate=10:duration=5", "-f", "lavfi", "-i",
        "sine=frequency=997:sample_rate=48000:duration=5", "-c:a", "aac",
        "-ac", "2", "-c:v", "libx264",
        "-pix_fmt", "yuv420p", "-profile:v", "baseline", "-bf", "0",
        "-x264-params", "slices=1:keyint=20", clip)
    original = clip.read_bytes()
    avcc = original.index(b"avcC")
    broken = directory / "BROKEN.MP4"
    broken.write_bytes(original[:avcc + 4] + b"\x00" + original[avcc + 5:])
    return clip, broken


def video_pixels(path, native=False):
    # Compare the rendered picture, not a clock/notification behind the player.
    with path.open("rb") as f:
        if f.readline().strip() != b"P6":
            raise RuntimeError("expected QEMU P6 screendump")
        width, height = map(int, f.readline().split())
        if f.readline().strip() != b"255" or width < 810 or height < 530:
            raise RuntimeError("unexpected QEMU screendump dimensions")
        rgb = f.read()
    x1, x2, y1, y2 = (500, 755, 240, 400) if native else (355, 805, 195, 520)
    return b"".join(rgb[3 * (width * y + x1):3 * (width * y + x2)] for y in range(y1, y2))


def profile_disk(folder, trial, trial_sha, kernel, player, fixtures):
    """Verify a supplied source-built profile, then add generated clips to a copy."""
    trial = regular(trial)
    if digest(trial) != trial_sha.lower():
        raise ValueError("profile trial SHA mismatch")
    helper = runpy.run_path(str(ROOT / "scripts/rebuild-trial.py"))
    esp_start, _ = helper["esp_bounds"](trial)
    # This optional entry point is restricted to build-minimal-image.py's
    # source-built profile geometry and labels, not arbitrary disk images.
    profile = runpy.run_path(str(ROOT / "scripts/build-minimal-image.py"))
    data_start = profile["DATA_START"] * 512
    if esp_start != profile["ESP_START"] * 512 or trial.stat().st_size != profile["TOTAL"] * 512:
        raise ValueError("not a source-built minimal profile")
    with trial.open("rb") as f:
        f.seek(data_start)
        b = f.read(512)
        if b[71:82] != b"FLOWDATA   " or b[510:] != b"\x55\xaa":
            raise ValueError("source profile FLOWDATA label mismatch")
    disk = folder / "profile-test-disk.img"
    shutil.copyfile(trial, disk)
    if digest(disk) != trial_sha.lower():
        raise ValueError("profile copy mismatch")
    data = f"{disk}@@{data_start}"
    esp = f"{disk}@@{esp_start}"
    for volume, name, expected in [(esp, "/EFI/BOOT/BOOTX64.EFI", kernel),
                                    (data, "/FLOWAVC.EXE", player)]:
        target = folder / ("readback-" + expected.name)
        run("mcopy", "-i", volume, "::" + name, target)
        if digest(target) != digest(expected):
            raise ValueError("profile kernel or worker mismatch")
    listing = subprocess.run(["mdir", "-b", "-i", data, "::/"], text=True,
                             capture_output=True, check=True).stdout.upper().splitlines()
    names = {line.rstrip("/").split("/")[-1] for line in listing}
    for src in fixtures:
        if src.name.upper() in names:
            raise ValueError("generated clip would replace existing profile file")
        run("mcopy", "-n", "-i", data, src, "::/" + src.name)
        dest = folder / ("readback-" + src.name)
        run("mcopy", "-i", data, "::/" + src.name, dest)
        if digest(dest) != digest(src):
            raise ValueError("generated clip readback mismatch")
    if digest(trial) != trial_sha.lower():
        raise ValueError("original source profile changed")
    return disk


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--native", action="store_true", help="open the built-in Video window")
    p.add_argument("--qemu", default="qemu-system-x86_64")
    p.add_argument("--firmware", type=Path)
    p.add_argument("--memory",type=int,default=1280,help="Guest RAM MiB; optional AAC DMA cache requires headroom")
    p.add_argument("--kernel", type=Path, default=DEFAULT_KERNEL)
    p.add_argument("--profile-trial", type=Path, help="test a SHA-pinned source-built profile already staged with FLOWAVC.EXE")
    p.add_argument("--profile-sha256", help="required with --profile-trial")
    p.add_argument("--player", type=Path, default=ROOT / (
        "apps/flow-avc-preview/target/x86_64-pc-windows-msvc/release/flowavc.exe"))
    for flag in ("code", "vars", "out"):
        p.add_argument(f"--{flag}", type=Path, required=True)
    args = p.parse_args()
    if bool(args.profile_trial) != bool(args.profile_sha256):
        p.error("--profile-trial and --profile-sha256 must be used together")
    kernel, player, code, fw_vars = map(regular, (args.kernel, args.player, args.code, args.vars))
    if ',' in str(code):
        p.error("firmware code path must not contain a comma")
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    if "," in str(out):
        p.error("output path must not contain a comma")
    serial = out / "flow.serial"
    with TemporaryDirectory(prefix="flow-avc-qemu-") as tmp:
        folder = Path(tmp)
        exe = folder / "FLOWAVC.EXE"
        shutil.copyfile(player, exe)
        fixtures = clips(folder)
        disk = (profile_disk(folder, args.profile_trial, args.profile_sha256, kernel, player, fixtures)
                if args.profile_trial else build_disk(folder, kernel, exe, *fixtures))
        vars_copy = folder / "vars.fd"
        shutil.copyfile(fw_vars, vars_copy)
        argv = [args.qemu]
        if args.firmware is not None:
            argv += ["-L", str(args.firmware)]
        argv += [
            "-machine", "q35,accel=tcg", "-m", str(args.memory), "-nic", "none", "-display", "none",
            "-vga", "none", "-device", "virtio-gpu-pci", "-monitor", "none", "-qmp", "stdio",
            "-device", "ich9-intel-hda,id=hda",
            "-audiodev", f"wav,id=audio,path={out / 'audio.wav'}",
            "-device", "hda-output,audiodev=audio",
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
                    wait_text(serial, "desktop: System + Files open", 120)
                    q.key("meta_l", "r")
                    q.text("flowavc.exe broken.mp4")
                    wait_text(serial, "invalid MP4 AVC configuration", 20)
                    wait_text(serial, "flowavc.exe exited, code 2 ", 10)
                    q.key("meta_l", "r")
                    if args.native:
                        for _ in range(4):
                            q.key("backspace") # remove Win+R's prefilled "run "
                        q.text("video clip.mp4")
                        wait_text(serial, "video: opened clip.mp4", 12)
                        time.sleep(.7)
                        q.key("spc")
                        wait_text(serial, "video: displaying native AVC frame 0", 15)
                    else:
                        q.text("flowavc.exe clip.mp4")
                        wait_text(serial, "win32 gui: SetTimer id=1 ms=10", 15)
                        wait_text(serial, "win32 gui: EXE painted", 12)
                    wait_text(serial, "AUDIO preview start rate=48000 frame=0", 10)
                    time.sleep(0.9)
                    q.shot(out / "playing-a.ppm")
                    if not args.native:
                        # Focus the preview window at the screen center.
                        for down in (True, False):
                            q.call("input-send-event", events=[
                                {"type": "btn", "data": {"button": "left", "down": down}},
                            ])
                            time.sleep(.15)
                    q.key("spc")
                    wait_text(serial, "Flow AVC worker: paused" if args.native else "Flow AVC: paused", 4)
                    # TCG may publish the last pre-pause frame after the pause
                    # serial event; allow repaint before comparing held frames.
                    time.sleep(4)
                    q.shot(out / "paused-a.ppm")
                    time.sleep(1)
                    q.shot(out / "paused-b.ppm")
                    if video_pixels(out / "paused-a.ppm", args.native) != video_pixels(out / "paused-b.ppm", args.native):
                        raise RuntimeError("paused player did not hold the same frame")
                    q.key("spc")
                    if args.native:
                        deadline = time.monotonic() + 5
                        while serial.read_text(errors="replace").count("Flow AVC worker: playing") < 2:
                            if time.monotonic() >= deadline:
                                raise RuntimeError("native worker did not resume")
                            time.sleep(.15)
                    else:
                        wait_text(serial, "Flow AVC: resumed", 4)
                    time.sleep(1.5 if args.native else .9)
                    q.shot(out / "playing-b.ppm")
                    wait_text(serial, "video: native AVC ended" if args.native else "Flow AVC: playback ended", 15)
                    time.sleep(1.8 if args.native else .6)
                    q.shot(out / "ended.ppm")
                    if args.native:
                        wait_text(serial, "user P4 exited, code=0", 10)
                        if "win32 gui: CreateWindowEx" in serial.read_text(errors="replace"):
                            raise RuntimeError("the native Video window used a separate Win32 window")
                        q.key("alt", "f4")
                        wait_text(serial, "shortcut: Alt+F4 closed Video", 5)
                    else:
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
                    if not args.native:
                        wait_text(serial, "flowavc.exe exited, code 0 ", 10)
                finally:
                    if proc.poll() is None:
                        try:
                            q.call("quit")
                        except (OSError, RuntimeError):
                            pass
                        try:
                            proc.wait(timeout=2)
                        except subprocess.TimeoutExpired:
                            pass
                    if proc.poll() is None:
                        proc.terminate()
                        try:
                            proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            proc.kill()
    if args.profile_trial and digest(regular(args.profile_trial)) != args.profile_sha256.lower():
        raise RuntimeError("original source profile changed during guest test")
    # TCG can deliver the serial frame event before scanout, and a playing
    # screenshot may still show the preceding paused frame. Require actual
    # vivid test-pattern pixels in the held and final frames, and a distinct
    # final frame rather than accepting blank or UI-only changes as playback.
    held = video_pixels(out / "paused-a.ppm", args.native)
    ended = video_pixels(out / "ended.ppm", args.native)
    def pattern_pixels(rgb):
        return sum(max(r, g, b) - min(r, g, b) >= 100
                   for r, g, b in zip(rgb[0::3], rgb[1::3], rgb[2::3]))
    if min(pattern_pixels(held), pattern_pixels(ended)) < 1000 or held == ended:
        raise RuntimeError("actual paused and final test-pattern frames not verified")
    starts = re.findall(r"AUDIO preview start rate=48000 frame=(\d+)",
                        serial.read_text(errors="replace"))
    if len(starts) != 2 or starts[0] != "0" or not 0 < int(starts[1]) < 240000:
        raise RuntimeError(f"missing bounded HDA resume position: {starts}")
    with wave.open(str(out / "audio.wav"), "rb") as capture:
        if capture.getsampwidth() != 2 or capture.getnchannels() != 2:
            raise RuntimeError("expected stereo S16 audio capture")
        rate = capture.getframerate()
        pcm = capture.readframes(capture.getnframes())
        left = [x[0] for x in struct.iter_unpack("<hh", pcm)]
        active = [i for i, x in enumerate(left) if abs(x) > 300]
        # A WAV backend may omit paused time or record zeros. Count only
        # active 20 ms blocks, not gaps, and detect repetition/truncation.
        block = rate // 50
        active_seconds = len({i // block for i in active}) / 50
        # Measure pitch in the most energetic contiguous quarter-second.
        stride = rate // 4
        windows = [left[i:i + stride] for i in range(0, len(left) - stride, stride)]
        if not windows: raise RuntimeError("no audio was captured")
        peak = max(windows, key=lambda w: sum(x * x for x in w))
        tone = sum(a <= 0 < b for a, b in zip(peak, peak[1:])) * rate / stride
        if not 4.5 <= active_seconds <= 5.4 or not 960 <= tone <= 1035:
            raise RuntimeError(f"expected five seconds of a 997 Hz tone, got {active_seconds:g}s at {tone:g}Hz")
        print(f"Captured {active_seconds:g}s at {tone:g} Hz; DMA resumed at frame {starts[1]}.")
    print(f"H.264/AAC preview, captured audio and invalid configuration refusal passed. Evidence: {out}")


if __name__ == "__main__":
    main()
