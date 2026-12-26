#!/usr/bin/env python3
"""Check NtCreateFile dispositions against persistent guest FAT entries."""
from pe_address_wait_qemu import DATA_START, SECTOR, run
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'NtCreateFile: new files, open, overwrite and refusal paths passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro name first,last
    leaq \first(%rip),%rax
    movq %rax,104(%r12)
    movw $(\last-\first),96(%r12)
    movw $(\last-\first),98(%r12)
.endm
.macro create disp,expected,share=3,access=0xc0000000,out=0
    lea \out(%r12),%rcx
    mov $\access,%edx
    mov $(\disp|(\share<<8)),%eax
    call create_file
 .if \expected == 0
    test %eax,%eax
 .else
    cmp $\expected,%eax
 .endif
    jne unexpected_status
.endm
.macro result info
    cmpq $0,16(%r12)
    jne fail
    cmpq $\info,24(%r12)
    jne fail
    mov (%r12),%r13
.endm
.macro leave_empty_outputs
    movq $-1,(%r12)
    movq $-1,16(%r12)
    movq $-1,24(%r12)
.endm
.macro assert_empty_outputs
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,16(%r12)
    jne fail
    cmpq $-1,24(%r12)
    jne fail
.endm
.macro close
    mov %r13,%rcx
    api 1
    test %eax,%eax
    jz fail
.endm
.macro read bytes, value=0
    mov $\bytes,%ebx
    call read_four
 .if \bytes == 4
    cmpl $\value,128(%r12)
    jne fail
 .endif
.endm
_start:
    sub $104,%rsp
    movabs $0x500000003000,%r12
    movl $48,40(%r12)
    lea 96(%r12),%rax
    mov %rax,56(%r12)
    movl $0x40,64(%r12)
    movq $0x80,168(%r12)       # FILE_ATTRIBUTE_NORMAL (default)
    movq $0x60,176(%r12)       # SYNCHRONOUS_IO_NONALERT | NON_DIRECTORY_FILE
    mov $11,%ebp
    name fresh, fresh_end
    create 1,0xc0000034        # FILE_OPEN will not create
    create 4,0xc0000034        # FILE_OVERWRITE will not create
    lea 184(%r12),%rax
    mov %rax,160(%r12)         # real optional allocation pointer, zero here
    create 2,0                 # FILE_CREATE creates a new empty file
    result 2
    read 0
    call write_four
    close
    create 2,0xc0000035        # FILE_CREATE will not replace existing data
    create 3,0                 # FILE_OPEN_IF opens it without truncating
    result 1
    read 4,0x44434241
    close
    create 1,0
    result 1
    close
    mov $12,%ebp
    name seed, seed_end
    create 1,0,1,0x80000000   # existing handle forbids write sharing
    result 1
    name alias, alias_end
    create 5,0xc0000043        # FILE_OVERWRITE_IF cannot truncate same FAT entry
    read 4,0x54534554         # TEST remains
    close
    create 1,0
    result 1
    mov %r13,%rcx
    mov $3,%edx
    xor %r8d,%r8d
    mov $4,%r9d
    movq $0,32(%rsp)
    lea 208(%r12),%rax
    mov %rax,40(%rsp)
    api 4                     # another handle's byte lock blocks truncate
    test %eax,%eax
    jz fail
    create 4,0xc0000054
    close
    create 4,0
    result 3
    read 0                    # overwrite existing returns empty file
    call write_four
    close
    create 5,0
    result 3
    read 0
    close
    name second, second_end
    create 5,0
    result 2                  # overwrite-if on an absent name creates it
    close
    name third, third_end
    create 3,0
    result 2                  # open-if on an absent name creates it
    close
    mov $13,%ebp
    name guard, guard_end
    leave_empty_outputs
    create 2,0xc0000005,3,0xc0000000,508
    movq $4096,184(%r12)
    create 2,0xc00000bb        # unsupported positive preallocation
    movq $-1,184(%r12)
    create 2,0xc000000d
    movq $0,160(%r12)
    movq $1,168(%r12)         # unsupported explicit attributes
    create 2,0xc00000bb
    movq $0,168(%r12)
    movq $1,200(%r12)         # nonzero EaLength, the 11th argument
    create 2,0xc00000bb
    movq $0,200(%r12)
    create 0,0xc00000bb        # no supersede or DELETE support
    create 6,0xc000000d
    create 2,0xc0000022,3,0x80000000
    create 1,0xc0000034        # all refusals left the guard path absent
    assert_empty_outputs
    name read_only, read_only_end
    create 5,0xc0000022
    create 1,0,1,0x80000000
    result 1
    read 4,0x44414552         # READ remains unmodified
    close
    mov $14,%ebp
    name exe, exe_end
    create 4,0xc0000022        # truncating the guest image is never allowed
    lea receipt(%rip),%rdi
    mov $(receipt_end-receipt),%esi
    mov $1,%eax
    int $0x80
    mov $37,%ebp
