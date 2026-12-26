#!/usr/bin/env python3
"""Test bounded binary USB Copy > using real guest and disposable files.

Generate a new regular 16 MiB FAT16 USB image with a 2 MiB binary file,
a corrupt-chain fixture, a protected EXE extension fixture and an oversized file. USB and original
trial are never written by the guest. Its copy of the trial is writable.
Verify the copied file byte-for-byte after guest exit plus refusals.
Never use physical disks.
"""
import argparse, shutil, subprocess, time
from pathlib import Path
from usb_fat_qemu import Qmp, regular, digest, wait_text

NAME="A-BINARY-DATA-LONG.BIN"
CORRUPT="BADCHAIN.BIN"
PROTECTED="CODE.EXE"
OVERSIZE="ZZZ-OVERSIZE.BIN"
SIZE=2*1024*1024
def main():
    ap=argparse.ArgumentParser(description=__doc__)
    for name in ("qemu","firmware","code","vars","trial","out"):
        ap.add_argument("--"+name,required=True,type=Path)
    ap.add_argument("--mcopy",default="mcopy")
    ap.add_argument("--mkfs",default="mkfs.fat")
    a=ap.parse_args()
    trial=regular(a.trial)
    a.out.mkdir(parents=True,exist_ok=False)
    out=a.out.resolve()
    usb=out/"usb-fixture.img"
    with usb.open("xb") as f:
        f.truncate(16*1024*1024)
    subprocess.run([a.mkfs,"-F","16","-s","1",str(usb)],check=True)
    original=out/"original.bin"
    # Non-text bytes including NUL, 0xff and an independent sector pattern.
    original.write_bytes(bytes((i//512*29+i*71)&255 for i in range(SIZE)))
    corrupt=out/"corrupt.bin"; corrupt.write_bytes(b"C"*(128*1024))
    protected=out/"protected.bin"; protected.write_bytes(b"NOT AN EXECUTABLE")
    oversized=out/"oversized.bin"; oversized.write_bytes(b"X"*(SIZE+1))
    for host,name in [(original,NAME),(corrupt,CORRUPT),(protected,PROTECTED),(oversized,OVERSIZE)]:
        subprocess.run([a.mcopy,"-i",str(usb),str(host),"::/"+name],check=True)
    # The corrupt fixture is a normal 128 KiB FAT16 file until its very
    # last cluster link is changed to the first cluster. Modify both FATs
    # in this newly generated regular test image only. Check the entire
    # chain before patching so an unexpected layout cannot affect another file.
    import struct,zlib
    with usb.open("r+b") as f:
        b=f.read(512)
        sector,spc,reserved,fats,root_count=struct.unpack_from("<HBHBH",b,11)
        fat_sectors=struct.unpack_from("<H",b,22)[0]
        assert sector==512 and spc==1 and reserved>0 and fats in (1,2) and fat_sectors>0
        f.seek((reserved+fats*fat_sectors)*sector); root=f.read(root_count*32)
        rows=[root[i:i+32] for i in range(0,len(root),32)
              if root[i:i+11]==b"BADCHAINBIN" and root[i+11]==0x20]
        assert len(rows)==1 and struct.unpack_from("<I",rows[0],28)[0]==corrupt.stat().st_size
        first=struct.unpack_from("<H",rows[0],26)[0]; chain=[]; current=first
        f.seek(reserved*sector); fat=bytearray(f.read(fat_sectors*sector))
        while 2<=current<0xfff0:
            assert current*2+2<=len(fat) and current not in chain and len(chain)<256
            chain.append(current); current=struct.unpack_from("<H",fat,current*2)[0]
        assert len(chain)==256 and current>=0xfff8
        for i in range(fats):
            at=(reserved+i*fat_sectors)*sector+chain[-1]*2
            f.seek(at); assert struct.unpack("<H",f.read(2))[0]==current
            f.seek(at); f.write(struct.pack("<H",first))
    before=(digest(trial),digest(usb))
    copy=out/"writable-disposable-trial.img"; shutil.copyfile(trial,copy)
    # Derive FLOWDATA offset from GPT entries and FAT label; no writes
    # until the disposable copy is verified.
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
    # No preexisting destination may make a refusal look like copying.
    def extract(name,output):
        return subprocess.run([a.mcopy,"-i",image,"::/DOCUMENTS/"+name,str(output)],
                              stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    for i,name in enumerate((NAME,CORRUPT,PROTECTED,OVERSIZE)):
        if extract(name,out/f"existing-{i}.bin").returncode==0:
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
            wait_text(serial,"left=USB:/ (4/4)",15)
            q.key("home");shot("01-binary-list")
            # The old text preview limit stays unchanged.
            q.key("spc");time.sleep(2);shot("02-binary-preview")
            q.key("esc")
            q.key("delete");wait_text(serial,"files: USB read-only refusal",10)
            click(142,430) # Copy > center (918,640)
            wait_text(serial,f"USB FAT whole file read passed, bytes={SIZE}",150)
            wait_text(serial,f"files: USB copied to C and verified, bytes={SIZE}",150)
            shot("03-copy-verified")
            q.key("home");click()
            wait_text(serial,"files: USB copy destination refused",8);shot("04-no-overwrite")
            # Selection moves in the source pane, not the C: destination.
            q.key("home");q.key("down");click()
            wait_text(serial,"files: USB copy read refused",70);shot("04b-corrupt-chain-refused")
            q.key("home");q.key("down");q.key("down");click()
            wait_text(serial,"files: USB copy limited to one unprotected file up to 2 MiB",10)
            shot("05-protected-refused")
            q.key("end");click()
            # Verify both actions reached refusal, not just the first one.
            deadline=time.monotonic()+10
            while time.monotonic()<deadline:
                if serial.read_text(errors="replace").count("files: USB copy limited to one unprotected file up to 2 MiB")>=2:break
                time.sleep(.2)
            else:raise RuntimeError("oversized refusal not logged")
            shot("06-oversize-refused")
            q.call("quit")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:proc.wait(timeout=10)
                except subprocess.TimeoutExpired:proc.kill();proc.wait()
            assert before==(digest(trial),digest(usb)),"original disk image changed"
    written=out/"copied-back.bin"
    extract(NAME,written).check_returncode()
    assert written.read_bytes()==original.read_bytes(), "copied binary mismatch"
    for name in (CORRUPT,PROTECTED,OVERSIZE):
        assert extract(name,out/("unexpected-"+name)).returncode!=0,"forbidden file copied"
    print("PASS USB binary whole-file copy, 2097152 bytes SHA",digest(written),
          "duplicate, corrupt chain, protected and oversized refusal; unchanged original and USB SHA",*before)
if __name__=="__main__":main()
