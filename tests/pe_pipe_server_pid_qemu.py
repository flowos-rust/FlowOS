#!/usr/bin/env python3
"""Check real named-pipe server identity from two independent guest processes."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Pipe server PID: separate client found the live server; no stale identity after close'
COMMON = r'''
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
.macro start
    sub $88,%rsp
    movabs $0x500000003000,%r12
.endm
.macro query idx, out
    mov %r13,%rcx
    lea \out(%r12),%rdx
    api \idx
.endm
.macro transfer idx, addr
    mov %r13,%rcx
    lea \addr(%r12),%rdx
    mov $4,%r8d
    lea 252(%r12),%r9
    movq $0,32(%rsp)
    api \idx
.endm
'''
NAME = r'''
name: .short 92,92,'.',92,'p','i','p','e',92,'F','l','o','w','P','I','D',0
'''
SERVER = COMMON + r'''
_start:
    start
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
    api 3
    mov %eax,%r14d
    query 2,220                    # server handle while listening
    ok
    cmp %r14d,220(%r12)
    jne fail
    mov %r13,%rcx
    lea _start(%rip),%rdx          # read-only guest code is not an output
    api 2
    test %eax,%eax
    jnz fail
    api 4
    cmp $998,%eax
    jne fail
    mov $12,%ebp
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
    mov %r13,%rcx
    xor %edx,%edx
    api 6
    test %eax,%eax
    jnz connected
    api 4
    cmp $535,%eax
    jne fail
connected:
    mov $13,%ebp
    transfer 7,224                 # client sent PID it queried, not ours by argument
    ok
    cmpl $4,252(%r12)
    jne fail
    cmp %r14d,224(%r12)
    jne fail
    mov %r13,%rcx
    api 8
    ok
    movl $0x12345678,220(%r12)
    query 2,220
    test %eax,%eax
    jnz fail
    api 4
    cmp $6,%eax
    jne fail
    cmpl $0x12345678,220(%r12)
    jne fail
    mov $14,%ebp
    mov 144(%r12),%rcx
    mov $5000,%edx
    api 9
    test %eax,%eax
    jnz fail
    mov 144(%r12),%rcx
    lea 224(%r12),%rdx
    api 10
    ok
    cmpl $45,224(%r12)
    jne fail
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
command: .short 'P','I','D','P','E','E','R','.','E','X','E',0
receipt: .ascii "Pipe server PID: separate client found the live server; no stale identity after close"
receipt_end:
''' + NAME
CLIENT = COMMON + r'''
_start:
    start
    mov $21,%ebp
    lea name(%rip),%rcx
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
    query 2,220                    # no application bytes exchanged yet
    ok
    api 3
    cmp %eax,220(%r12)              # must not be the caller's PID
    je fail
    cmpl $0,220(%r12)
    je fail
    transfer 4,220                 # server verifies against its own guest PID
    ok
    cmpl $4,252(%r12)
    jne fail
    mov $22,%ebp
    transfer 5,224                 # wait for actual server-end close
    test %eax,%eax
    jnz fail
    api 6
    cmp $109,%eax
    jne fail
    movl $0x12345678,220(%r12)
    query 2,220                    # client handle remains live, server identity does not
    test %eax,%eax
    jnz fail
    api 6
    cmp $109,%eax
    jne fail
    cmpl $0x12345678,220(%r12)
    jne fail
    mov %r13,%rcx
    api 7
    ok
    mov $45,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
''' + NAME


def fixtures(folder):
    server = build_kernel32_fixture(folder, 'PIPESPID', SERVER,
        (b'ExitProcess', b'CreateNamedPipeW', b'GetNamedPipeServerProcessId',
         b'GetCurrentProcessId', b'GetLastError', b'CreateProcessW', b'ConnectNamedPipe',
         b'ReadFile', b'CloseHandle', b'WaitForSingleObject', b'GetExitCodeProcess'), text_size=1536)
    client = build_kernel32_fixture(folder, 'PIDPEER', CLIENT,
        (b'ExitProcess', b'CreateFileW', b'GetNamedPipeServerProcessId', b'GetCurrentProcessId',
         b'WriteFile', b'ReadFile', b'GetLastError', b'CloseHandle'))
    return server, client


if __name__ == '__main__':
    run_fixture(fixtures, 'pipespid.exe', RECEIPT, __doc__)
