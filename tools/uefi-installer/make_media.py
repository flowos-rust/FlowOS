from pathlib import Path
import struct,uuid,zlib,shutil
fat=Path('esp.fat'); n=fat.stat().st_size//512; start=2048; end=start+n-1; last=end+2048
disk=uuid.UUID('0165fbce-ec45-424d-91f5-51d8328ec97d')
ent=bytearray(128*128)
struct.pack_into('<16s16sQQQ',ent,0,uuid.UUID('c12a7328-f81f-11d2-ba4b-00a0c93ec93b').bytes_le,uuid.UUID('e053f315-1bf9-411d-94ce-a43b938ab84b').bytes_le,start,end,0)
ent[56:56+len('FlowInstall'.encode('utf-16le'))]='FlowInstall'.encode('utf-16le')
def head(me,other,table):
 h=bytearray(512)
 struct.pack_into('<8sIIIIQQQQ16sQIII',h,0,b'EFI PART',0x10000,92,0,0,me,other,34,last-33,disk.bytes_le,table,128,128,zlib.crc32(ent))
 struct.pack_into('<I',h,16,zlib.crc32(h[:92]));return h
mbr=bytearray(512);struct.pack_into('<B3sB3sII',mbr,446,0,b'\x00\x02\x00',0xee,b'\xff\xff\xff',1,last);mbr[510:512]=b'\x55\xaa'
with open('FlowOS-Installer-USB.img','wb') as f:
 f.truncate((last+1)*512)
 f.write(mbr);f.write(head(1,last,2));f.write(ent);f.seek(start*512)
 with fat.open('rb') as src:shutil.copyfileobj(src,f,1024*1024)
 f.seek((last-32)*512);f.write(ent);f.write(head(last,1,last-32))
print('Created',Path('FlowOS-Installer-USB.img').stat().st_size)
