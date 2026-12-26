#!/usr/bin/env python3
"""Exercise real, guarded FAT attributes with A and W Win32 calls."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 FAT attributes: real change, reset, data and protection verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro set path, attr, idx=1
    lea \path(%rip),%rcx
    mov $\attr,%edx
    api \idx
.endm
.macro get path, attr, idx=3
    lea \path(%rip),%rcx
    api \idx
    cmp $\attr,%eax
    jne fail
.endm
.macro error expected
    test %eax,%eax
    jnz fail
    api 7
    cmp $\expected,%eax
    jne fail
.endm
_start:
    sub $664,%rsp
    lea 64(%rsp),%r12
    mov $31,%ebp
    get file,0x20
    mov $32,%ebp
    set widefile,0x26
    test %eax,%eax
    jz fail
    mov $33,%ebp
    get file,0x26
    mov $34,%ebp
    get widefile,0x26,4
    lea widefile(%rip),%rcx
    mov %r12,%rdx
    mov $35,%ebp
    api 5
    cmp $-1,%rax
    je fail
    mov $36,%ebp
    cmpl $0x26,(%r12)
    jne fail
    mov $40,%ebp
    cmpl $12,32(%r12)
    jne fail
    mov $38,%ebp
    cmpw $'a',44(%r12)
    jne fail
    mov %rax,%rcx
    mov $39,%ebp
    api 6
    test %eax,%eax
    jz fail
    mov $12,%ebp
    set file,0x80,2
    test %eax,%eax
    jz fail
    get widefile,0x80,4
    set widefile,1                    # READONLY is deliberately out of scope
    error 50
    set widefile,0x82                 # invalid NORMAL combination
    error 50
    set widefile,0
    error 87
    get file,0x80
    lea file(%rip),%rcx
    mov $0x80000000,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 8
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    mov %rax,%rcx
    mov %r12,%rdx
    mov $12,%r8d
    lea 16(%r12),%r9
    movq $0,32(%rsp)
    api 9
    test %eax,%eax
    jz fail
    cmpl $12,16(%r12)
    jne fail
    movabs $0x2d746e65746e6f63,%rax
    cmp %rax,(%r12)
    jne fail
    cmpl $0x6576696c,8(%r12)           # entire payload unchanged
    jne fail
    mov $13,%ebp
    set bootfile,2,2
    error 5
    set account,2,2
    error 5
    set missing,2,2
    error 2
    set root,2,2
    error 5
    set unc,2,2
    error 50
    mov $5,%ecx
    mov $2,%edx
    api 1
    error 998
    get file,0x80
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ecx
    api 0
fail:
    mov %ebp,%ecx
    api 0
file: .asciz "attributes long name.txt"
widefile: .short 'a','t','t','r','i','b','u','t','e','s',' ','l','o','n','g',' ','n','a','m','e','.','t','x','t',0
bootfile: .asciz "FATTRIB.EXE"
account: .asciz "FLOWACCT.DAT"
missing: .asciz "missing.txt"
root: .byte 'C',':',92,0
unc: .byte 92,92,'x',92,'y',0
receipt: .ascii "Win32 FAT attributes: real change, reset, data and protection verified"
receipt_end:
'''


def fixture(folder):
    data = folder / 'attributes long name.txt'
    data.write_bytes(b'content-live')
    return build_kernel32_fixture(folder, 'FATTRIB', ASM,
        (b'ExitProcess', b'SetFileAttributesW', b'SetFileAttributesA',
         b'GetFileAttributesA', b'GetFileAttributesW', b'FindFirstFileW',
         b'FindClose', b'GetLastError', b'CreateFileA', b'ReadFile'), text_size=1536), data


if __name__ == '__main__':
    run_fixture(fixture, 'fattrib.exe', RECEIPT, __doc__)
