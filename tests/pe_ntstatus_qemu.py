#!/usr/bin/env python3
"""Verify actual ntdll status conversion and independent per-thread TEB fields."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'NTSTATUS conversion: real NT error, Win32 mappings and thread state verified'
ASM = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    mov $0x1357,%ecx
    extcall 0x2188                  # SetLastError
    lea examples(%rip),%r13
    lea examples_end(%rip),%r14
check:
    mov 0(%r13),%ecx
    extcall 0x21e8                  # RtlNtStatusToDosError
    cmp 4(%r13),%eax
    jne fail
    mov 0(%r13),%eax
    cmp %eax,%gs:0x1250             # raw NTSTATUS, not normalized or translated
    jne fail
    extcall 0x2190                  # GetLastError unchanged
    cmp $0x1357,%eax
    jne fail
    add $8,%r13
    cmp %r14,%r13
    jb check
    mov $12,%ebp
    mov $-1,%rcx
    xor %edx,%edx
    lea 32(%r12),%r8
    mov $1,%r9d
    movq $0,32(%rsp)
    extcall 0x21f0                  # actual NtQueryInformationProcess length failure
    cmp $0xc0000004,%eax
    jne fail
    mov %eax,%ecx
    extcall 0x21e8
    cmp $24,%eax
    jne fail
    cmpl $0xc0000004,%gs:0x1250
    jne fail
    extcall 0x2190
    cmp $0x1357,%eax
    jne fail
    lea library(%rip),%rcx
    extcall 0x2198                  # GetModuleHandleA
    test %rax,%rax
    jz fail
    mov %rax,%rcx
    lea symbol(%rip),%rdx
    extcall 0x21a0                  # GetProcAddress
    movabs $0x5000000021e8,%r11
    cmp (%r11),%rax                  # dynamic and static bindings name the same code
    jne fail
    mov $13,%ebp
    xor %ecx,%ecx
    xor %edx,%edx
    lea sibling(%rip),%r8
    mov %r12,%r9
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    extcall 0x21a8                  # CreateThread
    test %rax,%rax
    jz fail
    mov %rax,%rcx
    mov $3000,%edx
    extcall 0x21b0                  # WaitForSingleObject
    test %eax,%eax
    jnz fail
    cmpl $0xabc,0(%r12)
    jne fail
    cmpl $0xc0000004,%gs:0x1250     # sibling did not write main's TEB
    jne fail
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    extcall 0x2180
    ud2
sibling:
    push %rbx
    sub $32,%rsp
    mov %rcx,%rbx
    cmpl $0,%gs:0x1250
    jne sibling_done
    mov $0xc0000120,%ecx
    extcall 0x21e8
    cmp $995,%eax
    jne sibling_done
    cmpl $0xc0000120,%gs:0x1250
    jne sibling_done
    movl $0xabc,0(%rbx)
sibling_done:
    add $32,%rsp
    pop %rbx
    xor %eax,%eax
    ret
examples:
    .long 0,0, 0x102,1460, 0x103,997, 0x80000005,234
    .long 0xc0000003,87, 0xc0000005,998, 0xc0000008,6, 0xc0000011,38
    .long 0xc0000022,5, 0xc0000023,122, 0xc0000034,2, 0xc000003a,3
    .long 0xc0000054,33, 0xc000007f,112, 0xc00000bb,50, 0xc0000120,995
    .long 0xc000014b,109, 0xc0000185,1117, 0x80070005,5, 0xc0070006,6
    .long 0xd0000005,998, 0xe0ab1234,0xe0ab1234, 0xc1239876,317
examples_end:
library: .asciz "ntdll.dll"
symbol: .asciz "RtlNtStatusToDosError"
receipt: .ascii "NTSTATUS conversion: real NT error, Win32 mappings and thread state verified"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'NTERRTST', ASM,
        (b'ExitProcess', b'SetLastError', b'GetLastError', b'GetModuleHandleA',
         b'GetProcAddress', b'CreateThread', b'WaitForSingleObject'),
        ntdll=(b'RtlNtStatusToDosError', b'NtQueryInformationProcess'), text_size=1536)


if __name__ == '__main__':
    run_fixture(fixture, 'nterrtst.exe', RECEIPT, __doc__)
