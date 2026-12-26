#!/usr/bin/env python3
"""Open a real FLOWDATA file through the x64 native ABI in offline QEMU."""
from pe_address_wait_qemu import DATA_START, SECTOR, run
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'NtOpenFile: counted name, disk data, shared handles and guards passed'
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
.macro open access,share,options,status,out=0,iosb=16,attrs=40
    lea \out(%r12),%rcx
 .if \access == 0x00100001
    mov %r15d,%edx
 .else
    mov $\access,%edx
 .endif
    lea \attrs(%r12),%r8
    lea \iosb(%r12),%r9
    mov $(\share|(\options<<8)),%eax
    call native_open
 .if \status == 0
    test %eax,%eax
 .else
    cmp $\status,%eax
 .endif
    jne unexpected_status
.endm
.macro no_result
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,16(%r12)
    jne fail
    cmpq $-1,24(%r12)
    jne fail
.endm
.macro open_win access,share
    lea win_alias(%rip),%rcx
    mov $\access,%edx
    mov $\share,%r8d
    xor %r9d,%r9d
    movq $3,32(%rsp)
    movq $0,40(%rsp)
    movq $0,48(%rsp)
    api 1
.endm
.macro close handle
    mov \handle,%rcx
    api 2
    test %eax,%eax
    jz fail
.endm
_start:
    sub $88,%rsp
    movabs $0x500000003000,%r12
    mov $0x00100001,%r15d
    movl $48,40(%r12)
    lea 96(%r12),%rax
    mov %rax,56(%r12)
    movl $0x40,64(%r12)
    mov $11,%ebp
    lea dll(%rip),%rcx
    api 6
    test %rax,%rax
    jz fail
    mov %rax,%rcx
    lea symbol(%rip),%rdx
    api 7
    movabs $0x5000000021e8,%rdx
    cmp (%rdx),%rax
    jne fail
    name full, full_end           # next word is NOT NUL
    mov $0x1357,%ecx
    api 5
    open 0x00100001,1,0x60,0
    mov $21,%ebp
    mov (%r12),%r13
    cmpq $0,16(%r12)
    jne fail
    cmpq $1,24(%r12)               # FILE_OPENED, not FILE_CREATED
    mov $22,%ebp
    api 4
    cmp $0x1357,%eax
    jne fail
    mov %r13,%rcx
    xor %edx,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    lea 16(%r12),%rax
    mov %rax,32(%rsp)
    lea 128(%r12),%rax
    mov %rax,40(%rsp)
    movq $4,48(%rsp)
    movq $0,56(%rsp)
    movq $0,64(%rsp)
    mov $23,%ebp
    api 14                        # NtReadFile on a native-opened handle
    test %eax,%eax
    jnz fail
    cmpq $4,24(%r12)
    jne fail
    cmpl $0x44434241,128(%r12)
    jne fail
    mov $24,%ebp
    mov %r13,%rcx
    lea 128(%r12),%rdx
    mov $4,%r8d
    lea 144(%r12),%r9
    movq $0,32(%rsp)
    api 3                         # Same cursor, Win32 reads the next four bytes
    test %eax,%eax
    jz fail
    cmpl $0x48474645,128(%r12)
    jne fail
    mov $12,%ebp
    open_win 0x40000000,3
    cmp $-1,%rax
    jne fail
    api 4
    cmp $32,%eax
    jne fail
    open_win 0x80000000,1
    cmp $-1,%rax
    je fail
    mov %rax,%r14
    close %r13
    name alias, alias_end
    movq $-1,(%r12)
    movq $-1,16(%r12)
    movq $-1,24(%r12)
    open 0x00100002,3,0x60,0xc0000043
    no_result
    open 0x00100001,0,0x60,0xc0000043
    no_result
    close %r14
    open 0x80000000,0,0x20,0      # generic read includes SYNCHRONIZE
    mov (%r12),%rax
    close %rax
    mov $13,%ebp
    movq $-1,(%r12)
    movq $-1,16(%r12)
    movq $-1,24(%r12)
    open 1,1,0x60,0xc000000d
    open 0x00100001,1,0,0xc00000bb  # asynchronous paths are not accepted
    open 0x00100001,1,0x50,0xc00000bb
    open 0x00100001,8,0x60,0xc000000d
    open 0x00100001,1,0x60,0xc0000005,508
    open 0x00100001,1,0x60,0xc0000005,0,504
    open 0x00100001,1,0x60,0xc000000d,16
    open 0x00100001,1,0x60,0xc0000005,0,16,488
    movq $1,48(%r12)               # unsupported relative root handle
    open 0x00100001,1,0x60,0xc00000bb
    movq $0,48(%r12)
    subw $2,98(%r12)
    open 0x00100001,1,0x60,0xc0000033
    name embedded, embedded_end
    open 0x00100001,1,0x60,0xc0000033
    name full, full_end
    addw $2,96(%r12)               # now include the trailing unpaired surrogate
    addw $2,98(%r12)
    open 0x00100001,1,0x60,0xc0000033
    name absent, absent_end
    open 0x00100001,1,0x60,0xc0000034
    name no_parent, no_parent_end
    open 0x00100001,1,0x60,0xc000003a
    name folder, folder_end
    open 0x00100001,1,0x60,0xc00000ba
    no_result
    mov $14,%ebp
    name alias, alias_end
    open 0x00100006,0,0x60,0      # WRITE_DATA plus APPEND_DATA is not append-only
    mov (%r12),%r13
    mov %r13,%rcx
    xor %edx,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    lea 16(%r12),%rax
    mov %rax,32(%rsp)
    movb $'X',128(%r12)
    lea 128(%r12),%rax
    mov %rax,40(%rsp)
    movq $1,48(%rsp)
    movq $2,152(%r12)
    lea 152(%r12),%rax
    mov %rax,56(%rsp)
    movq $0,64(%rsp)
    api 15
    test %eax,%eax
    jnz fail
    cmpq $1,24(%r12)
    jne fail
    close %r13
    open_win 0x80000000,1
    cmp $-1,%rax
    je fail
    mov %rax,%r13
    mov %rax,%rcx
    lea 128(%r12),%rdx
    mov $17,%r8d
    lea 144(%r12),%r9
    movq $0,32(%rsp)
    api 3
    test %eax,%eax
    jz fail
    cmpl $16,144(%r12)
    jne fail
    cmpl $0x44584241,128(%r12)     # ABXD; file length unchanged
    jne fail
    close %r13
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
dll: .asciz "ntdll.dll"
symbol: .asciz "NtOpenFile"
native_open:
    sub $56,%rsp
    movzbl %al,%r10d
    movzbl %ah,%eax
    mov %r10,32(%rsp)
    mov %rax,40(%rsp)
    api 13
    add $56,%rsp
    ret
