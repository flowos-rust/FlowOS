"""Check Flow's installed code pages and conversion agreement in offline QEMU."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'Win32 code pages: ANSI/OEM ASCII, UTF-8, conversion and guards passed'
SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro cpinfo page, width
    mov $\page,%ecx
    mov %r12,%rdx
    extcall 0x21a0
    cmp $1,%eax
    jne bad_info
    cmpl $\width,0(%r12)
    jne bad_info
    cmpw $63,4(%r12)                   # '?' and second default byte zero
    jne bad_info
    cmpq $0,6(%r12)                    # no DBCS lead-byte table
    jne bad_info
    cmpl $0,14(%r12)
    jne bad_info
    cmpl $0x76543210,20(%r12)           # exact CPINFO boundary
    jne bad_info
.endm
_start:
    sub $72,%rsp
    movabs $0x500000003000,%r12
    extcall 0x2188                     # GetACP()
    cmp $20127,%eax
    jne bad_page
    mov %eax,%r13d
    extcall 0x2190                     # GetOEMCP()
    cmp %r13d,%eax
    jne bad_page
    mov %eax,%ecx
    extcall 0x2198                     # IsValidCodePage
    test %eax,%eax
    jz bad_page
    mov $65001,%ecx
    extcall 0x2198
    test %eax,%eax
    jz bad_page
    mov $1252,%ecx
    extcall 0x2198
    test %eax,%eax
    jnz bad_page
    xor %ecx,%ecx                      # selector is not an installed ID
    extcall 0x2198
    test %eax,%eax
    jnz bad_page
    movl $0x76543210,20(%r12)
    cpinfo 0,1
    cpinfo 1,1
    cpinfo 20127,1
    cpinfo 65001,4
    mov $1252,%ecx
    mov %r12,%rdx
    extcall 0x21a0
    test %eax,%eax
    jnz bad_info
    extcall 0x21c8                     # GetLastError
    cmp $87,%eax
    jne bad_info
    cmpl $4,0(%r12)
    jne bad_info
    mov $65001,%ecx
    lea ascii(%rip),%rdx               # read-only output
    extcall 0x21a0
    test %eax,%eax
    jnz bad_info
    extcall 0x21c8
    cmp $998,%eax
    jne bad_info
    mov %r13d,%ecx                     # concrete ID returned by GetACP
    xor %edx,%edx
    lea ascii(%rip),%r8
    mov $2,%r9d
    lea 32(%r12),%rax
    mov %rax,32(%rsp)
    movq $2,40(%rsp)
    extcall 0x21a8                     # MultiByteToWideChar
    cmp $2,%eax
    jne bad_convert
    cmpl $0x007a0041,32(%r12)
    jne bad_convert
    mov $1,%ecx                        # select OEM ASCII, not the numeric ID
    xor %edx,%edx
    lea 32(%r12),%r8
    mov $2,%r9d
    lea 48(%r12),%rax
    mov %rax,32(%rsp)
    movq $2,40(%rsp)
    movq $0,48(%rsp)
    movq $0,56(%rsp)
    extcall 0x21b0                     # WideCharToMultiByte
    cmp $2,%eax
    jne bad_convert
    cmpw $0x7a41,48(%r12)
    jne bad_convert
    mov $65001,%ecx
    xor %edx,%edx
    lea utf8(%rip),%r8
    mov $6,%r9d
    lea 32(%r12),%rax
    mov %rax,32(%rsp)
    movq $3,40(%rsp)
    extcall 0x21a8
    cmp $3,%eax
    jne bad_convert
    cmpl $0xd83d0633,32(%r12)           # Arabic seen and emoji high surrogate
    jne bad_convert
    cmpw $0xde00,36(%r12)
    jne bad_convert
    mov $-11,%ecx
    extcall 0x21b8                     # GetStdHandle
    mov %rax,%rcx
    lea message(%rip),%rdx
    mov $(message_end-message),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x21c0                     # WriteConsoleA
    test %eax,%eax
    jz bad_convert
    mov $37,%ecx
    jmp exit
bad_page:    mov $11,%ecx; jmp exit
bad_info:    mov $12,%ecx; jmp exit
bad_convert: mov $13,%ecx
exit:
    extcall 0x2180
    ud2
ascii: .ascii "Az"
utf8: .byte 0xd8,0xb3,0xf0,0x9f,0x98,0x80
message: .ascii "Win32 code pages: ANSI/OEM ASCII, UTF-8, conversion and guards passed"
message_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'CPTEST', SRC,
        (b'ExitProcess', b'GetACP', b'GetOEMCP', b'IsValidCodePage',
         b'GetCPInfo', b'MultiByteToWideChar', b'WideCharToMultiByte',
         b'GetStdHandle', b'WriteConsoleA', b'GetLastError'))


if __name__ == '__main__':
    run_fixture(fixture, 'cptest.exe', RECEIPT, __doc__)
