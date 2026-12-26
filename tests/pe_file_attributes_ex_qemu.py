#!/usr/bin/env python3
"""Read file attributes and three independent timestamps from a FAT fixture."""
from datetime import datetime
from struct import pack_into, unpack_from

from pe_address_wait_qemu import DATA_START, SECTOR, run
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 extended FAT attributes: sizes, three real times and guards passed'
CREATED = datetime(2024, 2, 29, 7, 15, 9, 230000)
ACCESSED = datetime(2024, 3, 2)
MODIFIED = datetime(2025, 1, 22, 18, 43, 52)
PAYLOAD = b'FAT data belongs to this file only.'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro attr idx,name,level=0,output=0
    lea \name(%rip),%rcx
    mov $\level,%edx
    lea \output(%r12),%r8
    api \idx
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
.macro time at,value
    movabs $\value,%rax
    cmp %rax,\at(%r12)
    jne fail
.endm
.macro data attrs
    cmpl $\attrs,(%r12)
    jne fail
    time 4,CREATED
    time 12,ACCESSED
    time 20,MODIFIED
    cmpl $0,28(%r12)
    jne fail
    cmpl $SIZE,32(%r12)
    jne fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    movq $-1,36(%r12)
    attr 1,wide
    success
    data 0x22
    cmpq $-1,36(%r12)        # the API wrote precisely 36 bytes
    jne fail
    attr 2,short
    success
    data 0x22
    attr 1,verbatim
    success
    data 0x22
    lea wide(%rip),%rcx
    mov $4,%edx
    api 4                    # change the real entry, then query again
    success
    attr 1,wide
    success
    data 4
    mov $12,%ebp
    attr 1,folder
    success
    cmpl $16,(%r12)
    jne fail
    cmpq $0,28(%r12)
    jne fail
    attr 1,root
    success
    cmpl $16,(%r12)
    jne fail
    cmpq $0,4(%r12)
    jne fail
    cmpq $0,12(%r12)
    jne fail
    cmpq $0,20(%r12)
    jne fail
    attr 1,bad_dates
    success
    cmpq $0,4(%r12)
    jne fail
    cmpq $0,12(%r12)
    jne fail
    cmpq $0,20(%r12)
    jne fail
    mov $13,%ebp
    movq $-1,(%r12)
    attr 1,wide,1
    err 87
    attr 1,wide,0,490
    err 998
    attr 1,absent
    err 2
    attr 1,no_parent
    err 3
    attr 1,unc
    err 50
    attr 1,malformed
    err 1113
    cmpq $-1,(%r12)
    jne fail
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
wide: .short 'D','a','t','e','d',' ','M','e','t','a','d','a','t','a','.','t','x','t',0
verbatim: .short 92,92,'?',92,'C',':',92,'D','a','t','e','d',' ','M','e','t','a','d','a','t','a','.','t','x','t',0
short: .asciz "DATEDM~1.TXT"
folder: .short 'M','E','T','A','D','I','R',0
root: .short 'C',':',92,0
bad_dates: .short 'B','A','D','D','A','T','E','.','B','I','N',0
absent: .short 'M','I','S','S','I','N','G',0
no_parent: .short 'N','O','D','I','R',92,'F','I','L','E',0
unc: .short 92,92,'x',92,'y',0
malformed: .short 0xd800,0
receipt: .ascii "Win32 extended FAT attributes: sizes, three real times and guards passed"
receipt_end:
'''


def ticks(t):
    d = t - datetime(1601, 1, 1)
    return (d.days * 86400 + d.seconds) * 10_000_000 + d.microseconds * 10


def dos_date(t):
    return ((t.year - 1980) << 9) | (t.month << 5) | t.day


def dos_time(t):
    return (t.hour << 11) | (t.minute << 5) | (t.second // 2)


def fixture(folder):
    return build_kernel32_fixture(folder, 'ATTRSXT', ASM, (
        b'ExitProcess', b'GetFileAttributesExW', b'GetFileAttributesExA',
        b'GetLastError', b'SetFileAttributesW'),
        (f'CREATED={ticks(CREATED)}', f'ACCESSED={ticks(ACCESSED)}',
         f'MODIFIED={ticks(MODIFIED)}', f'SIZE={len(PAYLOAD)}'), text_size=1536)


def prepare(folder, disk):
    start = DATA_START * SECTOR
    data = f'{disk}@@{start}'
    source = folder / 'Dated Metadata.txt'
    source.write_bytes(PAYLOAD)
    invalid = folder / 'BADDATE.BIN'
    invalid.write_bytes(b'invalid timestamp fixture')
    run('mcopy', '-i', data, source, invalid, '::/')
    run('mmd', '-i', data, '::/METADIR')
    # Patch the known FAT short entries directly, independently of the
    # guest's own FAT/FILETIME encoding and the host's time zone.
    with disk.open('r+b') as stream:
        stream.seek(start)
        bpb = stream.read(SECTOR)
        assert unpack_from('<H', bpb, 11)[0] == SECTOR
        spc, reserved, fats = unpack_from('<BHB', bpb, 13)
        fat_size, root = unpack_from('<I4xI', bpb, 36)
        root_offset = start + (reserved + fats * fat_size + (root - 2) * spc) * SECTOR
        stream.seek(root_offset)
        first = bytearray(stream.read(spc * SECTOR))
        seen = set()
        for i in range(0, len(first), 32):
            short = bytes(first[i:i + 11])
            if short == b'DATEDM~1TXT':
                first[i + 11] = 0x22
                first[i + 13] = CREATED.second % 2 * 100 + CREATED.microsecond // 10000
                pack_into('<HHH', first, i + 14, dos_time(CREATED), dos_date(CREATED), dos_date(ACCESSED))
                pack_into('<HH', first, i + 22, dos_time(MODIFIED), dos_date(MODIFIED))
            elif short == b'BADDATE BIN':
                first[i + 13] = 255
                feb30 = ((2024 - 1980) << 9) | (2 << 5) | 30
                pack_into('<HHH', first, i + 14, 0, feb30, feb30)
                pack_into('<HH', first, i + 22, 31, dos_date(MODIFIED))
            else:
                continue
            seen.add(short)
        assert seen == {b'DATEDM~1TXT', b'BADDATE BIN'}
        stream.seek(root_offset)
        stream.write(first)


if __name__ == '__main__':
    run_fixture(fixture, 'attrsxt.exe', RECEIPT, __doc__, prepare_disk=prepare)
