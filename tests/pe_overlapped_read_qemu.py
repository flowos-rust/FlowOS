#!/usr/bin/env python3
"""Exercise real deferred Win32 reads in a source-built x64 PE, offline."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 deferred disk read: pending, data, event, EOF and close passed'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro open flags, access, disposition
    lea filename(%rip),%rcx
    mov $\access,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $\disposition,32(%rsp)
    movl $\flags,40(%rsp)
    movq $0,48(%rsp)
    api 1                      # CreateFileA
    cmp $-1,%rax
    je fail
.endm
.macro expect_error err
    test %eax,%eax
    jnz fail
    api 6                       # GetLastError
    cmp $\err,%eax
    jne fail
.endm
_start:
    sub $0x4158,%rsp
    movabs $0x500000003000,%r12 # x64 OVERLAPPED and output
    lea 256(%rsp),%rbx          # 16 KiB caller-owned data buffer
    mov $11,%ebp
    open 0x80,0x40000000,2
    mov %rax,%r13
    xor %ecx,%ecx
fill:
    mov %cl,(%rbx,%rcx)
    inc %ecx
    cmp $0x4000,%ecx
    jb fill
    lea 96(%r12),%r9
    call io_args
    movq $0,32(%rsp)
    api 2                       # WriteFile
    test %eax,%eax
    jz fail
    cmpl $0x4000,96(%r12)
    jne fail
    mov %r13,%rcx
    api 3                       # CloseHandle (flush)
    test %eax,%eax
    jz fail
    open 0x40000080,0x80000000,3
    mov %rax,%r13
    mov $12,%ebp
    xor %ecx,%ecx
    mov $1,%edx
    mov $1,%r8d                 # initial state is signaled
    xor %r9d,%r9d
    api 7                       # CreateEventA
    test %rax,%rax
    jz fail
    mov %rax,%r14
    mov %rax,24(%r12)
    movq $5,16(%r12)
    movb $0xfe,(%rbx)
    call submit
    cmpq $0x103,(%r12)          # STATUS_PENDING; no inline data copy
    jne fail
    cmpb $0xfe,(%rbx)
    jne fail
    movl $0x12345678,96(%r12)
    xor %r9d,%r9d
    call result_args
    api 5                       # GetOverlappedResult (poll only)
    expect_error 996
    cmpl $0x12345678,96(%r12)
    jne fail
    mov %r14,%rcx
    xor %edx,%edx
    api 8                       # WaitForSingleObject, zero timeout
    cmp $258,%eax               # the initially signaled event was reset
    jne fail
    mov $13,%ebp
    mov $1,%r9d
    call result_args
    api 5                       # GetOverlappedResult (wait)
    test %eax,%eax
    jz fail
    cmpl $0x3ffb,96(%r12)       # request straddles EOF
    jne fail
    cmpq $0,(%r12)
    jne fail
    cmpq $0x3ffb,8(%r12)
    jne fail
    cmpq $5,16(%r12)            # 64-bit offset not overwritten
    jne fail
    cmp %r14,24(%r12)           # event field not overwritten
    jne fail
    xor %ecx,%ecx
verify:
    lea 5(%rcx),%eax
    cmp %al,(%rbx,%rcx)
    jne fail
    inc %ecx
    cmp $0x3ffb,%ecx
    jb verify
    mov %r14,%rcx
    xor %edx,%edx
    api 8
    test %eax,%eax              # completion signaled the manual event
    jnz fail
    mov $14,%ebp
    movabs $0x100000000,%rax
    mov %rax,16(%r12)
    call submit
    mov %r14,%rcx
    mov $2000,%edx
    api 8                       # worker completes without a result call
    test %eax,%eax
    jnz fail
    xor %r9d,%r9d
    call result_args
    api 5
    expect_error 38             # ERROR_HANDLE_EOF, not a low-32-bit read
    cmpl $0,96(%r12)
    jne fail
    movl $0xc0000011,%eax
    cmp %rax,(%r12)
    jne fail
    cmpb $5,(%rbx)
    jne fail
    mov $15,%ebp
    lea 32(%r12),%rdx           # never submitted structure
    mov %r13,%rcx
    lea 96(%r12),%r8
    xor %r9d,%r9d
    api 5
    expect_error 87
    movq $0,16(%r12)
    call submit
    mov %r13,%rcx
    api 3
    test %eax,%eax
    jz fail
    movl $0xc0000120,%eax
    cmp %rax,(%r12)             # canceled, not reported as completed data
    jne fail
    xor %r9d,%r9d
    call result_args
    api 5
    expect_error 6
    mov $16,%ebp
    mov $-11,%ecx
    api 9                       # GetStdHandle
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(end_receipt-receipt),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    api 10                      # WriteConsoleA
    test %eax,%eax
    jz fail
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0                       # ExitProcess
    ud2
io_args:
    mov %r13,%rcx
    mov %rbx,%rdx
    mov $0x4000,%r8d
    ret
result_args:
    mov %r13,%rcx
    mov %r12,%rdx
    lea 96(%r12),%r8
    ret
submit:
    sub $40,%rsp
    call io_args
    xor %r9d,%r9d               # count is queried separately
    mov %r12,32(%rsp)
    api 4                       # ReadFile
    expect_error 997
    add $40,%rsp
    ret
filename: .asciz "OVREAD.BIN"
receipt: .ascii "Win32 deferred disk read: pending, data, event, EOF and close passed"
end_receipt:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'OVRTEST', SRC,
        (b'ExitProcess', b'CreateFileA', b'WriteFile', b'CloseHandle', b'ReadFile',
         b'GetOverlappedResult', b'GetLastError', b'CreateEventA',
         b'WaitForSingleObject', b'GetStdHandle', b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'ovrtest.exe', RECEIPT, __doc__)
