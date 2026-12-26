#!/usr/bin/env python3
"""Source-only, offline PE load-time and dynamic long DLL regression.
Requires locked release kernel, QEMU/OVMF, mtools, sfdisk, GNU binutils.
No external DLL or any real/user disk is used.
"""
import argparse
from pathlib import Path
from struct import pack_into
from tempfile import TemporaryDirectory
import shutil
import subprocess
import time

from pe_address_wait_qemu import DEFAULT_KERNEL, DATA_START, SECTOR, build_disk, run
from usb_fat_qemu import Qmp, regular, wait_text

STEM = 'static_flow_long_dll_' + 'x' * 38
DYNAMIC = 'dynamic_flow_long_dll_' + 'y' * 37 + '.dll'
STATIC = STEM + '.dll'
FOLDER = 'd' * 32
OVERLONG_FOLDER = FOLDER + 'd'
assert len(STATIC) == len(DYNAMIC) == 63
assert len(FOLDER) + 1 + len(STATIC) == 96
RECEIPT = 'Long DLL: static, dynamic, 63-byte names, PEB and refusals passed'


def wide(s):
    return ','.join(str(ord(c)) for c in s + '\0')


def dll(folder, filename, result):
    """Tiny position-independent x64 DLL with one actual exported function."""
    header = bytearray(512)
    header[:2] = b'MZ'
    pack_into('<I', header, 60, 0x40)
    header[0x40:0x44] = b'PE\0\0'
    pack_into('<HHIIIHH', header, 0x44, 0x8664, 2, 0, 0, 0, 240, 0x2022)
    x = 0x58
    pack_into('<H', header, x, 0x20b)
    pack_into('<I', header, x+20, 0x1000)
    pack_into('<QII', header, x+24, 0x520000000000, 4096, 512)
    pack_into('<II', header, x+56, 0x3000, 512)
    pack_into('<H', header, x+68, 3)
    pack_into('<QQQQII', header, x+72, 1024*1024, 4096, 1024*1024, 4096, 0, 16)
    pack_into('<II', header, x+112, 0x2000, 0x100)
    for i, (name, flags) in enumerate([(b'.text',0x60000020),(b'.rdata',0x40000040)]):
        pack_into('<8sIIIIIIHHI', header, x+240+40*i, name, 512, 4096*(i+1),
                  512, 512*(i+1), 0, 0, 0, 0, flags)
    code = bytearray(512)
    code[0] = 0xb8   # mov eax, immediate
    pack_into('<I', code, 1, result)
    code[5] = 0xc3   # ret
    rdata = bytearray(512)
    pack_into('<IIHHIIIIIII', rdata, 0, 0, 0, 0, 0, 0x2060, 1, 1, 1,
              0x2030, 0x2038, 0x2040)
    pack_into('<I', rdata, 0x30, 0x1000)
    pack_into('<I', rdata, 0x38, 0x2050)
    pack_into('<H', rdata, 0x40, 0)
    rdata[0x50:0x5a] = b'FlowValue\0'
    name = filename.encode() + b'\0'
    rdata[0x60:0x60+len(name)] = name
    path = folder / filename
    path.write_bytes(header + code + rdata)
    return path


