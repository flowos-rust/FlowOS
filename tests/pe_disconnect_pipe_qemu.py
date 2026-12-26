#!/usr/bin/env python3
"""Verify a server can reuse its real local byte pipe without retaining old I/O."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'DisconnectNamedPipe: discarded old bytes, stopped pending I/O, reused the server'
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
.macro error code
    test %eax,%eax
    jnz fail
    api 7
    cmp $\code,%eax
    jne fail
.endm
.macro transfer idx, handle, addr, size=4, done=176
    mov \handle,%rcx
    lea \addr(%r12),%rdx
    mov $\size,%r8d
    lea \done(%r12),%r9
    movq $0,32(%rsp)
    api \idx
.endm
.macro close handle
    mov \handle,%rcx
    api 8
    ok
.endm
.macro disconnect handle
    mov \handle,%rcx
    api 3
.endm
.macro peek_empty handle
    mov \handle,%rcx
    xor %edx,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    lea 180(%r12),%rax
    mov %rax,32(%rsp)
    movq $0,40(%rsp)
    movl $-1,180(%r12)
    api 6
    ok
    cmpl $0,180(%r12)
    jne fail
.endm
.macro open_client output
    lea name(%rip),%rcx
    mov $0xc0000000,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 2
    cmp $-1,%rax
    je fail
    mov %rax,\output
.endm
.macro launch which, handle_slot
    xor %ecx,%ecx
    xor %edx,%edx
    lea worker(%rip),%r8
    mov $\which,%r9d
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    api 9
    test %rax,%rax
    jz fail
    mov %rax,\handle_slot(%r12)
.endm
.macro wait handle_slot, timeout, expected
    mov \handle_slot(%r12),%rcx
    mov $\timeout,%edx
    api 10
    cmp $\expected,%eax
    jne fail
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    lea name(%rip),%rcx
    mov $3,%edx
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
    mov %rax,0(%r12)
    open_client %r14
    disconnect %r14                # requires the server end
    error 1
    movl $0x31444c4f,160(%r12)
    transfer 5,%r14,160
    ok
    movl $0x32444c4f,160(%r12)
    transfer 5,%r13,160
    ok
    disconnect %r13
    ok
    open_client %r15
    cmp %r14,%r15
    je fail
    peek_empty %r13
    peek_empty %r15                 # neither receive direction retained previous bytes
    transfer 4,%r14,160
    error 233
    close %r14                     # disconnected handle still requires CloseHandle
    mov %r14,%rcx
    api 8
    error 6
    mov %r15,24(%r12)               # current client kept closeable through detach
    mov $12,%ebp
    sub $4096,%rsp
    lea 88(%rsp),%rsi
    mov %rsi,%rdi
    mov $4096,%ecx
    mov $0x37,%eax
    cld
    rep stosb
    mov %r13,%rcx
    mov %rsi,%rdx
    mov $4096,%r8d
    lea 176(%r12),%r9
    movq $0,32(%rsp)
    api 5
    ok
    cmpl $4096,176(%r12)
    jne fail
    launch 0,80                    # server-side ReadFile: its receive queue is empty
    launch 1,88                    # server-side WriteFile: its peer queue is full
    wait 80,75,258
    wait 88,75,258
    cmpl $1,232(%r12)
    jne fail
    cmpl $1,236(%r12)
    jne fail
    disconnect %r13
    ok
    open_client %r14
    movl $0x2157454e,160(%r12)     # NEW!
    transfer 5,%r14,160
    ok
    wait 80,4000,0
    wait 88,4000,0
    cmpl $1,224(%r12)              # both old operations failed on the disconnect
    jne fail
    cmpl $1,228(%r12)
    jne fail
    peek_empty %r14                 # old write could not enter the new queue
    transfer 4,%r13,164
    ok
    cmpl $0x2157454e,164(%r12)      # old read could not consume the new queue
    jne fail
    mov 24(%r12),%r15
    transfer 5,%r15,160
    error 233
    close %r15
    close %r14
    mov $13,%ebp
    disconnect %r13                 # closing after ordinary client CloseHandle
    ok
    disconnect %r13                 # already disconnected
    error 233
    launch 2,96                    # old blocking ConnectNamedPipe must also stop
    wait 96,75,258
    cmpl $1,240(%r12)
    jne fail
    disconnect %r13
    ok
    wait 96,4000,0
    cmpl $1,244(%r12)
    jne fail
    open_client %r14
    peek_empty %r13
    close %r14
    disconnect %r13
    ok
    mov $14,%ebp
    xor %esi,%esi
fill_detached:
    open_client %r14
    mov %r14,256(%r12,%rsi,8)
    disconnect %r13
    ok
    inc %esi
    cmp $16,%esi
    jb fill_detached
    lea name(%rip),%rcx
    mov $0xc0000000,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 2
    cmp $-1,%rax
    jne fail
    api 7
    cmp $8,%eax                   # admission reserves detached-handle capacity
    jne fail
    close 256(%r12)
    open_client %r14              # closing a detached handle restores capacity
    close %r14
    mov $1,%esi
close_detached:
    mov 256(%r12,%rsi,8),%r15
    close %r15
    inc %esi
    cmp $16,%esi
    jb close_detached
    close %r13
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2

worker:
    push %r12
    push %r13
    push %r14
    sub $48,%rsp
    movabs $0x500000003000,%r12
    mov 0(%r12),%r13
    mov %ecx,%r14d
    cmp $2,%r14d
    je wait_connection
    movl $1,232(%r12,%r14,4)
    test %r14d,%r14d
    jnz write_wait
    transfer 4,%r13,192,1,208
    jmp verify
write_wait:
    movb $0xa5,200(%r12)
    transfer 5,%r13,200,1,212
    jmp verify
wait_connection:
    movl $1,240(%r12)
    mov %r13,%rcx
    xor %edx,%edx
    api 11
verify:
    test %eax,%eax
    jnz worker_done
    api 7
    cmp $233,%eax
    jne worker_done
    cmp $2,%r14d
    je connect_result
    movl $1,224(%r12,%r14,4)
    jmp worker_done
connect_result:
    movl $1,244(%r12)
worker_done:
    add $48,%rsp
    pop %r14
    pop %r13
    pop %r12
    xor %eax,%eax
    ret
name: .short 92,92,'.',92,'p','i','p','e',92,'F','l','o','w','R','e','u','s','e',0
receipt: .ascii "DisconnectNamedPipe: discarded old bytes, stopped pending I/O, reused the server"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'PIPEREUSE', ASM,
        (b'ExitProcess', b'CreateNamedPipeW', b'CreateFileW', b'DisconnectNamedPipe',
         b'ReadFile', b'WriteFile', b'PeekNamedPipe', b'GetLastError', b'CloseHandle',
         b'CreateThread', b'WaitForSingleObject', b'ConnectNamedPipe'), text_size=2560)


if __name__ == '__main__':
    run_fixture(fixture, 'pipereuse.exe', RECEIPT, __doc__)
