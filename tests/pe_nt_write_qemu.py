#!/usr/bin/env python3
"""Check NtWriteFile from ring 3 against bytes on the FLOWDATA disk."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Native writes: disk bytes, shared cursor, append and guard checks verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro open flags=0x80, access=0x80000000, name=file
    lea \name(%rip),%rcx
    mov $\access,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $\flags,40(%rsp)
    movq $0,48(%rsp)
    api 1
    cmp $-1,%rax
    je fail
.endm
.macro native n, expected, offset=-1, dest=32, iosb=0, event=0, apc=0, key=0
    mov $\event,%edx
    mov $\apc,%r8d
    mov $\key,%ecx
    lea \iosb(%r12),%r9
    mov $\n,%r10d
    mov $\offset,%r11d
.if \dest < 0
    xor %eax,%eax
.else
    lea \dest(%r12),%rax
.endif
    call native_write
    cmp $\expected,%eax
    jne fail
.endm
.macro completed n, status=0
    mov $\status,%eax
    cmp %rax,(%r12)
    jne fail
    cmpq $\n,8(%r12)
    jne fail
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open 0x80,0xc0000000
    mov %rax,%r13
    mov $0x1357,%ecx
    api 5
    movw $0x5958,32(%r12)          # XY, at cursor 0
    native 2,0
    completed 2
    movw $0x3433,32(%r12)          # 34, explicit offset 3
    movq $3,64(%r12)
    native 2,0,64
    completed 2
    api 6
    cmp $0x1357,%eax
    jne fail
    mov %r13,%rcx
    lea 56(%r12),%rdx
    mov $1,%r8d
    lea 16(%r12),%r9
    movq $0,32(%rsp)
    api 3                          # Win32 continues from native cursor 5
    test %eax,%eax
    jz fail
    cmpl $1,16(%r12)
    jne fail
    cmpb $'f',56(%r12)
    jne fail
    movb $'G',32(%r12)
    movq $-2,64(%r12)
    native 1,0,64                  # at current position 6
    completed 1
    native 0,0,-1,-1
    completed 0
    movb $'I',32(%r12)
    movq $-1,64(%r12)
    native 1,0,64                  # at real EOF 8
    completed 1

    mov $12,%ebp
    movq $-1,(%r12)
    movq $-1,8(%r12)
    native 1,0xc000000d,-1,8
    native 1,0xc0000005,-1,32,508
    native 1,0xc0000005,-1,-1
    native 1,0xc0000005,508
    movq $-3,64(%r12)
    native 1,0xc000000d,64
    native 1,0xc00000bb,-1,32,0,1
    native 1,0xc00000bb,-1,32,0,0,1
    native 1,0xc00000bb,-1,32,0,0,0,1
    native 65537,0xc00000bb
    movq $10,64(%r12)
    native 1,0xc00000bb,64         # does not create a hole
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,8(%r12)
    jne fail

    mov $13,%ebp
    open 0x80,0xc0000000
    mov %rax,%r14
    mov %r14,%rcx
    mov $3,%edx
    xor %r8d,%r8d
    mov $4,%r9d
    movq $0,32(%rsp)
    lea 96(%r12),%rax
    mov %rax,40(%rsp)
    api 4
    test %eax,%eax
    jz fail
    movq $0,64(%r12)
    native 2,0xc0000054,64
    cmpq $-1,(%r12)
    jne fail
    mov %r14,%rcx
    api 2
    test %eax,%eax
    jz fail
    mov %r13,%rcx
    api 2
    test %eax,%eax
    jz fail
    native 1,0xc0000008

    mov $14,%ebp
    open 0x80,4                    # FILE_APPEND_DATA only
    mov %rax,%r13
    movb $'J',32(%r12)
    native 1,0,64                  # explicit offset 0 does not widen append access
    completed 1
    mov %r13,%rcx
    api 2
    test %eax,%eax
    jz fail
    open 0x40000080
    mov %rax,%r13
    native 1,0xc0000022
    mov %r13,%rcx
    api 2
    test %eax,%eax
    jz fail
    open
    mov %rax,%r13
    native 1,0xc0000022
    mov %r13,%rcx
    lea 56(%r12),%rdx
    mov $12,%r8d
    lea 16(%r12),%r9
    movq $0,32(%rsp)
    api 3
    test %eax,%eax
    jz fail
    cmpl $10,16(%r12)
    jne fail
    cmpl $0x33635958,56(%r12)       # XYc3
    jne fail
    cmpl $0x68476634,60(%r12)       # 4fGh
    jne fail
    cmpw $0x4a49,64(%r12)           # IJ
    jne fail

    mov $15,%ebp
    open 0x80,0x40000000,bigfile
    mov %rax,%r13
    movq $1048574,64(%r12)
    native 1,0xc00000bb,64         # rejects oversized file even within its first MiB
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
native_write:
    sub $88,%rsp
    mov %r9,32(%rsp)
    mov %rax,40(%rsp)
    mov %r10,48(%rsp)
    xor %eax,%eax
    test %r11d,%r11d
    js no_offset
    lea (%r12,%r11),%rax
no_offset:
    mov %rax,56(%rsp)
    mov %rcx,64(%rsp)
    xor %r9d,%r9d
    mov %r13,%rcx
    api 13                         # NtWriteFile
    add $88,%rsp
    ret
file: .asciz "NTWRITE.BIN"
bigfile: .asciz "BIGWRITE.BIN"
receipt: .ascii "Native writes: disk bytes, shared cursor, append and guard checks verified"
receipt_end:
'''


def fixture(folder):
    data = folder / 'NTWRITE.BIN'
    data.write_bytes(b'abcdefgh')
    big = folder / 'BIGWRITE.BIN'
    big.write_bytes(bytes(1048575) + b'vw')
    exe = build_kernel32_fixture(folder, 'NTWRITE', ASM,
        (b'ExitProcess', b'CreateFileA', b'CloseHandle', b'ReadFile', b'LockFileEx',
         b'SetLastError', b'GetLastError'), ntdll=(b'NtWriteFile',), text_size=2560)
    return exe, data, big


if __name__ == '__main__':
    run_fixture(fixture, 'ntwrite.exe', RECEIPT, __doc__)
