#!/usr/bin/env python3
"""Verify that the FAT fallback reports EOF, not whole allocated clusters."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_file_attributes_ex_qemu import prepare as prepare_names
from pe_file_standard_info_qemu import prepare as prepare_allocation
from pe_nt_version_qemu import run_fixture

RECEIPT = 'GetCompressedFileSizeW: FAT logical EOF, not allocated clusters, and path guards passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro query name,out=0
    lea \name(%rip),%rcx
    .if \out == -1
      xor %edx,%edx
    .else
      lea \out(%r12),%rdx
    .endif
    api 1
.endm
.macro expect code
    cmp $-1,%eax
    jne fail
    api 2
    cmp $\code,%eax
    jne fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    movq $-1,(%r12)
    mov $123,%ecx
    api 3
    query slack
    cmp $35,%eax             # backing chain has 65536 bytes allocated
    jne fail
    cmpl $0,(%r12)
    jne fail
    cmpl $-1,4(%r12)
    jne fail
    api 2
    test %eax,%eax
    jnz fail
    query verbatim,-1
    cmp $35,%eax
    jne fail
    query alias
    cmp $35,%eax
    jne fail
    lea narrow(%rip),%rcx
    mov $0x80000000,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    api 4
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    mov %rax,%rcx
    lea 8(%r12),%rdx
    api 5
    test %eax,%eax
    jz fail
    cmpq $35,8(%r12)
    jne fail
    mov %r13,%rcx
    api 6
    test %eax,%eax
    jz fail
    mov $12,%ebp
    movq $-1,(%r12)
    query slack,510
    expect 998
    query missing
    expect 2
    query wrong_parent
    expect 3
    query directory
    expect 5
    query root
    expect 5
    query unc
    expect 50
    query malformed
    expect 1113
    cmpq $-1,(%r12)
    jne fail
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
slack: .short 'S','L','A','C','K','.','B','I','N',0
verbatim: .short 92,92,'?',92,'C',':',92,'S','L','A','C','K','.','B','I','N',0
alias: .short 'D','A','T','E','D','M','~','1','.','T','X','T',0
missing: .short 'M','E','T','A','D','I','R',92,'N','O','.','B','I','N',0
wrong_parent: .short 'N','O','D','I','R',92,'N','O','.','B','I','N',0
directory: .short 'M','E','T','A','D','I','R',0
root: .short 'C',':',92,0
unc: .short 92,92,'S','L','A','C','K','.','B','I','N',0
malformed: .short 0xd800,0
narrow: .asciz "SLACK.BIN"
receipt: .ascii "GetCompressedFileSizeW: FAT logical EOF, not allocated clusters, and path guards passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'FATSIZE', ASM, (
        b'ExitProcess', b'GetCompressedFileSizeW', b'GetLastError', b'SetLastError',
        b'CreateFileA', b'GetFileSizeEx', b'CloseHandle'), text_size=1536)


def prepare(folder, disk):
    prepare_names(folder, disk)
    prepare_allocation(folder, disk)


if __name__ == '__main__':
    run_fixture(fixture, 'fatsize.exe', RECEIPT, __doc__, prepare_disk=prepare)
