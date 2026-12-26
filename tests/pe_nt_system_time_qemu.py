#!/usr/bin/env python3
"""Check native boot and current time from the guest's real CMOS RTC."""
from datetime import datetime

from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RTC_BASE = '2024-02-29T14:20:00'
RECEIPT = 'Native system time: stable boot timestamp and advancing RTC verified'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro query len, status=0, buf=32, out=0, kind=3
    mov $\kind,%ecx
.if \buf < 0
    xor %edx,%edx
.else
    lea \buf(%r12),%rdx
.endif
    mov $\len,%r8d
.if \out < 0
    xor %r9d,%r9d
.else
    lea \out(%r12),%r9
.endif
    api 13
    cmp $\status,%eax
    jne fail
.endm
_start:
    sub $40,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    movl $-1,8(%r12)
    movq $-1,32(%r12)
    movq $-1,56(%r12)
    query 0,0,-1
    cmpl $0,(%r12)
    jne fail
    cmpq $-1,32(%r12)
    jne fail
    query 24
    cmpl $24,(%r12)
    jne fail
    cmpq $-1,56(%r12)
    jne fail
    mov 32(%r12),%r13               # save boot timestamp
    mov 40(%r12),%r14               # save first wall reading
    movabs $BASE,%rax
    cmp %rax,%r13
    jb fail
    movabs $LIMIT,%rax
    cmp %rax,%r14
    ja fail
    cmp %r13,%r14
    jb fail

    mov $12,%ebp
    mov $1300,%ecx
    api 1                           # Sleep at least one RTC second
    movl $0x4321,%ecx
    api 3                           # SetLastError
    movl $0x12344321,80(%r12)
    query 48
    cmpl $48,(%r12)
    jne fail
    cmp %r13,32(%r12)
    jne fail
    cmp %r14,40(%r12)
    jbe fail
    lea 88(%r12),%rcx
    api 2                           # Win32 GetSystemTimeAsFileTime
    mov 88(%r12),%rax
    sub 40(%r12),%rax
    cmp $20000000,%rax               # a read may straddle an RTC tick
    ja fail
    cmpq $0,48(%r12)                 # UTC clock, no timezone bias
    jne fail
    cmpq $0,56(%r12)                 # timezone ID and reserved word
    jne fail
    cmpq $0,64(%r12)                 # no boot-time adjustment
    jne fail
    cmpq $0,72(%r12)                 # no suspend clock adjustment
    jne fail
    cmpl $0x12344321,80(%r12)
    jne fail
    mov $0x4321,%ecx
    api 3
    query 48,0,32,-1
    api 4                           # native call leaves Win32 error alone
    cmp $0x4321,%eax
    jne fail

    mov $13,%ebp
    movq $-1,32(%r12)
    movl $-1,(%r12)
    query 49,0xc0000004
    cmpl $0,(%r12)
    jne fail
    movl $-1,(%r12)
    query 48,0xc0000005,480
    query 48,0xc0000005,32,510
    query 48,0xc000000d,32,64
    query 48,0xc0000003,32,0,0
    cmpq $-1,32(%r12)
    jne fail
    cmpl $-1,(%r12)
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
receipt: .ascii "Native system time: stable boot timestamp and advancing RTC verified"
receipt_end:
'''


def fixture(folder):
    delta = datetime.fromisoformat(RTC_BASE) - datetime(1601, 1, 1)
    base = (delta.days * 86400 + delta.seconds) * 10_000_000
    return build_kernel32_fixture(folder, 'NTSYSTIM', SRC,
        (b'ExitProcess', b'Sleep', b'GetSystemTimeAsFileTime', b'SetLastError', b'GetLastError'),
        (f'BASE={base}', f'LIMIT={base + 120 * 10_000_000}'),
        ntdll=(b'NtQuerySystemInformation',), text_size=1536)


if __name__ == '__main__':
    run_fixture(fixture, 'ntsystim.exe', RECEIPT, __doc__, rtc_base=RTC_BASE)
