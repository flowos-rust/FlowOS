#!/usr/bin/env python3
"""Verify real LZNT1 expansion and atomic errors in a ring-3 Windows PE."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'LZNT1: literal, overlap, chunk padding and guarded failures verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro decode source, cap, expected, format=2, out=%r13, count=%r12, work=%r14
    lea \source(%rip),%r9
    mov $(\source\()_end-\source),%r10d
    mov $\format,%ecx
    mov \out,%rdx
    mov $\cap,%r8d
    mov %r10,32(%rsp)
    mov \count,40(%rsp)
    mov \work,48(%rsp)
    api 13                        # RtlDecompressBufferEx
    cmp $\expected,%eax
    jne fail
.endm
_start:
    sub $12376,%rsp
    movabs $0x500000003000,%r12
    lea 80(%rsp),%r13             # 8 KiB writable output
    lea 8192(%r13),%r14           # 4 KiB caller workspace
    mov $11,%ebp
    mov $0x2468,%ecx
    api 1                         # SetLastError
    movb $0x55,12(%r13)
    decode overlap,12,0
    cmpl $12,(%r12)
    jne fail
    movabs $0x4443424144434241,%rax
    cmp %rax,(%r13)
    jne fail
    cmpl $0x44434241,8(%r13)
    jne fail
    cmpb $0x55,12(%r13)
    jne fail
    api 2
    cmp $0x2468,%eax
    jne fail
    mov $12,%ebp
    movb $0x7a,1(%r13)
    movb $0x7b,4097(%r13)
    decode multichunk,8192,0
    cmpl $4097,(%r12)
    jne fail
    cmpb $0x78,(%r13)
    jne fail
    cmpb $0,1(%r13)
    jne fail
    cmpb $0,4095(%r13)
    jne fail
    cmpb $0x79,4096(%r13)
    jne fail
    cmpb $0x7b,4097(%r13)
    jne fail
    mov $13,%ebp
    movl $0x55443322,(%r12)
    movq $-1,(%r13)
    decode overlap,11,0xc0000242   # not enough destination space
    decode malformed,8192,0xc0000242 # valid initial data, then truncated token
    decode overlap,12,0xc000000d,1
    decode overlap,12,0xc000025f,4
    decode overlap,65537,0xc00000bb
    decode overlap,12,0xc000000d,2,%r13,%r13
    xor %ebx,%ebx
    decode overlap,12,0xc0000005,2,%r13,%r12,%rbx
    decode overlap,12,0xc0000005,2,%r13,%rbx
    cmpl $0x55443322,(%r12)
    jne fail
    cmpq $-1,(%r13)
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
overlap: .byte 6,0xb0,0x10,'A','B','C','D',5,0x30
overlap_end:
multichunk: .byte 0,0x30,'x',0,0x30,'y',0,0
multichunk_end:
malformed: .byte 0,0x30,'x',1,0xb0,1,0
malformed_end:
receipt: .ascii "LZNT1: literal, overlap, chunk padding and guarded failures verified"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'LZNTTEST', ASM,
        (b'ExitProcess', b'SetLastError', b'GetLastError'),
        ntdll=(b'RtlDecompressBufferEx',), text_size=1536)


if __name__ == '__main__':
    run_fixture(fixture, 'lznttest.exe', RECEIPT, __doc__)
