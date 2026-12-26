#!/usr/bin/env python3
"""Test a SHA-pinned installer on newly created regular virtual disk files.

No physical disks, no networking, no modification of supplied media. Verify
both GPT copies, the protective MBR, exact source partition contents, boot on
a different virtual controller without installation media, and rejection of a
nonblank disk. Outputs are serial logs, screenshots and a JSON receipt.
"""
import argparse
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import time
import zlib

from usb_fat_qemu import Qmp, digest, regular, wait_text

SECTOR = 512
TARGET_SIZE = 512 * 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def get(f, lba, sectors=1):
    f.seek(lba * SECTOR)
    result = f.read(sectors * SECTOR)
    require(len(result) == sectors * SECTOR, "short GPT read")
    return result


def gpt(f, lba, last):
    h = bytearray(get(f, lba))
    require(h[:8] == b"EFI PART", "bad GPT signature")
    size, crc = struct.unpack_from("<II", h, 12)
    require(92 <= size <= SECTOR, "bad GPT header size")
    struct.pack_into("<I", h, 16, 0)
    require(zlib.crc32(h[:size]) == crc, "bad GPT header CRC")
    self_lba, other, first, end = struct.unpack_from("<QQQQ", h, 24)
    table, count, entry_size, table_crc = struct.unpack_from("<QIII", h, 72)
    require(self_lba == lba and other == (last if lba == 1 else 1), "wrong GPT LBA")
    require(2 <= first <= end < last, "invalid GPT usable range")
    require(count == 128 and entry_size == 128, "unexpected GPT table geometry")
    sectors = (count * entry_size + SECTOR - 1) // SECTOR
    require(table >= 2 and table + sectors <= last, "invalid GPT table bounds")
    require((table + sectors <= first if lba == 1 else table > end), "GPT table overlaps usable range")
    entries = get(f, table, sectors)[:count * entry_size]
    require(zlib.crc32(entries) == table_crc, "bad GPT table CRC")
    return first, end, entries


def verify(source, target):
    import hashlib
    src_last = source.stat().st_size // SECTOR - 1
    last = target.stat().st_size // SECTOR - 1
    with source.open("rb") as src, target.open("rb") as dst:
        mbr = get(dst, 0)
        require(mbr[510:512] == b"\x55\xaa", "invalid protective MBR signature")
        require(mbr[450] == 0xEE and struct.unpack_from("<II", mbr, 454) == (1, min(last, 0xFFFFFFFF)), "invalid protective MBR entry")
        require(not any(mbr[462:510]), "unexpected hybrid MBR entries")
        sp = gpt(src, 1, src_last)
        sb = gpt(src, src_last, src_last)
        dp = gpt(dst, 1, last)
        db = gpt(dst, last, last)
        require(sp == sb and dp == db, "GPT primary/backup disagree")
        require(sp[2] == dp[2], "installed GPT entries differ")
        partitions = []
        intervals = []
        for offset in range(0, len(dp[2]), 128):
            e = dp[2][offset:offset+128]
            if not any(e[:16]):
                continue
            begin, end = struct.unpack_from("<QQ", e, 32)
            require(dp[0] <= begin <= end <= min(dp[1], sp[1]), "partition out of bounds")
            require(all(end < a or begin > b for a, b in intervals), "overlapping partitions")
            intervals.append((begin, end))
            name = e[56:128].decode("utf-16le").rstrip("\0")
            src.seek(begin * SECTOR)
            dst.seek(begin * SECTOR)
            left = (end - begin + 1) * SECTOR
            hash1, hash2 = hashlib.sha256(), hashlib.sha256()
            while left:
                n = min(left, 1024 * 1024)
                a, b = src.read(n), dst.read(n)
                require(len(a) == len(b) == n and a == b, "partition content differs")
                hash1.update(a)
                hash2.update(b)
                left -= n
            partitions.append({"name": name, "start_lba": begin, "end_lba": end, "sha256": hash1.hexdigest(), "identical": hash1.digest() == hash2.digest()})
        require(len(partitions) == 2, "expected exactly two partitions")
        return partitions


