#!/usr/bin/env python3
"""Boot the source-only native-samples profile and actually open its fixtures.

No network, physical disks, existing user media, or persistent guest writes.
Requires QEMU, OVMF, mtools, Pillow and tesseract (to inspect the actual ZIP
preview). The test copies all four source-generated samples out before boot
and compares the bytes to the generator.
"""
import argparse
import json
from pathlib import Path
import runpy
import shutil
import struct
import subprocess
import tempfile
import time
import wave
from PIL import Image
from usb_fat_qemu import Qmp, regular, digest, wait_text

DATA_OFFSET = 133120*512
ROOT = Path(__file__).resolve().parents[1]


def terminal(q, command):
    q.key("meta_l","r")
    time.sleep(.5)
    for _ in range(4):
        q.key("backspace")
    q.text(command)


def shot(q, out, label):
    time.sleep(2)
    q.shot(out/(label+".ppm"))
    Image.open(out/(label+".ppm")).save(out/(label+".png"))


def painted_pixels(path, rect, expected):
    crop=Image.open(path).convert("RGB").crop(rect)
    colors=crop.getcolors(crop.width*crop.height)
    counts={color:count for count,color in colors}
    for color,minimum in expected:
        if counts.get(color,0)<minimum:
            raise ValueError(f"expected actual painted pixels {color} in {path.name}")


def search(q, name, prior=""):
    q.key("slash")
    for _ in prior:
        q.key("backspace")
    for c in name:
        q.key("dot" if c=="." else c)
    q.key("ret")
    q.key("home")
    q.key("spc")


def audio_verify(path):
    with wave.open(str(path),"rb") as f:
        channels, width, rate = f.getnchannels(), f.getsampwidth(), f.getframerate()
        raw = f.readframes(f.getnframes())
    if width != 2 or not 1 <= channels <= 2:
        raise ValueError("unexpected captured PCM format")
    samples = [t[0] for t in struct.iter_unpack("<h",raw)][::channels]
    active = [i for i,v in enumerate(samples) if abs(v)>300]
    if not active:
        raise ValueError("captured WAV silent")
    s=samples[active[0]:active[-1]+1]
    duration=len(s)/rate
    crossings=sum(a<=0<b for a,b in zip(s,s[1:]))
    frequency=crossings/duration
    if not .92 <= duration <= 1.08 or not 975 <= frequency <= 1020:
        raise ValueError(f"unexpected tone {duration}s {frequency}Hz")
    return {"duration_seconds": duration, "frequency_hz": frequency}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--qemu",default="qemu-system-x86_64")
    for arg in ("code","vars","trial","out"):
        p.add_argument("--"+arg,required=True,type=Path)
    a=p.parse_args()
    disk=regular(a.trial); before=digest(disk)
    a.out.mkdir(parents=True,exist_ok=False); out=a.out.resolve()
    hashes={}
    with tempfile.TemporaryDirectory(prefix="flow-samples-") as td:
        d=Path(td)
        paths=runpy.run_path(str(ROOT/"scripts/native-samples.py"))["generate"](d)
        for src in paths:
            dest=d/("read-"+src.name)
            subprocess.run(["mcopy","-i",f"{disk}@@{DATA_OFFSET}","::/"+src.name,str(dest)],check=True)
            if src.read_bytes()!=dest.read_bytes():
                raise ValueError("source sample mismatch: "+src.name)
            hashes[src.name]=digest(src)
        vars_copy=d/"vars.fd";shutil.copyfile(regular(a.vars),vars_copy)
        serial=out/"flow.serial"
        cmd=[a.qemu,"-machine","q35,accel=tcg","-m","768","-nic","none",
             "-display","none","-monitor","none","-vga","std","-qmp","stdio","-no-reboot",
             "-serial","file:"+str(serial),
             "-device","ich9-intel-hda,id=hda","-audiodev",f"wav,id=audio,path={out/'capture.wav'}",
             "-device","hda-output,audiodev=audio",
             "-drive","if=pflash,format=raw,readonly=on,file="+str(regular(a.code)),
             "-drive","if=pflash,format=raw,file="+str(vars_copy),
             "-drive",f"if=none,format=raw,snapshot=on,file={disk},id=flow",
             "-device","ahci,id=flowahci","-device","ide-hd,drive=flow,bus=flowahci.0,bootindex=1",
             "-device","qemu-xhci,id=xhci,p2=4,p3=0","-device","usb-kbd,bus=xhci.0,port=1",
             "-device","usb-mouse,bus=xhci.0,port=2"]
        with (out/"qemu.stderr").open("wb") as err, subprocess.Popen(cmd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err) as proc:
            q=Qmp(proc)
            try:
                q.message();q.call("qmp_capabilities")
                wait_text(serial,"desktop: System + Files open",180)
                shot(q,out,"desktop")
                terminal(q,"photos")
                wait_text(serial,"photos: WAVE.BMP BMP 320x200",30)
                shot(q,out,"photo")
                painted_pixels(out/"photo.png",(450,155,1040,530),[((255,200,80),3000)])
                terminal(q,"play tone.wav")
                wait_text(serial,"AUDIO played frames=48000",30)
                shot(q,out,"tone")
                q.key("meta_l","e");q.key("left")
                search(q,"sample.zip")
                wait_text(serial,"files: preview SAMPLE.ZIP",35)
                shot(q,out,"zip")
                ocr=subprocess.run(["tesseract",str(out/"zip.png"),"stdout","--psm","11"],capture_output=True,text=True,check=True).stdout.lower()
                (out/"zip.ocr.txt").write_text(ocr)
                if "crc-32 matching" not in ocr or "notes.txt" not in ocr:
                    raise ValueError("ZIP actual preview not confirmed: "+ocr)
                q.key("esc")
                search(q,"sample.pdf","sample.zip")
                wait_text(serial,"files: PDF vector page 1/1",45)
                shot(q,out,"pdf")
                painted_pixels(out/"pdf.png",(630,215,960,510),[((26,115,204),15000),((255,166,41),10000)])
                q.call("quit");proc.wait(timeout=15)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:proc.wait(timeout=10)
                    except subprocess.TimeoutExpired:proc.kill();proc.wait()
                if before!=digest(disk):
                    raise RuntimeError("input source-only image changed")
    measured=audio_verify(out/"capture.wav")
    receipt={"source_built_trial_sha256":before,"four_samples_byte_identical":hashes,
             "photos_native":True,"wav_native":measured,"zip_checked_preview":True,
             "pdf_vector_preview":True,"guest_input_unchanged":True,"virtual_only":True}
    (out/"receipt.json").write_text(json.dumps(receipt,indent=2)+"\n")
    print(json.dumps(receipt,indent=2))

if __name__=="__main__": main()
