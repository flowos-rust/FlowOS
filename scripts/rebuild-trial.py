#!/usr/bin/env python3
"""Rebuild a fresh trial disk using an exact known base image and a new kernel.
Only regular files; never updates the base, preserves the entire FLOWDATA volume.
Requires mtools. This is not a physical-disk writer or a substitute for the
missing original sample-app/generator sources.
"""
import argparse
import hashlib
import os
import pathlib
import shutil
import stat
import struct
import subprocess
import tempfile
import uuid
import zlib

BASE_SHA = '9aea9ad7036142dba05dd8c130105b2e4dfa07ab61517ed9c8557b4961438ee9'
ESP_TYPE = uuid.UUID('c12a7328-f81f-11d2-ba4b-00a0c93ec93b').bytes_le
BLOCK = 1024 * 1024

def digest(path, start=0, end=None):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        f.seek(start)
        remaining = (os.fstat(f.fileno()).st_size if end is None else end) - start
        while remaining:
            chunk = f.read(min(BLOCK, remaining))
            if not chunk:
                raise ValueError('short read')
            h.update(chunk)
            remaining -= len(chunk)
    return h.hexdigest()

def regular(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f'not a regular, non-symlink file: {path}')

def esp_bounds(path):
    size = path.stat().st_size
    if size % 512 or size < 65536:
        raise ValueError('invalid disk image size')
    with path.open('rb') as f:
        f.seek(512)
        header = bytearray(f.read(512))
        if header[:8] != b'EFI PART':
            raise ValueError('invalid GPT signature')
        length, expected = struct.unpack_from('<II', header, 12)
        if not 92 <= length <= 512:
            raise ValueError('invalid GPT header length')
        struct.pack_into('<I', header, 16, 0)
        if zlib.crc32(header[:length]) != expected:
            raise ValueError('invalid GPT header checksum')
        first, last = struct.unpack_from('<QQ', header, 40)
        table, count, entry_size, table_crc = struct.unpack_from('<QIII', header, 72)
        if not (table == 2 and 1 <= count <= 128 and entry_size == 128 and 34 <= first <= last < size//512):
            raise ValueError('unsupported GPT geometry')
        f.seek(table * 512)
        entries = f.read(count * entry_size)
        if len(entries) != count * entry_size or zlib.crc32(entries) != table_crc:
            raise ValueError('invalid GPT partition table checksum')
        intervals, esp = [], []
        for off in range(0, len(entries), entry_size):
            p = entries[off:off + entry_size]
            if not any(p[:16]):
                continue
            lo, hi = struct.unpack_from('<QQ', p, 32)
            if not first <= lo <= hi <= last or any(lo <= b and hi >= a for a,b in intervals):
                raise ValueError('invalid or overlapping partition')
            intervals.append((lo,hi))
            if p[:16] == ESP_TYPE:
                esp.append((lo * 512,(hi + 1) * 512))
        if len(esp) != 1 or len(intervals) != 2:
            raise ValueError('expected one ESP and one FLOWDATA partition')
        return esp[0]

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('base', type=pathlib.Path)
    ap.add_argument('kernel', type=pathlib.Path)
    ap.add_argument('output', type=pathlib.Path)
    ap.add_argument('--base-sha256', default=BASE_SHA, help='expected SHA-256 for a deliberately chosen base')
    args = ap.parse_args()
    for p in (args.base,args.kernel):
        regular(p)
    if args.output.exists() or args.output.is_symlink():
        raise SystemExit('Refusing existing output; choose a new file name.')
    if digest(args.base) != args.base_sha256.lower():
        raise SystemExit('Base image SHA-256 mismatch; no output written.')
    start,end = esp_bounds(args.base)
    if args.kernel.stat().st_size < 512 or args.kernel.stat().st_size > end-start:
        raise SystemExit('Invalid kernel size.')
    with args.kernel.open('rb') as f:
        if f.read(2) != b'MZ':
            raise SystemExit('Not a PE/UEFI image.')
    pre,post = digest(args.base,0,start), digest(args.base,end)
    with tempfile.TemporaryDirectory(prefix='.flow-rebuild-',dir=args.output.parent) as td:
        tmp=pathlib.Path(td)/'trial.img'; check=pathlib.Path(td)/'boot.efi'
        shutil.copyfile(args.base,tmp)
        if digest(tmp) != args.base_sha256.lower():
            raise SystemExit('Base changed or copy is incomplete.')
        image_arg=f'{tmp}@@{start}'
        subprocess.run(['mcopy','-i',image_arg,'-o',str(args.kernel),'::/EFI/BOOT/BOOTX64.EFI'],check=True)
        subprocess.run(['mcopy','-i',image_arg,'::/EFI/BOOT/BOOTX64.EFI',str(check)],check=True)
        if digest(check) != digest(args.kernel):
            raise SystemExit('Kernel readback mismatch.')
        if (tmp.stat().st_size != args.base.stat().st_size or esp_bounds(tmp)!=(start,end)
                or digest(tmp,0,start)!=pre or digest(tmp,end)!=post
                or digest(args.base)!=args.base_sha256.lower()):
            raise SystemExit('Non-ESP bytes changed; refusing output.')
        os.link(tmp,args.output) # atomic no-clobber publication
    print('Verified kernel SHA-256:',digest(args.kernel))
    print('Verified all bytes outside the ESP unchanged.')
    print('New trial image SHA-256:',digest(args.output))

if __name__=='__main__':
    main()
