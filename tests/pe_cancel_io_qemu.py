#!/usr/bin/env python3
"""Verify cancellation of real deferred disk requests across Win32 threads."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 I/O cancellation: scope and data checks passed'
NT_RECEIPT = 'Native I/O cancellation: sibling scope and separate status verified'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro native expected, out=144, selector=32
    mov %r13,%rcx
.if \selector < 0
    xor %edx,%edx
.else
    lea \selector(%r12),%rdx
.endif
    lea \out(%r12),%r8
    api 13                         # NtCancelIoFileEx (second DLL, RVA 0x21e8)
    cmp $\expected,%eax
    jne fail
.endm
.macro expect_error number
    test %eax,%eax
    jnz fail
    api 7                         # GetLastError
    cmp $\number,%eax
    jne fail
.endm
.macro open flags, access, disposition
    lea name(%rip),%rcx
    mov $\access,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $\disposition,32(%rsp)
    movq $\flags,40(%rsp)
    movq $0,48(%rsp)
    api 1                         # CreateFileA
    cmp $-1,%rax
    je fail
.endm
.macro submit ov, buffer
    lea \ov(%r12),%rcx
    mov \buffer(%r12),%rdx
    call submit_request
.endm
.macro result ov, wait
    lea \ov(%r12),%rdx
    mov $\wait,%r9d
    call request_result
.endm
_start:
    sub $0x30158,%rsp
    movabs $0x500000003000,%r12
    lea 256(%rsp),%rbx
    mov %rbx,120(%r12)
    lea 0x10000(%rbx),%rax
    mov %rax,128(%r12)
    lea 0x20000(%rbx),%rax
    mov %rax,136(%r12)
    mov $11,%ebp
    movl $0x4b534944,(%rbx)        # DISK data at the start
    movb $0xce,65535(%rbx)
    open 0x80,0x40000000,2
    mov %rax,%r13
    mov %r13,%rcx
    mov %rbx,%rdx
    mov $65536,%r8d
    lea 100(%r12),%r9
    movq $0,32(%rsp)
    api 2                         # WriteFile
    test %eax,%eax
    jz fail
    mov %r13,%rcx
    api 3                         # CloseHandle (flush)
    test %eax,%eax
    jz fail
    open 0x40000080,0x80000000,3
    mov %rax,%r13
    mov %rax,112(%r12)
    mov $12,%ebp
    submit 0,120
    mov %r13,%rcx
    api 5                         # CancelIo, own request
    test %eax,%eax
    jz fail
    mov $0xc0000120,%eax
    cmp %rax,(%r12)                # STATUS_CANCELLED
    jne fail
    result 0,0
    expect_error 995               # ERROR_OPERATION_ABORTED
    mov $13,%ebp
    xor %ecx,%ecx
    xor %edx,%edx
    lea sibling(%rip),%r8
    mov %r12,%r9
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    api 9                         # CreateThread
    test %rax,%rax
    jz fail
await_requests:
    mov $3,%eax
    int $0x80
    cmpl $1,96(%r12)
    jne await_requests
    mov %r13,%rcx
    api 5                         # must not cancel the other thread's work
    test %eax,%eax
    jz fail
    cmpq $0x103,32(%r12)
    jne fail
    cmpq $0x103,64(%r12)
    jne fail
.if NATIVE
    mov $0x4567,%ecx
    api 10                         # SetLastError
    native 0xc0000005,508          # 16-byte output crosses the writable .data range
    native 0xc000000d,32           # must not overwrite the request IOSB
    native 0xc000000d,64           # or a different pending request
    mov %r13,%rcx
    lea 32(%r12),%rdx
    mov 128(%r12),%r8              # overlaps a pending data buffer
    api 13
    cmp $0xc000000d,%eax
    jne fail
    cmpq $0x103,32(%r12)
    jne fail
    cmpq $0x103,64(%r12)
    jne fail
    movq $-1,144(%r12)
    movq $-1,152(%r12)
    native 0
    cmpq $0,144(%r12)
    jne fail
    cmpq $0,152(%r12)
    jne fail
    api 7                          # native path does not change Win32 last error
    cmp $0x4567,%eax
    jne fail
.else
    mov %r13,%rcx
    lea 32(%r12),%rdx
    api 6                         # CancelIoEx: only this sibling request
    test %eax,%eax
    jz fail
.endif
    result 32,0
    expect_error 995
    result 64,1                   # second sibling request still completes
    test %eax,%eax
    jz fail
    cmpl $65536,100(%r12)
    jne fail
    mov 136(%r12),%rax
    cmpl $0x4b534944,(%rax)
    jne fail
    cmpb $0xce,65535(%rax)
    jne fail
    mov $14,%ebp
.if NATIVE
    movq $-1,152(%r12)
    native 0xc0000225,144,-1       # no pending requests
    mov $0xc0000225,%eax
    cmp %rax,144(%r12)
    jne fail
    cmpq $0,152(%r12)
    jne fail
    submit 0,120
    native 0,144,-1                # NULL matches every pending request
    cmpq $0,144(%r12)
    jne fail
.else
    mov %r13,%rcx
    xor %edx,%edx
    api 6                         # no request left to cancel
    expect_error 1168
    submit 0,120
    mov %r13,%rcx
    xor %edx,%edx
    api 6                         # NULL matches all outstanding requests
    test %eax,%eax
    jz fail
.endif
    result 0,0
    expect_error 995
    movl $2,96(%r12)
.if NATIVE
    mov %r13,%rcx
    api 3
    test %eax,%eax
    jz fail
    native 0xc0000008,144,-1       # stale handle
    lea nt_receipt(%rip),%rdi
    mov $(nt_receipt_end-nt_receipt),%esi
.else
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
.endif
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
sibling:
    push %r12
    push %r13
    push %rbp
    sub $48,%rsp
    mov %rcx,%r12
    mov 112(%r12),%r13
    mov $21,%ebp
    submit 32,128
    submit 64,136
    movl $1,96(%r12)
await_main:
    mov $3,%eax
    int $0x80
    cmpl $2,96(%r12)
    jne await_main
    add $48,%rsp
    pop %rbp
    pop %r13
    pop %r12
    xor %eax,%eax
    ret
submit_request:
    sub $40,%rsp
    mov %rcx,32(%rsp)
    mov %r13,%rcx
    mov $65536,%r8d
    xor %r9d,%r9d
    api 4                         # ReadFile
    expect_error 997
    add $40,%rsp
    ret
request_result:
    sub $40,%rsp
    mov %r13,%rcx
    lea 100(%r12),%r8
    api 8                         # GetOverlappedResult
    add $40,%rsp
    ret
name: .asciz "IOCANCEL.BIN"
receipt: .ascii "Win32 I/O cancellation: scope and data checks passed"
receipt_end:
nt_receipt: .ascii "Native I/O cancellation: sibling scope and separate status verified"
nt_receipt_end:
'''


def fixture(folder, native=False):
    return build_kernel32_fixture(folder, 'NTCANCEL' if native else 'CANCELIO', SRC,
        (b'ExitProcess', b'CreateFileA', b'WriteFile', b'CloseHandle', b'ReadFile',
         b'CancelIo', b'CancelIoEx', b'GetLastError', b'GetOverlappedResult',
         b'CreateThread', b'SetLastError'), (f'NATIVE={int(native)}',),
        ntdll=(b'NtCancelIoFileEx',) if native else (), text_size=1536)


if __name__ == '__main__':
    import os
    if os.environ.get('FLOW_TEST_NT_CANCEL') == '1':
        run_fixture(lambda folder: fixture(folder, native=True), 'ntcancel.exe', NT_RECEIPT, __doc__)
    else:
        run_fixture(fixture, 'cancelio.exe', RECEIPT, __doc__)
