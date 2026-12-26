#!/usr/bin/env python3
"""Check native partition length from the real mounted GPT, offline."""
import os

import pe_address_wait_qemu as disk_fixture
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Native device control: mounted length and metadata-only guards verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro open path
    lea \path(%rip),%rcx
    mov $0x80000000,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 1                         # CreateFileA
    cmp $-1,%rax
    je fail
    mov %rax,%r13
.endm
.macro ioctl expected, n=8, iosb=32, out=0, code=0x7405c, event=0, inputsize=0
    mov %r13,%rcx
    mov $\event,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    lea \iosb(%r12),%rax
    mov %rax,32(%rsp)
    movq $\code,40(%rsp)
    movq $0,48(%rsp)
    movq $\inputsize,56(%rsp)
    lea \out(%r12),%rax
    mov %rax,64(%rsp)
    movq $\n,72(%rsp)
    api 13                        # NtDeviceIoControlFile
    cmp $\expected,%eax
    jne fail
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open volume
    mov $0x4711,%ecx
    api 4                        # SetLastError
    movq $-1,(%r12)
    movq $-1,8(%r12)
    movq $-1,32(%r12)
    movq $-1,40(%r12)
    ioctl 0xc0000023,7
    ioctl 0xc0000005,8,508
    ioctl 0xc0000005,8,32,508
    ioctl 0xc0000005,64,32,496    # full declared output range must be writable
    ioctl 0xc000000d,8,32,36      # IOSB and returned metadata may not overlap
    ioctl 0xc00000bb,8,32,0,0x7405c,1
    ioctl 0xc000000d,8,32,0,0x7405c,0,1
    ioctl 0xc0000010,8,32,0,0x70000
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,8(%r12)
    jne fail
    cmpq $-1,32(%r12)
    jne fail
    cmpq $-1,40(%r12)
    jne fail
    mov $12,%ebp
    ioctl 0,16
    movabs $EXACT_LENGTH,%rax
    cmp %rax,(%r12)
    jne fail
    cmpq $-1,8(%r12)
    jne fail
    cmpq $0,32(%r12)
    jne fail
    cmpq $8,40(%r12)
    jne fail
    api 3                        # GetLastError
    cmp $0x4711,%eax
    jne fail
    mov $13,%ebp
    mov %r13,%rcx
    api 2                        # CloseHandle
    test %eax,%eax
    jz fail
    ioctl 0xc0000008
    open file
    ioctl 0xc0000010
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
volume: .byte 92,92,'.',92,'C',':',0
file: .asciz "NTDEVIO.EXE"
receipt: .ascii "Native device control: mounted length and metadata-only guards verified"
receipt_end:
'''


def fixture(folder):
    size = disk_fixture.DATA_LENGTH * disk_fixture.SECTOR
    return build_kernel32_fixture(folder, 'NTDEVIO', ASM,
        (b'ExitProcess', b'CreateFileA', b'CloseHandle', b'GetLastError', b'SetLastError'),
        (f'EXACT_LENGTH={size}',), ntdll=(b'NtDeviceIoControlFile',), text_size=1536)


if __name__ == '__main__':
    if os.environ.get('FLOW_TEST_ALTERNATE_VOLUME') == '1':
        disk_fixture.DATA_LENGTH += 16384
    run_fixture(fixture, 'ntdevio.exe', RECEIPT, __doc__)
