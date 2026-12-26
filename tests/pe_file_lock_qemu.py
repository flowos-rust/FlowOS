#!/usr/bin/env python3
"""Verify real byte locks between handles and separate offline guest processes."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Byte locks: shared/exclusive I/O, blocked peer, unlock and close passed'
API = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro open path
    lea \path(%rip),%rcx
    mov $0xc0000000,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 1
    cmp $-1,%rax
    je fail
.endm
.macro lock handle, flags
    mov \handle,%rcx
    mov $\flags,%edx
    xor %r8d,%r8d
    mov $4,%r9d
    movq $0,32(%rsp)
    mov %r12,40(%rsp)
    api 2
.endm
.macro success
    test %eax,%eax
    jz fail
.endm
.macro failure n, geterr
    test %eax,%eax
    jnz fail
    api \geterr
    cmp $\n,%eax
    jne fail
.endm
.macro io idx, handle
    mov \handle,%rcx
    lea 224(%r12),%rdx
    mov $4,%r8d
    lea 228(%r12),%r9
    movq $0,32(%rsp)
    api \idx
.endm
.macro event idx
    xor %ecx,%ecx
    mov $1,%edx
    xor %r8d,%r8d
    lea eventname(%rip),%r9
    api \idx
    test %rax,%rax
    jz fail
.endm
'''
PARENT = API + r'''
.macro unlock handle, length
    mov \handle,%rcx
    xor %edx,%edx
    mov $\length,%r8d
    xor %r9d,%r9d
    mov %r12,32(%rsp)
    api 3
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open filename
    mov %rax,%r13
    open alias
    mov %rax,%r14
    lock %r13,3
    success
    io 4,%r14
    failure 33,10
    lock %r13,1                     # same handle can share its exclusive range
    success
    unlock %r13,3
    failure 158,10                  # exact original range required
    io 5,%r13
    failure 33,10                   # even the owner may not write a shared range
    unlock %r13,4                   # exclusive releases first
    success
    io 5,%r14
    failure 33,10                   # shared still forbids writes
    io 4,%r14
    success
    cmpl $0x44434241,224(%r12)
    jne fail
    unlock %r13,4
    success
    lock %r13,3
    success
    io 4,%r13
    success
    cmpl $0x44434241,224(%r12)
    jne fail
    unlock %r13,4
    success
    mov $12,%ebp
    movl $1,20(%r12)
    lock %r13,3                     # 64-bit offset beyond EOF
    success
    unlock %r13,4
    success
    movl $0,20(%r12)
    lock %r14,3
    success
    event 11
    mov %rax,%r15
    movl $104,32(%r12)
    xor %ecx,%ecx
    lea command(%rip),%rdx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    movq $0,56(%rsp)
    lea 32(%r12),%rax
    mov %rax,64(%rsp)
    lea 144(%r12),%rax
    mov %rax,72(%rsp)
    api 6
    success
    mov $13,%ebp
    mov %r15,%rcx
    mov $5000,%edx
    api 7
    test %eax,%eax
    jnz fail
    mov 144(%r12),%rcx
    mov $150,%edx
    api 7
    cmp $0x102,%eax
    jne fail                        # child did not complete while range was locked
    mov %r14,%rcx
    api 9                           # closing the owning handle releases the range
    success
    mov 144(%r12),%rcx
    mov $5000,%edx
    api 7
    test %eax,%eax
    jnz fail
    mov 144(%r12),%rcx
    lea 228(%r12),%rdx
    api 8
    success
    cmpl $45,228(%r12)
    jne fail
    lock %r13,3                     # child exit released its own unclosed lock
    success
    unlock %r13,4
    success
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ecx
    api 0
fail:
    mov %ebp,%ecx
    api 0
filename: .asciz "LOCKS.BIN"
alias: .asciz "locks.bin"
eventname: .asciz "FlowByteLockPeerReady"
command: .short 'L','O','C','K','P','E','E','R','.','E','X','E',0
receipt: .ascii "Byte locks: shared/exclusive I/O, blocked peer, unlock and close passed"
receipt_end:
'''
CHILD = API + r'''
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    open filename
    mov %rax,%r13
    io 3,%r13
    failure 33,4
    lock %r13,3
    failure 33,4
    event 5
    mov %rax,%rcx
    api 6
    success
    lock %r13,2                    # wait until parent closes its lock owner
    success
    io 3,%r13
    success
    cmpl $0x44434241,224(%r12)
    jne fail
    mov $45,%ecx
    api 0
fail:
    mov $23,%ecx
    api 0
filename: .asciz "locks.bin"
eventname: .asciz "FlowByteLockPeerReady"
'''


def fixtures(folder):
    parent = build_kernel32_fixture(folder, 'BYTELOCK', PARENT,
        (b'ExitProcess', b'CreateFileA', b'LockFileEx', b'UnlockFileEx', b'ReadFile',
         b'WriteFile', b'CreateProcessW', b'WaitForSingleObject', b'GetExitCodeProcess',
         b'CloseHandle', b'GetLastError', b'CreateEventA'), text_size=1536)
    child = build_kernel32_fixture(folder, 'LOCKPEER', CHILD,
        (b'ExitProcess', b'CreateFileA', b'LockFileEx', b'ReadFile', b'GetLastError',
         b'CreateEventA', b'SetEvent'))
    data = folder / 'LOCKS.BIN'
    data.write_bytes(b'ABCDEFGHIJKLMNOP')
    return parent, child, data


if __name__ == '__main__':
    run_fixture(fixtures, 'bytelock.exe', RECEIPT, __doc__)
