#!/usr/bin/env python3
"""Verify actual GetFinalPathNameByHandleW paths and guarded reopen in QEMU."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

import sys

ASCII_RECEIPT = 'Win32 final path: buffer, names, errors and reopen passed'
UNICODE_RECEIPT = 'Win32 final path: nested Arabic LFN and short alias passed'
SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro query size, flags, output
    mov %r13,%rcx
    lea \output(%r12),%rdx
    mov $\size,%r8d
    mov $\flags,%r9d
    extcall 0x2190
.endm
_start:
    sub $72,%rsp
    movabs $0x500000003000,%r12
    .ifndef UNICODE
    # Open this actual executable through different letter casing.
    lea input(%rip),%rcx
    mov $0x80000000,%edx
    mov $1,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    extcall 0x2188
    cmp $-1,%rax
    je bad_open
    mov %rax,%r13
    movl $0xdeadbeef,(%r12)
    query 0,0,0
    cmp $20,%eax                   # 7-prefix + 12-name + NUL
    jne bad_size
    query 19,0,0
    cmp $20,%eax
    jne bad_size
    cmpl $0xdeadbeef,(%r12)
    jne bad_size
    query 20,0,0
    cmp $19,%eax
    jne bad_name
    lea expected(%rip),%rsi
    mov %r12,%rdi
    mov $40,%ecx
    repe cmpsb
    jne bad_name
    query 20,8,0
    cmp $19,%eax                   # FILE_NAME_OPENED
    jne bad_name
    cmpw $102,14(%r12)             # lowercase f (not canonical F)
    jne bad_name
    query 20,4,0
    cmp $13,%eax                   # VOLUME_NAME_NONE
    jne bad_name
    cmpw $92,(%r12)
    jne bad_name
    cmpw $70,2(%r12)
    jne bad_name
    cmpw $0,26(%r12)
    jne bad_name
    query 20,9,0                  # FILE_NAME_OPENED | VOLUME_NAME_GUID
    test %eax,%eax
    jnz bad_error
    extcall 0x21a8
    cmp $50,%eax
    jne bad_error
    query 20,2,0                  # VOLUME_NAME_NT unsupported
    test %eax,%eax
    jnz bad_error
    extcall 0x21a8
    cmp $50,%eax
    jne bad_error
    query 20,16,0                 # invalid flag
    test %eax,%eax
    jnz bad_error
    extcall 0x21a8
    cmp $87,%eax
    jne bad_error
    mov %r13,%rcx
    lea expected(%rip),%rdx        # executable section is read-only
    mov $20,%r8d
    xor %r9d,%r9d
    extcall 0x2190
    test %eax,%eax
    jnz bad_error
    extcall 0x21a8
    cmp $998,%eax
    jne bad_error
    query 20,0,500                 # extends beyond data section
    test %eax,%eax
    jnz bad_error
    extcall 0x21a8
    cmp $998,%eax
    jne bad_error
    query 20,0,0
    cmp $19,%eax
    jne bad_name
    # CreateFileW opens the verbatim absolute path returned by the API.
    mov %r12,%rcx
    mov $0x80000000,%edx
    mov $1,%r8d
    xor %r9d,%r9d
    extcall 0x2188
    cmp $-1,%rax
    je bad_open
    mov %rax,%rcx
    extcall 0x2198
    test %eax,%eax
    jz bad_open
    mov %r13,%rcx
    extcall 0x2198
    test %eax,%eax
    jz bad_open
    query 20,0,0                   # stale closed handle
    test %eax,%eax
    jnz bad_error
    extcall 0x21a8
    cmp $6,%eax
    jne bad_error
    .else
    # A real nested FAT long Arabic name, opened through its
    # lower-case FAT short alias, verifies UTF-16 and components are normalized.
    lea folder(%rip),%rcx
    xor %edx,%edx
    extcall 0x21b0                # CreateDirectoryW
    test %eax,%eax
    jz bad_unicode
    lea arabic(%rip),%rcx
    mov $0x40000000,%edx
    mov $1,%r8d
    xor %r9d,%r9d
    movq $1,32(%rsp)              # CREATE_NEW
    extcall 0x2188
    cmp $-1,%rax
    je bad_unicode
    mov %rax,%rcx
    extcall 0x2198
    test %eax,%eax
    jz bad_unicode
    lea arabic_alias(%rip),%rcx
    mov $0x80000000,%edx
    mov $1,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    extcall 0x2188
    cmp $-1,%rax
    je bad_unicode
    mov %rax,%r13
    query 64,0,0
    cmp $28,%eax                 # 7-prefix + 21-component units
    jne bad_unicode
    lea arabic_final(%rip),%rsi
    mov %r12,%rdi
    mov $58,%ecx
    repe cmpsb
    jne bad_unicode
    query 64,8,0
    cmp $25,%eax                   # 7-prefix + 7-folder + 11-alias
    jne bad_unicode
    lea alias_final(%rip),%rsi
    mov %r12,%rdi
    mov $52,%ecx
    repe cmpsb
    jne bad_unicode
    mov %r13,%rcx
    extcall 0x2198
    test %eax,%eax
    jz bad_unicode
    .endif
    mov $-11,%ecx
    extcall 0x21a0
    mov %rax,%rcx
    lea message(%rip),%rdx
    mov $(message_end-message),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x21b8
    test %eax,%eax
    jz bad_report
    mov $37,%ecx
    jmp exit
bad_open: mov $11,%ecx; jmp exit
bad_size: mov $12,%ecx; jmp exit
bad_name: mov $13,%ecx; jmp exit
bad_error: mov $14,%ecx; jmp exit
bad_unicode: mov $15,%ecx; jmp exit
bad_report: mov $16,%ecx
exit:
    extcall 0x2180
    ud2
    .ifndef UNICODE
input: .short 102,105,110,97,108,112,97,116,46,101,120,101,0
expected: .short 92,92,63,92,67,58,92,70,73,78,65,76,80,65,84,46,69,88,69,0
    .else
folder: .short 70,79,76,68,69,82,0
arabic: .short 70,111,108,100,101,114,92,77,105,120,101,100,32,1587,1604,1575,1605,46,116,120,116,0
arabic_alias: .short 102,111,108,100,101,114,92,109,105,120,101,100,126,49,46,116,120,116,0
alias_final: .short 92,92,63,92,67,58,92,102,111,108,100,101,114,92,109,105,120,101,100,126,49,46,116,120,116,0
arabic_final: .short 92,92,63,92,67,58,92,70,79,76,68,69,82,92,77,105,120,101,100,32,1587,1604,1575,1605,46,116,120,116,0
    .endif
    .ifndef UNICODE
message: .ascii "Win32 final path: buffer, names, errors and reopen passed"
    .else
message: .ascii "Win32 final path: nested Arabic LFN and short alias passed"
    .endif
message_end:
'''


def fixture(folder, unicode=False):
    return build_kernel32_fixture(folder, 'FINALPAT', SRC,
        (b'ExitProcess', b'CreateFileW', b'GetFinalPathNameByHandleW',
         b'CloseHandle', b'GetStdHandle', b'GetLastError', b'CreateDirectoryW',
         b'WriteConsoleA'), ('UNICODE=1',) if unicode else ())


if __name__ == '__main__':
    unicode = '--unicode' in sys.argv
    if unicode:
        sys.argv.remove('--unicode')
    run_fixture(lambda folder: fixture(folder, unicode), 'finalpat.exe',
                UNICODE_RECEIPT if unicode else ASCII_RECEIPT, __doc__)