def fixture(folder, name, dependency, pass_case=True):
    # Use non-overlapping name and import slots, leaving space for a
    # full 63-byte NUL-terminated DLL spelling.
    src = r'''
.text
.global _start
.macro extcall addr
    .byte 0xff,0x15
    .long \addr-(0x1000+(. - _start)+4)
.endm
_start:
    sub $40,%rsp
    extcall 0x21e8                   # actual static long DLL export
    cmp $41,%eax                     # EXE folder wins over root decoy
    jne bad_static
    lea static_name(%rip),%rcx
    extcall 0x2190                   # GetModuleHandleA
    test %rax,%rax
    jz bad_static
    mov %rax,%r12
    lea static_name(%rip),%rcx
    extcall 0x2198                   # LoadLibraryA, same image
    cmp %r12,%rax
    jne bad_static
    mov %gs:0x60,%rax
    mov 0x18(%rax),%rax              # PEB.Ldr
    mov 0x10(%rax),%rax              # first list entry: EXE
    mov (%rax),%rbx                  # next: static long DLL
    cmp %r12,0x30(%rbx)
    jne bad_peb
    cmpw $198,0x48(%rbx)             # full path length, 99 UTF16 units
    jne bad_peb
    cmpw $126,0x58(%rbx)
    jne bad_peb
    mov 0x50(%rbx),%rsi
    lea static_full(%rip),%rdi
    mov $200,%ecx
    repe cmpsb
    jne bad_peb
    mov 0x60(%rbx),%rsi
    lea static_wide(%rip),%rdi
    mov $128,%ecx
    repe cmpsb
    jne bad_peb
    lea dynamic_wide(%rip),%rcx
    extcall 0x21a0                   # LoadLibraryW, actual DLL in root
    test %rax,%rax
    jz bad_dynamic
    mov %rax,%r13
    mov %r13,%rcx
    lea symbol(%rip),%rdx
    extcall 0x21a8                   # GetProcAddress
    test %rax,%rax
    jz bad_dynamic
    call *%rax
    cmp $73,%eax
    jne bad_dynamic
    mov %gs:0x60,%rax
    mov 0x18(%rax),%rax
    mov 0x10(%rax),%rax
    mov (%rax),%rbx                  # static slot still intact after rebuild
    cmp %r12,0x30(%rbx)
    jne bad_peb
    mov 0x50(%rbx),%rsi
    lea static_full(%rip),%rdi
    mov $200,%ecx
    repe cmpsb
    jne bad_peb
    mov (%rbx),%rbx                 # dynamic slot follows
    cmp %r13,0x30(%rbx)
    jne bad_peb
    cmpw $126,0x58(%rbx)
    jne bad_peb
    mov 0x60(%rbx),%rsi
    lea dynamic_wide(%rip),%rdi
    mov $128,%ecx
    repe cmpsb
    jne bad_peb
    lea long_invalid(%rip),%rcx
    extcall 0x2198                   # 64-byte basename not admitted
    test %rax,%rax
    jnz bad_refusal
    extcall 0x21b0                   # GetLastError
    cmp $126,%eax
    jne bad_refusal
    lea dots_invalid(%rip),%rcx
    extcall 0x2198
    test %rax,%rax
    jnz bad_refusal
    extcall 0x21b0
    cmp $126,%eax
    jne bad_refusal
    mov %r13,%rcx
    extcall 0x21b8                   # FreeLibrary
    test %eax,%eax
    jz bad_dynamic
    lea dynamic_name(%rip),%rcx
    extcall 0x2190
    test %rax,%rax                  # actually removed
    jnz bad_dynamic
    mov $-11,%ecx
    extcall 0x2188
    mov %rax,%rcx
    lea receipt(%rip),%rdx
    mov $(receipt_end-receipt),%r8d
    xor %r9d,%r9d
    movq $0,32(%rsp)
    extcall 0x21c0
    test %eax,%eax
    jz bad_refusal
    mov $37,%ecx
    jmp exit
bad_static: mov $11,%ecx; jmp exit
bad_dynamic: mov $12,%ecx; jmp exit
bad_peb: mov $13,%ecx; jmp exit
bad_refusal: mov $14,%ecx
exit:
    extcall 0x2180
    ud2
static_name: .asciz "STATIC_NAME"
static_wide: .short STATIC_WIDE
static_full: .short STATIC_FULL
dynamic_wide: .short DYNAMIC_WIDE
dynamic_name: .asciz "DYNAMIC_NAME"
symbol: .asciz "FlowValue"
long_invalid: .asciz "LONG_INVALID"
dots_invalid: .asciz "two.dots.dll"
receipt: .ascii "TEST_RECEIPT"
receipt_end:
'''
    if not pass_case:
        src = r'''
.text
.global _start
_start: sub $40,%rsp; mov $99,%ecx
    .byte 0xff,0x15
    .long 0x2180-(0x1000+(. - _start)+4)
    ud2
'''
    else:
        src = (src.replace('STATIC_NAME', STATIC.upper())
               .replace('STATIC_WIDE', wide(STATIC))
               .replace('STATIC_FULL', wide('C:\\' + FOLDER + '\\' + STATIC))
               .replace('DYNAMIC_WIDE', wide(DYNAMIC))
               .replace('DYNAMIC_NAME', DYNAMIC)
               .replace('LONG_INVALID', 'z'*60+'.dll')
               .replace('TEST_RECEIPT', RECEIPT))
    asm, obj, binary = [folder / (name + suffix) for suffix in ('.s','.o','.bin')]
    asm.write_text(src)
    run('as','--64','-o',obj,asm)
    run('objcopy','-O','binary','-j','.text',obj,binary)
    body=binary.read_bytes()
    assert len(body) <= 2048
    header = bytearray(512)
    header[:2] = b'MZ'
    pack_into('<I', header, 60, 0x40)
    header[0x40:0x44] = b'PE\0\0'
    pack_into('<HHIIIHH', header, 0x44, 0x8664, 3, 0, 0, 0, 240, 0x22)
    x=0x58
    pack_into('<H', header, x, 0x20b)
    pack_into('<II', header, x+16, 0x1000, 0x1000)
    pack_into('<QII', header, x+24, 0x500000000000, 4096, 512)
    pack_into('<II', header, x+56, 0x4000, 512)
    pack_into('<H', header, x+68, 3)
    pack_into('<QQQQII', header, x+72, 1024*1024,4096,1024*1024,4096,0,16)
    pack_into('<II',header,x+120,0x2000,60)
    for i,(section_name,size,raw,flags) in enumerate([
          (b'.text',2048,512,0x60000020), (b'.rdata',1024,2560,0x40000040),
          (b'.data',512,3584,0xc0000040)]):
        pack_into('<8sIIIIIIHHI',header,x+240+40*i,section_name,size,0x1000*(i+1),
                  size,raw,0,0,0,0,flags)
    rdata=bytearray(1024)
    pack_into('<IIIII',rdata,0,0x2100,0,0,0x2050,0x2180)
    pack_into('<IIIII',rdata,20,0x20c0,0,0,0x2060,0x21e8)
    rdata[0x50:0x5d]=b'kernel32.dll\0'
    encoded = dependency.encode() + b'\0'
    assert len(encoded)<=64
    rdata[0x60:0x60+len(encoded)]=encoded
    imports=(b'ExitProcess',b'GetStdHandle',b'GetModuleHandleA',b'LoadLibraryA',
             b'LoadLibraryW',b'GetProcAddress',b'GetLastError',b'FreeLibrary',
             b'WriteConsoleA')
    for symbols,lookup,iat,first in [(imports,0x100,0x180,0),
                                    ((b'FlowValue',),0xc0,0x1e8,len(imports))]:
        for i,symbol in enumerate(symbols):
            at=0x240+0x20*(first+i)
            for table in (lookup,iat):
                pack_into('<Q',rdata,table+8*i,0x2000+at)
            rdata[at+2:at+3+len(symbol)]=symbol+b'\0'
    exe=folder/(name+'.EXE')
    exe.write_bytes(header+body.ljust(2048,b'\0')+rdata+bytes(512))
    return exe


