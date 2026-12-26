#!/usr/bin/env python3
"""Record the actual Flow desktop, extract its saved AVI and play it in Flow.
Use a synthetic regular trial only; never any physical or personal disk.
The trial is copied before creating a collision-test marker or guest writing.
"""
import argparse, json, shutil, struct, subprocess, time, zlib
from pathlib import Path
from usb_fat_qemu import Qmp, digest, regular, wait_text

def flowdata_offset(path):
    with path.open('rb') as f:
        f.seek(512); h=bytearray(f.read(512))
        assert h[:8]==b'EFI PART'
        n,crc=struct.unpack_from('<II',h,12)
        assert 92<=n<=512
        struct.pack_into('<I',h,16,0)
        assert zlib.crc32(h[:n])==crc
        at,count,esize,tcrc=struct.unpack_from('<QIII',h,72)
        assert at==2 and 1<=count<=128 and esize==128
        f.seek(at*512); entries=f.read(count*esize)
        assert zlib.crc32(entries)==tcrc
        found=[]
        for i in range(count):
            e=entries[i*esize:(i+1)*esize]
            if not any(e[:16]): continue
            lo,hi=struct.unpack_from('<QQ',e,32)
            assert 34<=lo<=hi<path.stat().st_size//512
            f.seek(lo*512); b=f.read(512)
            if b[71:82]==b'FLOWDATA   ' and b[510:512]==b'\x55\xaa':
                found.append(lo*512)
        assert len(found)==1
        return found[0]

