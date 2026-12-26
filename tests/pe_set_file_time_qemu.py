#!/usr/bin/env python3
"""Check authorized SetFileTime changes on an actual FAT short entry."""
from datetime import datetime

from pe_disk_space_qemu import build_kernel32_fixture
from pe_file_attributes_ex_qemu import PAYLOAD, prepare, ticks
from pe_nt_version_qemu import run_fixture

RECEIPT = 'SetFileTime: real FAT timestamps, granularities and access guards passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro open access, name=alias,share=0
    lea \name(%rip),%rcx
    mov $\access,%edx
    mov $\share,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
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
.macro times access=inp_access, write=inp_write
    mov %r13,%rcx
    lea inp_creation(%rip),%rdx
    lea \access(%rip),%r8
    lea \write(%rip),%r9
    api 2
.endm
.macro timeat offset, expected
    movabs $\expected,%rax
    cmp %rax,\offset(%r12)
    jne fail
.endm
.macro diskdata
    lea alias(%rip),%rcx
    xor %edx,%edx
    mov %r12,%r8
    api 5
    success
    timeat 4,FAT_CREATION
    timeat 12,FAT_ACCESS
    timeat 20,FAT_WRITE
    movabs $(SIZE << 32),%rax
    cmp %rax,28(%r12)
    jne fail
    cmpl $0x22,(%r12)
    jne fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open 0x80000000             # exclusive data reader
    mov %r13,%r14
    times
    err 5                        # GENERIC_READ does not grant metadata writes
    open 0x100                   # metadata-only coexists with data reader
    times
    success
    diskdata
    mov %r13,%rcx
    lea inp_write(%rip),%rdx
    mov $4,%r8d
    lea 40(%r12),%r9
    movq $0,32(%rsp)
    api 6                        # metadata access cannot write file data
    err 5
    mov $12,%ebp
    times inp_access,invalid_date
    err 87                       # request checked as a whole
    times inp_access,sentinel
    err 50                       # no false success on suppression sentinel
    mov %r13,%rcx
    lea alternate(%rip),%rdx
    xor %r8d,%r8d
    lea sentinel(%rip),%r9
    api 2
    err 50                       # preceding valid change not committed
    mov %r13,%rcx
    lea alternate(%rip),%rdx
    xor %r8d,%r8d
    lea 508(%r12),%r9
    api 2
    err 998
    mov %r13,%rcx
    xor %edx,%edx
    lea zero(%rip),%r8
    xor %r9d,%r9d
    api 2                        # zero and null leave the fields untouched
    success
    close
    times
    err 6
    mov %r14,%r13
    close
    diskdata                      # metadata remains after both handles close
    mov $13,%ebp
    open 0x100,protected
    times
    err 5                        # protected executable's metadata is unchanged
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
alias: .asciz "DATEDM~1.TXT"
protected: .asciz "SETTIM.EXE"
inp_creation: .quad IN_CREATION
inp_access: .quad IN_ACCESS
inp_write: .quad IN_WRITE
invalid_date: .quad INVALID_DATE
alternate: .quad IN_ACCESS
sentinel: .quad -1
zero: .quad 0
receipt: .ascii "SetFileTime: real FAT timestamps, granularities and access guards passed"
receipt_end:
'''


def fixture(folder):
    inputs = (datetime(2026, 8, 9, 1, 2, 3, 456789),
              datetime(2026, 8, 10, 20, 30, 45), datetime(2026, 8, 11, 6, 7, 9, 999999))
    on_disk = (datetime(2026, 8, 9, 1, 2, 3, 450000),
               datetime(2026, 8, 10), datetime(2026, 8, 11, 6, 7, 8))
    defs = [f'{prefix}_{field}={ticks(value)}' for prefix, dates in [('IN', inputs), ('FAT', on_disk)]
            for field, value in zip(('CREATION', 'ACCESS', 'WRITE'), dates)]
    defs += [f'INVALID_DATE={ticks(datetime(1979, 12, 31))}', f'SIZE={len(PAYLOAD)}']
    return build_kernel32_fixture(folder, 'SETTIM', ASM, (
        b'ExitProcess', b'CreateFileA', b'SetFileTime', b'GetLastError',
        b'CloseHandle', b'GetFileAttributesExA', b'WriteFile'), defs, text_size=2560)


if __name__ == '__main__':
    run_fixture(fixture, 'settim.exe', RECEIPT, __doc__, prepare_disk=prepare)
