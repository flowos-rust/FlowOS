#!/usr/bin/env python3
"""Test the NT DLL version subset in a source-built x64 PE and offline VM.

Build the locked release kernel first. Requires QEMU/OVMF, GNU binutils,
sfdisk and mtools. No Windows binaries or persistent disks are used.
"""
import argparse
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import time

from pe_address_wait_qemu import DEFAULT_KERNEL, build_disk
from pe_disk_space_qemu import build_kernel32_fixture
from usb_fat_qemu import Qmp, regular, wait_text

SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
_start:
    sub $40,%rsp
    movabs $0x500000003000,%r12      # writable guest data, 512 bytes
    movw $0xffff,20(%r12)
    movl $276,(%r12)
    movl $0x13579bdf,276(%r12)       # beyond the basic layout
    mov $4321,%ecx
    extcall 0x21a8                   # SetLastError
    mov %r12,%rcx
    extcall 0x21e8                   # static ntdll!RtlGetVersion
    test %eax,%eax
    jne bad_basic
    extcall 0x21b0                   # GetLastError is untouched
    cmp $4321,%eax
    jne bad_basic
    cmpl $276,(%r12)
    jne bad_basic
    mov %gs:0x60,%rax                # same profile as the guest PEB
    mov 0x118(%rax),%edx
    cmp $10,%edx
    jne bad_basic
    cmp %edx,4(%r12)
    jne bad_basic
    mov 0x11c(%rax),%edx
    cmp %edx,8(%r12)
    jne bad_basic
    movzwl 0x120(%rax),%edx
    cmp %edx,12(%r12)
    jne bad_basic
    mov 0x124(%rax),%edx
    cmp %edx,16(%r12)
    jne bad_basic
    cmpw $0,20(%r12)
    jne bad_basic
    cmpl $0x13579bdf,276(%r12)
    jne bad_basic
    lea dll(%rip),%rcx
    extcall 0x2198                   # GetModuleHandleA
    test %rax,%rax
    jz bad_dynamic
    mov %rax,%r13
    mov %rax,%rcx
    lea symbol(%rip),%rdx
    extcall 0x21a0                   # GetProcAddress
    movabs $0x5000000021e8,%rdx
    cmp (%rdx),%rax
    jne bad_dynamic
    movl $284,(%r12)
    movq $-1,276(%r12)
    movl $0xdeadbeef,284(%r12)
    mov %r12,%rcx
    call *%rax
    test %eax,%eax
    jne bad_extended
    movabs $0x0001000000000000,%rax
    cmp %rax,276(%r12)
    jne bad_extended
    cmpl $0xdeadbeef,284(%r12)
    jne bad_extended
    mov %r13,%rcx
    lea unknown(%rip),%rdx
    extcall 0x21a0
    test %rax,%rax
    jne bad_dynamic
    extcall 0x21b0
    cmp $127,%eax                    # ERROR_PROC_NOT_FOUND
    jne bad_dynamic
    movl $277,(%r12)
    movl $0x12345678,4(%r12)
    mov %r12,%rcx
    extcall 0x21e8
    cmp $0xc000000d,%eax             # STATUS_INVALID_PARAMETER
    jne bad_argument
    cmpl $0x12345678,4(%r12)
    jne bad_argument
    movl $284,508(%r12)              # header fits but output cannot
    lea 508(%r12),%rcx
    extcall 0x21e8
    cmp $0xc0000005,%eax             # STATUS_ACCESS_VIOLATION
    jne bad_argument
    lea readonly(%rip),%rcx          # executable, not writable
    extcall 0x21e8
    cmp $0xc0000005,%eax
    jne bad_argument
    xor %ecx,%ecx
    extcall 0x21e8
    cmp $0xc0000005,%eax
    jne bad_argument
    mov $-11,%ecx
    extcall 0x2188                   # GetStdHandle(stdout)
    mov %rax,%rcx
    lea message(%rip),%rdx
    mov $(message_end-message),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x2190                   # WriteConsoleA
    test %eax,%eax
    jz bad_report
    mov $37,%ecx
    jmp exit
