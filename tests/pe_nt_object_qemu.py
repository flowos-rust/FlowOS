#!/usr/bin/env python3
"""Verify public NtQueryObject type names and checked guest output from ring 3."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Native object types: live event, mutant, semaphore and file handles verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro query cap, status=0, buf=32, out=0, kind=2
    mov %r13,%rcx
    mov $\kind,%edx
    lea \buf(%r12),%r8
    mov $\cap,%r9d
.if \out == -1
    movq $0,32(%rsp)
.else
    lea \out(%r12),%rax
    mov %rax,32(%rsp)
.endif
    api 13
    cmp $\status,%eax
    jne fail
.endm
.macro check bytes, name, returned=1
.if \returned
    cmpl $(106+\bytes),(%r12)
    jne fail
.endif
    cmpw $\bytes,32(%r12)
    jne fail
    cmpw $(\bytes+2),34(%r12)
    jne fail
    lea 136(%r12),%rax
    cmp %rax,40(%r12)
    jne fail
    lea \name(%rip),%rsi
    xor %edx,%edx
1:
    movzbl (%rsi,%rdx),%eax
    cmp %ax,136(%r12,%rdx,2)
    jne fail
    inc %edx
    cmp $(\bytes/2+1),%edx
    jne 1b
    cmpb $0x5a,(138+\bytes)(%r12)
    jne fail
.endm
.macro close
    mov %r13,%rcx
    api 1
    test %eax,%eax
    jz fail
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    xor %ecx,%ecx
    xor %edx,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    api 2                          # CreateEventA
    test %rax,%rax
    jz fail
    mov %rax,%r13
    mov $0x4335,%ecx
    api 6                          # SetLastError
    movb $0x5a,148(%r12)
    movq $-1,32(%r12)
    movq $-1,40(%r12)
    query 0,0xc0000004             # measure the exact result
    cmpl $116,(%r12)
    jne fail
    query 104,0xc0000004           # header alone cannot hold the name
    cmpq $-1,32(%r12)
    jne fail
    cmpq $-1,40(%r12)
    jne fail
    query 116
    check 10,event
    api 7                          # native queries don't change LastError
    cmp $0x4335,%eax
    jne fail

    mov $12,%ebp
    movl $0x87654321,(%r12)
    query 116,0xc0000005,480
    query 116,0xc0000005,32,510
    query 116,0xc000000d,32,100
    query 116,0xc0000003,32,0,0   # no ObjectBasicInformation shadow data
    cmpl $0x87654321,(%r12)
    jne fail
    check 10,event,0
    close
    query 116,0xc0000008
    cmpl $0x87654321,(%r12)
    jne fail

    mov $13,%ebp
    xor %ecx,%ecx
    xor %edx,%edx
    xor %r8d,%r8d
    api 3                          # CreateMutexA
    test %rax,%rax
    jz fail
    mov %rax,%r13
    movb $0x5a,150(%r12)
    query 128,0,32,-1
    check 12,mutant,0
    cmpl $0x87654321,(%r12)
    jne fail
    close
    xor %ecx,%ecx
    xor %edx,%edx
    mov $2,%r8d
    xor %r9d,%r9d
    api 4                          # CreateSemaphoreA
    test %rax,%rax
    jz fail
    mov %rax,%r13
    movb $0x5a,156(%r12)
    query 128
    check 18,semaphore
    close

    mov $14,%ebp
    lea filename(%rip),%rcx
    mov $0x80000000,%edx
    mov $1,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    api 5                          # CreateFileA
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    movb $0x5a,146(%r12)
    query 114
    check 8,file
    close
    query 114,0xc0000008
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
filename: .asciz "NTOBJ.BIN"
event: .asciz "Event"
mutant: .asciz "Mutant"
semaphore: .asciz "Semaphore"
file: .asciz "File"
receipt: .ascii "Native object types: live event, mutant, semaphore and file handles verified"
receipt_end:
'''


def fixture(folder):
    data = folder / 'NTOBJ.BIN'
    data.write_bytes(b'Flow native object fixture')
    exe = build_kernel32_fixture(folder, 'NTOBJ', ASM,
        (b'ExitProcess', b'CloseHandle', b'CreateEventA', b'CreateMutexA', b'CreateSemaphoreA',
         b'CreateFileA', b'SetLastError', b'GetLastError'), ntdll=(b'NtQueryObject',), text_size=2560)
    return exe, data


if __name__ == '__main__':
    run_fixture(fixture, 'ntobj.exe', RECEIPT, __doc__)
