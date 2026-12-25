#!/usr/bin/env python3
"""Boot a fresh minimal source-built Flow trial without physical disks."""
import argparse
from pathlib import Path
import shutil
import subprocess
import time
from usb_fat_qemu import Qmp,wait_text,digest,regular

def main():
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ('qemu','firmware','code','vars','trial','out'):
        p.add_argument('--'+arg,required=True,type=Path)
    a=p.parse_args();disk=regular(a.trial);before=digest(disk)
    a.out.mkdir(parents=True,exist_ok=False);out=a.out.resolve()
    vars_copy=out/'vars.fd';shutil.copyfile(regular(a.vars),vars_copy);serial=out/'flow.serial'
    cmd=[str(a.qemu),'-L',str(a.firmware),'-machine','q35,accel=tcg','-m','768','-nic','none','-display','none','-monitor','none','-vga','std','-qmp','stdio','-no-reboot','-serial','file:'+str(serial),'-drive','if=pflash,format=raw,readonly=on,file='+str(regular(a.code)),'-drive','if=pflash,format=raw,file='+str(vars_copy),'-drive','if=none,format=raw,snapshot=on,file='+str(disk)+',id=flow','-device','nvme,drive=flow,serial=FLOWCLEAN,bootindex=1','-device','qemu-xhci,id=xhci','-device','usb-kbd,bus=xhci.0']
    with (out/'qemu.stderr').open('wb') as err, subprocess.Popen(cmd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err) as proc:
        q=Qmp(proc)
        try:
            q.message();q.call('qmp_capabilities');wait_text(serial,'desktop: System + Files open',100);time.sleep(3);q.shot(out/'desktop.ppm')
        finally:
            proc.terminate()
            try:proc.wait(timeout=10)
            except subprocess.TimeoutExpired:proc.kill();proc.wait()
            if before!=digest(disk):raise RuntimeError('Input trial changed')
    if 'Flow OS minimal source-built image.' not in serial.read_text(errors='replace'):
        raise RuntimeError('Expected own FAT driver fixture read not present')
    from PIL import Image
    Image.open(out/'desktop.ppm').save(out/'desktop.png')
    print('PASS source-only boot, native HELLO.TXT read, desktop, unchanged disk SHA:',before)

if __name__=='__main__':main()
