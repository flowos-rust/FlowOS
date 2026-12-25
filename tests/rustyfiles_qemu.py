#!/usr/bin/env python3
"""Observe a verified official RustyFiles x64 EXE in an isolated Flow VM.
The original release is not redistributed; pass the official portable ZIP. The
disposable disk is generated from scratch and QEMU has no network interface.
Never execute this EXE on the host. A refusal is evidence, not compatibility.
"""
import argparse
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import time
import zipfile

from pe_address_wait_qemu import build_disk, DEFAULT_KERNEL
from rustyfiles_compat import DEFAULT_VERSION, RELEASES, RUNTIME_ENTRY, sha256_path, verify_zip
from usb_fat_qemu import Qmp, regular, wait_text


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--version", choices=RELEASES, default=DEFAULT_VERSION)
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    parser.add_argument("--firmware", type=Path)
    parser.add_argument("--kernel", type=Path, default=DEFAULT_KERNEL)
    for flag in ("code", "vars", "out"):
        parser.add_argument(f"--{flag}", type=Path, required=True)
    args = parser.parse_args()
    kernel, code, fw_vars, archive = map(regular, (args.kernel, args.code, args.vars, args.archive))
    if any("," in str(path) for path in (code, fw_vars)):
        parser.error("firmware paths cannot contain a comma")
    release = RELEASES[args.version]
    try:
        verify_zip(archive, release)
    except ValueError as err:
        parser.error(str(err))
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    with TemporaryDirectory(prefix="flow-rusty-qemu-") as tmp:
        directory = Path(tmp)
        fixture = directory / "RUSTY.EXE"
        with zipfile.ZipFile(archive) as package, package.open(RUNTIME_ENTRY) as src, fixture.open("xb") as dst:
            shutil.copyfileobj(src, dst)
        if sha256_path(fixture) != release.exe_sha256:
            raise ValueError("inner release EXE integrity mismatch")
        disk = build_disk(directory, kernel, fixture)
        vars_copy = directory / "vars.fd"
        shutil.copyfile(fw_vars, vars_copy)
        serial = out / "flow.serial"
        command = [args.qemu]
        if args.firmware:
            command.extend(["-L", str(args.firmware.resolve())])
        command.extend([
            "-machine", "q35,accel=tcg", "-m", "1024", "-nic", "none",
            "-display", "none", "-vga", "none", "-device", "virtio-gpu-pci",
            "-monitor", "none", "-qmp", "stdio", "-no-reboot",
            "-serial", f"file:{serial}",
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={vars_copy}",
            "-drive", f"if=none,format=raw,snapshot=on,file={disk},id=flow",
            "-device", "nvme,drive=flow,serial=FLOWTEST,bootindex=1",
        ])
        with (out / "qemu.stderr").open("wb") as stderr, subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr
        ) as proc:
            qmp = Qmp(proc)
            try:
                qmp.message()
                qmp.call("qmp_capabilities")
                wait_text(serial, "desktop: System + Files open", 180)
                time.sleep(2)  # Wait for the first full TCG desktop frame before input.
                qmp.key("meta_l", "r")
                qmp.text("rusty.exe")
                wait_text(serial, "pe: run refused:", 180)
                time.sleep(5)  # The serial receipt precedes the updated frame.
                qmp.shot(out / "refusal.ppm")
                print(f"Observed RustyFiles {args.version} guest refusal:", serial.read_text(errors="replace").split("pe: run refused:")[-1].splitlines()[0])
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=5)


if __name__ == "__main__":
    main()
