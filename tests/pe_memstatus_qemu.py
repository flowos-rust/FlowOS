#!/usr/bin/env python3
"""Check Win32 memory status, including changes as backed arenas fill and free."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Memory status: live accounting and both 72 MiB arena bounds passed'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro status offset
    lea \offset(%r12),%rcx
    movl $64,(%rcx)
    api 1
    test %eax,%eax
    jz fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    status 0
    cmpl $64,(%r12)
    jne fail
    cmpq $0,56(%r12)
    jne fail
    mov 8(%r12),%rcx
    test %rcx,%rcx
    jz fail
    mov 16(%r12),%rdx
    cmp %rcx,%rdx
    ja fail
    mov %rcx,%rax
    sub %rdx,%rax
    imul $100,%rax,%rax
    xor %edx,%edx
    div %rcx
    cmp %eax,4(%r12)
    jne fail
    mov 40(%r12),%rax
    test %rax,%rax
    cmp $0x4800000,%rax
    jne fail
    cmp %rax,48(%r12)
    jne fail
    add %rax,%rax
    cmp %rax,24(%r12)
    jne fail
    cmp %rax,32(%r12)
    jne fail
    mov $12,%ebp
    xor %ecx,%ecx
    mov $0x4400000,%edx
    mov $0x3000,%r8d
    mov $4,%r9d
    api 2
    test %rax,%rax
    jz fail
    mov %rax,%r13
    movb $0x5a,0x43fffff(%r13)
    api 4
    mov %rax,%r14
    mov %rax,%rcx
    xor %edx,%edx
    mov $0x4400000,%r8d
    api 5
    test %rax,%rax
    jz fail
    mov %rax,%r15
    movb $0xa5,0x43fffff(%r15)
    status 64
    mov 48(%r12),%rax
    sub $0x4400000,%rax
    cmp %rax,112(%r12)
    jne fail
    mov 32(%r12),%rax
    sub $0x8800000,%rax
    cmp %rax,96(%r12)
    jne fail
    mov $13,%ebp
    mov %r13,%rcx
    xor %edx,%edx
    mov $0x8000,%r8d
    api 3
    test %eax,%eax
    jz fail
    mov %r14,%rcx
    xor %edx,%edx
    mov %r15,%r8
    api 6
    test %eax,%eax
    jz fail
    status 64
    mov 48(%r12),%rax
    cmp %rax,112(%r12)
    jne fail
    mov 32(%r12),%rax
    cmp %rax,96(%r12)
    jne fail
    mov $14,%ebp
    movl $63,64(%r12)
    movl $0x197b34,68(%r12)
    lea 64(%r12),%rcx
    api 1
    test %eax,%eax
    jnz fail
    api 7
    cmp $87,%eax
    jne fail
    cmpl $0x197b34,68(%r12)
    jne fail
    lea read_only(%rip),%rcx
    api 1
    test %eax,%eax
    jnz fail
    api 7
    cmp $998,%eax
    jne fail
    mov $-11,%ecx
    api 8
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(receipt_end-receipt),%r8d
    lea 128(%r12),%r9
    movq $0,32(%rsp)
    api 9
    mov $37,%ecx
    api 0
fail:
    mov %ebp,%ecx
    api 0
read_only: .long 64
receipt: .ascii "Memory status: live accounting and both 72 MiB arena bounds passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'MEMSTAT', SRC,
        (b'ExitProcess', b'GlobalMemoryStatusEx', b'VirtualAlloc', b'VirtualFree',
         b'GetProcessHeap', b'HeapAlloc', b'HeapFree', b'GetLastError',
         b'GetStdHandle', b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'memstat.exe', RECEIPT, __doc__, ram_mib=1024)
