#!/usr/bin/env python3
"""Build a blank-disk-only UEFI installer USB image for a verified Flow image.
This generates new regular files only. It does not access real block devices.
"""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import stat
import subprocess
import tempfile
import zlib

HERE=Path(__file__).resolve().parent

def checksums(path):
    sha=hashlib.sha256(); crc=0
    with path.open('rb') as f:
        for block in iter(lambda:f.read(1024*1024),b''):
            sha.update(block);crc=zlib.crc32(block,crc)
    return sha.hexdigest(),crc

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('image',type=Path)
    p.add_argument('output',type=Path)
    p.add_argument('--sha256',required=True,help='expected SHA-256 of the approved input image')
    p.add_argument('--include',type=Path,default=Path('/usr/include'))
    p.add_argument('--lib',type=Path,default=Path('/usr/lib'))
    a=p.parse_args()
    if not stat.S_ISREG(a.image.lstat().st_mode):
        raise SystemExit('Input must be a regular file, not symlink/device.')
    if a.output.exists() or a.output.is_symlink():
        raise SystemExit('Output already exists; refusing to overwrite.')
    if a.image.stat().st_size!=203423744:
        raise SystemExit('Only the verified current Flow trial disk geometry is supported.')
    # Verify partition layout/CRC with the standard rebuilt-image checker.
    check=runpy.run_path(str(HERE.parent.parent/'scripts/rebuild-trial.py'))
    check['esp_bounds'](a.image)
    sha,crc=checksums(a.image)
    if sha!=a.sha256.lower():
        raise SystemExit('Input SHA-256 mismatch.')
    inc=a.include.resolve(); lib=a.lib.resolve()
    with tempfile.TemporaryDirectory(dir=a.output.parent,prefix='.flow-installer-') as t:
        td=Path(t); source=td/'FLOW-OS.IMG';shutil.copyfile(a.image,source)
        if checksums(source)!=(sha,crc):
            raise SystemExit('Input changed during copy.')
        def run(*args): subprocess.run(args,cwd=td,check=True)
        run('gcc',f'-I{inc}/efi',f'-I{inc}/efi/x86_64','-fpic','-fshort-wchar','-mno-red-zone','-fno-stack-protector','-fno-strict-aliasing','-ffreestanding','-DGNU_EFI_USE_MS_ABI',f'-DIMAGE_BYTES={source.stat().st_size}ULL',f'-DIMAGE_CRC=0x{crc:08x}U','-O2','-Wall','-Wextra','-c',str(HERE/'installer.c'),'-o','installer.o')
        run('ld','-nostdlib','-znocombreloc','-T',str(lib/'elf_x86_64_efi.lds'),'-shared','-Bsymbolic',str(lib/'crt0-efi-x86_64.o'),'installer.o',f'-L{lib}','-lefi','-lgnuefi','-o','installer.so')
        run('objcopy',*[x for section in ('.text','.sdata','.data','.rodata','.dynamic','.dynsym','.dynstr','.rel','.rela','.rela.plt','.reloc') for x in ('-j',section)],'--target=efi-app-x86_64','installer.so','BOOTX64.EFI')
        with (td/'esp.fat').open('wb') as f:f.truncate(256*1024*1024)
        run('mkfs.fat','-F','32','-n','FLOWINSTALL','esp.fat')
        run('mmd','-i','esp.fat','::/EFI','::/EFI/BOOT')
        run('mcopy','-i','esp.fat','BOOTX64.EFI','::/EFI/BOOT/BOOTX64.EFI')
        run('mcopy','-i','esp.fat','FLOW-OS.IMG','::/FLOW-OS.IMG')
        run('mcopy','-i','esp.fat','::/FLOW-OS.IMG','readback.img')
        if checksums(td/'readback.img')!=(sha,crc):raise SystemExit('Media readback mismatch.')
        run('python3',str(HERE/'make_media.py'))
        os.link(td/'FlowOS-Installer-USB.img',a.output)
    print('Pinned source SHA-256:',sha)
    print('Embedded source CRC32:',f'{crc:08x}')
    print('New installer SHA-256:',checksums(a.output)[0])

if __name__=='__main__':main()
