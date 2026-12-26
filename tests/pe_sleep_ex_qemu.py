#!/usr/bin/env python3
"""Verify SleepEx deadlines, thread-local APCs and deferred disk completion."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'SleepEx: tick deadline, zero yield, thread APC and real I/O verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro sleep_ex ms,mode,result
    mov $\ms,%ecx
    mov $\mode,%edx
    api 1
    cmp $\result,%eax
    jne fail
.endm
.macro apc target, record
    lea ordinary(%rip),%rcx
    mov \target,%rdx
    lea \record(%r12),%r8
    api 2
    test %eax,%eax
    jz fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    apc $-2,16
    apc $-2,32
    api 3                            # PIT-based GetTickCount
    mov %eax,%r13d
    sleep_ex 70,0,0                  # nonalertable timeout retains APCs
    api 3
    sub %r13d,%eax
    cmp $60,%eax
    jb fail
    cmpq $0,0(%r12)
    jne fail
    sleep_ex 0,1,192                 # alertable zero yields or drains pending APCs
    cmpq $2,0(%r12)
    jne fail
    cmpq $1,16(%r12)
    jne fail
    cmpq $2,32(%r12)
    jne fail
    mov %gs:0x48,%rax
    cmp %rax,24(%r12)
    jne fail
    cmp %rax,40(%r12)
    jne fail
    sleep_ex 0,1,0                   # empty queue has no phantom completion
    mov $12,%ebp
    api 3
    mov %eax,%r13d
    sleep_ex 110,1,0                 # finite alertable timeout with no callback
    api 3
    sub %r13d,%eax
    cmp $100,%eax
    jb fail
    xor %ecx,%ecx
    xor %edx,%edx
    lea sibling(%rip),%r8
    mov %r12,%r9
    movq $0,32(%rsp)
    lea 72(%r12),%rax
    mov %rax,40(%rsp)
    api 4                            # CreateThread
    test %rax,%rax
    jz fail
    mov %rax,%r14
    sleep_ex 150,0,0                 # let the sibling enter its infinite sleep
    cmpq $1,64(%r12)
    jne fail
    cmpq $-1,56(%r12)                # no timeout or spurious immediate return
    jne fail
    apc %r14,48
    mov %r14,%rcx
    mov $3000,%edx
    api 5                            # WaitForSingleObject
    test %eax,%eax
    jnz fail
    cmpq $192,56(%r12)
    jne fail
    cmpq $3,48(%r12)
    jne fail
    mov 72(%r12),%eax
    cmp %rax,80(%r12)
    jne fail
    mov $13,%ebp
    lea file(%rip),%rcx
    mov $0x80000000,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0x40000080,40(%rsp)
    movq $0,48(%rsp)
    api 6                            # CreateFileA(OVERLAPPED)
    cmp $-1,%rax
    je fail
    mov %rax,%rcx
    lea 128(%r12),%rdx
    mov $4,%r8d
    lea 96(%r12),%r9
    movq $3,112(%r12)
    lea io_callback(%rip),%rax
    mov %rax,32(%rsp)
    api 7                            # ReadFileEx
    test %eax,%eax
    jz fail
    sleep_ex 3000,1,192              # wake on real completion, not fake success
    cmpl $0x36353433,128(%r12)        # bytes "3456"
    jne fail
    cmpl $0,132(%r12)
    jne fail
    cmpl $4,136(%r12)
    jne fail
    lea 96(%r12),%rax
    cmp %rax,144(%r12)
    jne fail
    mov %gs:0x48,%rax
    cmp %rax,152(%r12)
    jne fail
    cmpq $0,96(%r12)
    jne fail
    cmpq $4,104(%r12)
    jne fail
    sleep_ex 0,1,0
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
    movq $-1,56(%rbx)
    movq $1,64(%rbx)
    mov $-1,%ecx
    mov $1,%edx
    api 1
    mov %rax,56(%rbx)
    add $32,%rsp
    pop %rbx
    xor %eax,%eax
    ret
ordinary:
    movabs $0x500000003000,%rax
    incq (%rax)
    mov (%rax),%rax
    mov %rax,(%rcx)
    mov %gs:0x48,%rax
    movabs $0x500000003000,%rdx
    lea 48(%rdx),%r9
    cmp %r9,%rcx
    je sibling_id
    mov %rax,8(%rcx)
    jmp ordinary_done
sibling_id:
    mov %rax,80(%rdx)
ordinary_done:
    mov $0xdeadbeef,%r11d             # volatile: the wait stub must keep its opcode
    ret
io_callback:
    movabs $0x500000003000,%rax
    mov %ecx,132(%rax)
    mov %edx,136(%rax)
    mov %r8,144(%rax)
    mov %gs:0x48,%rcx
    mov %rcx,152(%rax)
    ret
file: .asciz "ALERT.BIN"
receipt: .ascii "SleepEx: tick deadline, zero yield, thread APC and real I/O verified"
receipt_end:
'''


def fixture(folder):
    data = folder / 'ALERT.BIN'
    data.write_bytes(b'0123456789')
    return build_kernel32_fixture(folder, 'SLEXTEST', ASM,
        (b'ExitProcess', b'SleepEx', b'QueueUserAPC', b'GetTickCount',
         b'CreateThread', b'WaitForSingleObject', b'CreateFileA', b'ReadFileEx'),
        text_size=1536), data


if __name__ == '__main__':
    run_fixture(fixture, 'slextest.exe', RECEIPT, __doc__)
