#!/usr/bin/env python3
"""Check actual FAT allocation and logical EOF through a live file handle."""
from struct import pack_into, unpack_from

from pe_address_wait_qemu import DATA_START, SECTOR, run
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'FileStandardInfo: actual allocation, logical EOF, live growth and corrupt chains passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro success
    test %eax,%eax
    jz fail
.endm
.macro err code
    test %eax,%eax
    jnz fail
    api 3
    cmp $\code,%eax
    jne fail
.endm
.macro open path,access=0x80000000,disp=3
    lea \path(%rip),%rcx
    mov $\access,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $\disp,32(%rsp)
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    api 1
    cmp $-1,%rax
    je fail
    mov %rax,%r13
.endm
.macro close
    mov %r13,%rcx
    api 4
    success
.endm
.macro query out=0,sz=24
    mov %r13,%rcx
    mov $1,%edx
    lea \out(%r12),%r8
    mov $\sz,%r9d
    api 2
.endm
.macro sizes alloc,eof
    cmpq $\alloc,(%r12)
    jne fail
    cmpq $\eof,8(%r12)
    jne fail
    cmpq $1,16(%r12)           # one link, not delete-pending, not a directory
    jne fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open slack
    movq $-1,24(%r12)
    query 0,48
    success
    sizes 65536,35             # 64 KiB really allocated; EOF is independently patched
    cmpq $-1,24(%r12)
    jne fail
    movq $-1,(%r12)
    query 0,23
    err 122
    query 500
    err 998
    cmpq $-1,(%r12)
    jne fail
    close
    query
    err 6
    mov $12,%ebp
    open newborn,0xc0000000,1
    query
    success
    sizes 0,0
    mov %r13,%rcx
    lea data(%rip),%rdx
    mov $4,%r8d
    lea 32(%r12),%r9
    movq $0,32(%rsp)
    api 5
    success
    cmpl $4,32(%r12)
    jne fail
    query
    success
    mov (%r12),%rax
    test %rax,%rax
    je fail
    test $511,%rax
    jne fail
    cmpq $4,8(%r12)
    jne fail
    cmpq $1,16(%r12)
    jne fail
    close
    mov $13,%ebp
    open looped
    movq $-1,(%r12)
    query
    err 1392
    cmpq $-1,(%r12)
    jne fail
    close
    open too_short
    query
    err 1392
    cmpq $-1,(%r12)
    jne fail
    close
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
slack: .asciz "SLACK.BIN"
newborn: .asciz "GROW.BIN"
looped: .asciz "LOOP.BIN"
too_short: .asciz "SHORT.BIN"
data: .ascii "LIVE"
receipt: .ascii "FileStandardInfo: actual allocation, logical EOF, live growth and corrupt chains passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'FATSTD', ASM, (
        b'ExitProcess', b'CreateFileA', b'GetFileInformationByHandleEx',
        b'GetLastError', b'CloseHandle', b'WriteFile'), text_size=1536)


def prepare(folder, disk):
    start = DATA_START * SECTOR
    for name, size in [('SLACK.BIN', 65536), ('LOOP.BIN', 4), ('SHORT.BIN', 4)]:
        path = folder / name
        path.write_bytes(b'z' * size)
        run('mcopy', '-i', f'{disk}@@{start}', path, '::/')
    with disk.open('r+b') as stream:
        stream.seek(start)
        bpb = stream.read(SECTOR)
        assert unpack_from('<H', bpb, 11)[0] == SECTOR
        spc, reserved, fats = unpack_from('<BHB', bpb, 13)
        fat_size, root = unpack_from('<I4xI', bpb, 36)
        assert (65536 % (spc * SECTOR)) == 0
        root_offset = start + (reserved + fats * fat_size + (root - 2) * spc) * SECTOR
        stream.seek(root_offset)
        entries = bytearray(stream.read(spc * SECTOR))
        seen = set()
        for i in range(0, len(entries), 32):
            name = bytes(entries[i:i + 11])
            if name == b'SLACK   BIN':
                pack_into('<I', entries, i + 28, 35)
            elif name == b'LOOP    BIN':
                cluster = (unpack_from('<H', entries, i + 20)[0] << 16
                           | unpack_from('<H', entries, i + 26)[0])
                assert cluster >= 2
                for copy in range(fats):
                    stream.seek(start + (reserved + copy * fat_size) * SECTOR + cluster * 4)
                    stream.write(cluster.to_bytes(4, 'little'))
            elif name == b'SHORT   BIN':
                pack_into('<I', entries, i + 28, 2 * spc * SECTOR)
            else:
                continue
            seen.add(name)
        assert len(seen) == 3
        stream.seek(root_offset)
        stream.write(entries)


if __name__ == '__main__':
    run_fixture(fixture, 'fatstd.exe', RECEIPT, __doc__, prepare_disk=prepare)
