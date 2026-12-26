#!/usr/bin/env python3
"""Build the open-source kernel into a fresh minimal UEFI trial disk.
No old disk image, sample binaries, or root required. Unlike make-image.sh,
this profile intentionally excludes legacy apps and trust-store artifacts
whose generator sources are absent. Never use a physical disk as output.
"""
import argparse
from pathlib import Path
import hashlib
import os
import runpy
import shutil
import stat
import struct
import subprocess
import tempfile
import uuid
import zlib

SECTOR = 512
ESP_START, ESP_SECTORS = 2048, 131072
DATA_START, DATA_SECTORS = 133120, 262144
TOTAL = DATA_START + DATA_SECTORS + 2048

def command(*args):
    subprocess.run([str(x) for x in args],check=True)

def format_partition(path, count, label, start, fat32):
    with path.open('xb') as f: f.truncate(count*SECTOR)
    command('mformat','-i',path,*(['-F'] if fat32 else []),'-v',label,'::')
    with path.open('r+b') as f:
        b=bytearray(f.read(SECTOR))
        u16=lambda off:struct.unpack_from('<H',b,off)[0]
        u32=lambda off:struct.unpack_from('<I',b,off)[0]
        if b[510:]!=b'\x55\xaa' or u16(11)!=SECTOR or (u16(19) or u32(32))!=count:
            raise ValueError('Wrong FAT boot geometry')
        if (u16(17)==0 and u32(36)!=0)!=fat32 or b[(71 if fat32 else 43):(82 if fat32 else 54)]!=label.encode().ljust(11,b' '):
            raise ValueError('Wrong FAT type or label')
        if fat32 and (b[66]!=0x29 or u16(40)&0x80):raise ValueError('FAT32 must be writable/mirrored')
        struct.pack_into('<I',b,28,start);f.seek(0);f.write(b)
        if fat32 and u16(50):
            f.seek(u16(50)*SECTOR+28);f.write(struct.pack('<I',start))

def write_gpt(output, esp, data):
    entries=bytearray(128*128)
    for i,(kind,start,count,name) in enumerate([
            ('C12A7328-F81F-11D2-BA4B-00A0C93EC93B',ESP_START,ESP_SECTORS,'FlowESP'),
            ('EBD0A0A2-B9E5-4433-87C0-68B6B72699C7',DATA_START,DATA_SECTORS,'FlowData')]):
        off=i*128;entries[off:off+16]=uuid.UUID(kind).bytes_le
        entries[off+16:off+32]=uuid.uuid4().bytes_le
        struct.pack_into('<QQQ',entries,off+32,start,start+count-1,0)
        n=name.encode('utf-16-le');entries[off+56:off+56+len(n)]=n
    disk_id=uuid.uuid4().bytes_le
    def header(at,other,table):
        h=bytearray(SECTOR);h[:8]=b'EFI PART'
        struct.pack_into('<III',h,8,0x10000,92,0)
        struct.pack_into('<QQQQ',h,24,at,other,34,TOTAL-34)
        h[56:72]=disk_id
        struct.pack_into('<QIII',h,72,table,128,128,zlib.crc32(entries))
        struct.pack_into('<I',h,16,zlib.crc32(h[:92]))
        return h
    with output.open('xb') as f:
        f.truncate(TOTAL*SECTOR)
        mbr=bytearray(SECTOR);mbr[446+4]=0xee;mbr[448]=2;mbr[451:454]=b'\xff\xff\xff'
        struct.pack_into('<II',mbr,454,1,TOTAL-1);mbr[510:]=b'\x55\xaa';f.write(mbr)
        f.seek(SECTOR);f.write(header(1,TOTAL-1,2));f.write(entries)
        for at,source in [(ESP_START,esp),(DATA_START,data)]:
            f.seek(at*SECTOR)
            with source.open('rb') as src:shutil.copyfileobj(src,f,1024*1024)
        f.seek((TOTAL-33)*SECTOR);f.write(entries)
        f.seek((TOTAL-1)*SECTOR);f.write(header(TOTAL-1,1,TOTAL-33))
        f.flush();os.fsync(f.fileno())