def run():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ('qemu','firmware','code','vars','trial','out'):
        p.add_argument('--'+name,required=True,type=Path)
    for name in ('mcopy','ffprobe','ffmpeg'):
        p.add_argument('--'+name,default=name)
    p.add_argument('--quick', action='store_true', help='Test the old 5-second quick mode instead of the 20-second long mode')
    p.add_argument('--boot-timeout', type=int, default=180)
    a=p.parse_args()
    trial=regular(a.trial); before=digest(trial)
    a.out.mkdir(parents=True,exist_ok=False); out=a.out.resolve()
    disk=out/'disposable.img'; shutil.copyfile(trial,disk)
    data=f'{disk}@@{flowdata_offset(disk)}'
    def extract(name, dest, required=True):
        ret=subprocess.run([a.mcopy,'-i',data,'::/'+name,str(dest)],
                           stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        if required: ret.check_returncode()
        return ret.returncode==0
    for n in range(1,4):
        if extract(f'REC{n:05d}.AVI',out/f'existing{n}',False):
            raise ValueError('synthetic fixture recording names already exist')
    marker=out/'marker.bin'; marker.write_bytes(b'FLOW RECORDER NO OVERWRITE MARKER\x00\x01\xff')
    subprocess.run([a.mcopy,'-i',data,str(marker),'::/REC00001.AVI'],check=True)
    vars_copy=out/'vars.fd'; shutil.copyfile(regular(a.vars),vars_copy)
    serial=out/'flow.serial'
    args=[str(a.qemu),'-L',str(a.firmware),'-machine','q35,accel=tcg','-m','768',
          '-display','none','-vga','std','-net','none','-no-reboot','-qmp','stdio','-monitor','none',
          '-serial','file:'+str(serial),'-drive','if=pflash,format=raw,readonly=on,file='+str(regular(a.code)),
          '-drive','if=pflash,format=raw,file='+str(vars_copy),
          '-device','ahci,id=flowahci','-drive','if=none,format=raw,id=flowdisk,file='+str(disk),
          '-device','ide-hd,drive=flowdisk,bus=flowahci.0,bootindex=1',
          '-device','qemu-xhci,id=xhci,p2=4,p3=0',
          '-device','usb-kbd,bus=xhci.0,port=1','-device','usb-mouse,bus=xhci.0,port=2']
    with (out/'qemu.log').open('wb') as err:
        proc=subprocess.Popen(args,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err,bufsize=0)
        try:
            q=Qmp(proc);q.message();q.call('qmp_capabilities')
            wait_text(serial,'desktop: System + Files open',a.boot_timeout)
            time.sleep(2)
            q.key('meta_l','r')
            wait_text(serial,"shortcut: Win+R typed 'run ' in the Terminal",15)
            time.sleep(.7); q.key('esc'); q.text('record' if a.quick else 'record long')
            wait_text(serial,'record: captured presented frame 1',30)
            q.shot(out/'active.ppm')
            # A visible change to the native compositor, not host pixels.
            q.key('meta_l','d')
            wait_text(serial,'shortcut: Win+D',10)
            time.sleep(1); q.key('meta_l','d')
            wait_text(serial,'record: saved REC00002.AVI',180)
            time.sleep(1);q.shot(out/'saved.ppm')
            # Reopen the exact guest-saved file in its own Video player.
            q.key('meta_l','r');time.sleep(.7);q.key('esc');q.text('video rec00002.avi')
            wait_text(serial,'video: opened rec00002.avi kind=1 codec=DIB ',20)
            text=serial.read_text(errors='replace')
            import re
            opened=re.search(r'video: opened rec00002\.avi.*',text).group(0)
            assert '320x200 fps=2/1' in opened and 'playable=1' in opened and 'audio_kind=0' in opened
            n=int(re.search(r'frames=(\d+)',opened).group(1))
            assert (2<=n<=10 if a.quick else 21<=n<=40), f'unexpected frame count: {n}'
            time.sleep(1);q.shot(out/'playback-open.ppm')
            q.key('spc')
            wait_text(serial,'video: playing pos_ms=0 frame=0',15)
            wait_text(serial,f'video: ended frames={n}',90)
            time.sleep(1);q.shot(out/'playback-ended.ppm')
            # Start again, then cancel rather than creating another file.
            q.key('meta_l','r');time.sleep(.7);q.key('esc');q.text('record long')
            deadline=time.monotonic()+20
            while serial.read_text(errors='replace').count('record: started desktop-only video')<2:
                assert time.monotonic()<deadline,'second recording did not start'
                time.sleep(.25)
            q.text('record cancel')
            wait_text(serial,'record: discarded, user cancelled',20)
            time.sleep(1);q.shot(out/'cancelled.ppm')
            q.call('quit')
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:proc.wait(timeout=10)
                except subprocess.TimeoutExpired:proc.kill();proc.wait()
            assert digest(trial)==before,'original trial changed'
    assert extract('REC00001.AVI',out/'marker-readback.bin') and (out/'marker-readback.bin').read_bytes()==marker.read_bytes()
    clip=out/'guest-recording.avi'
    extract('REC00002.AVI',clip)
    assert not extract('REC00003.AVI',out/'unexpected.avi',False),'cancel created a file'
    meta=json.loads(subprocess.check_output([a.ffprobe,'-v','error','-show_streams','-of','json',str(clip)]))
    st,=meta['streams']
    assert (st['codec_name'],st['width'],st['height'],st['r_frame_rate'])==('rawvideo',320,200,'2/1')
    assert int(st['nb_frames'])==n and float(st['duration'])==n/2
    assert a.quick or clip.stat().st_size>2*1024*1024,'long-mode file did not exceed generic writer bound'
    assert clip.stat().st_size<8*1024*1024
    assert 'record: started desktop-only video, nominal 2 fps, frame limit=' + ('10' if a.quick else '40') in serial.read_text(errors='replace')
    md5=subprocess.check_output([a.ffmpeg,'-v','error','-i',str(clip),'-f','framemd5','-'],text=True)
    lines=[x for x in md5.splitlines() if x and not x.startswith('#')]
    assert len(lines)==n and len({x.rsplit(',',1)[-1].strip() for x in lines})>=2,'captured frames never changed'
    (out/'frames.md5').write_text(md5)
    (out/'metadata.json').write_text(json.dumps(meta,indent=2))
    from PIL import Image
    for ppm in out.glob('*.ppm'):
        Image.open(ppm).save(ppm.with_suffix('.png'))
    # Contact sheet of the exact exported pixels; not reconstructed art.
    subprocess.run([a.ffmpeg,'-v','error','-i',str(clip),'-vf',('tile=2x5' if a.quick else 'tile=4x10'),'-frames:v','1',str(out/'recorded-frames.png')],check=True)
    print('PASS native recording, native playback/end, external decode, distinct frames, collision marker unchanged, cancel no output')
    print('Guest AVI:',n,'frames,',n/2,'seconds,',clip.stat().st_size,'bytes, SHA256',digest(clip),'Original trial SHA256',before)
if __name__=='__main__':run()
