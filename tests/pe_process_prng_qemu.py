#!/usr/bin/env python3
"""Test bounded ProcessPrng via source-built x64 PE, with/without RDRAND.
Both machines are offline and use disposable regular disk images only.
The fixture tests distinct samples and full buffer writes; it never logs
random bytes and is not a statistical or physical entropy certification.
"""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
import shutil
import subprocess
import time

from struct import pack_into

from pe_address_wait_qemu import build_disk, DEFAULT_KERNEL, run
from usb_fat_qemu import Qmp, regular, wait_text

WITH_RNG = "ProcessPrng: RDRAND, static/dynamic, limits and writable ranges passed"
WITHOUT_RNG = "ProcessPrng: no RDRAND, safe refusals and untouched output passed"

SRC = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
.macro rng size, offset
    lea \offset(%r12),%rcx
    mov $\size,%edx
    extcall 0x21e8
.endm
.macro err expected
    test %eax,%eax
    jnz bad_args
    extcall 0x21b0
    cmp $\expected,%eax
    jne bad_args
.endm
_start:
    sub $0x1128,%rsp               # aligned Win64 shadow space + scratch
    movabs $0x500000003000,%r12    # 512 writable declared bytes
    movl $1,%eax
    cpuid
    shr $30,%ecx
    and $1,%ecx
    cmp $EXPECT_RDRAND,%ecx         # don't let a misconfigured VM pass
    jne bad_cpu

    lea dll(%rip),%rcx
    extcall 0x2198                  # GetModuleHandleA
    test %rax,%rax
    jz bad_dynamic
    mov %rax,%r13
    lea dll(%rip),%rcx
    extcall 0x21b8                  # LoadLibraryA
    cmp %r13,%rax
    jne bad_dynamic
    mov %r13,%rcx
    lea symbol(%rip),%rdx
    extcall 0x21a0                  # GetProcAddress
    movabs $0x5000000021e8,%rdx
    cmp (%rdx),%rax
    jne bad_dynamic
    mov %rax,%r14
    mov %r13,%rcx
    lea absent(%rip),%rdx
    extcall 0x21a0
    test %rax,%rax
    jnz bad_dynamic
    extcall 0x21b0
    cmp $127,%eax
    jne bad_dynamic

    mov %gs:0x60,%rax               # PEB.Ldr load-order list
    mov 0x18(%rax),%rax
    lea 0x10(%rax),%r15             # list sentinel
    mov (%r15),%rbx
    mov $40,%ecx
find_module:
    cmp %r15,%rbx
    je bad_dynamic
    cmp %r13,0x30(%rbx)
    je found_module
    mov (%rbx),%rbx
    loop find_module
    jmp bad_dynamic
found_module:
    cmpw $40,0x58(%rbx)             # BCRYPTPRIMITIVES.DLL (20 UTF16)
    jne bad_dynamic
    mov 0x60(%rbx),%rsi
    lea wide_name(%rip),%rdi
    mov $42,%ecx
    repe cmpsb
    jne bad_dynamic
    mov %r13,%rcx
    extcall 0x21c0                  # FreeLibrary leaves system module pinned
    test %eax,%eax
    jz bad_dynamic

    mov $4321,%ecx
    extcall 0x21a8                  # SetLastError
    xor %ecx,%ecx                   # zero-length NULL touches no buffer
    xor %edx,%edx
    extcall 0x21e8
    cmp $1,%eax
    jne bad_args
    extcall 0x21b0
    cmp $4321,%eax
    jne bad_args

    movl $0x78563412,508(%r12)
    rng 8,508                       # starts writable, ends outside region
    err 998
    cmpl $0x78563412,508(%r12)        # no partial write
    jne bad_args
    lea readonly(%rip),%rcx
    mov $4,%edx
    extcall 0x21e8
    err 998
    cmpl $0x89abcdef,readonly(%rip)
    jne bad_args
    xor %ecx,%ecx
    mov $1,%edx
    extcall 0x21e8
    err 998
    mov $-1,%rcx
    mov $8,%edx
    extcall 0x21e8
    err 998
    movq $0x1234,(%r12)
    rng 4097,0                      # request cap
    err 87
    cmpq $0x1234,(%r12)
    jne bad_args
    mov $-1,%rdx                    # SIZE_T, not truncated to 32 bits
    mov %r12,%rcx
    extcall 0x21e8
    err 87

    mov %r12,%rdi
    mov $0xa5,%al
    mov $256,%ecx
    rep stosb
