#!/usr/bin/env python3
"""Check NtReadFile from ring 3 against bytes on the FLOWDATA disk."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Native reads: disk bytes, shared cursor, EOF and guard checks verified'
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
    call native_read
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
    open
    mov %rax,%r13
    mov $0x1357,%ecx
    api 5                          # SetLastError
    native 3,0
    completed 3
    cmpw $0x6261,32(%r12)           # ab
    jne fail
    cmpb $0x63,34(%r12)             # c
    jne fail
    api 6
    cmp $0x1357,%eax
    jne fail
    movq $7,64(%r12)
    native 4,0,64                  # explicit seek, then read hijk
    completed 4
    cmpl $0x6b6a6968,32(%r12)
    jne fail
    mov %r13,%rcx
    lea 32(%r12),%rdx
    mov $2,%r8d
    lea 16(%r12),%r9
    movq $0,32(%rsp)
    api 3                          # real Win32 read continues from native cursor
    test %eax,%eax
    jz fail
    cmpl $2,16(%r12)
    jne fail
    cmpw $0x6d6c,32(%r12)           # lm
    jne fail
    movq $-2,64(%r12)               # FILE_USE_FILE_POINTER_POSITION
    native 4,0,64                  # only nop is left
    completed 3
    cmpw $0x6f6e,32(%r12)
    jne fail
    cmpw $0x6b70,34(%r12)           # untouched buffer tail after p
    jne fail
    native 4,0xc0000011
    completed 0,0xc0000011
    native 0,0,-1,-1               # zero bytes requires no buffer
    completed 0
    mov $12,%ebp
    movq $-1,(%r12)
    movq $-1,8(%r12)
    movq $-1,32(%r12)
    native 1,0xc000000d,-1,8        # separate native outputs required
    native 1,0xc0000005,-1,32,508   # status output outside writable region
    native 1,0xc0000005,-1,-1       # bad data pointer even before EOF
    native 1,0xc0000005,508         # truncated LARGE_INTEGER
    movq $-3,64(%r12)
    native 1,0xc000000d,64
    native 1,0xc00000bb,-1,32,0,1  # no pretend event signaling
    native 1,0xc00000bb,-1,32,0,0,1
    native 1,0xc00000bb,-1,32,0,0,0,1
    native 65537,0xc00000bb
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,8(%r12)
    jne fail
    cmpq $-1,32(%r12)
    jne fail
    mov $13,%ebp
    open 0x80,0xc0000000
    mov %rax,%r14
    mov %r14,%rcx
    mov $3,%edx                    # LOCKFILE_EXCLUSIVE_LOCK | FAIL_IMMEDIATELY
    xor %r8d,%r8d
    mov $4,%r9d
    movq $0,32(%rsp)
    lea 96(%r12),%rax
    mov %rax,40(%rsp)
    api 4                          # lock the first four bytes via a different handle
    test %eax,%eax
    jz fail
    movq $0,64(%r12)
    native 4,0xc0000054,64
    cmpq $-1,32(%r12)
    jne fail
    mov %r14,%rcx
    api 2                          # releasing owner's handle also releases lock
    test %eax,%eax
    jz fail
    native 4,0,64
    completed 4
    cmpl $0x64636261,32(%r12)
    jne fail
    mov %r13,%rcx
    api 2
    test %eax,%eax
    jz fail
    native 1,0xc0000008
    mov $14,%ebp
    open 0x40000080                # documented synchronous-only native subset
    mov %rax,%r13
    native 1,0xc00000bb
    mov %r13,%rcx
    api 2
    test %eax,%eax
    jz fail
    open 0x80,0x80000000,bigfile
    mov %rax,%r13
    movq $1048575,64(%r12)
    native 2,0xc00000bb,64         # data exists, but would traverse past bound
    native 1,0,64
    completed 1
    cmpb $0x76,32(%r12)
    jne fail
    native 1,0xc00000bb
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
native_read:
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
    api 13                         # NtReadFile
    add $88,%rsp
    ret
file: .asciz "NTREAD.BIN"
bigfile: .asciz "BIGREAD.BIN"
receipt: .ascii "Native reads: disk bytes, shared cursor, EOF and guard checks verified"
receipt_end:
'''


def fixture(folder):
    data = folder / 'NTREAD.BIN'
    data.write_bytes(b'abcdefghijklmnop')
    big = folder / 'BIGREAD.BIN'
    big.write_bytes(bytes(1048575) + b'vw')
    exe = build_kernel32_fixture(folder, 'NTREAD', ASM,
        (b'ExitProcess', b'CreateFileA', b'CloseHandle', b'ReadFile', b'LockFileEx',
         b'SetLastError', b'GetLastError'), ntdll=(b'NtReadFile',), text_size=2560)
    return exe, data, big


if __name__ == '__main__':
    run_fixture(fixture, 'ntread.exe', RECEIPT, __doc__)
