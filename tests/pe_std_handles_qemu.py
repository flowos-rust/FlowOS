#!/usr/bin/env python3
"""Check the ring-3 standard handle table, including real disk redirection."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 standard handles: disk redirection, independent slots and stale I/O passed'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro get selector
    mov $\selector,%ecx
    api 1                         # GetStdHandle
.endm
.macro set selector, handle
    mov $\selector,%ecx
    mov \handle,%rdx
    api 2                         # SetStdHandle
    test %eax,%eax
    jz fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    get -10                       # no default stdin in Flow
    test %rax,%rax
    jnz fail
    get -11
    cmp $0xf10f,%rax
    jne fail
    mov %rax,%r15
    get -12
    cmp %r15,%rax
    jne fail
    lea filename(%rip),%rcx
    mov $0xc0000000,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $2,32(%rsp)               # CREATE_ALWAYS
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    api 3                         # CreateFileA
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    mov $12,%ebp
    set -11,%r13
    get -11
    cmp %r13,%rax
    jne fail
    mov %gs:0x60,%r14
    mov 0x20(%r14),%r14            # PEB.ProcessParameters
    cmp %r13,0x28(%r14)
    jne fail
    cmp %r15,0x30(%r14)
    jne fail
    mov %rax,%rcx
    api 9                         # GetFileType, redirected disk handle
    cmp $1,%eax
    jne fail
    get -11
    mov %rax,%rcx
    lea payload(%rip),%rdx
    mov $(payload_end-payload),%r8d
    mov %r12,%r9
    movq $0,32(%rsp)
    api 4                         # WriteFile(GetStdHandle(...))
    test %eax,%eax
    jz fail
    cmpl $(payload_end-payload),(%r12)
    jne fail
    mov %r13,%rcx
    xor %edx,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    api 5                         # SetFilePointerEx(FILE_BEGIN)
    test %eax,%eax
    jz fail
    set -10,%r13
    get -10
    cmp %r13,%rax
    jne fail
    mov %rax,%rcx
    lea 8(%r12),%rdx
    mov $(payload_end-payload),%r8d
    mov %r12,%r9
    movq $0,32(%rsp)
    api 6                         # ReadFile from redirected stdin
    test %eax,%eax
    jz fail
    cmpl $(payload_end-payload),(%r12)
    jne fail
    mov payload(%rip),%rax
    cmp %rax,8(%r12)
    jne fail
    mov $13,%ebp
    set -11,%r15                  # changing the slot does not close the file
    mov %r13,%rcx
    api 9
    cmp $1,%eax
    jne fail
    set -12,$0
    get -12                       # null is a valid slot value
    test %rax,%rax
    jnz fail
    get -11                       # stdout is still independent
    cmp %r15,%rax
    jne fail
    mov $99,%ecx                  # invalid selector
    mov %r13,%rdx
    api 2
    test %eax,%eax
    jnz fail
    api 8                         # GetLastError
    cmp $87,%eax
    jne fail
    get 99
    cmp $-1,%rax
    jne fail
    mov $14,%ebp
    mov %r13,%rcx
    api 7                         # CloseHandle
    test %eax,%eax
    jz fail
    get -10                       # stale value remains, but cannot be used
    cmp %r13,%rax
    jne fail
    mov %rax,%rcx
    api 9
    test %eax,%eax
    jnz fail
    api 8
    cmp $6,%eax
    jne fail
    get -11
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(end_receipt-receipt),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    api 10                        # WriteConsoleA, restored default stdout
    test %eax,%eax
    jz fail
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
filename: .asciz "STDIO.BIN"
payload: .ascii "REALDATA"
payload_end:
receipt: .ascii "Win32 standard handles: disk redirection, independent slots and stale I/O passed"
end_receipt:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'STDIOTST', SRC,
        (b'ExitProcess', b'GetStdHandle', b'SetStdHandle', b'CreateFileA',
         b'WriteFile', b'SetFilePointerEx', b'ReadFile', b'CloseHandle', b'GetLastError',
         b'GetFileType', b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'stdiotst.exe', RECEIPT, __doc__)
