#!/usr/bin/env python3
"""Check that Win32 reads live FAT metadata, volume ID and file identity."""
from struct import pack

from pe_address_wait_qemu import DATA_START, SECTOR, run
from pe_disk_space_qemu import build_kernel32_fixture
from pe_file_attributes_ex_qemu import ACCESSED, CREATED, MODIFIED, PAYLOAD, prepare, ticks
from pe_nt_version_qemu import run_fixture

RECEIPT = 'BY_HANDLE_FILE_INFORMATION: live metadata, volume serial and FAT identities passed'
SERIAL = 0x3A64DA19
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro success
    test %eax,%eax
    jz fail
.endm
.macro err code
    test %eax,%eax
    jnz fail
    api 3
    cmp $\code,%eax
    jne fail
.endm
.macro open path, access=0x80000000, disp=3
    lea \path(%rip),%rcx
    mov $\access,%edx
    mov $3,%r8d
    xor %r9d,%r9d
    movq $\disp,32(%rsp)
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    api 1
    cmp $-1,%rax
    je fail
    mov %rax,%r13
.endm
.macro close
    mov %r13,%rcx
    api 4
    success
.endm
.macro query out=0
    mov %r13,%rcx
    lea \out(%r12),%rdx
    api 2
.endm
.macro expect_time offset, value
    movabs $\value,%rax
    cmp %rax,\offset(%r12)
    jne fail
.endm
_start:
    sub $72,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    mov $40,%ebp
    open long_name,0x100
    mov %r13,%r14
    movq $-1,52(%r12)
    query
    mov $41,%ebp
    success
    mov $42,%ebp
    cmpl $0x22,(%r12)
    jne fail
    mov $43,%ebp
    expect_time 4,CREATED
    mov $44,%ebp
    expect_time 12,ACCESSED
    mov $45,%ebp
    expect_time 20,MODIFIED
    mov $46,%ebp
    cmpl $SERIAL,28(%r12)
    jne fail
    mov $47,%ebp
    cmpl $0,32(%r12)
    jne fail
    mov $48,%ebp
    cmpl $SIZE,36(%r12)
    jne fail
    mov $49,%ebp
    cmpl $1,40(%r12)
    jne fail
    mov $50,%ebp
    cmpq $-1,52(%r12)
    jne fail
    mov 44(%r12),%rbx
    mov $51,%ebp
    test %rbx,%rbx
    jz fail
    mov $52,%ebp
    open alias,0x80000000
    query
    mov $53,%ebp
    success
    mov $54,%ebp
    cmp 44(%r12),%rbx
    jne fail
    close
    mov %r14,%r13
    query 461
    mov $55,%ebp
    err 998
    close
    query
    mov $56,%ebp
    err 6
    lea root(%rip),%rcx
    xor %edx,%edx
    xor %r8d,%r8d
    lea 60(%r12),%r9
    movq $0,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    movq $0,56(%rsp)
    api 5
    mov $57,%ebp
    success
    mov $58,%ebp
    cmpl $SERIAL,60(%r12)
    jne fail
    mov $12,%ebp
    open first,0x40000000,1
    mov %r13,%r14
    query
    success
    cmpl $0,36(%r12)
    jne fail
    mov 44(%r12),%rbx
    open second,0x40000000,1
    query
    success
    cmpl $0,36(%r12)
    jne fail
    cmp 44(%r12),%rbx
    je fail
    close
    open nested
    query
    success
    cmpl $0,36(%r12)
    jne fail
    cmp 44(%r12),%rbx
    je fail
    close
    mov %r14,%r13
    mov %r13,%rcx
    lea data(%rip),%rdx
    mov $4,%r8d
    lea 64(%r12),%r9
    movq $0,32(%rsp)
    api 6
    success
    query
    success
    cmpl $4,36(%r12)
    jne fail
    cmp 44(%r12),%rbx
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
long_name: .asciz "Dated Metadata.txt"
alias: .asciz "DATEDM~1.TXT"
root: .asciz "C:/"
first: .asciz "ONE.BIN"
second: .asciz "TWO.BIN"
nested: .asciz "METADIR/ONE.BIN"
data: .ascii "LIVE"
receipt: .ascii "BY_HANDLE_FILE_INFORMATION: live metadata, volume serial and FAT identities passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'FATID', ASM, (
        b'ExitProcess', b'CreateFileA', b'GetFileInformationByHandle', b'GetLastError',
        b'CloseHandle', b'GetVolumeInformationA', b'WriteFile'), (
        f'CREATED={ticks(CREATED)}', f'ACCESSED={ticks(ACCESSED)}',
        f'MODIFIED={ticks(MODIFIED)}', f'SIZE={len(PAYLOAD)}', f'SERIAL={SERIAL}'),
        text_size=2560)


def prepare_disk(folder, disk):
    prepare(folder, disk)
    start = DATA_START * SECTOR
    empty = folder / 'ONE.BIN'
    empty.touch()
    run('mcopy', '-i', f'{disk}@@{start}', empty, '::/METADIR/')
    with disk.open('r+b') as stream:
        stream.seek(start + 67)
        stream.write(pack('<I', SERIAL))


if __name__ == '__main__':
    run_fixture(fixture, 'fatid.exe', RECEIPT, __doc__, prepare_disk=prepare_disk)
