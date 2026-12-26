#!/usr/bin/env python3
"""Check Win32 disk space against Flow's FAT and classify file handles.

Build the kernel with cargo build --locked --release --manifest-path
kernel/Cargo.toml. Requires QEMU/OVMF, GNU binutils, sfdisk and mtools.
The guest uses a disposable FAT32 image, no user files, and no network.
"""
import argparse
from pathlib import Path
import shutil
from struct import pack_into, unpack_from
import subprocess
from tempfile import TemporaryDirectory
import time

from pe_address_wait_qemu import DEFAULT_KERNEL, DATA_START, SECTOR, build_disk, run
from usb_fat_qemu import Qmp, regular, wait_text

SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
_start:
    sub $72,%rsp
    movabs $0x500000003000,%r12
    lea root(%rip),%rcx
    lea 0(%r12),%rdx
    lea 4(%r12),%r8
    lea 8(%r12),%r9
    lea 12(%r12),%rax
    mov %rax,32(%rsp)
    extcall 0x2188                   # GetDiskFreeSpaceW
    test %eax,%eax
    jz geometry_fail
    cmpl $SPC,0(%r12)
    jne geometry_fail
    cmpl $512,4(%r12)
    jne geometry_fail
    cmpl $FREE,8(%r12)
    jne geometry_fail
    cmpl $TOTAL,12(%r12)
    jne geometry_fail
    lea folder(%rip),%rcx
    lea 16(%r12),%rdx
    lea 24(%r12),%r8
    lea 32(%r12),%r9
    extcall 0x2190                   # GetDiskFreeSpaceExW
    test %eax,%eax
    jz bytes_fail
    movabs $(FREE*SPC*512),%rax
    cmp %rax,16(%r12)
    jne bytes_fail
    cmp %rax,32(%r12)
    jne bytes_fail
    movabs $(TOTAL*SPC*512),%rax
    cmp %rax,24(%r12)
    jne bytes_fail
    xor %ecx,%ecx                    # current volume, optional outputs
    xor %edx,%edx
    xor %r8d,%r8d
    lea 40(%r12),%r9
    extcall 0x2190
    test %eax,%eax
    jz bytes_fail
    movabs $(FREE*SPC*512),%rax
    cmp %rax,40(%r12)
    jne bytes_fail
    lea missing(%rip),%rcx
    lea 48(%r12),%rdx
    xor %r8d,%r8d
    xor %r9d,%r9d
    extcall 0x2190
    test %eax,%eax
    jnz args_fail
    extcall 0x2198                   # GetLastError
    cmp $3,%eax
    jne args_fail
    cmpq $0,48(%r12)
    jne args_fail
    lea root(%rip),%rcx
    lea 48(%r12),%rdx
    xor %r8d,%r8d                    # missing required output
    lea 56(%r12),%r9
    lea 60(%r12),%rax
    mov %rax,32(%rsp)
    extcall 0x2188
    test %eax,%eax
    jnz args_fail
    extcall 0x2198
    cmp $87,%eax
    jne args_fail
    cmpq $0,48(%r12)
    jne args_fail
    mov $-11,%ecx
    extcall 0x21a0                   # GetStdHandle (stdout)
    mov %rax,%r13
    mov %rax,%rcx
    extcall 0x21b0                   # GetFileType
    cmp $2,%eax                      # FILE_TYPE_CHAR
    jne type_fail
    mov $-12,%ecx
    extcall 0x21a0                   # GetStdHandle (stderr)
    mov %rax,%rcx
    extcall 0x21b0                   # GetFileType
    cmp $2,%eax
    jne type_fail
    lea filename(%rip),%rcx
    mov $0x80000000,%edx             # GENERIC_READ
    mov $1,%r8d                      # FILE_SHARE_READ
    xor %r9d,%r9d
    movq $3,32(%rsp)                 # OPEN_EXISTING
    movq $0x80,40(%rsp)              # FILE_ATTRIBUTE_NORMAL
    movq $0,48(%rsp)
    extcall 0x21b8                   # CreateFileA
    cmp $-1,%rax
    je type_fail
    mov %rax,%r14
    mov %rax,%rcx
    extcall 0x21b0                   # GetFileType
    cmp $1,%eax                      # FILE_TYPE_DISK
    jne type_fail
    mov %r14,%rcx
    extcall 0x21c0                   # CloseHandle
    test %eax,%eax
    jz type_fail
    mov %r14,%rcx
    extcall 0x21b0                   # closed handle cannot still be disk
    test %eax,%eax
    jnz type_fail
    extcall 0x2198                   # GetLastError
    cmp $6,%eax                      # ERROR_INVALID_HANDLE
    jne type_fail
    xor %ecx,%ecx                   # NULL handle also fails
    extcall 0x21b0
    test %eax,%eax
    jnz type_fail
    extcall 0x2198
    cmp $6,%eax
    jne type_fail
    mov %r13,%rcx
    lea success(%rip),%rdx
    mov $success_end-success,%r8d
    lea 64(%r12),%r9
    movq $0,32(%rsp)
    extcall 0x21a8                   # WriteConsoleA
    test %eax,%eax
    jz args_fail
    mov $37,%ecx
    jmp exit
