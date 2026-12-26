#!/usr/bin/env python3
"""Verify a real FLOWDATA partition-length query, without raw disk access."""
import os

import pe_address_wait_qemu as disk_fixture
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'DeviceIoControl: real partition length and metadata-only access verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro open path,flags,apiidx=1
    lea \path(%rip),%rcx
    mov $\flags,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api \apiidx
.endm
.macro error n
    test %eax,%eax
    jnz fail
    api 3
    cmp $\n,%eax
    jne fail
.endm
.macro ioctl len, count, code=0x7405c
    mov %r13,%rcx
    mov $\code,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    mov %r12,32(%rsp)
    movq $\len,40(%rsp)
    lea \count(%rip),%rax
    mov %rax,48(%rsp)
    movq $0,56(%rsp)
    api 2
.endm
.macro io idx
    mov %r13,%rcx
    lea 32(%r12),%rdx
    mov $8,%r8d
    lea 40(%r12),%r9
    movq $0,32(%rsp)
    api \idx
.endm
_start:
    sub $72,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open volume,0x40000000          # no write-capable volume handle
    cmp $-1,%rax
    jne fail
    api 3
    cmp $5,%eax
    jne fail
    open volume,0x80000000
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    mov %rax,%rcx
    api 5
    cmp $1,%eax
    jne fail
    movq $-1,(%r12)
    ioctl 7,.Lwrong_count           # insufficient output size
    error 122
    cmpq $-1,(%r12)
    jne fail
    ioctl 8,.Lwrong_count           # count points into read-only .text
    error 998
    cmpq $-1,(%r12)
    jne fail
    ioctl 8,.Lwrong_count,0x70000   # an unimplemented code cannot succeed
    error 1
    cmpq $-1,(%r12)
    jne fail
    mov $12,%ebp
    mov %r13,%rcx
    mov $0x7405c,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    mov %r12,32(%rsp)
    movq $8,40(%rsp)
    lea 8(%r12),%rax
    mov %rax,48(%rsp)
    movq $0,56(%rsp)
    api 2
    test %eax,%eax
    jz fail
    cmpl $8,8(%r12)
    jne fail
    movabs $EXPECTED_VOLUME_BYTES,%rax
    cmp %rax,(%r12)
    jne fail
    mov $13,%ebp
    io 6                            # no unrestricted disk reads or writes
    error 5
    io 7
    error 5
    mov %r13,%rcx
    api 4
    test %eax,%eax
    jz fail
    ioctl 8,.Lwrong_count           # an old token never remains live
    error 6
    open file,0x80000000,8          # normal file handle is not a volume
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    ioctl 8,.Lwrong_count
    error 1
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ecx
    api 0
fail:
    mov %ebp,%ecx
    api 0
volume: .short 92,92,'.',92,'c',':',0
file: .asciz "VOLQUERY.EXE"
.Lwrong_count: .long 0
receipt: .ascii "DeviceIoControl: real partition length and metadata-only access verified"
receipt_end:
'''


def fixture(folder):
    source = ASM.replace('EXPECTED_VOLUME_BYTES', str(disk_fixture.DATA_LENGTH * disk_fixture.SECTOR))
    return build_kernel32_fixture(folder, 'VOLQUERY', source,
        (b'ExitProcess', b'CreateFileW', b'DeviceIoControl', b'GetLastError',
         b'CloseHandle', b'GetFileType', b'ReadFile', b'WriteFile', b'CreateFileA'), text_size=1536)


if __name__ == '__main__':
    # Optional alternate GPT partition size, used to check that this is
    # not the normal fixture size reported by a hardcoded implementation.
    if os.environ.get('FLOW_TEST_ALTERNATE_VOLUME') == '1':
        disk_fixture.DATA_LENGTH += 16384
    run_fixture(fixture, 'volquery.exe', RECEIPT, __doc__)
