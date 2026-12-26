#!/usr/bin/env python3
"""Verify fixed local allocation, reuse and ownership in offline QEMU."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'LocalAlloc/LocalFree: zeroing, real arena accounting and ownership passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro available
    movl $64,(%r12)
    mov %r12,%rcx
    api 4
    test %eax,%eax
    jz fail
    mov 32(%r12),%rax
.endm
.macro alloc flags, size
    mov $\flags,%ecx
    mov $\size,%edx
    api 1
.endm
.macro release address
    mov \address,%rcx
    api 2
.endm
_start:
    sub $40,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    available
    mov %rax,%r13
    alloc 0,4096
    test %rax,%rax
    jz fail
    mov %rax,%r14
    mov %rax,%rdi
    mov $4096,%ecx
    mov $0x71,%eax
    cld
    rep stosb
    available
    lea -4096(%r13),%rdx
    cmp %rdx,%rax
    jne fail
    lea 1(%r14),%rbx
    release %rbx                   # only the exact base is owned
    cmp %rbx,%rax
    jne fail
    api 3
    cmp $6,%eax
    jne fail
    release %r14
    test %rax,%rax
    jnz fail
    release %r14                   # reject a double free before reuse
    cmp %r14,%rax
    jne fail
    api 3
    cmp $6,%eax
    jne fail
    available
    cmp %r13,%rax
    jne fail
    mov $12,%ebp
    alloc 0x40,4096
    cmp %r14,%rax                  # the same real units are reusable
    jne fail
    mov %rax,%rsi
    mov $4096,%ecx
check_zero:
    cmpb $0,(%rsi)
    jne fail
    inc %rsi
    loop check_zero
    mov %r14,%rcx
    api 8                           # cannot GlobalFree local ownership
    cmp %r14,%rax
    jne fail
    api 5
    mov %rax,%r15
    mov %rax,%rcx
    xor %edx,%edx
    mov %r14,%r8
    api 7                           # cannot HeapFree local ownership
    test %eax,%eax
    jnz fail
    release %r14
    test %rax,%rax
    jnz fail
    mov %r15,%rcx
    xor %edx,%edx
    mov $32,%r8d
    api 6
    test %rax,%rax
    jz fail
    mov %rax,%r14
    release %r14                   # cannot LocalFree HeapAlloc ownership
    cmp %r14,%rax
    jne fail
    mov %r15,%rcx
    xor %edx,%edx
    mov %r14,%r8
    api 7
    test %eax,%eax
    jz fail
    mov $13,%ebp
    alloc 2,32                      # movable refused, never returned as pointer
    test %rax,%rax
    jnz fail
    api 3
    cmp $50,%eax
    jne fail
    alloc 0,0x7fffffff              # cannot conjure units beyond the map
    test %rax,%rax
    jnz fail
    api 3
    cmp $8,%eax
    jne fail
    xor %ebx,%ebx
    release %rbx                   # NULL is a documented no-op
    test %rax,%rax
    jnz fail
    available
    cmp %r13,%rax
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
receipt: .ascii "LocalAlloc/LocalFree: zeroing, real arena accounting and ownership passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'LOCALMEM', ASM,
        (b'ExitProcess', b'LocalAlloc', b'LocalFree', b'GetLastError',
         b'GlobalMemoryStatusEx', b'GetProcessHeap', b'HeapAlloc', b'HeapFree',
         b'GlobalFree'))


if __name__ == '__main__':
    run_fixture(fixture, 'localmem.exe', RECEIPT, __doc__)
