#!/usr/bin/env python3
"""Check native Win32 SYSTEM_INFO against guest CPUID and live allocation placement."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'SYSTEM_INFO: native CPUID, address bounds and live allocation granularity passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro alloc dest
    xor %ecx,%ecx
    mov $1,%edx
    mov $0x3000,%r8d
    mov $4,%r9d
    api 4
    test %rax,%rax
    jz fail
    mov %rax,\dest
.endm
.macro release src
    mov \src,%rcx
    xor %edx,%edx
    mov $0x8000,%r8d
    api 5
    test %eax,%eax
    jz fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    movq $-1,48(%r12)
    movq $-1,112(%r12)
    mov %r12,%rcx
    api 1
    lea 64(%r12),%rcx
    api 2
    mov %r12,%rsi
    lea 64(%r12),%rdi
    mov $6,%ecx
    cld
    repe cmpsq
    jne fail
    cmpq $-1,48(%r12)
    jne fail
    cmpq $-1,112(%r12)
    jne fail
    cmpl $9,(%r12)               # architecture and reserved word
    jne fail
    cmpl $4096,4(%r12)
    jne fail
    cmpq $1,24(%r12)             # scheduler's CPU mask
    jne fail
    cmpl $1,32(%r12)
    jne fail
    cmpl $8664,36(%r12)
    jne fail
    lea _start(%rip),%rax
    cmp 8(%r12),%rax
    jb fail
    cmp 16(%r12),%rsp
    ja fail
    mov $12,%ebp
    mov $1,%eax
    cpuid
    mov %eax,%ebx
    shr $8,%eax
    and $15,%eax
    mov %eax,%ecx
    mov %ebx,%edx
    shr $4,%edx
    and $15,%edx
    cmp $15,%ecx
    jne 1f
    mov %ebx,%edi
    shr $20,%edi
    and $255,%edi
    add %edi,%eax
    jmp 2f
1:
    cmp $6,%ecx
    jne 3f
2:
    mov %ebx,%edi
    shr $16,%edi
    and $15,%edi
    shl $4,%edi
    or %edi,%edx
3:
    cmpw 44(%r12),%ax
    jne fail
    and $15,%ebx
    shl $8,%edx
    or %ebx,%edx
    cmpw 46(%r12),%dx
    jne fail
    mov $13,%ebp
    alloc %r13
    alloc %r14
    cmp 8(%r12),%r13
    jb fail
    cmp 16(%r12),%r14
    ja fail
    mov %r14,%rax
    sub %r13,%rax
    movl 40(%r12),%edx
    cmp %rdx,%rax
    jne fail
    dec %rdx
    test %r13,%rdx
    jne fail
    release %r13
    release %r14
    movq $-1,480(%r12)
    lea 480(%r12),%rcx
    api 1
    api 3
    cmp $998,%eax
    jne fail
    cmpq $-1,480(%r12)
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
receipt: .ascii "SYSTEM_INFO: native CPUID, address bounds and live allocation granularity passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'SYSINF', ASM, (
        b'ExitProcess', b'GetSystemInfo', b'GetNativeSystemInfo', b'GetLastError',
        b'VirtualAlloc', b'VirtualFree'), text_size=1536)


if __name__ == '__main__':
    run_fixture(fixture, 'sysinf.exe', RECEIPT, __doc__)