fail:
    mov %ebp,%ecx
    api 0
    ud2
unexpected_status:
    mov %eax,%ecx
    api 0
    ud2
create_file:
    sub $88,%rsp
    lea 40(%r12),%r8
    lea 16(%r12),%r9
    mov %eax,%r10d
    shr $8,%r10d
    movzbl %al,%eax
    movq %r10,48(%rsp)
    movq %rax,56(%rsp)
    movq 160(%r12),%rax
    movq %rax,32(%rsp)
    movq 168(%r12),%rax
    movq %rax,40(%rsp)
    movq 176(%r12),%rax
    movq %rax,64(%rsp)
    movq $0,72(%rsp)
    movq 200(%r12),%rax
    movq %rax,80(%rsp)
    api 13
    add $88,%rsp
    ret
read_four:
    sub $56,%rsp
    mov %r13,%rcx
    lea 128(%r12),%rdx
    mov $4,%r8d
    lea 144(%r12),%r9
    movq $0,32(%rsp)
    api 2
    add $56,%rsp
    test %eax,%eax
    jz fail
    cmp %ebx,144(%r12)
    jne fail
    ret
write_four:
    sub $56,%rsp
    mov %r13,%rcx
    lea sample(%rip),%rdx
    mov $4,%r8d
    lea 144(%r12),%r9
    movq $0,32(%rsp)
    api 3
    add $56,%rsp
    test %eax,%eax
    jz fail
    cmpl $4,144(%r12)
    jne fail
    ret
fresh: .short 92,'?','?',92,'C',':',92,'F','R','E','S','H','.','B','I','N'
fresh_end:
seed: .short 92,'?','?',92,'C',':',92,'O','l','d',' ','D','a','t','a',' ','F','i','l','e','.','b','i','n'
seed_end:
alias: .short 92,'?','?',92,'C',':',92,'O','L','D','D','A','T','~','1','.','B','I','N'
alias_end:
second: .short 92,'?','?',92,'C',':',92,'S','E','C','O','N','D','.','B','I','N'
second_end:
third: .short 92,'?','?',92,'C',':',92,'T','H','I','R','D','.','B','I','N'
third_end:
guard: .short 92,'?','?',92,'C',':',92,'G','U','A','R','D','.','B','I','N'
guard_end:
read_only: .short 92,'?','?',92,'C',':',92,'R','E','A','D','O','N','L','Y','.','B','I','N'
read_only_end:
exe: .short 92,'?','?',92,'C',':',92,'N','T','C','R','E','A','T','E','.','E','X','E'
exe_end:
sample: .ascii "ABCD"
receipt: .ascii "NtCreateFile: new files, open, overwrite and refusal paths passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'NTCREATE', ASM, (
        b'ExitProcess', b'CloseHandle', b'ReadFile', b'WriteFile', b'LockFileEx'),
        ntdll=(b'NtCreateFile',), text_size=2560)


def prepare(folder, disk):
    data = f'{disk}@@{DATA_START * SECTOR}'
    seed = folder / 'Old Data File.bin'
    seed.write_bytes(b'TEST')
    read_only = folder / 'READONLY.BIN'
    read_only.write_bytes(b'READ')
    run('mcopy', '-i', data, seed, read_only, '::/')
    run('mattrib', '-i', data, '+r', '::/READONLY.BIN')


if __name__ == '__main__':
    run_fixture(fixture, 'ntcreate.exe', RECEIPT, __doc__, prepare_disk=prepare)
