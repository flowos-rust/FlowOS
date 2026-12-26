#!/usr/bin/env python3
"""Run a parent and child PE in independent address spaces in an offline VM."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'CreateProcessW: independent child, distinct exit codes and handle reuse checks passed'
API = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
'''
PARENT = API + r'''
.macro failure number
    test %eax,%eax
    jnz fail
    api 8
    cmp $\number,%eax
    jne fail
.endm
.macro query kind, offset, expected
    mov \offset(%r12),%rcx
    lea 208(%r12),%rdx
    api \kind
    test %eax,%eax
    jz fail
    cmpl $\expected,208(%r12)
    jne fail
.endm
.macro wait offset, timeout, expected
    mov \offset(%r12),%rcx
    mov $\timeout,%edx
    api 2
    cmp $\expected,%eax
    jne fail
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    movl $104,(%r12)
    movl $0x3981df,224(%r12)          # must not be visible to child
    mov $11,%ebp
    xor %ebx,%ebx
    xor %ecx,%ecx
    lea missing(%rip),%rdx
    lea 112(%r12),%r10
    movq $0x1234,(%r10)
    call spawn
    failure 2
    cmpq $0x1234,112(%r12)
    jne fail
    xor %ecx,%ecx
    lea unc(%rip),%rdx
    lea 112(%r12),%r10
    call spawn
    failure 50
    mov $4,%ebx                      # CREATE_SUSPENDED unsupported
    xor %ecx,%ecx
    lea command(%rip),%rdx
    lea 112(%r12),%r10
    call spawn
    failure 50
    xor %ebx,%ebx
    xor %ecx,%ecx
    lea command(%rip),%rdx
    lea receipt(%rip),%r10            # read-only PROCESS_INFORMATION
    call spawn
    failure 998
    mov $12,%ebp
    xor %ecx,%ecx
    lea command(%rip),%rdx
    lea 112(%r12),%r10
    call spawn
    test %eax,%eax
    jz fail
    api 7
    cmp %eax,128(%r12)
    je fail
    mov 112(%r12),%rcx
    api 6
    cmp %eax,128(%r12)
    jne fail
    cmpq $0,120(%r12)
    je fail
    cmpl $0,132(%r12)
    je fail
    wait 120,-1,0                    # primary thread ends before its process
    query 4,120,71
    query 3,112,259
    wait 112,0,0x102
    lea application(%rip),%rcx
    xor %edx,%edx
    lea 144(%r12),%r10
    call spawn
    failure 8                        # parent and child occupy both slots
    wait 112,-1,0
    query 3,112,73
    mov $13,%ebp
    lea application(%rip),%rcx       # explicit application, default command line
    xor %edx,%edx
    lea 144(%r12),%r10
    call spawn
    test %eax,%eax
    jz fail
    mov 144(%r12),%rax
    cmp %rax,112(%r12)
    je fail
    wait 144,-1,0
    query 3,144,72
    query 4,152,72
    query 3,112,73                    # old handles keep their own exit codes
    query 4,120,71
    cmpl $0x3981df,224(%r12)          # same virtual address, different physical page
    jne fail
    mov $14,%ebp
    mov 112(%r12),%rcx
    api 5
    test %eax,%eax
    jz fail
    wait 112,0,-1
    api 8
    cmp $6,%eax
    jne fail
    query 4,120,71                    # closing process handle left primary thread handle
    mov $-11,%ecx
    api 9
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(receipt_end-receipt),%r8d
    lea 212(%r12),%r9
    movq $0,32(%rsp)
    api 10
    mov $37,%ecx
    api 0
fail:
    mov %ebp,%ecx
    api 0
spawn:
    sub $88,%rsp
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    mov %rbx,40(%rsp)
    movq $0,48(%rsp)
    movq $0,56(%rsp)
    mov %r12,64(%rsp)
    mov %r10,72(%rsp)
    api 1
    add $88,%rsp
    ret
missing: .short 'M','I','S','S','.','E','X','E',0
unc: .short 92,92,'H','O','S','T',92,'C','H','I','L','D','.','E','X','E',0
application: .short 'C',':',92,'C','H','I','L','D','.','E','X','E',0
command: .short 34,'C','H','I','L','D','.','E','X','E',34,' ','w','o','r','k',0
receipt: .ascii "CreateProcessW: independent child, distinct exit codes and handle reuse checks passed"
receipt_end:
'''
CHILD = API + r'''
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    cmpl $0,224(%r12)
    jne fail
    movl $0xced109,224(%r12)
    api 2
    cmp %gs:0x40,%rax                 # process's own TEB identity
    jne fail
    cmp $404,%eax
    jne fail
    api 1
    cmpw $34,(%rax)
    jne direct
    cmpw $'w',24(%rax)
    jne fail
    cmpw $'k',30(%rax)
    jne fail
    cmpw $0,32(%rax)
    jne fail
    xor %ecx,%ecx
    xor %edx,%edx
    lea worker(%rip),%r8
    xor %r9d,%r9d
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    api 3
    test %rax,%rax
    jz fail
    mov $71,%ecx
    api 4
worker:
    sub $40,%rsp
    mov $1800,%ecx
    api 5
    mov $73,%ecx
    api 4
direct:
    cmpw $':',2(%rax)
    jne fail
    cmpw $'E',22(%rax)
    jne fail
    cmpw $0,24(%rax)
    jne fail
    mov $72,%ecx
    api 0
fail:
    mov $55,%ecx
    api 0
'''


def fixtures(folder):
    parent = build_kernel32_fixture(folder, 'SPAWN', PARENT,
        (b'ExitProcess', b'CreateProcessW', b'WaitForSingleObject', b'GetExitCodeProcess',
         b'GetExitCodeThread', b'CloseHandle', b'GetProcessId', b'GetCurrentProcessId',
         b'GetLastError', b'GetStdHandle', b'WriteConsoleA'), text_size=1536)
    child = build_kernel32_fixture(folder, 'CHILD', CHILD,
        (b'ExitProcess', b'GetCommandLineW', b'GetCurrentProcessId', b'CreateThread',
         b'ExitThread', b'Sleep'))
    return parent, child


if __name__ == '__main__':
    run_fixture(fixtures, 'spawn.exe', RECEIPT, __doc__)
