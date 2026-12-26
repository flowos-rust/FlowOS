#!/usr/bin/env python3
"""Verify FLOWDATA sharing and path pinning on offline ring-3 guests."""
from pe_address_wait_qemu import DATA_START, SECTOR, run
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'FLOWDATA sharing: long/short aliases, separate process, close and exit passed'
API = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro open path, access, share, disposition=3
    lea \path(%rip),%rcx
    mov $\access,%edx
    mov $\share,%r8d
    xor %r9d,%r9d
    movq $\disposition,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 1
.endm
.macro check_open
    cmp $-1,%rax
    je fail
.endm
.macro success
    test %eax,%eax
    jz fail
.endm
.macro denied_open
    cmp $-1,%rax
    jne fail
    api 2
    cmp $32,%eax
    jne fail
.endm
.macro denied_mutation
    test %eax,%eax
    jnz fail
    api 2
    cmp $32,%eax
    jne fail
.endm
.macro close handle
    mov \handle,%rcx
    api 3
    success
.endm
'''
PATHS = r'''
filename: .asciz "PINTEST/Share Protected Data.bin"
alias: .asciz "PINTEST/SHAREP~1.BIN"
exitfile: .asciz "EXITPIN.BIN"
'''
PARENT = API + r'''
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    open filename, 0x80000000, 5
    check_open
    mov %rax,%r13
    open alias, 0x40000000, 3, 5    # existing handle denies write; truncation must not happen
    denied_open
    open alias, 0x80000000, 2       # new handle denies the existing read
    denied_open
    open alias, 0x80000000, 1
    check_open
    mov %rax,%r14
    mov %rax,%rcx
    lea 224(%r12),%rdx
    mov $4,%r8d
    lea 228(%r12),%r9
    movq $0,32(%rsp)
    api 4
    success
    cmpl $4,228(%r12)
    jne fail
    cmpl $0x44434241,224(%r12)
    jne fail
    close %r14
    mov $12,%ebp
    lea alias(%rip),%rcx
    api 5
    denied_mutation                # even though FILE_SHARE_DELETE was passed
    lea alias(%rip),%rcx
    lea renamed(%rip),%rdx
    api 6
    denied_mutation
    lea folder(%rip),%rcx
    lea newfolder(%rip),%rdx
    api 6
    denied_mutation
    mov $13,%ebp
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
    api 7
    success
    mov 144(%r12),%rcx
    mov $5000,%edx
    api 8
    test %eax,%eax
    jnz fail
    mov 144(%r12),%rcx
    lea 232(%r12),%rdx
    api 9
    success
    cmpl $45,232(%r12)
    jne fail
    mov $14,%ebp
    open exitfile, 0x40000000, 0    # peer exited while holding this same path exclusively
    check_open
    close %rax
    close %r13
    lea folder(%rip),%rcx
    lea newfolder(%rip),%rdx
    api 6
    success
    lea moved(%rip),%rcx
    api 5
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
folder: .asciz "PINTEST"
newfolder: .asciz "MOVED"
renamed: .asciz "PINTEST/NEW.BIN"
moved: .asciz "MOVED/SHAREP~1.BIN"
command: .short 'S','H','A','R','E','P','E','R','.','E','X','E',0
receipt: .ascii "FLOWDATA sharing: long/short aliases, separate process, close and exit passed"
receipt_end:
''' + PATHS
CHILD = API + r'''
_start:
    sub $56,%rsp
    open alias, 0x40000000, 3
    denied_open
    open alias, 0x80000000, 1
    check_open
    close %rax
    open exitfile, 0x80000000, 0
    check_open
    mov $45,%ecx
    api 0
fail:
    mov $23,%ecx
    api 0
''' + PATHS


def fixtures(folder):
    basic = (b'ExitProcess', b'CreateFileA', b'GetLastError', b'CloseHandle')
    parent = build_kernel32_fixture(folder, 'SHARETST', PARENT, basic + (
        b'ReadFile', b'DeleteFileA', b'MoveFileA', b'CreateProcessW',
        b'WaitForSingleObject', b'GetExitCodeProcess'), text_size=1536)
    child = build_kernel32_fixture(folder, 'SHAREPER', CHILD, basic)
    second = folder / 'EXITPIN.BIN'
    second.write_bytes(b'peer-only open')
    return parent, child, second


def prepare(folder, disk):
    data = f'{disk}@@{DATA_START * SECTOR}'
    source = folder / 'Share Protected Data.bin'
    source.write_bytes(b'ABCDEFGHIJKLMNOP')
    run('mmd', '-i', data, '::/PINTEST')
    run('mcopy', '-i', data, source, '::/PINTEST/')


if __name__ == '__main__':
    run_fixture(fixtures, 'sharetst.exe', RECEIPT, __doc__, prepare_disk=prepare)
