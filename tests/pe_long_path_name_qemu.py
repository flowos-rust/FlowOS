#!/usr/bin/env python3
"""Expand genuine nested FAT aliases to UTF-16 paths without changing path form."""
from struct import unpack

from pe_disk_space_qemu import build_kernel32_fixture
from pe_nt_version_qemu import run_fixture

RECEIPT = 'GetLongPathNameW: nested FAT aliases, Unicode, relative paths and buffers passed'
ASM = r'''
.text
.global _start
.macro api idx
    .byte 0xff,0x15
    .long 0x2180+8*\idx-(0x1000+(. - _start)+4)
.endm
.macro query label,cap=90,ptr=0
    lea \label(%rip),%rcx
    lea \ptr(%r12),%rdx
    mov $\cap,%r8d
    api 1
.endm
.macro check label
    cmp $((\label\()_end-\label)/2-1),%eax
    jne fail
    mov %r12,%rdi
    lea \label(%rip),%rsi
    mov $(\label\()_end-\label),%ecx
    repe cmpsb
    jne fail
    cmpb $0x5a,\label\()_end-\label(%r12)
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
    lea folder(%rip),%rcx
    xor %edx,%edx
    api 3                     # create actual VFAT long folder and alias
    success
    lea absolute_expected(%rip),%rcx
    mov $0x40000000,%edx
    mov $1,%r8d
    xor %r9d,%r9d
    movq $1,32(%rsp)
    movq $0x80,40(%rsp)
    movq $0,48(%rsp)
    api 4                     # create Unicode name with short alias
    cmp $-1,%rax
    je fail
    mov %rax,%rcx
    api 5
    success
    mov $12,%ebp
    movq $-1,(%r12)
    query absolute_short,0
    cmp $((absolute_expected_end-absolute_expected)/2),%eax
    jne fail
    query absolute_short,(absolute_expected_end-absolute_expected)/2-1
    cmp $((absolute_expected_end-absolute_expected)/2),%eax
    jne fail
    cmpq $-1,(%r12)
    jne fail
    movb $0x5a,absolute_expected_end-absolute_expected(%r12)
    query absolute_short,(absolute_expected_end-absolute_expected)/2
    check absolute_expected
    movb $0x5a,verbatim_expected_end-verbatim_expected(%r12)
    query verbatim_short
    check verbatim_expected
    movb $0x5a,folder_trailing_end-folder_trailing(%r12)
    query folder_short_trailing
    check folder_trailing
    movb $0x5a,plain_end-plain(%r12)
    query plain
    check plain                # a real short-only root file keeps input case
    movb $0x5a,root_end-root(%r12)
    query root
    check root
    mov $13,%ebp
    lea folder_short(%rip),%rcx
    api 6
    success
    movb $0x5a,leaf_expected_end-leaf_expected(%r12)
    query leaf_short
    check leaf_expected         # do not prefix the process's working directory
    movb $0x5a,drive_leaf_expected_end-drive_leaf_expected(%r12)
    query drive_leaf_short
    check drive_leaf_expected
    mov $15,%ebp
    movb $0x5a,leaf_expected_end-leaf_expected(%r12)
    lea leaf_short(%rip),%rsi
    mov %r12,%rdi
    mov $(leaf_short_end-leaf_short),%ecx
    rep movsb
    mov %r12,%rcx
    mov %r12,%rdx
    mov $90,%r8d
    api 1                     # same input/output buffer is documented
    check leaf_expected
    mov $14,%ebp
    movq $-1,(%r12)
    query missing_file
    err 2
    query missing_parent
    err 3
    query unc
    err 50
    query malformed
    err 1113
    query double_slash
    err 123
    query trailing_file
    err 3
    query leaf_short,90,500
    err 998
    cmpq $-1,(%r12)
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
receipt: .ascii "GetLongPathNameW: nested FAT aliases, Unicode, relative paths and buffers passed"
receipt_end:
malformed: .short 0xd800,0
'''


def filename(label, path):
    data = (path + '\0').encode('utf-16le')
    units = unpack(f'<{len(data) // 2}H', data)
    return label + ': .short ' + ','.join(map(str, units)) + '\n' + label + '_end:\n'


def fixture(folder):
    directory, leaf = 'Folder With Spaces', 'Mixed سلام.txt'
    short_directory, short_leaf = 'folder~1', 'mixed~1.txt'
    full = f'{directory}\\{leaf}'
    short = f'{short_directory}\\{short_leaf}'
    labels = {'folder': directory, 'absolute_expected': 'C:\\' + full,
              'absolute_short': 'C:\\' + short, 'verbatim_expected': '\\\\?\\C:\\' + full,
              'verbatim_short': '\\\\?\\C:\\' + short, 'folder_trailing': 'C:\\' + directory + '\\',
              'folder_short_trailing': 'C:\\' + short_directory + '\\',
              'folder_short': short_directory, 'leaf_expected': leaf, 'leaf_short': short_leaf,
              'drive_leaf_expected': 'C:' + leaf, 'drive_leaf_short': 'C:' + short_leaf,
              'plain': 'longnam.exe', 'root': 'C:\\', 'missing_file': 'NOFILE.TXT',
              'missing_parent': 'C:\\NOFOLDER\\NOFILE.TXT', 'unc': '\\\\x\\y',
              'trailing_file': short_leaf + '\\', 'double_slash': 'C:\\\\'}
    source = ASM + ''.join(filename(k, v) for k, v in labels.items())
    return build_kernel32_fixture(folder, 'LONGNAM', source, (
        b'ExitProcess', b'GetLongPathNameW', b'GetLastError', b'CreateDirectoryW',
        b'CreateFileW', b'CloseHandle', b'SetCurrentDirectoryW'), text_size=2560)


if __name__ == '__main__':
    run_fixture(fixture, 'longnam.exe', RECEIPT, __doc__)
