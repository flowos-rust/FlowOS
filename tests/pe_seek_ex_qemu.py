"""Verify the bounded Win32 64-bit file seek ABI in offline QEMU."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 seek: 64-bit offsets, EOF, shared cursor and errors passed'
SRC = r'''
.text
.global _start
.macro call_api addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro seek disp, mode, out=0
    mov %r13,%rcx
    movabs $\disp,%rdx
    .if \out
        mov %r12,%r8
    .else
        xor %r8d,%r8d
    .endif
    mov $\mode,%r9d
    call_api 0x21a0
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    lea name(%rip),%rcx
    mov $0xc0000000,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    movq $2,32(%rsp)                  # CREATE_ALWAYS
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    call_api 0x2188                    # CreateFileA
    cmp $-1,%rax
    je bad_file
    mov %rax,%r13
    mov %r13,%rcx
    lea bytes(%rip),%rdx
    mov $6,%r8d
    lea 16(%r12),%r9
    movq $0,32(%rsp)
    call_api 0x2190                    # WriteFile
    test %eax,%eax
    jz bad_file
    cmpl $6,16(%r12)
    jne bad_file
    movabs $0x1122334455667788,%r14
    mov %r14,8(%r12)
    seek 0x100000123,0,1
    test %eax,%eax
    jz bad_seek_1
    movabs $0x100000123,%r15
    cmp %r15,0(%r12)
    jne bad_seek_2
    cmp %r14,8(%r12)
    jne bad_seek_3
    mov %r13,%rcx
    lea 24(%r12),%rdx
    call_api 0x21b0                    # GetFileSizeEx: seek didn't extend
    test %eax,%eax
    jz bad_seek_4
    cmpq $6,24(%r12)
    jne bad_seek_5
    call read_one
    cmpl $0,16(%r12)                   # past EOF, no bytes read
    jne bad_seek_6
    seek -2,2,1
    test %eax,%eax
    jz bad_seek_7
    cmpq $4,0(%r12)
    jne bad_seek_8
    call read_one                      # same cursor as ReadFile
    cmpl $1,16(%r12)
    jne bad_seek_9
    cmpb $101,32(%r12)
    jne bad_seek_10
    seek -6,1,1                        # would seek before file start
    test %eax,%eax
    jnz bad_errors
    call_api 0x21a8                    # GetLastError
    cmp $131,%eax
    jne bad_errors
    cmpq $4,0(%r12)                    # output unchanged
    jne bad_errors
    mov %r13,%rcx
    xor %edx,%edx
    lea bytes(%rip),%r8                # read-only output
    xor %r9d,%r9d
    call_api 0x21a0
    test %eax,%eax
    jnz bad_errors
    call_api 0x21a8
    cmp $998,%eax
    jne bad_errors
    seek 0,1,1
    test %eax,%eax
    jz bad_errors
    cmpq $5,0(%r12)                    # failed seeks didn't move it
    jne bad_errors
    seek 0x7fffffffffffffff,0          # optional output omitted
    test %eax,%eax
    jz bad_errors
    seek 1,1,1                        # reject overflow
    test %eax,%eax
    jnz bad_errors
    seek 0,4,1                        # invalid method
    test %eax,%eax
    jnz bad_errors
    xor %ecx,%ecx
    xor %edx,%edx
    xor %r8d,%r8d
    xor %r9d,%r9d
    call_api 0x21a0
    test %eax,%eax
    jnz bad_errors
    call_api 0x21a8
    cmp $6,%eax
    jne bad_errors
    mov $-11,%ecx
    call_api 0x21b8                    # GetStdHandle
    mov %rax,%rcx
    lea message(%rip),%rdx
    mov $(message_end-message),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    call_api 0x21c0                    # WriteConsoleA
    test %eax,%eax
    jz bad_errors
    mov $37,%ecx
    jmp exit
read_one:
    sub $40,%rsp
    mov %r13,%rcx
    lea 32(%r12),%rdx
    mov $1,%r8d
    lea 16(%r12),%r9
    movq $0,32(%rsp)
    call_api 0x2198                    # ReadFile
    add $40,%rsp
    test %eax,%eax
    jz bad_file
    ret
bad_file:   mov $11,%ecx; jmp exit
bad_seek_1: mov $41,%ecx; jmp exit
bad_seek_2: mov $42,%ecx; jmp exit
bad_seek_3: mov $43,%ecx; jmp exit
bad_seek_4: mov $44,%ecx; jmp exit
bad_seek_5: mov $45,%ecx; jmp exit
bad_seek_6: mov $46,%ecx; jmp exit
bad_seek_7: mov $47,%ecx; jmp exit
bad_seek_8: mov $48,%ecx; jmp exit
bad_seek_9: mov $49,%ecx; jmp exit
bad_seek_10: mov $50,%ecx; jmp exit
bad_errors: mov $13,%ecx
exit:
    call_api 0x2180
    ud2
name: .asciz "SEEK.TXT"
bytes: .ascii "abcdef"
message: .ascii "Win32 seek: 64-bit offsets, EOF, shared cursor and errors passed"
message_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'SEEKTEST', SRC,
        (b'ExitProcess', b'CreateFileA', b'WriteFile', b'ReadFile',
         b'SetFilePointerEx', b'GetLastError', b'GetFileSizeEx',
         b'GetStdHandle', b'WriteConsoleA'))


if __name__ == '__main__':
    run_fixture(fixture, 'seektest.exe', RECEIPT, __doc__)