.if EXPECT_RDRAND
    mov $4321,%ecx
    extcall 0x21a8
    rng 17,1                       # odd length and unaligned destination
    cmp $1,%eax
    jne bad_entropy
    extcall 0x21b0
    cmp $4321,%eax
    jne bad_entropy
    cmpb $0xa5,0(%r12)
    jne bad_entropy
    cmpb $0xa5,18(%r12)
    jne bad_entropy
    lea 65(%r12),%rcx
    mov $17,%edx
    call *%r14                     # dynamic call is the same trampoline
    cmp $1,%eax
    jne bad_entropy
    cmpb $0xa5,64(%r12)
    jne bad_entropy
    cmpb $0xa5,82(%r12)
    jne bad_entropy
    lea 1(%r12),%rsi
    lea 65(%r12),%rdi
    mov $17,%ecx
    repe cmpsb                     # two independent nonconstant samples
    je bad_entropy
    movabs $0xa5a5a5a5a5a5a5a5,%r15
    cmp %r15,1(%r12)
    je bad_entropy
    cmp %r15,65(%r12)
    je bad_entropy

    lea 63(%rsp),%rbx               # scratch across page boundary
    mov %rbx,%rdi
    mov $0xa5,%al
    mov $4098,%ecx
    rep stosb
    lea 1(%rbx),%rcx
    mov $4096,%edx
    extcall 0x21e8
    cmp $1,%eax
    jne bad_entropy
    cmpb $0xa5,0(%rbx)
    jne bad_entropy
    cmpb $0xa5,4097(%rbx)
    jne bad_entropy
    cmp %r15,1(%rbx)
    je bad_entropy
    cmp %r15,4089(%rbx)
    je bad_entropy
.else
    rng 17,1
    err 50                          # CPU lacks hardware randomness
    lea 65(%r12),%rcx
    mov $17,%edx
    call *%r14
    err 50
    mov %r12,%rdi
    mov $0xa5,%al
    mov $256,%ecx
    repe scasb                      # no bytes modified on either failed call
    jne bad_entropy
.endif
    mov $-11,%ecx
    extcall 0x2188
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(receipt_end-receipt),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x2190
    test %eax,%eax
    jz bad_report
    mov $37,%ecx
    jmp exit
bad_cpu: mov $11,%ecx; jmp exit
bad_dynamic: mov $12,%ecx; jmp exit
bad_args: mov $13,%ecx; jmp exit
bad_entropy: mov $14,%ecx; jmp exit
bad_report: mov $15,%ecx
exit:
    extcall 0x2180
    ud2
