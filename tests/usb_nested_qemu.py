#!/usr/bin/env python3
"""Test nested VFAT long names and guarded copy to a disposable C: image.

Provide a rebuilt regular Flow trial and a regular FAT16 USB fixture with
USB-NESTED/ملف اختبار طويل.txt containing exactly 600 known bytes. The
USB fixture and original trial are never written. The trial is copied,
the copy is writable, and the copied file is extracted after guest exit
and compared byte-for-byte using mtools. Never use physical disks.
"""
import argparse, shutil, subprocess, time
from pathlib import Path
from usb_fat_qemu import Qmp, regular, digest, wait_text

FOLDER="USB-NESTED"
NAME="ملف اختبار طويل.txt"
def main():
    ap=argparse.ArgumentParser(description=__doc__)
    for name in ("qemu","firmware","code","vars","trial","usb","out"):
        ap.add_argument("--"+name,required=True,type=Path)
    ap.add_argument("--mcopy",default="mcopy")
    a=ap.parse_args()
    trial,usb=regular(a.trial),regular(a.usb)
    if trial==usb: raise ValueError("trial and USB must be distinct regular files")
    before=(digest(trial),digest(usb))
    a.out.mkdir(parents=True,exist_ok=False)
    out=a.out.resolve()
    original=out/"original.txt"
    subprocess.run([a.mcopy,"-i",str(usb),"::/"+FOLDER+"/"+NAME,str(original)],check=True)
    assert original.stat().st_size==600
    copy=out/"writable-disposable-trial.img"; shutil.copyfile(trial,copy)
    # Derive FLOWDATA offset from GPT entries and FAT label; no writes
    # until the disposable copy is verified.
    import struct,zlib
    with copy.open("rb") as f:
        f.seek(512); h=bytearray(f.read(512))
        assert h[:8]==b"EFI PART"
        length,crc=struct.unpack_from("<II",h,12); assert 92<=length<=512
        struct.pack_into("<I",h,16,0); assert zlib.crc32(h[:length])==crc
        table,count,esize,tcrc=struct.unpack_from("<QIII",h,72)
        assert table==2 and 1<=count<=128 and esize==128
        f.seek(table*512); entries=f.read(count*esize); assert zlib.crc32(entries)==tcrc
        found=[]
        for i in range(count):
            e=entries[i*esize:(i+1)*esize]
            if not any(e[:16]):continue
            lo,hi=struct.unpack_from("<QQ",e,32); assert 34<=lo<=hi<copy.stat().st_size//512
            f.seek(lo*512); b=f.read(512)
            if b[71:82]==b"FLOWDATA   " and b[510:512]==b"\x55\xaa":found.append(lo*512)
        assert len(found)==1
        image=f"{copy}@@{found[0]}"
    # Must be absent before the guest creates this fixture.
    if subprocess.run([a.mcopy,"-i",image,"::/DOCUMENTS/"+NAME,str(out/"existing.txt")],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode==0:
        raise ValueError("fixture destination already exists")
    varcopy=out/"vars.fd"; shutil.copyfile(regular(a.vars),varcopy)
    serial=out/"flow.serial"
    args=[str(a.qemu),"-L",str(a.firmware),"-machine","q35,accel=tcg","-m","768","-display","none","-vga","std","-net","none","-no-reboot","-qmp","stdio","-monitor","none","-serial","file:"+str(serial),
          "-drive","if=pflash,format=raw,readonly=on,file="+str(regular(a.code)),
          "-drive","if=pflash,format=raw,file="+str(varcopy),
          "-device","ahci,id=flowahci","-drive","if=none,format=raw,id=flowdisk,file="+str(copy),
          "-device","ide-hd,drive=flowdisk,bus=flowahci.0,bootindex=1",
          "-device","qemu-xhci,id=xhci,p2=4,p3=0",
          "-device","usb-kbd,bus=xhci.0,port=1","-device","usb-mouse,bus=xhci.0,port=2",
          "-drive","if=none,format=raw,readonly=on,id=usbstorage,file="+str(usb),
          "-device","usb-storage,bus=xhci.0,port=3,drive=usbstorage"]
    with (out/"qemu.log").open("wb") as errors:
        proc=subprocess.Popen(args,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=errors,bufsize=0)
        try:
            q=Qmp(proc);q.message();q.call("qmp_capabilities")
            wait_text(serial,"desktop: System + Files open",150)
            wait_text(serial,"USB BOT read-only probe passed",10)
            time.sleep(3);q.key("meta_l","e")
            def click(dx=0,dy=0):
                def hmp(cmd): q.call("human-monitor-command",**{"command-line":cmd})
                if dx or dy: hmp(f"mouse_move {dx} {dy}");time.sleep(1)
                hmp("mouse_button 1");time.sleep(.25);hmp("mouse_button 0");time.sleep(.8)
            def shot(name):time.sleep(5);q.shot(out/(name+".ppm"))
            click(136,-190)
            wait_text(serial,"left=USB:/ (1/1)",15)
            q.key("home");q.key("ret")
            wait_text(serial,"left=USB:/"+FOLDER+" (1/1)",15)
            q.key("home");shot("01-nested-list")
            q.key("spc");wait_text(serial,"files: USB preview passed",15);shot("02-long-name-preview")
            q.key("esc");q.key("delete");wait_text(serial,"files: USB read-only refusal",10)
            click(142,430) # Copy > center 918,640
            wait_text(serial,"files: USB copied to C and verified, bytes=600",20);shot("03-copy-verified")
            q.key("home");click()
            wait_text(serial,"files: USB copy destination refused",8);shot("04-no-overwrite")
            q.key("backspace")
            wait_text(serial,"opened a folder; tab=1/1 left=USB:/ (1/1)",15)
            shot("05-back-to-root")
            q.call("quit")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:proc.wait(timeout=10)
                except subprocess.TimeoutExpired:proc.kill();proc.wait()
            assert before==(digest(trial),digest(usb)),"original disk image changed"
    written=out/"copied-back.txt"
    subprocess.run([a.mcopy,"-i",image,"::/DOCUMENTS/"+NAME,str(written)],check=True)
    assert written.read_bytes()==original.read_bytes(), "copied file mismatch"
    print("PASS USB long Arabic name nested preview, file copy SHA",digest(written),
          "duplicate refusal, root navigation, unchanged original and USB SHA",*before)
if __name__=="__main__":main()
