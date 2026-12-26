#!/usr/bin/env python3
"""Prove byte-mode peeks report real queue lengths without consuming bytes."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'PeekNamedPipe: real counts, intact bytes, access and closure verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro peek handle, cap, buffer=64, guard=0
    mov \handle,%rcx
    .if \buffer
        lea \buffer(%r12),%rdx
    .else
        xor %edx,%edx
    .endif
    mov $\cap,%r8d
    lea 4(%r12),%r9
    lea 8(%r12),%rax
    mov %rax,32(%rsp)
    .if \guard
        lea _start(%rip),%rax
    .else
        lea 12(%r12),%rax
    .endif
    mov %rax,40(%rsp)
    api 3
.endm
.macro ok
    test %eax,%eax
    jz fail
.endm
.macro error value
    test %eax,%eax
    jnz fail
    api 6
    cmp $\value,%eax
    jne fail
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    lea name(%rip),%rcx
    mov $1,%edx                   # read-only server, write-only client
    mov $8,%r8d
    mov $1,%r9d
    movq $4096,32(%rsp)
    movq $4096,40(%rsp)
    movq $0,48(%rsp)
    movq $0,56(%rsp)
    api 1
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    mov $21,%ebp
    peek %r13,0,0
    error 230                     # no connection yet
    mov $22,%ebp
    lea name(%rip),%rcx
    mov $0x40000000,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 2
    cmp $-1,%rax
    je fail
    mov %rax,%r14
    mov $23,%ebp
    peek %r14,1
    error 5
    mov $12,%ebp
    peek %r13,4                   # live but empty; must not wait
    ok
    cmpq $0,4(%r12)
    jne fail
    cmpl $0,12(%r12)
    jne fail
    mov %r14,%rcx
    lea payload(%rip),%rdx
    mov $4,%r8d
    lea 16(%r12),%r9
    movq $0,32(%rsp)
    api 4
    ok
    cmpl $4,16(%r12)
    jne fail
    mov $13,%ebp
    movl $0x55555555,64(%r12)
    movq $-1,4(%r12)
    peek %r13,2,64,1              # bad last output cannot write other outputs
    error 998
    cmpq $-1,4(%r12)
    jne fail
    cmpl $0x55555555,64(%r12)
    jne fail
    peek %r13,99,0                # count-only, no receive buffer
    ok
    cmpl $0,4(%r12)
    jne fail
    cmpl $4,8(%r12)
    jne fail
    mov $14,%ebp
    peek %r13,2
    ok
    cmpl $2,4(%r12)
    jne fail
    cmpl $4,8(%r12)
    jne fail
    cmpl $0,12(%r12)
    jne fail
    cmpl $0x55554241,64(%r12)
    jne fail
    mov %r14,%rcx
    api 7
    ok
    peek %r13,8                   # read buffer survives peer close until drained
    ok
    cmpl $4,4(%r12)
    jne fail
    cmpl $4,8(%r12)
    jne fail
    cmpl $0x44434241,64(%r12)
    jne fail
    mov %r13,%rcx
    lea 72(%r12),%rdx
    mov $4,%r8d
    lea 16(%r12),%r9
    movq $0,32(%rsp)
    api 5
    ok
    cmpl $4,16(%r12)
    jne fail
    cmpl $0x44434241,72(%r12)
    jne fail
    mov $15,%ebp
    peek %r13,1
    error 109
    mov %r13,%rcx
    api 7
    ok
    peek %r13,1
    error 6
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
name: .short 92,92,'.',92,'p','i','p','e',92,'F','l','o','w','P','e','e','k',0
payload: .ascii "ABCD"
receipt: .ascii "PeekNamedPipe: real counts, intact bytes, access and closure verified"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'PEEKPIPE', ASM,
        (b'ExitProcess', b'CreateNamedPipeW', b'CreateFileW', b'PeekNamedPipe',
         b'WriteFile', b'ReadFile', b'GetLastError', b'CloseHandle'), text_size=1536)


if __name__ == '__main__':
    run_fixture(fixture, 'peekpipe.exe', RECEIPT, __doc__)
