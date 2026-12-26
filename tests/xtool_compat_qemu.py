#!/usr/bin/env python3
"""Check the official xtool Linux AppImage format and Flow's safe refusal.

Only the pinned official release is accepted; no account, Apple SDK, or
network is used in the guest. The AppImage is copied to XTOOL.EXE solely to
exercise Flow's current PE loader, not converted or made executable on host.
The refusal is an incompatibility receipt, not a successful xtool launch.
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import time

from pe_address_wait_qemu import build_disk, DEFAULT_KERNEL
from usb_fat_qemu import Qmp, regular, digest, wait_text

VERSION = "1.26.0"
SHA256 = "1db531d39dcc96e18d7365b990f4803b896b20bbb5c2b4c9aac4da860460f26d"
SIZE = 57289208
URL = f"https://github.com/xtool-org/xtool/releases/download/{VERSION}/xtool-x86_64.AppImage"


def main():
    p = argparse.ArgumentParser(description=__doc__, epilog=URL)
    p.add_argument("appimage", type=Path)
    p.add_argument("--qemu", default="qemu-system-x86_64")
    p.add_argument("--kernel", type=Path, default=DEFAULT_KERNEL)
    for name in ("code", "vars", "out"):
        p.add_argument("--" + name, required=True, type=Path)
    a = p.parse_args()
    image, kernel, code, vars = map(regular, (a.appimage, a.kernel, a.code, a.vars))
    if image.stat().st_size != SIZE or digest(image) != SHA256:
        p.error("official AppImage size or SHA256 differs")
    with image.open("rb") as f:
        header = f.read(64)
    if not (header[:6] == b"\x7fELF\x02\x01" and header[18:20] == b"\x3e\x00"):
        p.error("expected x86_64 ELF64 Linux artifact")
    a.out.mkdir(parents=True, exist_ok=False)
    out = a.out.resolve()
    serial = out / "flow.serial"
    with TemporaryDirectory(prefix="flow-xtool-qa-") as tmp:
        directory = Path(tmp)
        fixture = directory / "XTOOL.EXE"
        shutil.copyfile(image, fixture)
        disk = build_disk(directory, kernel, fixture)
        vars_copy = directory / "vars.fd"
        shutil.copyfile(vars, vars_copy)
        command = [a.qemu, "-machine", "q35,accel=tcg", "-m", "768", "-nic", "none",
                   "-display", "none", "-vga", "none", "-device", "virtio-gpu-pci",
                   "-monitor", "none", "-qmp", "stdio", "-no-reboot", "-serial", f"file:{serial}",
                   "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
                   "-drive", f"if=pflash,format=raw,file={vars_copy}",
                   "-drive", f"if=none,format=raw,snapshot=on,file={disk},id=flow",
                   "-device", "nvme,drive=flow,serial=FLOWTEST,bootindex=1"]
        with (out / "qemu.stderr").open("wb") as err, subprocess.Popen(
                command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err) as proc:
            q = Qmp(proc)
            try:
                q.message()
                q.call("qmp_capabilities")
                wait_text(serial, "desktop: System + Files open", 180)
                time.sleep(3)
                q.key("meta_l", "r")
                q.text("xtool.exe")
                wait_text(serial, "pe: run refused:", 180)
                text = serial.read_text(errors="replace").split("pe: run refused:")[-1].splitlines()[0].strip()
                if "no MZ header" not in text:
                    raise RuntimeError(f"unexpected refusal: {text}")
                time.sleep(3)
                q.shot(out / "refusal.ppm")
                q.call("quit")
                proc.wait(timeout=15)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
    if digest(image) != SHA256:
        raise RuntimeError("input artifact changed")
    receipt = {"version": VERSION, "sha256": SHA256, "bytes": SIZE, "format": "ELF64 x86-64 AppImage",
               "guest_refusal": text, "xtool_runs": False, "guest_offline": True}
    (out / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n")
    print(json.dumps(receipt, indent=2))


if __name__ == "__main__":
    main()
