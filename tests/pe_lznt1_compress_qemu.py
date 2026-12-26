#!/usr/bin/env python3
"""Run the real LZNT1 compressor and its workspace ABI from a Windows PE."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'LZNT1 compression: workspace, real matches, raw fallback and round trips verified'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro workspace format, expected, fragment=4
    mov $\format,%ecx
    lea 0(%r12),%rdx
    lea \fragment(%r12),%r8
    api 13
    cmp $\expected,%eax
    jne fail
.endm
.macro encode source, len, capacity, expected, format=2, chunk=4096, work=%r13
    mov $\format,%ecx
    mov \source,%rdx
    mov $\len,%r8d
    mov %r14,%r9
    movq $\capacity,32(%rsp)
    movq $\chunk,40(%rsp)
    lea 8(%r12),%rax
    mov %rax,48(%rsp)
    mov \work,56(%rsp)
    api 14
    cmp $\expected,%eax
    jne fail
.endm
.macro decode capacity
    mov $2,%ecx
    mov %r15,%rdx
    mov $\capacity,%r8d
    mov %r14,%r9
    mov 8(%r12),%eax
    mov %rax,32(%rsp)
    lea 12(%r12),%rax
    mov %rax,40(%rsp)
    mov %r13,48(%rsp)
    api 15
    test %eax,%eax
    jnz fail
.endm
_start:
    sub $49384,%rsp
    movabs $0x500000003000,%r12
    lea 80(%rsp),%r13              # guest-supplied 0x8010 byte workspace
    lea 32800(%r13),%r14          # 8192 byte compressed output
    lea 8192(%r14),%r15           # 8192 byte decoded output
    mov $11,%ebp
    mov $0x2468,%ecx
    api 1
    workspace 2,0
    cmpl $0x8010,0(%r12)
    jne fail
    cmpl $0x1000,4(%r12)
    jne fail
    movq $-1,(%r12)
    workspace 0x102,0xc00000bb    # maximum engine is not masqueraded as standard
    workspace 3,0xc000025f        # XPRESS is intentionally not implemented
    workspace 0,0xc000000d
    workspace 2,0xc000000d,0      # outputs overlap
    mov $2,%ecx
    mov %r12,%rdx
    lea _start(%rip),%r8
    api 13
    cmp $0xc0000005,%eax
    jne fail
    cmpq $-1,(%r12)
    jne fail
    api 2
    cmp $0x2468,%eax
    jne fail
    mov $12,%ebp
    movb $0x55,9(%r14)
    movb $0xa7,0(%r13)
    movb $0x8d,0x8010(%r13)
    lea match_input(%rip),%rbx
    encode %rbx,12,9,0
    cmpl $9,8(%r12)
    jne fail
    cmpb $0,0(%r13)               # actual match table was used and written back
    jne fail
    cmpb $0x8d,0x8010(%r13)       # no write beyond returned workspace size
    jne fail
    movabs $0x054443424110b006,%rax
    cmp %rax,0(%r14)
    jne fail
    cmpw $0x5530,8(%r14)
    jne fail
    decode 12
    cmpl $12,12(%r12)
    jne fail
    movabs $0x4443424144434241,%rax
    cmp %rax,0(%r15)
    jne fail
    cmpl $0x44434241,8(%r15)
    jne fail
    mov $13,%ebp
    lea literals(%rip),%rbx
    encode %rbx,4,8,0
    cmpl $6,8(%r12)
    jne fail
    cmpw $0x3003,0(%r14)
    jne fail
    cmpl $0x64636261,2(%r14)       # valid uncompressed chunk, not discarded data
    jne fail
    lea zeros(%rip),%rbx
    encode %rbx,32,16,0x117
    decode 32
    cmpl $32,12(%r12)
    jne fail
    mov %r15,%rdi
    mov $32,%ecx
    xor %eax,%eax
    cld
    repe scasb
    jne fail
    mov $14,%ebp
    mov %r15,%rdi
    mov $4096,%ecx
    mov $0x41,%eax
    rep stosb
    movl $0x4c4c4548,0(%rdi)
    movb $0x4f,4(%rdi)
    mov %r15,%rbx
    encode %rbx,4101,8192,0
    cmpl $128,8(%r12)              # first chunk really compressed
    jae fail
    movq $0,0(%r15)
    movq $0,4093(%r15)
    decode 4101
    cmpl $4101,12(%r12)
    jne fail
    mov %r15,%rdi
    mov $4096,%ecx
    mov $0x41,%eax
    repe scasb
    jne fail
    cmpl $0x4c4c4548,0(%rdi)
    jne fail
    cmpb $0x4f,4(%rdi)
    jne fail
    mov $15,%ebp
    lea match_input(%rip),%rbx
    movq $-1,0(%r14)
    movl $0xdeadbeef,8(%r12)
    encode %rbx,12,8,0xc0000023    # return no partial output
    lea -20000(%r14),%rsi
    encode %rbx,12,12,0xc000000d,2,4096,%rsi  # valid workspace range aliases output
    xor %esi,%esi
    encode %rbx,12,12,0xc0000005,2,4096,%rsi  # missing workspace
    encode %rbx,12,12,0xc00000bb,2,1024       # unsupported chunk profile
    cmpq $-1,0(%r14)
    jne fail
    cmpl $0xdeadbeef,8(%r12)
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
match_input: .ascii "ABCDABCDABCD"
literals: .ascii "abcd"
zeros: .zero 32
receipt: .ascii "LZNT1 compression: workspace, real matches, raw fallback and round trips verified"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'LZPACK', ASM,
        (b'ExitProcess', b'SetLastError', b'GetLastError'),
        ntdll=(b'RtlGetCompressionWorkSpaceSize', b'RtlCompressBuffer', b'RtlDecompressBufferEx'),
        text_size=2560)


if __name__ == '__main__':
    run_fixture(fixture, 'lzpack.exe', RECEIPT, __doc__)