geometry_fail:
    mov $11,%ecx
    jmp exit
bytes_fail:
    mov $12,%ecx
    jmp exit
args_fail:
    mov $13,%ecx
    jmp exit
type_fail:
    mov $14,%ecx
exit:
    extcall 0x2180                   # ExitProcess
root:    .short 67,58,92,0
folder:  .short 67,58,92,84,69,83,84,68,73,82,92,0
missing: .short 67,58,92,77,73,83,83,73,78,71,0
filename: .asciz "SPACETST.EXE"
success: .ascii "Win32 disk space: geometry, byte totals and errors verified\nWin32 file type: console, live disk and closed handles verified\n"
success_end:
'''


def build_kernel32_fixture(folder, name, source, imports, definitions=(), *, ntdll=(), text_size=1024):
    """Build a source-only x64 PE with Kernel32 and optional NT DLL imports."""
    asm, obj, binfile = [folder / (name + suffix) for suffix in ('.s', '.o', '.bin')]
    asm.write_text(source)
    defs = [part for value in definitions for part in ('--defsym', value)]
    run('as', '--64', *defs, '-o', obj, asm)
    run('objcopy', '-O', 'binary', '-j', '.text', obj, binfile)
    code = binfile.read_bytes()
    # Each IMAGE_IMPORT_BY_NAME has a 2-byte hint, a NUL, and word alignment.
    name_bytes = sum((len(symbol) + 4) & ~1 for symbol in (*imports, *ntdll))
    if (text_size not in (1024, 1536, 2560) or len(code) > text_size or len(imports) > 12 or len(ntdll) > 10
            or len(imports) + len(ntdll) > 14 or name_bytes > 1024 - 0x240):
        raise ValueError('fixture does not fit its bounded sections')
    header = bytearray(512)
    header[:2] = b'MZ'
    pack_into('<I', header, 60, 0x40)
    header[0x40:0x44] = b'PE\0\0'
    pack_into('<HHIIIHH', header, 0x44, 0x8664, 3, 0, 0, 0, 240, 0x22)
    x = 0x58
    pack_into('<H', header, x, 0x20b)
    pack_into('<II', header, x+16, 0x1000, 0x1000)
    pack_into('<QII', header, x+24, 0x500000000000, 4096, 512)
    pack_into('<II', header, x+56, 0x4000, 512)
    pack_into('<H', header, x+68, 3)
    pack_into('<QQQQII', header, x+72, 1024*1024, 4096, 1024*1024, 4096, 0, 16)
    pack_into('<II', header, x+112+8, 0x2000, 60 if ntdll else 40)
    for i, (section_name, size, raw, characteristics) in enumerate([
        (b'.text', text_size, 512, 0x60000020),
        (b'.rdata', 1024, 512 + text_size, 0x40000040),
        (b'.data', 512, 1536 + text_size, 0xC0000040),
    ]):
        pack_into('<8sIIIIIIHHI', header, x+240+40*i, section_name, size, 0x1000*(i+1),
                  size, raw, 0, 0, 0, 0, characteristics)
    rdata = bytearray(1024)
    pack_into('<IIIII', rdata, 0, 0x2100, 0, 0, 0x2050, 0x2180)
    rdata[0x50:0x5d] = b'kernel32.dll\0'
    if ntdll:
        pack_into('<IIIII', rdata, 20, 0x2080, 0, 0, 0x2060, 0x21e8)
        rdata[0x60:0x6a] = b'NtDll.DlL\0'  # Case-insensitive library name.
    at = 0x240
    for symbols, lookup, iat in [(imports, 0x100, 0x180), (ntdll, 0x80, 0x1e8)]:
        for i, symbol in enumerate(symbols):
            for table in (lookup, iat):
                pack_into('<Q', rdata, table+8*i, 0x2000+at)
            rdata[at+2:at+3+len(symbol)] = symbol+b'\0'
            at += (len(symbol) + 4) & ~1
    path = folder / (name + '.EXE')
    path.write_bytes(header + code.ljust(text_size, b'\0') + rdata + bytes(512))
    return path


def fixture(folder, spc=0, free=0, total=0):
    return build_kernel32_fixture(folder, 'SPACETST', SRC,
        (b'ExitProcess', b'GetDiskFreeSpaceW', b'GetDiskFreeSpaceExW',
         b'GetLastError', b'GetStdHandle', b'WriteConsoleA',
         b'GetFileType', b'CreateFileA', b'CloseHandle'),
        (f'SPC={spc}', f'FREE={free}', f'TOTAL={total}'))


def fat_geometry(disk):
    # Read the fixture independently; don't use the FSInfo free count.
    start = DATA_START * SECTOR
    with disk.open('rb') as f:
        f.seek(start)
        bpb = f.read(SECTOR)
        assert unpack_from('<H', bpb, 11)[0] == SECTOR
        spc, reserved, fats = unpack_from('<BHB', bpb, 13)
        sectors, fat_length = unpack_from('<II', bpb, 32)
        total = (sectors - reserved - fats * fat_length) // spc
        f.seek(start + reserved * SECTOR)
        fat = f.read(fat_length * SECTOR)
    free = sum(unpack_from('<I', fat, 4*i)[0] & 0xfffffff == 0 for i in range(2, total+2))
    assert 0 < free < total
    return spc, free, total


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--kernel', type=Path, default=DEFAULT_KERNEL)
    cli.add_argument('--firmware', type=Path)
    for name in ('code', 'vars', 'out'):
        cli.add_argument('--'+name, type=Path, required=True)
    args = cli.parse_args()
    kernel, code, fw_vars = map(regular, (args.kernel, args.code, args.vars))
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    log = out / 'flow.serial'
    with TemporaryDirectory(prefix='flow-disk-space-') as tmp:
        tmp = Path(tmp)
        disk = build_disk(tmp, kernel, fixture(tmp))
        data = f'{disk}@@{DATA_START * SECTOR}'
        run('mmd', '-i', data, '::/TESTDIR')
        stats = fat_geometry(disk)
        run('mcopy', '-o', '-i', data, fixture(tmp, *stats), '::/SPACETST.EXE')
        assert fat_geometry(disk) == stats
        (out / 'expected.txt').write_text(f'Sectors per cluster, free clusters, total clusters: {stats}\n')
        vars_copy = tmp / 'vars.fd'
        shutil.copyfile(fw_vars, vars_copy)
        command = ['qemu-system-x86_64']
        if args.firmware:
            command += ['-L', str(args.firmware)]
        command += ['-machine', 'q35,accel=tcg', '-m', '768', '-nic', 'none',
                    '-display', 'none', '-vga', 'none', '-device', 'virtio-gpu-pci', '-monitor', 'none',
                    '-qmp', 'stdio', '-no-reboot', '-serial', f'file:{log}',
                    '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
                    '-drive', f'if=pflash,format=raw,file={vars_copy}',
                    '-drive', f'if=none,format=raw,snapshot=on,file={disk},id=flow',
                    '-device', 'nvme,drive=flow,serial=FLOWSPACE,bootindex=1']
        with (out / 'qemu.stderr').open('wb') as stderr, subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr
        ) as proc:
            q = Qmp(proc)
            try:
                q.message()
                q.call('qmp_capabilities')
                wait_text(log, 'desktop: System + Files open', 60)
                time.sleep(2)
                q.key('meta_l', 'r')
                q.text('spacetst.exe')
                wait_text(log, 'Win32 disk space: geometry, byte totals and errors verified', 25)
                wait_text(log, 'Win32 file type: console, live disk and closed handles verified', 10)
                wait_text(log, 'spacetst.exe exited, code 37 ', 15)
                time.sleep(5)
                q.shot(out / 'result.ppm')
            finally:
                if proc.poll() is None:
                    proc.terminate()
                proc.wait(timeout=5)
    print(f'Checked Win32 disk space against FAT32: sectors/cluster={stats[0]}, free={stats[1]}, total={stats[2]}')


if __name__ == '__main__':
    main()
