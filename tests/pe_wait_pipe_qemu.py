#!/usr/bin/env python3
"""Exercise real WaitNamedPipeW admission and finite wait deadlines in ring 3."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Named-pipe waits: availability, explicit and server-default deadlines verified'
SRC = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro wait timeout, name=wide_name
    lea \name(%rip),%rcx
    mov $\timeout,%edx
    api 3
.endm
.macro failed code
    test %eax,%eax
    jnz fail
    api 4
    cmp $\code,%eax
    jne fail
.endm
.macro start_clock
    api 5
    mov %eax,%r15d
.endm
.macro elapsed minimum, maximum
    api 5
    sub %r15d,%eax
    cmp $\minimum,%eax
    jb fail
    cmp $\maximum,%eax
    ja fail
.endm
_start:
    sub $88,%rsp
    mov $11,%ebp
    start_clock
    wait 0xffffffff                 # an absent instance doesn't wait forever
    failed 2
    elapsed 0,1000
    wait 20,bad_name
    failed 123
    xor %ecx,%ecx
    mov $20,%edx
    api 3                           # invalid guest input
    failed 998

    mov $12,%ebp
    lea wide_name(%rip),%rcx
    mov $3,%edx                     # duplex, synchronous
    xor %r8d,%r8d                   # byte stream
    mov $1,%r9d                     # one instance
    movq $512,32(%rsp)
    movq $512,40(%rsp)
    movq $360,48(%rsp)              # actual default wait interval
    movq $0,56(%rsp)
    api 1
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    wait 0xffffffff
    test %eax,%eax
    jz fail
    wait 0,other_case                # availability did not reserve the endpoint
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
    start_clock
    wait 80
    failed 121                      # ERROR_SEM_TIMEOUT after the explicit interval
    elapsed 80,1500
    start_clock
    wait 0                          # same occupied instance, use server's 360 ms
    failed 121
    elapsed 360,1800
    mov %r14,%rcx
    api 6
    test %eax,%eax
    jz fail
    wait 10                         # closing the peer alone isn't a new listen
    failed 121
    mov %r13,%rcx
    api 6
    test %eax,%eax
    jz fail
    wait 0xffffffff
    failed 2
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
wide_name:  .short 92,92,46,92,112,105,112,101,92,70,108,111,119,87,97,105,116,0
other_case: .short 92,92,46,92,80,73,80,69,92,102,108,111,119,119,97,105,116,0
bad_name:   .short 112,105,112,101,0
ansi_name: .asciz "\\\\.\\pipe\\FlowWait"
receipt: .ascii "Named-pipe waits: availability, explicit and server-default deadlines verified"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'PIPEWAIT', SRC,
        (b'ExitProcess', b'CreateNamedPipeW', b'CreateFileA', b'WaitNamedPipeW',
         b'GetLastError', b'GetTickCount', b'CloseHandle'), text_size=1536)


if __name__ == '__main__':
    run_fixture(fixture, 'pipewait.exe', RECEIPT, __doc__)
