#!/usr/bin/env python3
"""Check Win32 UTC SYSTEMTIME/FILETIME conversions in an offline Flow VM.

Build the kernel with cargo build --locked --release --manifest-path
kernel/Cargo.toml. Requires QEMU/OVMF, GNU binutils, sfdisk and mtools.
"""
import argparse
from datetime import datetime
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
.macro check_ft label, expected
    lea \label(%rip),%rcx
    lea 0(%r12),%rdx
    extcall 0x2188
    test %eax,%eax
    jz encode_fail
    movabs $\expected,%rax
    cmp %rax,(%r12)
    jne encode_fail
.endm
.macro check_st label, expected
    lea \label(%rip),%rcx
    lea 16(%r12),%rdx
    extcall 0x2190
    test %eax,%eax
    jz decode_fail
    lea \expected(%rip),%rax
    mov 0(%rax),%r10
    cmp %r10,16(%r12)
    jne decode_fail
    mov 8(%rax),%r10
    cmp %r10,24(%r12)
    jne decode_fail
.endm
.macro check_error code
    test %eax,%eax
    jnz args_fail
    extcall 0x2198
    cmp $\code,%eax
    jne args_fail
    cmpq $123,0(%r12)
    jne args_fail
    cmpq $456,8(%r12)
    jne args_fail
.endm
_start:
    sub $56,%rsp
    movabs $0x500000003000,%r12
    check_ft epoch,0
    check_ft leap,LEAP
    check_ft latest,LATEST
    check_st zero,epoch_expected
    check_st fractional,leap_expected
    check_st latest_ticks,latest_expected
    movq $123,0(%r12)
    movq $456,8(%r12)
    lea invalid(%rip),%rcx
    lea 0(%r12),%rdx
    extcall 0x2188
    check_error 87
    lea high_bit(%rip),%rcx
    lea 0(%r12),%rdx
    extcall 0x2190
    check_error 87
    mov $5,%ecx
    lea 0(%r12),%rdx
    extcall 0x2188
    check_error 998
    lea leap(%rip),%rcx
    lea leap(%rip),%rdx        # read-only image text, not a writable result
    extcall 0x2188
    check_error 998
    mov $-11,%ecx
    extcall 0x21a0
    mov %rax,%rcx
    lea success(%rip),%rdx
    mov $success_end-success,%r8d
    lea 64(%r12),%r9
    movq $0,32(%rsp)
    extcall 0x21a8
    test %eax,%eax
    jz args_fail
    mov $37,%ecx
    jmp exit
encode_fail:
    mov $11,%ecx
    jmp exit
decode_fail:
    mov $12,%ecx
    jmp exit
args_fail:
    mov $13,%ecx
exit:
    extcall 0x2180
invalid:         .short 1900,2,0,29,0,0,0,0
zero:            .quad 0
fractional:      .quad LEAP+9999  # sub-millisecond ticks are truncated
latest_ticks:    .quad LATEST
high_bit:        .quad 0x8000000000000000
success:         .ascii "Win32 time: UTC epoch, leap day, milliseconds and errors verified\n"
success_end:
'''


def fixture(folder):
    epoch = datetime(1601, 1, 1)
    leap = datetime(2000, 2, 29, 12, 34, 56, 789000)
    # Python datetime ends at 9999. The Gregorian cycle repeats every
    # 400 years, including weekday, so shift back 70 whole cycles.
    latest = datetime(2827, 12, 31, 23, 59, 59, 999000)

    def ticks(time, extra_days=0):
        diff = time - epoch
        return ((diff.days + extra_days) * 86400 + diff.seconds) * 10_000_000 + diff.microseconds * 10

    def fields(time, year=None, weekday=None):
        return ','.join(map(str, (year or time.year, time.month,
            (time.weekday() + 1) % 7 if weekday is None else weekday,
            time.day, time.hour, time.minute, time.second, time.microsecond // 1000)))

    src = SRC
    for name, value, year in (('epoch', epoch, None), ('leap', leap, None), ('latest', latest, 30827)):
        src += f'{name}: .short {fields(value, year, 65535)}\n'
        src += f'{name}_expected: .short {fields(value, year)}\n'
    return build_kernel32_fixture(folder, 'TIMETEST', src,
        (b'ExitProcess', b'SystemTimeToFileTime', b'FileTimeToSystemTime',
         b'GetLastError', b'GetStdHandle', b'WriteConsoleA'),
        (f'LEAP={ticks(leap)}', f'LATEST={ticks(latest, 70 * 146097)}'))


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--kernel', type=Path, default=DEFAULT_KERNEL)
    cli.add_argument('--firmware', type=Path)
    for name in ('code', 'vars', 'out'):
        cli.add_argument('--' + name, type=Path, required=True)
    args = cli.parse_args()
    kernel, code, fw_vars = map(regular, (args.kernel, args.code, args.vars))
    args.out.mkdir(parents=True, exist_ok=False)
    out = args.out.resolve()
    log = out / 'flow.serial'
    with TemporaryDirectory(prefix='flow-filetime-') as tmp:
        tmp = Path(tmp)
        disk = build_disk(tmp, kernel, fixture(tmp))
        vars_copy = tmp / 'vars.fd'
        shutil.copyfile(fw_vars, vars_copy)
        command = ['qemu-system-x86_64']
        if args.firmware:
            command += ['-L', str(args.firmware)]
        command += ['-machine', 'q35,accel=tcg', '-m', '768', '-nic', 'none',
                    '-display', 'none', '-vga', 'none', '-device', 'virtio-gpu-pci',
                    '-qmp', 'stdio', '-monitor', 'none', '-no-reboot', '-serial', f'file:{log}',
                    '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
                    '-drive', f'if=pflash,format=raw,file={vars_copy}',
                    '-drive', f'if=none,format=raw,snapshot=on,file={disk},id=flow',
                    '-device', 'nvme,drive=flow,serial=FLOWTIME,bootindex=1']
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
                qmp.text('timetest.exe')
                wait_text(log, 'timetest.exe exited, code ', 25)
                time.sleep(5)
                qmp.shot(out / 'result.ppm')
                wait_text(log, 'timetest.exe exited, code 37 ', 2)
                wait_text(log, 'Win32 time: UTC epoch, leap day, milliseconds and errors verified', 2)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                proc.wait(timeout=5)
    print('QEMU passed both Win32 UTC conversions, valid boundaries, and rejected inputs.')


if __name__ == '__main__':
    main()