dll: .asciz "BcRyPtPrImItIvEs.DlL"
symbol: .asciz "ProcessPrng"
absent: .asciz "NoSuchEntropyExport"
readonly: .long 0x89abcdef
wide_name: .short 66,67,82,89,80,84,80,82,73,77,73,84,73,86,69,83,46,68,76,76,0
receipt: .ascii "TEST_RECEIPT"
receipt_end:
'''


def fixture(folder, expect):
    receipt = WITH_RNG if expect else WITHOUT_RNG
    asm,obj,binfile=(folder/('PRNGTEST'+suffix) for suffix in ('.s','.o','.bin'))
    asm.write_text(SRC.replace('TEST_RECEIPT',receipt))
    run('as','--64','--defsym',f'EXPECT_RDRAND={int(expect)}','-o',obj,asm)
    run('objcopy','-O','binary','-j','.text',obj,binfile)
    body=binfile.read_bytes()
    assert len(body)<=2048
    header=bytearray(512)
    header[:2]=b'MZ'
    pack_into('<I',header,60,0x40)
    header[0x40:0x44]=b'PE\0\0'
    pack_into('<HHIIIHH',header,0x44,0x8664,3,0,0,0,240,0x22)
    x=0x58
    pack_into('<H',header,x,0x20b)
    pack_into('<II',header,x+16,0x1000,0x1000)
    pack_into('<QII',header,x+24,0x500000000000,4096,512)
    pack_into('<II',header,x+56,0x4000,512)
    pack_into('<H',header,x+68,3)
    pack_into('<QQQQII',header,x+72,1024*1024,4096,1024*1024,4096,0,16)
    pack_into('<II',header,x+120,0x2000,60)
    for i,(name,size,raw,flags) in enumerate([
            (b'.text',2048,512,0x60000020),(b'.rdata',1024,2560,0x40000040),
            (b'.data',512,3584,0xc0000040)]):
        pack_into('<8sIIIIIIHHI',header,x+240+40*i,name,size,0x1000*(i+1),
                  size,raw,0,0,0,0,flags)
    rdata=bytearray(1024)
    pack_into('<IIIII',rdata,0,0x2100,0,0,0x2050,0x2180)
    pack_into('<IIIII',rdata,20,0x20c0,0,0,0x2060,0x21e8)
    rdata[0x50:0x5d]=b'kernel32.dll\0'
    dll=b'BcRyPtPrImItIvEs.DlL\0'
    rdata[0x60:0x60+len(dll)]=dll
    imports=(b'ExitProcess',b'GetStdHandle',b'WriteConsoleA',b'GetModuleHandleA',
             b'GetProcAddress',b'SetLastError',b'GetLastError',b'LoadLibraryA',b'FreeLibrary')
    for symbols,lookup,iat,first in [(imports,0x100,0x180,0),
                                    ((b'ProcessPrng',),0xc0,0x1e8,len(imports))]:
        for i,symbol in enumerate(symbols):
            at=0x240+0x20*(first+i)
            for table in (lookup,iat):
                pack_into('<Q',rdata,table+8*i,0x2000+at)
            rdata[at+2:at+3+len(symbol)]=symbol+b'\0'
    exe=folder/'PRNGTEST.EXE'
    exe.write_bytes(header+body.ljust(2048,b'\0')+rdata+bytes(512))
    return exe


def test(args, expect, directory):
    directory.mkdir()
    log = directory / 'flow.serial'
    with TemporaryDirectory(prefix='flow-prng-') as tmp:
        tmp = Path(tmp)
        disk = build_disk(tmp, args.kernel, fixture(tmp, expect))
        fw_vars = tmp / 'vars.fd'
        shutil.copyfile(args.vars, fw_vars)
        command = [args.qemu]
        if args.firmware:
            command += ['-L', str(args.firmware)]
        command += ['-machine','q35,accel=tcg','-cpu','max,'+('+' if expect else '-')+'rdrand',
                    '-m','768','-nic','none','-display','none','-vga','none','-device','virtio-gpu-pci',
                    '-qmp','stdio','-monitor','none','-no-reboot','-serial',f'file:{log}',
                    '-drive',f'if=pflash,format=raw,readonly=on,file={args.code}',
                    '-drive',f'if=pflash,format=raw,file={fw_vars}',
                    '-drive',f'if=none,format=raw,snapshot=on,file={disk},id=flow',
                    '-device','nvme,drive=flow,serial=FLOWPRNG,bootindex=1']
        with (directory/'qemu.stderr').open('wb') as err, subprocess.Popen(
                command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err) as proc:
            qmp = Qmp(proc)
            try:
                qmp.message()
                qmp.call('qmp_capabilities')
                wait_text(log, 'desktop: System + Files open', 180)
                time.sleep(2)
                qmp.key('meta_l','r')
                qmp.text('prngtest.exe')
                wait_text(log, 'prngtest.exe exited, code ', 120)
                time.sleep(4)
                qmp.shot(directory/'result.ppm')
                wait_text(log, 'prngtest.exe exited, code 37 ', 2)
                wait_text(log, WITH_RNG if expect else WITHOUT_RNG, 2)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=5)
    print(WITH_RNG if expect else WITHOUT_RNG)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--kernel', type=Path, default=DEFAULT_KERNEL)
    p.add_argument('--qemu', default='qemu-system-x86_64')
    p.add_argument('--firmware', type=Path)
    p.add_argument('--mode', choices=('both','with','without'), default='both')
    for name in ('code','vars','out'):
        p.add_argument('--'+name,type=Path,required=True)
    args = p.parse_args()
    args.kernel,args.code,args.vars = map(regular,(args.kernel,args.code,args.vars))
    args.out.mkdir(parents=True,exist_ok=False)
    for expect in (True,False):
        if args.mode != 'both' and expect != (args.mode == 'with'):
            continue
        test(args,expect,args.out.resolve()/('with-rdrand' if expect else 'without-rdrand'))


if __name__ == '__main__':
    main()
