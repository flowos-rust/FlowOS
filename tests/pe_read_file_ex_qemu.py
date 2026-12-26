#!/usr/bin/env python3
"""Verify real ReadFileEx I/O and issuing-thread ring-3 callbacks offline."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'ReadFileEx: real deferred data, issuer callback, EOF and cancellation verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro wait handle, ms, alertable, expected
    mov \handle,%rcx
    mov $\ms,%edx
    mov $\alertable,%r8d
    api 4
    cmp $\expected,%eax
    jne fail
.endm
.macro submit n, ov=0
    mov %r13,%rcx
    mov %rbx,%rdx
    mov $\n,%r8d
    lea \ov(%r12),%r9
    lea callback(%rip),%rax
    mov %rax,32(%rsp)
    api 2
    test %eax,%eax
    jz fail
.endm
.macro err expected
    test %eax,%eax
    jnz fail
    api 5
    cmp $\expected,%eax
    jne fail
.endm
_start:
    sub $0x10058,%rsp
    lea 64(%rsp),%rbx                  # 64 KiB caller-owned buffer
    movabs $0x500000003000,%r12       # OVERLAPPED plus proof records
    mov $11,%ebp
    lea file(%rip),%rcx
    mov $0x80000000,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0x40000080,40(%rsp)
    movq $0,48(%rsp)
    api 1                            # CreateFileA(OVERLAPPED)
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    xor %ecx,%ecx
    mov $1,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    api 3                            # unsignaled manual event
    test %rax,%rax
    jz fail
    mov %rax,%r14
    mov %rax,64(%r12)
    mov %rax,24(%r12)                 # ReadFileEx is required to ignore hEvent
    movq $5,16(%r12)
    movb $0xfe,(%rbx)
    mov $0,%r15d
queue_ordinary:
    lea ordinary(%rip),%rcx
    mov $-2,%rdx
    mov %r15,%r8
    api 9
    test %eax,%eax
    jz fail
    inc %r15d
    cmp $7,%r15d
    jne queue_ordinary
    submit 0x4000                   # reserves the last APC slot
    lea ordinary(%rip),%rcx
    mov $-2,%rdx
    mov $7,%r8d
    api 9
    err 8                           # ordinary APCs cannot take reserved space
    cmpq $0x103,(%r12)
    jne fail
    cmpb $0xfe,(%rbx)
    jne fail
    mov $30,%r15d
await_disk:
    wait %r14,100,0,258               # worker runs, nonalertable wait cannot dispatch
    cmpq $0x103,(%r12)
    jne disk_done
    dec %r15d
    jnz await_disk
    jmp fail
disk_done:
    cmpq $0,(%r12)
    jne fail
    cmpq $0x4000,8(%r12)
    jne fail
    cmpq $0,88(%r12)
    jne fail
    cmpq $0,112(%r12)
    jne fail
    cmp %r14,24(%r12)
    jne fail
    mov $12,%ebp
    xor %ecx,%ecx
    xor %edx,%edx
    lea sibling(%rip),%r8
    mov %r12,%r9
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    api 7                            # a second thread becomes alertable
    test %rax,%rax
    jz fail
    mov %rax,%r15
    wait %r15,2000,0,0
    cmpq $258,104(%r12)               # sibling waited without stealing the callback
    jne fail
    cmpq $0,88(%r12)
    jne fail
    cmp %r14,24(%r12)
    jne fail
    wait %r14,2000,1,192              # issuer alone receives WAIT_IO_COMPLETION
    cmpq $1,88(%r12)
    jne fail
    cmpq $7,112(%r12)
    jne fail
    cmpq $7,152(%r12)               # older user APCs ran before I/O completion
    jne fail
    cmpl $0,128(%r12)
    jne fail
    cmpl $0x4000,132(%r12)
    jne fail
    cmp %r12,136(%r12)
    jne fail
    mov %gs:0x48,%rax
    cmp %rax,144(%r12)
    jne fail
    wait %r14,0,1,258                 # neither a duplicate APC nor an hEvent signal
    xor %ecx,%ecx
verify:
    lea 5(%rcx),%eax
    cmp %al,(%rbx,%rcx)
    jne fail
    inc %ecx
    cmp $0x4000,%ecx
    jb verify
    mov $13,%ebp
    movabs $0x100000000,%rax
    mov %rax,16(%r12)
    submit 16
    wait %r14,2000,1,192
    cmpl $38,160(%r12)                # ERROR_HANDLE_EOF, not low-32-bit read
    jne fail
    cmpl $0,164(%r12)
    jne fail
    cmp %r12,168(%r12)
    jne fail
    cmpq $2,88(%r12)
    jne fail
    mov $14,%ebp
    movq $-3,56(%r12)                 # an invalid hEvent must also be ignored
    submit 0x10000,32
    mov %r13,%rcx
    lea 32(%r12),%rdx
    api 6                            # CancelIoEx: still reports via issuer callback
    test %eax,%eax
    jz fail
    wait %r14,2000,1,192
    cmpl $995,192(%r12)
    jne fail
    cmpl $0,196(%r12)
    jne fail
    lea 32(%r12),%rax
    cmp %rax,200(%r12)
    jne fail
    cmpq $3,88(%r12)
    jne fail
    mov $15,%ebp
    mov %r13,%rcx
    mov %rbx,%rdx
    mov $1,%r8d
    lea 32(%r12),%r9
    lea 96(%r12),%rax                # no calls into writable data
    mov %rax,32(%rsp)
    api 2
    err 87
    submit 0x10000,32
    mov %r13,%rcx
    api 8                            # close cancels once without losing the APC
    test %eax,%eax
    jz fail
    wait %r14,2000,1,192
    cmpl $995,224(%r12)
    jne fail
    cmpq $4,88(%r12)
    jne fail
    wait %r14,0,1,258
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
sibling:
    push %rbx
    sub $32,%rsp
    mov %rcx,%rbx
    mov 64(%rbx),%rcx
    mov $50,%edx
    mov $1,%r8d
    api 4
    mov %rax,104(%rbx)
    add $32,%rsp
    pop %rbx
    xor %eax,%eax
    ret
ordinary:
    movabs $0x500000003000,%rax
    cmp %rcx,112(%rax)
    jne callback_done
    incq 112(%rax)
    ret
callback:
    movabs $0x500000003000,%rax
    mov 88(%rax),%r9
    cmp $8,%r9
    jae callback_done
    incq 88(%rax)
    shl $5,%r9
    lea 128(%rax,%r9),%r9
    mov %ecx,(%r9)
    mov %edx,4(%r9)
    mov %r8,8(%r9)
    mov 112(%rax),%rax
    mov %rax,24(%r9)
    mov %gs:0x48,%rax
    mov %rax,16(%r9)
callback_done:
    ret
file: .asciz "EXREAD.BIN"
receipt: .ascii "ReadFileEx: real deferred data, issuer callback, EOF and cancellation verified"
receipt_end:
'''


def fixture(folder):
    data = folder / 'EXREAD.BIN'
    data.write_bytes(bytes(range(256)) * 512)
    return build_kernel32_fixture(folder, 'REXTEST', ASM,
        (b'ExitProcess', b'CreateFileA', b'ReadFileEx', b'CreateEventA',
         b'WaitForSingleObjectEx', b'GetLastError', b'CancelIoEx',
         b'CreateThread', b'CloseHandle', b'QueueUserAPC'), text_size=1536), data


if __name__ == '__main__':
    run_fixture(fixture, 'rextest.exe', RECEIPT, __doc__)
