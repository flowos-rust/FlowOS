#!/usr/bin/env python3
"""Verify the Win32 SYSTEMTIME clock views against a fixed QEMU RTC date."""
from datetime import datetime

from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RTC_BASE = '2024-02-29T14:20:00'
SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro check_calendar at
    cmpw $2024,\at(%r12)
    jne wrong_calendar
    cmpw $2,\at+2(%r12)
    jne wrong_calendar
    cmpw $WEEKDAY,\at+4(%r12)
    jne wrong_calendar
    cmpw $29,\at+6(%r12)
    jne wrong_calendar
    cmpw $14,\at+8(%r12)
    jne wrong_calendar
    cmpw $0,\at+14(%r12)            # whole-second firmware RTC
    jne wrong_calendar
.endm
_start:
    sub $40,%rsp
    movabs $0x500000003000,%r12
    movl $0xdeadbeef,16(%r12)
    movl $0xabcdef40,48(%r12)
    lea 0(%r12),%rcx
    extcall 0x2188                   # GetSystemTime
    check_calendar 0
    cmpl $0xdeadbeef,16(%r12)
    jne wrong_calendar
    lea 32(%r12),%rcx
    extcall 0x2190                   # GetLocalTime (Flow's local view is UTC)
    check_calendar 32
    cmpl $0xabcdef40,48(%r12)
    jne wrong_calendar
    lea 0(%r12),%rcx
    lea 64(%r12),%rdx
    extcall 0x2198                   # SystemTimeToFileTime
    test %eax,%eax
    jz wrong_time
    lea 32(%r12),%rcx
    lea 72(%r12),%rdx
    extcall 0x2198
    test %eax,%eax
    jz wrong_time
    lea 80(%r12),%rcx
    extcall 0x21a0                   # GetSystemTimeAsFileTime
    movabs $EPOCH,%rax
    mov 64(%r12),%rdx
    cmp %rax,%rdx
    jb wrong_time
    movabs $LIMIT,%rax
    cmp %rax,%rdx
    ja wrong_time
    cmp 72(%r12),%rdx               # local then raw UTC, both nondecreasing in this VM
    ja wrong_time
    mov 80(%r12),%rax
    cmp 72(%r12),%rax
    jb wrong_time
    sub %rdx,%rax
    cmp $20000000,%rax              # allow an RTC boundary between snapshots
    ja wrong_time
    lea readonly(%rip),%rcx
    extcall 0x2188
    extcall 0x21a8                   # GetLastError
    cmp $998,%eax                    # ERROR_NOACCESS
    jne wrong_args
    xor %ecx,%ecx
    extcall 0x2190
    extcall 0x21a8
    cmp $998,%eax
    jne wrong_args
    mov $-11,%ecx
    extcall 0x21b0                   # GetStdHandle(stdout)
    mov %rax,%rcx
    lea message(%rip),%rdx
    mov $(message_end-message),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x21b8                   # WriteConsoleA
    test %eax,%eax
    jz wrong_report
    mov $37,%ecx
    jmp exit
wrong_calendar: mov $11,%ecx; jmp exit
wrong_time:     mov $12,%ecx; jmp exit
wrong_args:     mov $13,%ecx; jmp exit
wrong_report:   mov $14,%ecx
exit:
    extcall 0x2180                   # ExitProcess
    ud2
readonly: .quad 0,0
message: .ascii "Win32 clock: UTC and local views match the fixed leap-day RTC"
message_end:
'''


def fixture(folder):
    fixed = datetime.fromisoformat(RTC_BASE)
    delta = fixed - datetime(1601, 1, 1)
    ticks = (delta.days * 86400 + delta.seconds) * 10_000_000
    return build_kernel32_fixture(folder, 'CLOCKTST', SRC,
        (b'ExitProcess', b'GetSystemTime', b'GetLocalTime', b'SystemTimeToFileTime',
         b'GetSystemTimeAsFileTime', b'GetLastError', b'GetStdHandle', b'WriteConsoleA'),
        (f'WEEKDAY={(fixed.weekday() + 1) % 7}', f'EPOCH={ticks}',
         f'LIMIT={ticks + 120 * 10_000_000}'))


if __name__ == '__main__':
    run_fixture(fixture, 'clocktst.exe',
                'Win32 clock: UTC and local views match the fixed leap-day RTC', __doc__,
                rtc_base=RTC_BASE)
