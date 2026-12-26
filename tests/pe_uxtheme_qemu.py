#!/usr/bin/env python3
"""Real Win64 UxTheme guest regression in a fresh disposable offline QEMU."""
import argparse
from pathlib import Path
import shutil
from struct import pack_into
import subprocess
import time
from tempfile import TemporaryDirectory

from pe_address_wait_qemu import build_disk, DEFAULT_KERNEL, run
from usb_fat_qemu import Qmp, regular, wait_text

RECEIPT = "UxTheme: static/dynamic, window geometry, lifetime, bounds passed"
ASM = Path(__file__).with_name("pe_uxtheme_guest.s")


def fixture(folder):
    obj = folder / "theme.o"
    raw = folder / "theme.bin"
    run("as", "--64", "-o", obj, ASM)
    run("objcopy", "-O", "binary", "-j", ".text", obj, raw)
    body = raw.read_bytes()
    assert len(body) <= 8192, len(body)
    header = bytearray(512)
    header[:2] = b"MZ"
    pack_into("<I", header, 60, 0x40)
    header[0x40:0x44] = b"PE\0\0"
    pack_into("<HHIIIHH", header, 0x44, 0x8664, 3, 0, 0, 0, 240, 0x22)
    opt = 0x58
    pack_into("<H", header, opt, 0x20b)
    pack_into("<II", header, opt+16, 0x1000, 0x1000)
    pack_into("<QII", header, opt+24, 0x500000000000, 4096, 512)
    pack_into("<II", header, opt+56, 0x5000, 512)
    pack_into("<H", header, opt+68, 3)
    pack_into("<QQQQII", header, opt+72, 1024*1024, 4096, 1024*1024, 4096, 0, 16)
    pack_into("<II", header, opt+120, 0x3000, 80)
    for i, (name, declared, size, offset, flags) in enumerate([
        (b".text", len(body), 8192, 512, 0x60000020),
        (b".rdata", 2048, 2048, 8704, 0x40000040),
        (b".data", 512, 512, 10752, 0xc0000040),
    ]):
        pack_into("<8sIIIIIIHHI", header, opt+240+40*i, name, declared,
                  (0x1000,0x3000,0x4000)[i], size, offset, 0, 0, 0, 0, flags)
    rdata = bytearray(2048)
    dlls = [
        (b"kernel32.dll", 0x80, 0x100, 0x180,
         (b"ExitProcess", b"GetStdHandle", b"WriteConsoleA", b"GetModuleHandleA",
          b"GetProcAddress", b"SetLastError", b"GetLastError", b"LoadLibraryA", b"FreeLibrary")),
        (b"UxThEmE.DlL", 0x90, 0x1d0, 0x200,
         (b"OpenThemeDataForDpi", b"CloseThemeData", b"HitTestThemeBackground", b"OpenThemeData")),
        (b"user32.dll", 0xa0, 0x270, 0x240,
         (b"RegisterClassA", b"CreateWindowExA", b"DestroyWindow")),
    ]
    counter = 0
    for i, (dll, name, lookup, iat, symbols) in enumerate(dlls):
        pack_into("<IIIII", rdata, i*20, 0x3000+lookup, 0, 0, 0x3000+name, 0x3000+iat)
        rdata[name:name+len(dll)+1] = dll+b"\0"
        for j, symbol in enumerate(symbols):
            at = 0x300 + 0x30*counter
            for table in (lookup, iat):
                pack_into("<Q", rdata, table+8*j, 0x3000+at)
            rdata[at+2:at+3+len(symbol)] = symbol+b"\0"
            counter += 1
    exe = folder / "THEMETEST.EXE"
    exe.write_bytes(header + body.ljust(8192,b"\0") + rdata + bytes(512))
    return exe


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path, default=DEFAULT_KERNEL)
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    parser.add_argument("--firmware", type=Path)
    for arg in ("code", "vars", "out"):
        parser.add_argument("--"+arg, type=Path, required=True)
    args = parser.parse_args()
    kernel, code, vars_ = map(regular, (args.kernel,args.code,args.vars))
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    serial = out/"flow.serial"
    with TemporaryDirectory(prefix="flow-theme-") as tmp:
        dir_ = Path(tmp)
        disk = build_disk(dir_,kernel,fixture(dir_))
        fw = dir_/"vars.fd"
        shutil.copyfile(vars_, fw)
        command = [args.qemu]
        if args.firmware:
            command += ["-L",str(args.firmware)]
        command += [
            "-machine","q35,accel=tcg","-m","768","-nic","none",
            "-display","none","-vga","none","-device","virtio-gpu-pci",
            "-monitor","none","-qmp","stdio","-serial",f"file:{serial}",
            "-no-reboot",
            "-drive",f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive",f"if=pflash,format=raw,file={fw}",
            "-drive",f"if=none,format=raw,snapshot=on,file={disk},id=flow",
            "-device","nvme,drive=flow,serial=FLOWTHEME,bootindex=1",
        ]
        with (out/"qemu.stderr").open("wb") as stderr, subprocess.Popen(
                command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=stderr) as proc:
            qmp = Qmp(proc)
            try:
                qmp.message()
                qmp.call("qmp_capabilities")
                wait_text(serial,"desktop: System + Files open",180)
                time.sleep(2)
                qmp.key("meta_l","r")
                qmp.text("themetest.exe")
                wait_text(serial,"themetest.exe exited, code ",120)
                time.sleep(4)
                qmp.shot(out/"result.ppm")
                wait_text(serial,"themetest.exe exited, code 37 ",2)
                wait_text(serial,RECEIPT,2)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=5)
    print(RECEIPT)


if __name__ == "__main__":
    main()
