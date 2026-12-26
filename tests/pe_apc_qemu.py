#!/usr/bin/env python3
"""Verify ring-3 APC FIFO and alertable waits, including a sibling thread."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 alertable wait: real FIFO callbacks ran on the target thread'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro wait handle, ms, alertable, result
    mov \handle,%rcx
    mov $\ms,%edx
    mov $\alertable,%r8d
    api 2                         # WaitForSingleObjectEx
    cmp $\result,%eax
    jne fail
.endm
.macro self_apc offset
    lea callback(%rip),%rcx
    mov $-2,%rdx                  # current-thread pseudo-handle
    lea \offset(%r12),%r8
    api 3                         # QueueUserAPC
    test %eax,%eax
    jz fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    xor %ecx,%ecx
    xor %edx,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    api 1                         # CreateEventA, unsignaled auto-reset event
    test %rax,%rax
    jz fail
    mov %rax,%r13
    mov %rax,16(%r12)
    self_apc 32
    self_apc 48
    wait %r13,0,0,258              # non-alertable poll leaves both queued
    cmpq $0,32(%r12)
    jne fail
    cmpq $0,48(%r12)
    jne fail
    wait $0,0,1,-1                # invalid wait does not run queued APCs
    api 4                         # GetLastError
    cmp $6,%eax
    jne fail
    cmpq $0,32(%r12)
    jne fail
    mov $12,%ebp
    movabs $0x1122334455667788,%rdi
    movabs $0x8877665544332211,%rsi
    wait %r13,1000,1,192           # WAIT_IO_COMPLETION
    movabs $0x1122334455667788,%rax
    cmp %rax,%rdi                  # preserve Win64 nonvolatile registers
    jne fail
    movabs $0x8877665544332211,%rax
    cmp %rax,%rsi
    jne fail
    cmpq $1,32(%r12)
    jne fail
    cmpq $2,48(%r12)
    jne fail
    mov %gs:0x48,%rax
    cmp %rax,40(%r12)              # callback ran on main thread
    jne fail
    cmp %rax,56(%r12)
    jne fail
    wait %r13,0,1,258              # calls were consumed once
    mov $13,%ebp
    xor %ecx,%ecx
    xor %edx,%edx
    lea sibling(%rip),%r8
    mov %r12,%r9
    movq $0,32(%rsp)
    lea 8(%r12),%rax
    mov %rax,40(%rsp)
    api 5                         # CreateThread
    test %rax,%rax
    jz fail
    mov %rax,%r14
    lea callback(%rip),%rcx
    mov %r14,%rdx
    lea 64(%r12),%r8
    api 3                         # queue a callback to the actual sibling
    test %eax,%eax
    jz fail
    wait %r14,3000,0,0            # wait for sibling to return
    cmpq $192,24(%r12)
    jne fail
    cmpq $3,64(%r12)
    jne fail
    mov 8(%r12),%eax              # ID returned by CreateThread
    cmp %rax,72(%r12)
    jne fail
    mov $14,%ebp
    lea 32(%r12),%rcx             # non-executable address rejected at queue
    mov $-2,%rdx
    xor %r8d,%r8d
    api 3
    test %eax,%eax
    jnz fail
    api 4
    cmp $87,%eax
    jne fail
    mov $-11,%ecx
    api 6                         # GetStdHandle
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(end_receipt-receipt),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    api 7                         # WriteConsoleA
    test %eax,%eax
    jz fail
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
sibling:
    push %rbx
    sub $32,%rsp
    mov %rcx,%rbx
    mov 16(%rbx),%rcx
    mov $2000,%edx
    mov $1,%r8d
    api 2
    mov %rax,24(%rbx)
    xor %eax,%eax
    add $32,%rsp
    pop %rbx
    ret
callback:
    movabs $0x500000003000,%rax
    incq (%rax)
    mov (%rax),%rax
    mov %rax,(%rcx)               # argument identifies this callback's record
    mov %gs:0x48,%rax
    mov %rax,8(%rcx)              # capture the running TEB's thread ID
    ret
receipt: .ascii "Win32 alertable wait: real FIFO callbacks ran on the target thread"
end_receipt:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'APCTEST', SRC,
        (b'ExitProcess', b'CreateEventA', b'WaitForSingleObjectEx', b'QueueUserAPC',
         b'GetLastError', b'CreateThread', b'GetStdHandle', b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'apctest.exe', RECEIPT, __doc__)