win_alias: .asciz "NTOPEND/NATIVE~1.BIN"
full: .short 92,'?','?',92,'C',':',92,'N','T','O','P','E','N','D',92,'N','a','t','i','v','e',' ','O','p','e','n',' ','D','a','t','a','.','b','i','n'
full_end: .short 0xd800
alias: .short 92,'?','?',92,'C',':',92,'N','T','O','P','E','N','D',92,'N','A','T','I','V','E','~','1','.','B','I','N'
alias_end:
embedded: .short 92,'?','?',92,'C',':',92,0,'x'
embedded_end:
absent: .short 92,'?','?',92,'C',':',92,'A','B','S','E','N','T','.','B','I','N'
absent_end:
no_parent: .short 92,'?','?',92,'C',':',92,'N','O','D','I','R',92,'X'
no_parent_end:
folder: .short 92,'?','?',92,'C',':',92,'N','T','O','P','E','N','D'
folder_end:
receipt: .ascii "NtOpenFile: counted name, disk data, shared handles and guards passed"
receipt_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'NTOPENT', ASM, (
        b'ExitProcess', b'CreateFileA', b'CloseHandle', b'ReadFile', b'GetLastError',
        b'SetLastError', b'GetModuleHandleA', b'GetProcAddress'),
        ntdll=(b'NtOpenFile', b'NtReadFile', b'NtWriteFile'), text_size=2560)


def prepare(folder, disk):
    data = f'{disk}@@{DATA_START * SECTOR}'
    source = folder / 'Native Open Data.bin'
    source.write_bytes(b'ABCDEFGHIJKLMNOP')
    run('mmd', '-i', data, '::/NTOPEND')
    run('mcopy', '-i', data, source, '::/NTOPEND/')


if __name__ == '__main__':
    run_fixture(fixture, 'ntopent.exe', RECEIPT, __doc__, prepare_disk=prepare)
