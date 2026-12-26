#!/usr/bin/env python3
"""Observe the extra PIT turn after a waited-for Win32 event, in an offline VM."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Wake boost: disabled and enabled scheduler turns differ; sibling still runs'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro yield
    mov $3,%eax
    int $0x80
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    mov $-2,%rcx
    lea 24(%r12),%rdx
    movl $-1,(%rdx)
    api 2                          # GetThreadPriorityBoost, default
    test %eax,%eax
    jz fail
    cmpl $0,24(%r12)
    jne fail
    xor %ecx,%ecx
    xor %edx,%edx                   # auto-reset event
    xor %r8d,%r8d
    xor %r9d,%r9d
    api 3
    test %rax,%rax
    jz fail
    mov %rax,(%r12)
    xor %ecx,%ecx
    xor %edx,%edx
    lea sibling(%rip),%r8
    mov %r12,%r9
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    api 5
    test %rax,%rax
    jz fail
    mov %rax,%r14
    mov %r14,%rcx
    mov $1,%edx
    api 1                          # sibling can be set independently
    test %eax,%eax
    jz fail
    mov %r14,%rcx
    lea 24(%r12),%rdx
    api 2
    test %eax,%eax
    jz fail
    cmpl $1,24(%r12)
    jne fail
    mov $-2,%rcx
    lea 24(%r12),%rdx
    api 2
    test %eax,%eax
    jz fail
    cmpl $0,24(%r12)
    jne fail
    mov $12,%ebp
    mov $-2,%rcx
    mov $1,%edx
    api 1                          # disable main's boost for the first trial
    test %eax,%eax
    jz fail
    movl $1,8(%r12)
    call wait_for_worker
    cmpl $1,12(%r12)                # sibling ran at the normal next turn
    jne fail
    mov $13,%ebp
    mov $-2,%rcx
    xor %edx,%edx
    api 1                          # restore normal boosting
    test %eax,%eax
    jz fail
    movl $2,8(%r12)
    call wait_for_worker
    cmpl $1,12(%r12)                # the extra turn kept the sibling waiting
    jne fail
fair_turn:
    yield
    cmpl $2,12(%r12)                # sibling must still get its next round
    jne fair_turn
    mov $14,%ebp
    mov $-2,%rcx
    xor %edx,%edx
    api 2                          # output is required
    test %eax,%eax
    jnz fail
    api 8
    cmp $998,%eax
    jne fail
    mov $-1,%rcx
    mov $1,%edx
    api 1                          # process pseudo-handle is not a thread
    test %eax,%eax
    jnz fail
    api 8
    cmp $6,%eax
    jne fail
    mov $-11,%ecx
    api 9
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(receipt_end-receipt),%r8d
    lea 28(%r12),%r9
    movq $0,32(%rsp)
    api 10
    mov $37,%ecx
    api 0
fail:
    mov %ebp,%ecx
    api 0
wait_for_worker:
    sub $40,%rsp
    mov (%r12),%rcx
    mov $-1,%edx
    api 6
    test %eax,%eax
    jnz fail
    api 7
    mov %eax,%r13d
next_tick:
    api 7
    cmp %r13d,%eax
    je next_tick
    add $40,%rsp
    ret
sibling:
    push %r12
    push %r13
    sub $40,%rsp
    mov %rcx,%r12
    xor %r13d,%r13d
next_phase:
    yield
    cmp %r13d,8(%r12)
    je next_phase
    mov 8(%r12),%r13d
    yield                          # enter an already-pending wait before signaling
    mov (%r12),%rcx
    api 4
    yield                          # sibling's normal turn after the waiter resumes
    mov %r13d,12(%r12)
    cmp $2,%r13d
    jne next_phase
    add $40,%rsp
    pop %r13
    pop %r12
    xor %eax,%eax
    ret
receipt: .ascii "Wake boost: disabled and enabled scheduler turns differ; sibling still runs"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'BOOST', SRC,
        (b'ExitProcess', b'SetThreadPriorityBoost', b'GetThreadPriorityBoost',
         b'CreateEventA', b'SetEvent', b'CreateThread', b'WaitForSingleObject',
         b'GetTickCount', b'GetLastError', b'GetStdHandle', b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'boost.exe', RECEIPT, __doc__)
