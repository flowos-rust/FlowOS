#!/usr/bin/env python3
"""Verify FindFirstFileExW modes using actual FLOWDATA FAT directory entries."""
from pe_address_wait_qemu import DATA_START, SECTOR, run
from pe_disk_space_qemu import build_kernel32_fixture
from pe_file_attributes_ex_qemu import ACCESSED, CREATED, MODIFIED, PAYLOAD, prepare, ticks
from pe_nt_version_qemu import run_fixture

RECEIPT = 'FindFirstFileExW: FAT metadata, Basic and Standard, directory filtering and large fetch passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro ex name,level=0,search=0,flags=0,filter=0,out=1
    lea \name(%rip),%rcx
    mov $\level,%edx
    .if \out
      mov %r12,%r8
    .else
      xor %r8d,%r8d
    .endif
    mov $\search,%r9d
    movq $\filter,32(%rsp)
    movq $\flags,40(%rsp)
    api 1
.endm
.macro handle
    cmp $-1,%rax
    je fail
    mov %rax,%r13
.endm
.macro err code,ret=0
    cmp $\ret,%rax
    jne fail
    api 4
    cmp $\code,%eax
    jne fail
.endm
.macro success
    test %eax,%eax
    jz fail
.endm
.macro close
    mov %r13,%rcx
    api 3
    success
.endm
.macro next
    mov %r13,%rcx
    mov %r12,%rdx
    api 2
.endm
.macro time offset, value
    movabs $\value,%rax
    cmp %rax,\offset(%r12)
    jne fail
.endm
_start:
    sub $728,%rsp
    lea 80(%rsp),%r12
    mov $11,%ebp
    movq $-1,592(%r12)
    ex alias
    handle
    cmpl $0x22,(%r12)
    jne fail
    time 4,CREATED
    time 12,ACCESSED
    time 20,MODIFIED
    cmpl $0,28(%r12)
    jne fail
    cmpl $SIZE,32(%r12)
    jne fail
    cmpw $'D',44(%r12)
    jne fail
    cmpw $'a',46(%r12)
    jne fail
    cmpw $'D',564(%r12)
    jne fail
    cmpw $'A',566(%r12)
    jne fail
    cmpq $-1,592(%r12)
    jne fail
    next
    err 18
    close
    next
    err 6
    mov $12,%ebp
    ex txt,1
    handle
    cmpq $0,564(%r12)
    jne fail
    movw 44(%r12),%r14w
    movq $-1,564(%r12)
    next
    success
    cmpq $0,564(%r12)
    jne fail
    cmpw 44(%r12),%r14w
    je fail
    next
    err 18
    close
    mov $13,%ebp
    ex meta,1,1
    handle
    cmpl $0x10,(%r12)
    jne fail
    next
    err 18
    close
    ex many,0,0,2
    handle
    cmpl $1,32(%r12)
    jne fail
    close
    mov $14,%ebp
    movq $-1,(%r12)
    ex alias,2
    err 87,-1
    ex alias,0,2
    err 87,-1
    ex alias,0,0,1
    err 87,-1
    ex alias,0,0,0,1
    err 87,-1
    ex alias,0,0,0,0,0
    err 998,-1
    ex unc
    err 50,-1
    cmpq $-1,(%r12)
    jne fail
    ex verbatim
    handle
    close
    lea alias(%rip),%rcx
    mov %r12,%rdx
    api 5
    handle
    cmpw $'a',46(%r12)
    jne fail
    cmpw $'A',566(%r12)
    jne fail
    close
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
alias: .short 'D','A','T','E','D','M','~','1','.','T','X','T',0
txt: .short '*','.','t','x','t',0
meta: .short 'M','E','T','A','*',0
many: .short 'M','E','T','A','D','I','R',92,'F','0','6','9','.','B','I','N',0
unc: .short 92,92,'M','E','T','A','D','I','R',92,'F','0','6','9','.','B','I','N',0
verbatim: .short 92,92,'?',92,'C',':',92,'D','A','T','E','D','M','~','1','.','T','X','T',0
receipt: .ascii "FindFirstFileExW: FAT metadata, Basic and Standard, directory filtering and large fetch passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'FINDX', ASM, (
        b'ExitProcess', b'FindFirstFileExW', b'FindNextFileW', b'FindClose',
        b'GetLastError', b'FindFirstFileW'), (
        f'CREATED={ticks(CREATED)}', f'ACCESSED={ticks(ACCESSED)}',
        f'MODIFIED={ticks(MODIFIED)}', f'SIZE={len(PAYLOAD)}'), text_size=2560)


def prepare_disk(folder, disk):
    prepare(folder, disk)
    data = f'{disk}@@{DATA_START * SECTOR}'
    extra, matching_file = folder / 'Extra Metadata.txt', folder / 'METAONE.BIN'
    extra.write_bytes(b'extra long name')
    matching_file.touch()
    run('mcopy', '-i', data, extra, matching_file, '::/')
    files = [folder / f'F{i:03}.BIN' for i in range(70)]
    for file in files:
        file.write_bytes(b'x')
    run('mcopy', '-i', data, *files, '::/METADIR/')


if __name__ == '__main__':
    run_fixture(fixture, 'findx.exe', RECEIPT, __doc__, prepare_disk=prepare_disk)
