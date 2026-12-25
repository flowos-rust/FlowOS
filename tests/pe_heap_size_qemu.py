#!/usr/bin/env python3
"""Run the Windows HeapSize regression from source in an isolated QEMU VM.

First build the guest kernel from the repo root:
  cargo build --locked --release --manifest-path kernel/Cargo.toml
Then run this script with --code and --vars pointing to matching OVMF firmware;
run --help for an example. Requires Python 3, GNU binutils x86-64, sfdisk,
mtools and QEMU. It generates both the fixture and a disposable disk; it does
not boot an existing image, touch physical disks, or attach a network card.
"""
import argparse
from pathlib import Path
import shutil
from struct import pack_into
import subprocess
from tempfile import TemporaryDirectory
import time

from usb_fat_qemu import Qmp, regular, wait_text


TESTS = Path(__file__).resolve().parent
ROOT = TESTS.parent
DEFAULT_KERNEL = ROOT / "kernel/target/x86_64-unknown-uefi/release/flow-kernel.efi"
ESP_START, ESP_LENGTH = 2048, 131072
DATA_START, DATA_LENGTH = ESP_START + ESP_LENGTH, 196608
SECTOR = 512


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def build_fixture(directory, second=False):
    object_file = directory / ("heap-b.o" if second else "heap-a.o")
    code_file = directory / ("heap-b.bin" if second else "heap-a.bin")
    command = ["as", "--64"]
    if second:
        command.extend(["--defsym", "SECOND=1"])
    run(*command, "-o", object_file, TESTS / "pe_heap_size_guest.s")
    run("objcopy", "-O", "binary", "-j", ".text", object_file, code_file)
    code = code_file.read_bytes()
    if len(code) > 1024:
        raise ValueError("guest code no longer fits .text")
    BASE = 0x500000000000
    header = bytearray(512)
    header[:2] = b'MZ'
    pack_into('<I',header,60,0x40)
    header[0x40:0x44] = b'PE\0\0'
    pack_into('<HHIIIHH',header,0x44,0x8664,3,0,0,0,240,0x22)
    x = 0x58
    pack_into('<H',header,x,0x20b)
    pack_into('<II',header,x+16,0x1000,0x1000)
    pack_into('<QII',header,x+24,BASE,4096,512)
    pack_into('<II',header,x+56,0x4000,512)
    pack_into('<H',header,x+68,3)
    pack_into('<QQQQII',header,x+72,1024*1024,4096,1024*1024,4096,0,16)
    pack_into('<II',header,x+112+8,0x2000,40)
    pack_into('<8sIIIIIIHHI',header,x+240,b'.text',len(code),0x1000,1024,512,0,0,0,0,0x60000020)
    pack_into('<8sIIIIIIHHI',header,x+280,b'.rdata',1024,0x2000,1024,1536,0,0,0,0,0x40000040)
    pack_into('<8sIIIIIIHHI',header,x+320,b'.data',512,0x3000,512,2560,0,0,0,0,0xC0000040)
    rdata = bytearray(1024)
    pack_into('<IIIII',rdata,0,0x2100,0,0,0x2050,0x2180)
    rdata[0x50:0x5d] = b'kernel32.dll\0'
    names = [b'ExitProcess',b'GetProcessHeap',b'HeapAlloc',b'HeapSize',b'HeapFree',
             b'GetTickCount',b'SetLastError',b'GetLastError',b'Sleep',
             b'GetStdHandle',b'WriteConsoleA']
    for i,name in enumerate(names):
        at = 0x240 + 0x20*i
        pack_into('<Q',rdata,0x100+8*i,0x2000+at)
        pack_into('<Q',rdata,0x180+8*i,0x2000+at)
        rdata[at+2:at+3+len(name)] = name+b'\0'
    fixture = directory / ("HEAPB.EXE" if second else "HEAPA.EXE")
    fixture.write_bytes(header + code.ljust(1024, b'\0') + rdata + bytearray(512))
    return fixture


