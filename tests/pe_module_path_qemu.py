#!/usr/bin/env python3
"""Verify the UTF-16 module and process image paths in an offline Win32 guest."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
_start:
    sub $40,%rsp
    movabs $0x500000003000,%r12
    movw $0xbeef,94(%r12)
    xor %ecx,%ecx
    lea 0(%r12),%rdx
    mov $64,%r8d
    extcall 0x2188                  # GetModuleFileNameA baseline
    cmp $14,%eax                    # C:\MODPATH.EXE (or its original case)
    jne bad_path
    mov %rax,%r13
    xor %ecx,%ecx
    lea 64(%r12),%rdx
    mov $64,%r8d
    extcall 0x2190                  # GetModuleFileNameW
    cmp %r13,%rax
    jne bad_path
    cmpw $67,64(%r12)               # C:\
    jne bad_path
    cmpw $58,66(%r12)
    jne bad_path
    cmpw $92,68(%r12)
    jne bad_path
    xor %r11d,%r11d
compare_ansi:
    movzbl (%r12,%r11),%eax
    cmp %ax,64(%r12,%r11,2)
    jne bad_path
    inc %r11
    cmp %r13,%r11
    jbe compare_ansi                # include the NUL
    xor %ecx,%ecx
    lea 64(%r12),%rdx
    mov %r13d,%r8d                   # exactly short by the NUL
    extcall 0x2190
    cmp %r13,%rax
    jne bad_trunc
    cmpw $0,62(%r12,%r13,2)
    jne bad_trunc
    cmpw $0,64(%r12,%r13,2)          # the prior full-path NUL is still there
    jne bad_trunc
    cmpw $0xbeef,94(%r12)
    jne bad_trunc
    extcall 0x21a0                  # GetLastError
    cmp $122,%eax
    jne bad_trunc
    xor %ecx,%ecx
    lea 224(%r12),%rdx
    mov $1,%r8d
    movl $0xfeed1234,224(%r12)
    extcall 0x2190
    cmp $1,%eax
    jne bad_trunc
    cmpl $0xfeed0000,224(%r12)
    jne bad_trunc
    lea dll(%rip),%rcx
    extcall 0x21a8                  # GetModuleHandleA
    test %rax,%rax
    jz bad_path
    mov %rax,%rcx
    lea 64(%r12),%rdx
    mov $64,%r8d
    extcall 0x2190
    cmp $9,%eax                     # NTDLL.DLL (built-in, no disk path)
    jne bad_path
    lea dll_w(%rip),%rdi
    lea 64(%r12),%rsi
    mov $20,%ecx
    repe cmpsb
    jne bad_path
    mov $1,%ecx
    lea 64(%r12),%rdx
    mov $64,%r8d
    extcall 0x2190
    test %eax,%eax
    jnz bad_args
    extcall 0x21a0
    cmp $126,%eax                   # ERROR_MOD_NOT_FOUND
    jne bad_args
    extcall 0x21b0                  # GetCurrentProcess
    mov %rax,%r14
    mov %rax,%rcx
    xor %edx,%edx
    lea 64(%r12),%r8
    lea 200(%r12),%r9
    movl $64,200(%r12)
    extcall 0x2198                  # QueryFullProcessImageNameW
    test %eax,%eax
    jz bad_query
    cmp %r13d,200(%r12)
    jne bad_query
    xor %r11d,%r11d
compare_query:
    movzbl (%r12,%r11),%eax
    cmp %ax,64(%r12,%r11,2)
    jne bad_query
    inc %r11
    cmp %r13,%r11
    jbe compare_query
    mov %r14,%rcx
    xor %edx,%edx
    lea 224(%r12),%r8
    lea 200(%r12),%r9
    mov %r13d,200(%r12)
    movl $0x12345678,224(%r12)
    extcall 0x2198                  # short Query... destination is untouched
    test %eax,%eax
    jnz bad_query
    cmp %r13d,200(%r12)
    jne bad_query
    cmpl $0x12345678,224(%r12)
    jne bad_query
    extcall 0x21a0
    cmp $122,%eax
    jne bad_query
    mov %r14,%rcx
    mov $1,%edx                      # no native NT path namespace
    lea 224(%r12),%r8
    lea 200(%r12),%r9
    extcall 0x2198
    test %eax,%eax
    jnz bad_args
    extcall 0x21a0
    cmp $50,%eax
    jne bad_args
    mov %r14,%rcx
    xor %edx,%edx
    lea 224(%r12),%r8
    lea readonly(%rip),%r9            # read-only in/out size must prevent write
    extcall 0x2198
    test %eax,%eax
    jnz bad_args
    cmpl $0x12345678,224(%r12)
    jne bad_args
    extcall 0x21a0
    cmp $998,%eax                     # ERROR_NOACCESS
    jne bad_args
    mov $-11,%ecx
    extcall 0x21b8                    # GetStdHandle(stdout)
    mov %rax,%rcx
    lea message(%rip),%rdx
    mov $(message_end-message),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x21c0                    # WriteConsoleA
    test %eax,%eax
    jz bad_report
    mov $37,%ecx
    jmp exit
bad_path:   mov $11,%ecx; jmp exit
bad_trunc:  mov $12,%ecx; jmp exit
bad_query:  mov $13,%ecx; jmp exit
bad_args:   mov $14,%ecx; jmp exit
bad_report: mov $15,%ecx
exit:
    extcall 0x2180                    # ExitProcess
    ud2
dll: .asciz "NTDLL.DLL"
dll_w: .short 78,84,68,76,76,46,68,76,76,0
readonly: .long 64
message: .ascii "Win32 wide paths: module and process image names, truncation and errors passed"
message_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'MODPATH', SRC,
        (b'ExitProcess', b'GetModuleFileNameA', b'GetModuleFileNameW', b'QueryFullProcessImageNameW',
         b'GetLastError', b'GetModuleHandleA', b'GetCurrentProcess', b'GetStdHandle', b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'modpath.exe',
                'Win32 wide paths: module and process image names, truncation and errors passed', __doc__)
