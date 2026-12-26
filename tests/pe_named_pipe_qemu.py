#!/usr/bin/env python3
"""Verify local synchronous named-pipe bytes in two separate guest processes."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Named pipe: real duplex bytes, close and stale-handle checks passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro ok
    test %eax,%eax
    jz fail
.endm
.macro io idx, ptr, len
    mov %r13,%rcx
    lea \ptr(%r12),%rdx
    mov $\len,%r8d
    lea 248(%r12),%r9
    movq $0,32(%rsp)
    api \idx
.endm
.macro start
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    sub $4096,%rsp                 # separate checked guest buffer below locals
    lea 88(%rsp),%rbx
.endm
.macro event idx, name
    xor %ecx,%ecx
    mov $1,%edx
    xor %r8d,%r8d
    lea \name(%rip),%r9
    api \idx
    test %rax,%rax
    jz fail
.endm
.macro bulk idx, size
    mov %r13,%rcx
    mov %rbx,%rdx
    mov $\size,%r8d
    lea 248(%r12),%r9
    movq $0,32(%rsp)
    api \idx
.endm
'''
PARENT = ASM + r'''
.macro create flags
    lea pipename(%rip),%rcx
    mov $\flags,%edx
    mov $8,%r8d                     # reject remote, synchronous byte mode
    mov $1,%r9d
    movq $4096,32(%rsp)
    movq $4096,40(%rsp)
    movq $0,48(%rsp)
    movq $0,56(%rsp)
    api 1
.endm
_start:
    start
    create 0x40000003               # overlapped mode must not masquerade as sync
    cmp $-1,%rax
    jne fail
    api 10
    cmp $50,%eax
    jne fail
    create 0x80003                  # duplex + first-instance flag
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    create 0x80003                  # duplicate server cannot replace first
    cmp $-1,%rax
    jne fail
    api 10
    cmp $5,%eax
    jne fail
    mov $12,%ebp
    event 9,full_event
    mov %rax,%r14
    event 9,extra_event
    mov %rax,%r15
    movl $104,32(%r12)
    xor %ecx,%ecx
    lea command(%rip),%rdx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    movq $0,56(%rsp)
    lea 32(%r12),%rax
    mov %rax,64(%rsp)
    lea 144(%r12),%rax
    mov %rax,72(%rsp)
    api 5
    ok
    mov $13,%ebp
    mov %r13,%rcx
    xor %edx,%edx
    api 2                           # either waited, or real early connection
    test %eax,%eax
    jnz connected
    api 10
    cmp $535,%eax
    jne fail
connected:
    io 3,232,2
    ok
    cmpw $0x4950,232(%r12)
    jne fail
    cmpl $2,248(%r12)
    jne fail
    io 3,234,6
    ok
    cmpw $0x474e,234(%r12)
    jne fail
    cmpl $2,248(%r12)
    jne fail
    movl $0x474e4f50,232(%r12)      # PONG
    io 4,232,4
    ok
    cmpl $4,248(%r12)
    jne fail
    mov $14,%ebp
    mov %rbx,%rdi
    mov $4096,%ecx
    mov $0x36,%eax
    cld
    rep stosb
    bulk 4,4096
    ok
    cmpl $4096,248(%r12)
    jne fail
    mov %r14,%rcx
    api 11                         # the buffer is full, tell the peer
    ok
    movb $0x71,232(%r12)
    io 4,232,1                     # this must wait for the peer to drain room
    ok
    mov %r15,%rcx
    api 11
    ok
    mov $15,%ebp
    mov 144(%r12),%rcx
    mov $5000,%edx
    api 6
    test %eax,%eax
    jnz fail
    mov 144(%r12),%rcx
    lea 248(%r12),%rdx
    api 7
    ok
    cmpl $45,248(%r12)
    jne fail
    io 3,232,4                      # buffered tail survives peer process exit
    ok
    cmpl $0x4c494154,232(%r12)
    jne fail
    io 3,232,4
    test %eax,%eax
    jnz fail
    api 10
    cmp $109,%eax
    jne fail
    mov %r13,%rcx
    api 8
    ok
    create 3
    cmp $-1,%rax
    je fail
    cmp %r13,%rax
    je fail
    mov %r13,%rcx
    api 8
    test %eax,%eax
    jnz fail
    api 10
    cmp $6,%eax
    jne fail
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ecx
    api 0
fail:
    mov %ebp,%ecx
    api 0
pipename: .short 92,92,'.',92,'p','i','p','e',92,'F','l','o','w','T','e','s','t',0
command: .short 'P','I','P','E','P','E','E','R','.','E','X','E',0
full_event: .asciz "FlowNamedPipeBufferIsFull"
extra_event: .asciz "FlowNamedPipeExtraWriteFinished"
receipt: .ascii "Named pipe: real duplex bytes, close and stale-handle checks passed"
receipt_end:
'''
CHILD = ASM + r'''
_start:
    start
    lea pipename(%rip),%rcx
    mov $0xc0000000,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 1
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    mov %rax,%rcx
    api 4
    cmp $3,%eax
    jne fail
    mov $22,%ebp
    movl $0x474e4950,232(%r12)       # PING
    io 3,232,4
    ok
    cmpl $4,248(%r12)
    jne fail
    io 2,232,4
    ok
    cmpl $0x474e4f50,232(%r12)
    jne fail
    cmpl $4,248(%r12)
    jne fail
    mov $23,%ebp
    event 5,full_event
    mov %rax,%rcx
    mov $5000,%edx
    api 6
    test %eax,%eax
    jnz fail
    event 5,extra_event
    mov %rax,%r15
    mov %r15,%rcx
    mov $200,%edx
    api 6
    cmp $0x102,%eax                 # writer did not report completion while full
    jne fail
    io 2,232,4
    ok
    cmpl $0x36363636,232(%r12)
    jne fail
    mov %r15,%rcx
    mov $5000,%edx
    api 6
    test %eax,%eax
    jnz fail
    bulk 2,4096
    ok
    cmpl $4093,248(%r12)
    jne fail
    mov %rbx,%rsi
    mov $4092,%ecx
    cld
loop_bytes:
    cmpb $0x36,(%rsi)
    jne fail
    inc %rsi
    loop loop_bytes
    cmpb $0x71,(%rsi)
    jne fail
    movl $0x4c494154,232(%r12)       # TAIL
    io 3,232,4
    ok
    mov $45,%ecx                     # deliberately let exit close the pipe
    api 0
fail:
    mov %ebp,%ecx
    api 0
pipename: .byte 92,92,'.',92
    .ascii "PIPE"
    .byte 92
    .asciz "flowtest"
full_event: .asciz "FlowNamedPipeBufferIsFull"
extra_event: .asciz "FlowNamedPipeExtraWriteFinished"
'''


def fixtures(folder):
    parent = build_kernel32_fixture(folder, 'NAMEDIPC', PARENT,
        (b'ExitProcess', b'CreateNamedPipeW', b'ConnectNamedPipe', b'ReadFile',
         b'WriteFile', b'CreateProcessW', b'WaitForSingleObject', b'GetExitCodeProcess',
         b'CloseHandle', b'CreateEventA', b'GetLastError', b'SetEvent'), text_size=1536)
    child = build_kernel32_fixture(folder, 'PIPEPEER', CHILD,
        (b'ExitProcess', b'CreateFileA', b'ReadFile', b'WriteFile', b'GetFileType',
         b'CreateEventA', b'WaitForSingleObject'), text_size=1536)
    return parent, child


if __name__ == '__main__':
    run_fixture(fixtures, 'namedipc.exe', RECEIPT, __doc__)
