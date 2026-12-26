#!/usr/bin/env python3
"""Verify counted native pipe creation and real Win32 peer exchange."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Native pipe creation: counted names, real peer bytes and default deadline verified'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro native expected=0, disp=3, h=0, io=16, access=0xc0100000, share=3, opts=32, mode=0, quota=1024, timeout=128
    lea \h(%r12),%rcx
    mov $\access,%edx
    lea 48(%r12),%r8
    lea \io(%r12),%r9
    movl $\share,32(%rsp)
    movl $\disp,40(%rsp)
    movl $\opts,48(%rsp)
    movl $\mode,56(%rsp)
    movl $0,64(%rsp)
    movl $0,72(%rsp)
    movl $1,80(%rsp)
    movl $1024,88(%rsp)
    movl $\quota,96(%rsp)
    lea \timeout(%r12),%rax
    mov %rax,104(%rsp)
    api 13
    cmp $\expected,%eax
    jne fail
.endm
.macro setname name
    movw $(\name\()_end-\name),104(%r12)
    movw $(\name\()_end-\name),106(%r12)
    lea \name(%rip),%rax
    mov %rax,112(%r12)
.endm
.macro wait timeout
    lea wide_name(%rip),%rcx
    mov $\timeout,%edx
    api 1
.endm
.macro winio fn, handle, addr
    mov \handle,%rcx
    lea \addr(%r12),%rdx
    mov $4,%r8d
    lea 184(%r12),%r9
    movq $0,32(%rsp)
    api \fn
    test %eax,%eax
    jz fail
    cmpl $4,184(%r12)
    jne fail
.endm
_start:
    sub $120,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    movl $48,48(%r12)
    lea 104(%r12),%rax
    mov %rax,64(%r12)
    movl $0x40,72(%r12)
    movq $-2600000,128(%r12)         # native signed relative 100 ns units: 260 ms
    movq $-1,(%r12)
    movq $-1,16(%r12)
    movq $-1,24(%r12)
    setname device_name
    native 0xc000000d,3,8,8
    native 0xc0000005,3,508,16
    native 0xc00000bb,3,0,16,0xc0100000,1
    native 0xc00000bb,3,0,16,0xc0100000,3,0
    native 0xc00000bb,3,0,16,0xc0100000,3,32,1
    native 0xc0000005,3,0,16,0xc0100000,3,32,0,1024,508
    movb $17,104(%r12)               # odd count
    native 0xc0000033
    setname device_name
    movq $1,80(%r12)                 # caller security descriptor unsupported
    native 0xc00000bb
    movq $0,80(%r12)
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,16(%r12)
    jne fail
    cmpq $-1,24(%r12)
    jne fail
    wait 10
    test %eax,%eax
    jnz fail
    api 6
    cmp $2,%eax
    jne fail

    mov $12,%ebp
    mov $2468,%ecx
    api 9                           # native call must leave Win32 error alone
    native
    api 6
    cmp $2468,%eax
    jne fail
    mov (%r12),%r13
    cmp $-1,%r13
    je fail
    cmpq $0,16(%r12)
    jne fail
    cmpq $2,24(%r12)                 # FILE_CREATED
    setname dos_name                 # same named-pipe namespace, different prefix and case
    native 0xc0000035,2
    native 0xc00000ab,3
    cmp %r13,(%r12)
    jne fail
    wait 0xffffffff
    test %eax,%eax
    jz fail
    lea ansi_name(%rip),%rcx
    mov $0xc0000000,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    api 2
    cmp $-1,%rax
    je fail
    mov %rax,%r14

    mov $13,%ebp
    movl $0x656d6974,160(%r12)
    winio 4,%r14,160                 # client writes
    winio 3,%r13,164                 # server created natively reads
    cmpl $0x656d6974,164(%r12)
    jne fail
    movl $0x65706970,160(%r12)
    winio 4,%r13,160
    winio 3,%r14,164
    cmpl $0x65706970,164(%r12)
    jne fail
    api 7                            # measure the native server's default
    mov %eax,%r15d
    wait 0
    test %eax,%eax
    jnz fail
    api 6
    cmp $121,%eax
    jne fail
    api 7
    sub %r15d,%eax
    cmp $260,%eax
    jb fail
    cmp $1600,%eax
    ja fail
    mov %r14,%rcx
    api 5
    test %eax,%eax
    jz fail
    mov %r13,%rcx
    api 5
    test %eax,%eax
    jz fail
    wait 0xffffffff
    test %eax,%eax
    jnz fail
    api 6
    cmp $2,%eax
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
ansi_name: .asciz "\\\\.\\pipe\\FlowNative"
receipt: .ascii "Native pipe creation: counted names, real peer bytes and default deadline verified"
receipt_end:
'''


def fixture(folder):
    def wide(name, text, terminated=False):
        codepoints = [ord(c) for c in text] + ([0] if terminated else [])
        return f"\n{name}: .short {','.join(map(str, codepoints))}\n{name}_end:\n"

    asm = SRC + wide('device_name', r'\Device\NamedPipe\FlowNative')
    asm += wide('dos_name', r'\??\pipe\flownative')
    asm += wide('wide_name', r'\\.\pipe\FlowNative', True)
    return build_kernel32_fixture(folder, 'NTPIPE', asm,
        (b'ExitProcess', b'WaitNamedPipeW', b'CreateFileA', b'ReadFile', b'WriteFile',
         b'CloseHandle', b'GetLastError', b'GetTickCount', b'GetFileType', b'SetLastError'),
        ntdll=(b'NtCreateNamedPipeFile',), text_size=2560)


if __name__ == '__main__':
    run_fixture(fixture, 'ntpipe.exe', RECEIPT, __doc__)
