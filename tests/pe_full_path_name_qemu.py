#!/usr/bin/env python3
"""Check lexical GetFullPathNameW without requiring any target file to exist."""
from pe_disk_space_qemu import build_kernel32_fixture
from pe_long_path_name_qemu import filename
from pe_nt_version_qemu import run_fixture

RECEIPT = 'GetFullPathNameW: lexical paths, UTF-16 file part and guarded buffers passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro query path,cap=96,out=0,pointer=256
    lea \path(%rip),%rcx
    mov $\cap,%edx
    lea \out(%r12),%r8
    lea \pointer(%r12),%r9
    api 1
.endm
.macro check expected,part=-1
    cmp $((\expected\()_end-\expected)/2-1),%eax
    jne fail
    lea \expected(%rip),%rsi
    mov %r12,%rdi
    mov $(\expected\()_end-\expected),%ecx
    repe cmpsb
    jne fail
 .if \part == -1
    cmpq $0,256(%r12)
 .else
    lea (2*\part)(%r12),%rax
    cmp %rax,256(%r12)
 .endif
    jne fail
.endm
.macro err code
    test %eax,%eax
    jnz fail
    api 2
    cmp $\code,%eax
    jne fail
.endm
.macro success
    test %eax,%eax
    jz fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    mov $11,%ebp
    lea cwd_relative(%rip),%rcx
    xor %edx,%edx
    api 3
    success
    lea cwd_relative(%rip),%rcx
    api 4
    success
    mov $12,%ebp
    movq $-1,(%r12)
    movq $-1,256(%r12)
    query relative,0
    cmp $((relative_expected_end-relative_expected)/2),%eax
    jne fail
    query relative,(relative_expected_end-relative_expected)/2-1
    cmp $((relative_expected_end-relative_expected)/2),%eax
    jne fail
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,256(%r12)
    jne fail
    query relative,(relative_expected_end-relative_expected)/2
    check relative_expected,RELATIVE_PART
    query drive_relative
    check drive_expected,DRIVE_PART
    query rooted
    check rooted_expected,ROOTED_PART
    query absolute
    check absolute_expected,ABSOLUTE_PART
    query directory
    check directory_expected
    query drive_root
    check drive_root_expected
    query short_alias
    check alias_expected,3
    query trim_final
    check trim_expected,3
    mov $13,%ebp
    movq $-1,(%r12)
    movq $-1,256(%r12)
    query relative,96,500
    err 998
    query relative,96,0,508
    err 998
    query relative,96,0,4
    err 87
    query unc
    err 50
    query off_drive_relative
    err 50
    query device
    err 50
    query malformed
    err 1113
    cmpq $-1,(%r12)
    jne fail
    cmpq $-1,256(%r12)
    jne fail
    query root_null_part,96,0,256
    check drive_root_expected
    lea root_null_part(%rip),%rcx
    mov $96,%edx
    mov %r12,%r8
    xor %r9d,%r9d
    api 1
    cmp $3,%eax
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
malformed: .short 0xd800,0
receipt: .ascii "GetFullPathNameW: lexical paths, UTF-16 file part and guarded buffers passed"
receipt_end:
'''


def fixture(folder):
    labels = {'cwd_relative': 'Work', 'relative': './غرفة📁/not-there.txt',
              'relative_expected': 'C:\\Work\\غرفة📁\\not-there.txt',
              'drive_relative': 'c:dir/../missing.bin', 'drive_expected': 'C:\\Work\\missing.bin',
              'rooted': '/fake//sub/../Absent.txt', 'rooted_expected': 'C:\\fake\\Absent.txt',
              'absolute': 'e:/folder/./missing', 'absolute_expected': 'e:\\folder\\missing',
              'directory': 'C:/fake/child/../', 'directory_expected': 'C:\\fake\\',
              'drive_root': 'd:/nonexistent/../../', 'drive_root_expected': 'd:\\',
              'short_alias': 'C:\\FAKE~1.TXT', 'alias_expected': 'C:\\FAKE~1.TXT',
              'trim_final': 'C:/name.txt.  ', 'trim_expected': 'C:\\name.txt',
              'unc': '\\\\server\\share', 'off_drive_relative': 'd:no.txt',
              'device': 'C:\\fake\\NUL.txt', 'root_null_part': 'd:/' }
    defs = []
    for short, key in [('RELATIVE', 'relative_expected'), ('DRIVE', 'drive_expected'),
                       ('ROOTED', 'rooted_expected'), ('ABSOLUTE', 'absolute_expected')]:
        prefix = labels[key].rsplit('\\', 1)[0] + '\\'
        defs.append(f'{short}_PART={len(prefix.encode("utf-16le")) // 2}')
    source = ASM + ''.join(filename(k, v) for k, v in labels.items())
    return build_kernel32_fixture(folder, 'FULLNAM', source, (
        b'ExitProcess', b'GetFullPathNameW', b'GetLastError',
        b'CreateDirectoryW', b'SetCurrentDirectoryW'), defs, text_size=2560)


if __name__ == '__main__':
    run_fixture(fixture, 'fullnam.exe', RECEIPT, __doc__)