def build_disk(directory, kernel, *fixtures):
    disk = directory / "test-disk.img"
    with disk.open("xb") as stream:
        stream.truncate((DATA_START + DATA_LENGTH + 2048) * SECTOR)
    layout = ("label: gpt\nunit: sectors\n\n"
              f"start={ESP_START}, size={ESP_LENGTH}, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B\n"
              f"start={DATA_START}, size={DATA_LENGTH}, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7\n")
    run("sfdisk", disk, text=True, input=layout, stdout=subprocess.PIPE)
    esp = f"{disk}@@{ESP_START * SECTOR}"
    data = f"{disk}@@{DATA_START * SECTOR}"
    run("mformat", "-F", "-T", str(ESP_LENGTH), "-i", esp, "-v", "FLOWBOOT", "::")
    run("mmd", "-i", esp, "::/EFI", "::/EFI/BOOT")
    run("mcopy", "-i", esp, kernel, "::/EFI/BOOT/BOOTX64.EFI")
    run("mformat", "-F", "-T", str(DATA_LENGTH), "-i", data, "-v", "FLOWDATA", "::")
    for fixture in fixtures:
        run("mcopy", "-i", data, fixture, f"::/{fixture.name}")
    return disk


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog=(
        "Example (Ubuntu): --code /usr/share/OVMF/OVMF_CODE_4M.fd "
        "--vars /usr/share/OVMF/OVMF_VARS_4M.fd --out /tmp/flow-heap-result"))
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    parser.add_argument("--firmware", type=Path, help="optional QEMU firmware search directory")
    parser.add_argument("--kernel", type=Path, default=DEFAULT_KERNEL)
    for flag in ("code", "vars", "out"):
        parser.add_argument(f"--{flag}", type=Path, required=True)
    args = parser.parse_args()
    kernel, code, fw_vars = map(regular, (args.kernel, args.code, args.vars))
    if ',' in str(code):
        parser.error("firmware code path must not contain a comma")
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    serial = out / "flow.serial"
    with TemporaryDirectory(prefix="flow-heap-qemu-") as tmp:
        directory = Path(tmp)
        disk = build_disk(directory, kernel, build_fixture(directory), build_fixture(directory, True))
        vars_copy = directory / "vars.fd"
        shutil.copyfile(fw_vars, vars_copy)
        command = [args.qemu]
        if args.firmware is not None:
            command += ["-L", str(args.firmware.resolve())]
        command += [
            "-machine", "q35,accel=tcg", "-m", "768", "-nic", "none",
            "-display", "none", "-vga", "none", "-device", "virtio-gpu-pci",
            "-monitor", "none", "-qmp", "stdio", "-no-reboot",
            "-serial", f"file:{serial}",
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={vars_copy}",
            "-drive", f"if=none,format=raw,snapshot=on,file={disk},id=flow",
            "-device", "nvme,drive=flow,serial=FLOWTEST,bootindex=1",
            "-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0",
        ]
        with (out / "qemu.stderr").open("wb") as stderr:
            with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=stderr) as proc:
                qmp = Qmp(proc)
                try:
                    qmp.message()
                    qmp.call("qmp_capabilities")
                    wait_text(serial, "desktop: System + Files open", 180)
                    qmp.key("meta_l", "r")
                    qmp.text("heapa.exe")
                    wait_text(serial, "desktop: heapa.exe launched in slot ", 25)
                    wait_text(serial, "HEAPA allocation live", 25)
                    qmp.key("meta_l", "r")
                    qmp.text("heapb.exe")
                    wait_text(serial, "heapb.exe exited, code 37 ", 25)
                    wait_text(serial, "heapa.exe exited, code 37 ", 120)
                    evidence = serial.read_text(errors="replace")
                    assert "desktop: heapa.exe launched in slot 1" in evidence
                    assert "desktop: heapb.exe launched in slot 2" in evidence
                    assert evidence.index("heapb.exe exited, code 37 ") < evidence.index("heapa.exe exited, code 37 ")
                    time.sleep(0.75)
                    qmp.shot(out / "result.ppm")
                finally:
                    # Handles startup failure, a guest hang, or a host interrupt.
                    if proc.poll() is None:
                        proc.terminate()
                        try:
                            proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            proc.kill()
                            proc.wait(timeout=5)
    print("QEMU passed HeapSize requested sizes, invalid/freed pointers and handles, last-error preservation, and concurrent-process isolation.")


if __name__ == "__main__":
    main()
