#!/usr/bin/env python3
"""Run the Windows address-wait regression from source in an isolated QEMU VM.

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


def build_fixture(directory):
    object_file = directory / "wait.o"
    code_file = directory / "wait.bin"
    run("as", "--64", "-o", object_file, TESTS / "pe_address_wait_guest.s")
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
    pack_into('<II',header,x+112+8,0x2000,60)
    pack_into('<8sIIIIIIHHI',header,x+240,b'.text',len(code),0x1000,1024,512,0,0,0,0,0x60000020)
    pack_into('<8sIIIIIIHHI',header,x+280,b'.rdata',1024,0x2000,1024,1536,0,0,0,0,0x40000040)
    pack_into('<8sIIIIIIHHI',header,x+320,b'.data',512,0x3000,512,2560,0,0,0,0,0xC0000040)
    rdata = bytearray(1024)
    pack_into('<IIIII',rdata,0,0x2150,0,0,0x2050,0x2180)
    pack_into('<IIIII',rdata,20,0x21d0,0,0,0x2070,0x2200)
    for off,name in ((0x50,b'kernel32.dll'),(0x70,b'api-ms-win-core-synch-l1-2-0.dll')):
        rdata[off:off+len(name)+1]=name+b'\0'
    for idx,(name,lookup,iat,start) in enumerate((
        (b'ExitProcess',0x150,0x180,0x240),
        (b'CreateThread',0x158,0x188,0x260),
        (b'WaitForSingleObject',0x160,0x190,0x280),
        (b'Sleep',0x168,0x198,0x2a0),
        (b'GetLastError',0x170,0x1a0,0x2c0),
        (b'WaitOnAddress',0x1d0,0x200,0x2e0),
        (b'WakeByAddressSingle',0x1d8,0x208,0x300),
        (b'WakeByAddressAll',0x1e0,0x210,0x320),
    )):
        pack_into('<Q',rdata,lookup,0x2000+start)
        pack_into('<Q',rdata,iat,0x2000+start)
        rdata[start+2:start+3+len(name)]=name+b'\0'
    data = bytearray(512)
    pack_into('<I',data,4,1)
    fixture = directory / 'WAITTEST.EXE'
    fixture.write_bytes(header + code.ljust(1024, b'\0') + rdata + data)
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
        "--vars /usr/share/OVMF/OVMF_VARS_4M.fd --out /tmp/flow-wait-result"))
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
    with TemporaryDirectory(prefix="flow-pe-qemu-") as tmp:
        directory = Path(tmp)
        disk = build_disk(directory, kernel, build_fixture(directory))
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
                    wait_text(serial, "desktop: System + Files open", 45)
                    qmp.key("meta_l", "r")
                    qmp.text("waittest.exe")
                    wait_text(serial, "waittest.exe exited, code ", 25)
                    # Let the guest render the exit notice after the serial event.
                    time.sleep(0.75)
                    qmp.shot(out / "result.ppm")
                    wait_text(serial, "waittest.exe exited, code 37 ", 2)
                finally:
                    # Handles startup failure, a guest hang, or a host interrupt.
                    if proc.poll() is None:
                        proc.terminate()
                        try:
                            proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            proc.kill()
                            proc.wait(timeout=5)
    print("QEMU passed address comparison, timeout, pointer/size checks, FIFO wake-one and wake-all.")


if __name__ == "__main__":
    main()
