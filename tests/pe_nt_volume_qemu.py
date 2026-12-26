#!/usr/bin/env python3
"""Verify native FLOWDATA geometry against the actual FAT, offline."""
import os

import pe_address_wait_qemu as disk_fixture
from pe_disk_space_qemu import build_kernel32_fixture, fat_geometry
from pe_nt_version_qemu import run_fixture

RECEIPT = 'NT volume: FAT allocation units, I/O status and guarded outputs verified'
LIMIT_RECEIPT = 'NT volume: oversized FAT refused without touching guest outputs'
ASM = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro open filename
    lea \filename(%rip),%rcx
    mov $0x80000000,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    extcall 0x2188
    cmp $-1,%rax
    je fail
    mov %rax,%r13
.endm
.macro query n, class, expected, out=32, status=0, handle=%r13
    mov \handle,%rcx
    lea \status(%r12),%rdx
    lea \out(%r12),%r8
    mov $\n,%r9d
    movq $\class,32(%rsp)
    extcall 0x21e8
    cmp $\expected,%eax
    jne fail
.endm
.macro untouched
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,8(%r12)
    jne fail
    cmpq $-1,32(%r12)
    jne fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open file
    movq $-1,(%r12)
    movq $-1,8(%r12)
    movq $-1,32(%r12)
.if EXPECT_LIMIT
    query 24,3,0xc00000bb
    query 32,7,0xc00000bb
    untouched
    lea limit_receipt(%rip),%rdi
    mov $(limit_end-limit_receipt),%esi
    jmp success
.endif
    mov $0x1357,%ecx
    extcall 0x2198                  # SetLastError; a native call must not change it
    query 23,3,0xc0000004
    query 32,1,0xc0000003
    query 32,7,0xc0000008,32,0,$1
    query 24,3,0xc0000005,508
    query 24,3,0xc0000005,32,504
    query 24,3,0xc000000d,8
    untouched
    query 32,3,0
    cmpq $0,(%r12)
    jne fail
    cmpq $24,8(%r12)
    jne fail
    movabs $TOTAL,%rax
    cmp %rax,32(%r12)
    jne fail
    movabs $FREE,%rax
    cmp %rax,40(%r12)
    jne fail
    cmpl $SPC,48(%r12)
    jne fail
    cmpl $512,52(%r12)
    jne fail
    cmpq $0,56(%r12)               # class 3 did not overwrite its larger buffer tail
    jne fail
    extcall 0x21a0                  # GetLastError
    cmp $0x1357,%eax
    jne fail
    mov $12,%ebp
    mov %r13,%rcx
    extcall 0x2190                  # CloseHandle
    test %eax,%eax
    jz fail
    query 24,3,0xc0000008           # stale handle
    open volume
    query 32,7,0
    cmpq $0,(%r12)
    jne fail
    cmpq $32,8(%r12)
    jne fail
    movabs $TOTAL,%rax
    cmp %rax,32(%r12)
    jne fail
    movabs $FREE,%rax
    cmp %rax,40(%r12)
    jne fail
    cmp %rax,48(%r12)
    jne fail
    cmpl $SPC,56(%r12)
    jne fail
    cmpl $512,60(%r12)
    jne fail
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
success:
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    extcall 0x2180
    ud2
file: .asciz "NTVOL.EXE"
volume: .byte 92,92,'.',92,'C',':',0
receipt: .ascii "NT volume: FAT allocation units, I/O status and guarded outputs verified"
receipt_end:
limit_receipt: .ascii "NT volume: oversized FAT refused without touching guest outputs"
limit_end:
'''

LIMIT = os.environ.get('FLOW_TEST_NT_VOLUME_LIMIT') == '1'


def fixture(folder, stats=(0, 0, 0)):
    spc, free, total = stats
    return build_kernel32_fixture(folder, 'NTVOL', ASM,
        (b'ExitProcess', b'CreateFileA', b'CloseHandle', b'SetLastError', b'GetLastError'),
        (f'SPC={spc}', f'FREE={free}', f'TOTAL={total}', f'EXPECT_LIMIT={int(LIMIT)}'),
        ntdll=(b'NtQueryVolumeInformationFile',), text_size=1536)


def prepare(folder, disk):
    data = f'{disk}@@{disk_fixture.DATA_START * disk_fixture.SECTOR}'
    if LIMIT:
        disk_fixture.run('mformat', '-F', '-T', str(disk_fixture.DATA_LENGTH), '-c', '1',
                         '-i', data, '-v', 'FLOWDATA', '::')
        disk_fixture.run('mcopy', '-i', data, fixture(folder), '::/NTVOL.EXE')
    stats = fat_geometry(disk)
    assert (stats[2] > 262_144) == LIMIT, stats
    disk_fixture.run('mcopy', '-o', '-i', data, fixture(folder, stats), '::/NTVOL.EXE')
    assert fat_geometry(disk) == stats, stats


if __name__ == '__main__':
    if LIMIT:
        disk_fixture.DATA_LENGTH = 614_400  # 300 MiB, one sector per cluster
    run_fixture(fixture, 'ntvol.exe', LIMIT_RECEIPT if LIMIT else RECEIPT, __doc__, prepare_disk=prepare)