def launch(qmp, path):
    qmp.key('meta_l','r')
    for c in path:
        qmp.key({'.':'dot','/':'slash'}.get(c,c))
    qmp.key('ret')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--kernel',type=Path,default=DEFAULT_KERNEL)
    for flag in ('code','vars','out'):
        parser.add_argument('--'+flag,type=Path,required=True)
    args = parser.parse_args()
    kernel, code, fw_vars = map(regular,(args.kernel,args.code,args.vars))
    args.out.mkdir(parents=True,exist_ok=False)
    out = args.out.resolve()
    serial = out/'flow.serial'
    with TemporaryDirectory(prefix='flow-dll-test-') as td:
        tmp = Path(td)
        folder = tmp/'app'
        folder.mkdir()
        test = fixture(folder,'LONGTEST', STATIC)
        local_dll = dll(folder, STATIC, 41)
        root_dll = dll(tmp,STATIC,13)  # do not choose this over preferred folder
        dynamic = dll(tmp,DYNAMIC,73)
        invalid = dll(tmp,'z'*60+'.dll',99)
        dotted = dll(tmp,'two.dots.dll',99)
        unsafe = fixture(tmp,'BADPATH','../evil.dll',False)
        disk = build_disk(tmp,kernel,root_dll,dynamic,invalid,dotted,unsafe)
        data = f'{disk}@@{DATA_START*SECTOR}'
        run('mmd','-i',data,'::/'+FOLDER)
        run('mcopy','-i',data,test,'::/'+FOLDER+'/'+test.name)
        run('mcopy','-i',data,local_dll,'::/'+FOLDER+'/'+STATIC)
        run('mmd','-i',data,'::/'+OVERLONG_FOLDER)
        run('mcopy','-i',data,test,'::/'+OVERLONG_FOLDER+'/'+test.name)
        vars_copy=tmp/'vars.fd'; shutil.copyfile(fw_vars, vars_copy)
        cmd=['qemu-system-x86_64','-machine','q35,accel=tcg','-m','768','-nic','none',
             '-display','none','-vga','none','-device','virtio-gpu-pci','-monitor','none',
             '-qmp','stdio','-no-reboot','-serial',f'file:{serial}',
             '-drive',f'if=pflash,format=raw,readonly=on,file={code}',
             '-drive',f'if=pflash,format=raw,file={vars_copy}',
             '-drive',f'if=none,format=raw,snapshot=on,file={disk},id=flow',
             '-device','nvme,drive=flow,serial=FLOWDLL9,bootindex=1']
        with (out/'qemu.stderr').open('wb') as err, subprocess.Popen(
                cmd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err) as proc:
            q=Qmp(proc)
            try:
                q.message(); q.call('qmp_capabilities')
                wait_text(serial,'desktop: System + Files open',180)
                time.sleep(2)
                launch(q,FOLDER+'/longtest.exe')
                wait_text(serial,'longtest.exe exited, code ',120)
                wait_text(serial, 'longtest.exe exited, code 37 ',3)
                wait_text(serial,RECEIPT,3)
                time.sleep(3)
                q.shot(out/'result.ppm')
                launch(q,'badpath.exe')
                wait_text(serial,"unsupported DLL '../evil.dll': one plain .DLL basename",60)
                time.sleep(3)
                q.shot(out/'refusal.ppm')
                launch(q,OVERLONG_FOLDER+'/longtest.exe')
                wait_text(serial,'DLL path exceeds 96 bytes:',90)
                # Root has a DLL of the same name: refusing rather than
                # silently falling back is particularly important here.
                assert serial.read_text(errors='replace').count('longtest.exe exited, code ') == 1
            finally:
                if proc.poll() is None: proc.terminate()
                proc.wait(timeout=10)
    print(RECEIPT)


if __name__=='__main__': main()