def guest(args, directory, out, mode, target, installer):
    varfile = directory / (mode + ".fd")
    shutil.copyfile(regular(args.vars), varfile)
    serial = out / (mode + ".serial")
    command = [args.qemu, "-machine", "q35,accel=tcg", "-m", "768", "-display", "none",
               "-vga", "std", "-nic", "none", "-no-reboot", "-monitor", "none", "-qmp", "stdio",
               "-serial", "file:" + str(serial), "-drive", "if=pflash,format=raw,readonly=on,file=" + str(regular(args.code)),
               "-drive", "if=pflash,format=raw,file=" + str(varfile),
               "-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0",
               "-device", "usb-mouse,bus=xhci.0"]
    require(all("," not in str(x) for x in (target, installer, regular(args.code), varfile)), "path contains comma")
    if mode == "boot":
        command += ["-device", "ahci,id=flowahci",
                    "-drive", f"if=none,format=raw,file={target},id=target,snapshot=on",
                    "-device", "ide-hd,drive=target,bus=flowahci.0,bootindex=1"]
    else:
        command += ["-drive", f"if=none,format=raw,file={target},id=target",
                    "-device", "nvme,drive=target,serial=FLOWTEST,bootindex=2",
                    "-drive", f"if=none,format=raw,file={installer},id=installusb,snapshot=on",
                    "-device", "usb-storage,drive=installusb,bus=xhci.0,bootindex=1"]
    with (out / (mode + ".errors")).open("wb") as err, subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err) as proc:
        qmp = Qmp(proc)
        try:
            qmp.message()
            qmp.call("qmp_capabilities")
            if mode == "boot":
                wait_text(serial, "desktop: System + Files open", args.timeout)
                time.sleep(3)
            else:
                wait_text(serial, "Select a dedicated blank test disk", args.timeout)
                time.sleep(1)
                qmp.shot(out / (mode + "-choice.ppm"))
                qmp.key("1")
                time.sleep(.4)
                for c in "install":
                    qmp.key("shift", c)
                qmp.key("ret")
                expected = ("INSTALLATION VERIFIED" if mode == "install" else
                            "Disk contains existing data. REFUSED. Nothing written.")
                wait_text(serial, expected, args.timeout)
                time.sleep(2)
            qmp.shot(out / (mode + ".ppm"))
            qmp.call("quit")
            proc.wait(timeout=15)
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--qemu", default="qemu-system-x86_64")
    for flag in ("code", "vars", "trial", "installer", "out"):
        p.add_argument("--" + flag, required=True, type=Path)
    p.add_argument("--trial-sha256", required=True)
    p.add_argument("--installer-sha256", required=True)
    p.add_argument("--timeout", type=int, default=180)
    a = p.parse_args()
    source, installer = regular(a.trial), regular(a.installer)
    require(source != installer, "source and installer must be distinct")
    require(digest(source) == a.trial_sha256 and digest(installer) == a.installer_sha256, "input SHA mismatch")
    a.out.mkdir(parents=True, exist_ok=False)
    out = a.out.resolve()
    with tempfile.TemporaryDirectory(prefix="installer-qa-", dir=out) as tmp:
        directory = Path(tmp)
        target = directory / "blank.img"
        with target.open("xb") as f:
            f.truncate(TARGET_SIZE)
        guest(a, directory, out, "install", target, installer)
        partitions = verify(source, target)
        before_boot = digest(target)
        guest(a, directory, out, "boot", target, installer)
        require(before_boot == digest(target), "boot snapshot changed the original disk")
        protected = directory / "nonblank.img"
        with protected.open("xb") as f:
            f.truncate(TARGET_SIZE)
            f.seek(19 * 1024 * 1024)
            f.write(b"FLOW VIRTUAL TEST: DO NOT OVERWRITE")
        before = digest(protected)
        guest(a, directory, out, "reject", protected, installer)
        require(before == digest(protected), "nonblank disk changed")
    require(digest(source) == a.trial_sha256 and digest(installer) == a.installer_sha256, "supplied media changed")
    receipt = {"virtual_only": True, "trial_sha256": a.trial_sha256, "installer_sha256": a.installer_sha256,
               "primary_gpt_valid": True, "backup_gpt_valid": True, "protective_mbr_valid": True,
               "partitions": partitions, "installed_disk_sha256": before_boot,
               "sata_boot_without_installer": True, "nonblank_refused_unchanged": True}
    (out / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n")
    print(json.dumps(receipt, indent=2))


if __name__ == "__main__":
    main()
