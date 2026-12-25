#!/usr/bin/env python3
"""Verify Flow's two current-process NT queries in a source-built offline guest."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro query handle, cls, size
    mov $\handle,%rcx
    mov $\cls,%edx
    lea 0(%r12),%r8
    mov $\size,%r9d
    lea 56(%r12),%rax
    mov %rax,32(%rsp)
    extcall 0x21e8                   # ntdll!NtQueryInformationProcess
.endm
_start:
    sub $40,%rsp
    movabs $0x500000003000,%r12
    movl $0xcafebabe,48(%r12)        # canary after PROCESS_BASIC_INFORMATION
    mov $4321,%ecx
    extcall 0x21a0                   # SetLastError
    query -1,0,48                    # ProcessBasicInformation
    test %eax,%eax
    jne bad_basic
    extcall 0x21a8                   # GetLastError
    cmp $4321,%eax
    jne bad_basic
    cmpl $259,0(%r12)                # STILL_ACTIVE
    jne bad_basic
    mov %gs:0x60,%rax
    cmp %rax,8(%r12)
    jne bad_basic
    cmpq $1,16(%r12)
    jne bad_basic
    cmpl $8,24(%r12)
    jne bad_basic
    extcall 0x2198                   # GetCurrentProcessId
    cmp %rax,32(%r12)
    jne bad_basic
    cmpq $0,40(%r12)                 # no Windows parent
    jne bad_basic
    cmpl $0xcafebabe,48(%r12)
    jne bad_basic
    cmpl $48,56(%r12)
    jne bad_basic
    query -1,26,8                    # ProcessWow64Information; native guest
    test %eax,%eax
    jne bad_arch
    cmpq $0,0(%r12)
    jne bad_arch
    cmpl $8,56(%r12)
    jne bad_arch
    movq $12345,0(%r12)
    movl $0,56(%r12)
    query -1,26,7
    cmp $0xc0000004,%eax             # STATUS_INFO_LENGTH_MISMATCH
    jne bad_args
    cmpq $12345,0(%r12)
    jne bad_args
    cmpl $8,56(%r12)
    jne bad_args
    query 0,26,8
    cmp $0xc0000008,%eax             # STATUS_INVALID_HANDLE
    jne bad_args
    query -1,99,8
    cmp $0xc0000003,%eax             # STATUS_INVALID_INFO_CLASS
    jne bad_args
    mov $-1,%rcx
    mov $26,%edx
    lea 0(%r12),%r8
    mov $8,%r9d
    lea readonly(%rip),%rax
    mov %rax,32(%rsp)                # Read-only ReturnLength must block all output
    extcall 0x21e8
    cmp $0xc0000005,%eax             # STATUS_ACCESS_VIOLATION
    jne bad_args
    cmpq $12345,0(%r12)
    jne bad_args
    mov $-1,%rcx
    mov $26,%edx
    xor %r8d,%r8d
    mov $8,%r9d
    movq $0,32(%rsp)                 # optional ReturnLength omitted
    extcall 0x21e8
    cmp $0xc0000005,%eax
    jne bad_args
    mov $-1,%rcx
    mov $26,%edx
    lea 0(%r12),%r8
    mov $8,%r9d
    movq $0,32(%rsp)
    extcall 0x21e8
    test %eax,%eax
    jne bad_args
    cmpq $0,0(%r12)
    jne bad_args
    mov $-11,%ecx
    extcall 0x2188                   # GetStdHandle(stdout)
    mov %rax,%rcx
    lea message(%rip),%rdx
    mov $(message_end-message),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x2190                   # WriteConsoleA
    test %eax,%eax
    jz bad_report
    mov $37,%ecx
    jmp exit
bad_basic:  mov $11,%ecx; jmp exit
bad_arch:   mov $12,%ecx; jmp exit
bad_args:   mov $13,%ecx; jmp exit
bad_report: mov $14,%ecx
exit:
    extcall 0x2180                   # ExitProcess
    ud2
readonly: .long 0
message: .ascii "NT process queries: own PID, PEB, native x64 and error paths passed"
message_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'NTQRYTST', SRC,
        (b'ExitProcess', b'GetStdHandle', b'WriteConsoleA', b'GetCurrentProcessId',
         b'SetLastError', b'GetLastError'), ntdll=(b'NtQueryInformationProcess',))


if __name__ == '__main__':
    run_fixture(fixture, 'ntqrytst.exe',
                'NT process queries: own PID, PEB, native x64 and error paths passed', __doc__)