def verify_backup(path):
    with path.open('rb') as f:
        f.seek(SECTOR*2);primary=f.read(128*128)
        f.seek((TOTAL-33)*SECTOR);backup=f.read(128*128);h=bytearray(f.read(SECTOR))
        crc=struct.unpack_from('<I',h,16)[0];struct.pack_into('<I',h,16,0)
        if h[:8]!=b'EFI PART' or zlib.crc32(h[:92])!=crc or primary!=backup or struct.unpack_from('<I',h,88)[0]!=zlib.crc32(backup):
            raise ValueError('Backup GPT validation failed')

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('kernel',type=Path)
    p.add_argument('output',type=Path)
    p.add_argument('--native-samples',action='store_true',help='include original generated BMP, WAV, ZIP and PDF samples')
    a=p.parse_args();helper=runpy.run_path(str(Path(__file__).with_name('rebuild-trial.py')))
    helper['regular'](a.kernel);digest=helper['digest']
    if a.output.exists() or a.output.is_symlink():p.error('Output already exists; no overwrite.')
    if not 512<=a.kernel.stat().st_size<ESP_SECTORS*SECTOR:p.error('Kernel size outside ESP bounds')
    with a.kernel.open('rb') as f:
        if f.read(2)!=b'MZ':p.error('Kernel is not a PE/UEFI image')
    source_hash=digest(a.kernel)
    with tempfile.TemporaryDirectory(prefix='.flow-clean-',dir=a.output.parent) as d:
        td=Path(d);esp=td/'esp.fat';data=td/'data.fat';disk=td/'disk.img'
        format_partition(esp,ESP_SECTORS,'FLOWESP',ESP_START,False)
        format_partition(data,DATA_SECTORS,'FLOWDATA',DATA_START,True)
        command('mmd','-i',esp,'::/EFI','::/EFI/BOOT');command('mcopy','-i',esp,a.kernel,'::/EFI/BOOT/BOOTX64.EFI')
        hello=td/'HELLO.TXT';hello.write_text('Flow OS minimal source-built image.\nNative applications are in the kernel.\nLegacy demo executables and TLS root store are not bundled.\n',encoding='utf-8')
        command('mcopy','-i',data,hello,'::/HELLO.TXT');command('mmd','-i',data,'::/DOCUMENTS')
        samples=[]
        if a.native_samples:
            samples=runpy.run_path(str(Path(__file__).with_name('native-samples.py')))['generate'](td)
            for item in samples:command('mcopy','-i',data,item,'::/'+item.name)
        write_gpt(disk,esp,data);helper['esp_bounds'](disk);verify_backup(disk)
        for source,offset,count in [(esp,ESP_START,ESP_SECTORS),(data,DATA_START,DATA_SECTORS)]:
            if digest(source)!=digest(disk,offset*SECTOR,(offset+count)*SECTOR):raise ValueError('Partition byte readback mismatch')
        readback=td/'readback.efi';command('mcopy','-i',f'{disk}@@{ESP_START*SECTOR}','::/EFI/BOOT/BOOTX64.EFI',readback)
        if digest(readback)!=source_hash or digest(a.kernel)!=source_hash:raise ValueError('Kernel readback mismatch')
        for item in samples:
            sample_readback=td/('readback-'+item.name)
            command('mcopy','-i',f'{disk}@@{DATA_START*SECTOR}','::/'+item.name,sample_readback)
            if digest(sample_readback)!=digest(item):raise ValueError('Sample readback mismatch: '+item.name)
            print('Sample verified:',item.name,digest(item))
        os.link(disk,a.output)
    print('Minimal image SHA-256:',digest(a.output))
    print('Profile: native kernel and '+('original generated media/archive/PDF fixtures' if a.native_samples else 'text fixture only')+'; legacy demo and TLS assets excluded.')

if __name__=='__main__': main()
