#!/usr/bin/env python3
"""Verify live FileBasicInfo results on open FLOWDATA handles."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_file_attributes_ex_qemu import ACCESSED, CREATED, MODIFIED, prepare, ticks
from pe_nt_version_qemu import run_fixture

RECEIPT = 'FileBasicInfo: live FAT attributes, independent times and handle guards passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro open path
    lea \path(%rip),%rcx
    mov $0x80000000,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    api 1
    cmp $-1,%rax
    je fail
    mov %rax,%r13
.endm
.macro query class=0,out=0,sz=40
    mov %r13,%rcx
    mov $\class,%edx
    lea \out(%r12),%r8
    mov $\sz,%r9d
    api 2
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
.macro time offset,value
    movabs $\value,%rax
    cmp %rax,\offset(%r12)
    jne fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open alias
    movq $-1,40(%r12)
    query 0,0,48
    success
    time 0,CREATED
    time 8,ACCESSED
    time 16,MODIFIED
    time 24,0                  # FAT has no metadata ChangeTime
    cmpq $0x22,32(%r12)
    jne fail
    cmpq $-1,40(%r12)
    jne fail
    lea alias(%rip),%rcx
    mov $4,%edx
    api 4
    success
    query                      # same open handle sees a real live change
    success
    cmpq $4,32(%r12)
    jne fail
    time 24,0
    mov $12,%ebp
    movq $-1,(%r12)
    query 2                    # class intentionally outside the subset
    err 50
    query 0,0,39
    err 122
    query 0,480
    err 998
    cmpq $-1,(%r12)
    jne fail
    mov %r13,%rcx
    api 5
    success
    query
    err 6                      # closed generation
    open invalid
    query
    success
    time 0,0
    time 8,0
    time 16,0
    time 24,0
    mov %r13,%rcx
    api 5
    success
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
alias: .asciz "DATEDM~1.TXT"
invalid: .asciz "BADDATE.BIN"
receipt: .ascii "FileBasicInfo: live FAT attributes, independent times and handle guards passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'FATBASIC', ASM, (
        b'ExitProcess', b'CreateFileA', b'GetFileInformationByHandleEx',
        b'GetLastError', b'SetFileAttributesA', b'CloseHandle'), (
        f'CREATED={ticks(CREATED)}', f'ACCESSED={ticks(ACCESSED)}',
        f'MODIFIED={ticks(MODIFIED)}'), text_size=1536)


if __name__ == '__main__':
    run_fixture(fixture, 'fatbasic.exe', RECEIPT, __doc__, prepare_disk=prepare)
