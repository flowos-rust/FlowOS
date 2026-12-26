#!/usr/bin/env python3
"""Verify rights-limited OpenProcess on live guest processes and slot reuse."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'OpenProcess: query rights, wait rights and independent lifetime verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro success
    test %eax,%eax
    jz fail
.endm
.macro event idx
    xor %ecx,%ecx
    mov $1,%edx
    xor %r8d,%r8d
    lea gate(%rip),%r9
    api \idx
    test %rax,%rax
    jz fail
.endm
'''
PARENT = ASM + r'''
.macro last n
    api 8
    cmp $\n,%eax
    jne fail
.endm
.macro open rights,pid,inherit=0
    mov $\rights,%ecx
    mov $\inherit,%edx
    mov \pid,%r8d
    api 1
.endm
.macro spawn
    xor %ecx,%ecx
    lea cmd(%rip),%rdx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    movq $0,56(%rsp)
    mov %r12,64(%rsp)
    lea 112(%r12),%rax
    mov %rax,72(%rsp)
    api 3
    success
.endm
.macro query handle,expected
    mov \handle,%rcx
    lea 224(%r12),%rdx
    api 4
    success
    cmpl $\expected,224(%r12)
    jne fail
.endm
.macro wait handle,timeout,expected
    mov \handle,%rcx
    mov $\timeout,%edx
    api 7
    cmp $\expected,%eax
    jne fail
.endm
.macro close handle
    mov \handle,%rcx
    api 6
    success
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    api 2
    mov %eax,%r14d
    open 0x1000,%r14d
    test %rax,%rax
    jz fail
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    mov %r13,%rcx
    api 5
    cmp %r14d,%eax
    jne fail
    query %r13,259
    wait %r13,0,-1
    last 5
    close %r13
    open 0x20,%r14d                  # VM write is never granted
    test %rax,%rax
    jnz fail
    last 5
    open 0x1000,%r14d,1
    test %rax,%rax
    jnz fail
    last 50
    xor %ebx,%ebx
    open 0x1000,%ebx
    test %rax,%rax
    jnz fail
    last 87
    mov $12,%ebp
    event 9
    mov %rax,%r15
    movl $104,(%r12)
    spawn
    mov 128(%r12),%r14d
    open 0x100000,%r14d              # synchronize-only process handle
    test %rax,%rax
    jz fail
    mov %rax,%r13
    cmp 112(%r12),%rax
    je fail
    mov %r13,%rcx
    api 5
    test %eax,%eax
    jnz fail
    last 5
    wait %r13,0,0x102
    open 0x101000,%r14d
    test %rax,%rax
    jz fail
    mov %rax,%rbx
    query %rbx,259
    close 112(%r12)                  # the independent opened handles stay valid
    close 120(%r12)
    mov %r15,%rcx
    api 10
    success
    wait %r13,5000,0
    wait %rbx,0,0
    query %rbx,45
    close %r13
    open 0x1000,%r14d                # the slot is no longer a live PID
    test %rax,%rax
    jnz fail
    last 87
    mov $13,%ebp
    mov %r15,%rcx
    api 11
    success
    spawn
    cmp %r14d,128(%r12)
    jne fail
    open 0x100400,%r14d              # new slot incarnation, full query flag
    test %rax,%rax
    jz fail
    mov %rax,%r13
    cmp %rbx,%rax
    je fail
    query %r13,259
    query %rbx,45                    # old handle did not rebind by PID
    mov %r15,%rcx
    api 10
    success
    wait %r13,5000,0
    close %r13
    mov %r13,%rcx
    api 5
    test %eax,%eax
    jnz fail
    last 6
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ecx
    api 0
fail:
    mov %ebp,%ecx
    api 0
cmd: .short 'O','P','E','N','P','E','E','R','.','E','X','E',0
gate: .asciz "FlowOpenProcessTestGate"
receipt: .ascii "OpenProcess: query rights, wait rights and independent lifetime verified"
receipt_end:
'''
CHILD = ASM + r'''
_start:
    sub $40,%rsp
    event 1
    mov %rax,%rcx
    mov $10000,%edx
    api 2
    test %eax,%eax
    jnz fail
    mov $45,%ecx
    api 0
fail:
    mov $23,%ecx
    api 0
gate: .asciz "FlowOpenProcessTestGate"
'''


def fixtures(folder):
    parent = build_kernel32_fixture(folder, 'OPENPROC', PARENT,
        (b'ExitProcess', b'OpenProcess', b'GetCurrentProcessId', b'CreateProcessW',
         b'GetExitCodeProcess', b'GetProcessId', b'CloseHandle', b'WaitForSingleObject',
         b'GetLastError', b'CreateEventA', b'SetEvent', b'ResetEvent'), text_size=1536)
    child = build_kernel32_fixture(folder, 'OPENPEER', CHILD,
        (b'ExitProcess', b'CreateEventA', b'WaitForSingleObject'))
    return parent, child


if __name__ == '__main__':
    run_fixture(fixtures, 'openproc.exe', RECEIPT, __doc__)