bad_basic:    mov $11,%ecx; jmp exit
bad_dynamic:  mov $12,%ecx; jmp exit
bad_extended: mov $13,%ecx; jmp exit
bad_argument: mov $14,%ecx; jmp exit
bad_report:   mov $15,%ecx
exit:
    extcall 0x2180                   # ExitProcess
    ud2
readonly: .long 276
dll: .asciz "ntdll.dll"
symbol: .asciz "RtlGetVersion"
unknown: .asciz "FlowOSFixtureMissingNtdllSymbol"
message: .ascii "NT DLL version: static and dynamic bindings, both layouts and failure checks passed"
message_end:
'''


def fixture(folder):
    return build_kernel32_fixture(folder, 'NTVERTST', SRC,
        (b'ExitProcess', b'GetStdHandle', b'WriteConsoleA', b'GetModuleHandleA',
         b'GetProcAddress', b'SetLastError', b'GetLastError'), ntdll=(b'RtlGetVersion',))


def run_fixture(make_fixture, exe, receipt, description, *, rtc_base=None, ram_mib=768, prepare_disk=None):
    cli = argparse.ArgumentParser(description=description)
    cli.add_argument('--kernel', type=Path, default=DEFAULT_KERNEL)
    cli.add_argument('--firmware', type=Path)
    for name in ('code', 'vars', 'out'):
        cli.add_argument('--' + name, type=Path, required=True)
    args = cli.parse_args()
    kernel, code, fw_vars = map(regular, (args.kernel, args.code, args.vars))
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    log = out / 'flow.serial'
    with TemporaryDirectory(prefix='flow-nt-test-') as tmp:
        tmp = Path(tmp)
        fixtures = make_fixture(tmp)
        if isinstance(fixtures, Path):
            fixtures = (fixtures,)
        disk = build_disk(tmp, kernel, *fixtures)
        if prepare_disk is not None:
            prepare_disk(tmp, disk)
        vars_copy = tmp / 'vars.fd'
        shutil.copyfile(fw_vars, vars_copy)
        command = ['qemu-system-x86_64']
        if args.firmware:
            command += ['-L', str(args.firmware)]
        if rtc_base is not None:
            command += ['-rtc', f'base={rtc_base},clock=vm']
        command += ['-machine', 'q35,accel=tcg', '-m', str(ram_mib), '-nic', 'none',
                    '-display', 'none', '-vga', 'none', '-device', 'virtio-gpu-pci',
                    '-qmp', 'stdio', '-monitor', 'none', '-no-reboot', '-serial', f'file:{log}',
                    '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
                    '-drive', f'if=pflash,format=raw,file={vars_copy}',
                    '-drive', f'if=none,format=raw,snapshot=on,file={disk},id=flow',
                    '-device', 'nvme,drive=flow,serial=FLOWNTVER,bootindex=1']
        with (out / 'qemu.stderr').open('wb') as stderr, subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr
        ) as proc:
            qmp = Qmp(proc)
            try:
                qmp.message()
                qmp.call('qmp_capabilities')
                wait_text(log, 'desktop: System + Files open', 45)
                time.sleep(2)
                qmp.key('meta_l', 'r')
                qmp.text(exe)
                wait_text(log, f'{exe} exited, code ', 25)
                time.sleep(5)
                qmp.shot(out / 'result.ppm')
                wait_text(log, f'{exe} exited, code 37 ', 2)
                wait_text(log, receipt, 2)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                proc.wait(timeout=5)
    print(receipt)


if __name__ == '__main__':
    run_fixture(fixture, 'ntvertst.exe',
                'NT DLL version: static and dynamic bindings, both layouts and failure checks passed',
                __doc__)
