#!/usr/bin/env python3
"""Check file and explicit-event signals for deferred Win32 reads in QEMU."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 completion modes: file signal, sticky suppression, explicit event passed'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro wait handle, timeout, expected
    mov \handle,%rcx
    mov $\timeout,%edx
    api 6                         # WaitForSingleObject
    cmp $\expected,%eax
    jne fail
.endm
.macro mode handle, flags
    mov \handle,%rcx
    mov $\flags,%edx
    api 3                         # SetFileCompletionNotificationModes
.endm
.macro expect_error number
    test %eax,%eax
    jnz fail
    api 4                         # GetLastError
    cmp $\number,%eax
    jne fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    call open_file
    mov %rax,%r13
    call open_file
    mov %rax,%r14
    mov $0x99999,%ecx
    mov $2,%edx
    api 3
    expect_error 6
    mode %r13,6                    # invalid bit, no partial update
    expect_error 87
    mode %r13,1                    # IOCP mode not implemented
    expect_error 50
    mov $12,%ebp
    wait %r13,0,258                # file event starts unsignaled
    mov %r13,%rcx
    call submit                   # no explicit event
    wait %r13,2000,0               # actual completion signals file event
    wait %r14,0,258                # no signal on a different open handle
    mov %r13,%rcx
    call result
    mov $13,%ebp
    mode %r14,2                    # suppress only file object's signal
    test %eax,%eax
    jz fail
    mode %r14,0                    # cannot clear the mode
    test %eax,%eax
    jz fail
    xor %ecx,%ecx
    mov $1,%edx                   # manual-reset event
    xor %r8d,%r8d
    xor %r9d,%r9d
    api 7                         # CreateEventA
    test %rax,%rax
    jz fail
    mov %rax,%r15
    mov %rax,24(%r12)
    mov %r14,%rcx
    call submit
    wait %r15,2000,0               # explicit event still signals
    mov %r14,%rcx
    call result
    wait %r14,0,258                # file stays unsignaled after completion
    wait %r13,0,0                  # other file state remains untouched
    mov $-11,%ecx
    api 8                         # GetStdHandle
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(receipt_end-receipt),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    api 9                         # WriteConsoleA
    test %eax,%eax
    jz fail
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
open_file:
    sub $56,%rsp
    lea name(%rip),%rcx
    mov $0x80000000,%edx
    mov $1,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0x40000080,40(%rsp)
    movq $0,48(%rsp)
    api 1                         # CreateFileA
    cmp $-1,%rax
    je fail
    add $56,%rsp
    ret
submit:
    sub $40,%rsp
    lea 40(%r12),%rdx
    movw $0,40(%r12)
    mov $2,%r8d
    xor %r9d,%r9d
    mov %r12,32(%rsp)
    api 2                         # ReadFile
    expect_error 997
    add $40,%rsp
    ret
result:
    sub $40,%rsp
    mov %r12,%rdx
    lea 48(%r12),%r8
    xor %r9d,%r9d
    api 5                         # GetOverlappedResult
    test %eax,%eax
    jz fail
    cmpl $2,48(%r12)
    jne fail
    cmpw $0x5a4d,40(%r12)         # read the two PE signature bytes
    jne fail
    add $40,%rsp
    ret
name: .asciz "IOMODE.EXE"
receipt: .ascii "Win32 completion modes: file signal, sticky suppression, explicit event passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'IOMODE', SRC,
        (b'ExitProcess', b'CreateFileA', b'ReadFile', b'SetFileCompletionNotificationModes',
         b'GetLastError', b'GetOverlappedResult', b'WaitForSingleObject',
         b'CreateEventA', b'GetStdHandle', b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'iomode.exe', RECEIPT, __doc__)
