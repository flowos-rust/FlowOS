from pathlib import Path
import struct,zlib,hashlib,json
src=Path('flow-os-trial/flow-os.img'); dst=Path('install-target.img');last=dst.stat().st_size//512-1
def get(f,lba,n=1):f.seek(lba*512);return f.read(n*512)
def header(f,lba):
 h=bytearray(get(f,lba));assert h[:8]==b'EFI PART'
 size,check=struct.unpack_from('<II',h,12);struct.pack_into('<I',h,16,0);assert zlib.crc32(h[:size])==check
 me,other,first,usable=struct.unpack_from('<QQQQ',h,24);table,n,es,tc=struct.unpack_from('<QIII',h,72)
 t=get(f,table,(n*es+511)//512)[:n*es];assert zlib.crc32(t)==tc
 return me,other,first,usable,table,t
with src.open('rb') as s,dst.open('rb') as d:
 a=header(s,1);b=header(d,1);c=header(d,last)
 assert b[:2]==(1,last) and c[:2]==(last,1) and b[-1]==c[-1]==a[-1]
 out=[]
 for i in range(128):
  e=b[-1][i*128:(i+1)*128]
  if not any(e[:16]):continue
  begin,end=struct.unpack_from('<QQ',e,32);name=e[56:128].decode('utf-16le').rstrip('\0')
  hh1,hh2=hashlib.sha256(),hashlib.sha256()
  s.seek(begin*512);d.seek(begin*512);remain=(end-begin+1)*512
  while remain:
   z=min(remain,1024*1024);hh1.update(s.read(z));hh2.update(d.read(z));remain-=z
  assert hh1.digest()==hh2.digest()
  out.append({"partition":name,"start":begin,"end":end,"sha256":hh1.hexdigest(),"identical":True})
 print(json.dumps({"primary_gpt_valid":True,"backup_gpt_valid":True,"partitions":out},indent=2))
