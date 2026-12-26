import os,subprocess,json,time,pathlib,select,sys,shutil,hashlib
base=pathlib.Path.cwd();root=base/'root'
env=os.environ.copy();env['LD_LIBRARY_PATH']=str(root/'usr/lib/x86_64-linux-gnu');env['QEMU_MODULE_DIR']=str(root/'usr/lib/x86_64-linux-gnu/qemu')
mode=sys.argv[1] if len(sys.argv)>1 else 'install'
target=base/f'{mode}-target.img'
if mode=='boot': target=base/'install-target.img'
else:
 with target.open('wb') as f:
  f.truncate(512*1024*1024)
  if mode=='reject':f.seek(19*1024*1024);f.write(b'DO NOT OVERWRITE')
vars=base/f'vars-{mode}.fd';shutil.copyfile(root/'usr/share/OVMF/OVMF_VARS_4M.fd',vars)
cmd=[str(root/'usr/bin/qemu-system-x86_64'),'-L',str(root/'usr/share/qemu'),'-machine','q35','-accel','tcg','-m','512','-drive',f'if=pflash,format=raw,readonly=on,file={root}/usr/share/OVMF/OVMF_CODE_4M.fd','-drive',f'if=pflash,format=raw,file={vars}','-netdev','user,id=flownet,restrict=on','-device','e1000,netdev=flownet,mac=52:54:00:12:34:56,romfile=','-device','qemu-xhci,id=xhci','-device','usb-kbd,bus=xhci.0','-device','usb-mouse,bus=xhci.0','-serial',f'file:serial-{mode}.log','-vga','none','-device','virtio-gpu-pci,id=gpu0','-drive',f'if=none,format=raw,file={target},id=targetdisk'+(',snapshot=on' if mode=='boot' else ''),'-device',f'nvme,drive=targetdisk,serial=FLOWTEST,bootindex={1 if mode=="boot" else 2}','-display','none','-qmp','stdio','-monitor','none']
if mode!='boot':
 cmd+=['-drive','if=none,format=raw,file=FlowOS-Installer-USB.img,id=installusb,snapshot=on','-device','usb-storage,drive=installusb,bus=xhci.0,bootindex=1']
 # Existing-data disk must not appear in the candidates.
 with open('protected.img','wb') as f:f.truncate(256*1024*1024);f.write(b'EXISTING DATA')
 cmd+=['-drive','if=none,format=raw,file=protected.img,id=protected,snapshot=on','-device','nvme,drive=protected,serial=PROTECTED']
with open(f'qemu-errors-{mode}.txt','w') as err:
 p=subprocess.Popen(cmd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err,text=True,env=env,bufsize=1)
 def read(timeout=10):
  r,_,_=select.select([p.stdout],[],[],timeout)
  if not r:raise TimeoutError('QMP timeout')
  l=p.stdout.readline()
  if not l:raise RuntimeError('QEMU exited')
  return json.loads(l)
 def call(name,args=None):
  o={'execute':name}
  if args is not None:o['arguments']=args
  p.stdin.write(json.dumps(o)+'\n');p.stdin.flush()
  while True:
   obj=read()
   if 'return'in obj or 'error'in obj:return obj
 def screen(label):print('SCREEN',call('screendump',{'filename':str(base/f'{mode}-{label}.ppm')}),flush=True)
 def key(k,shift=False):
  ks=[{'type':'qcode','data':'shift'}] if shift else []
  ks.append({'type':'qcode','data':k})
  print('KEY',k,call('send-key',{'keys':ks,'hold-time':100}),flush=True);time.sleep(.22)
 def serial():return (base/f'serial-{mode}.log').read_text(errors='replace')
 try:
  print(read(),flush=True);print(call('qmp_capabilities'),flush=True)
  if mode=='boot':
   for _ in range(35):
    time.sleep(3)
    if 'desktop: System + Files open' in serial():break
   time.sleep(5);screen('desktop');print(serial()[-2400:],flush=True)
  else:
   for _ in range(30):
    time.sleep(2)
    if 'Select a dedicated blank test disk' in serial():break
   screen('choice');print('SERIAL',serial()[-1500:],flush=True)
   key('1');time.sleep(.4)
   for c in 'install':key(c,True)
   key('ret')
   for _ in range(35):
    time.sleep(2)
    if any(s in serial() for s in ('INSTALLATION VERIFIED','Disk contains existing data','Installer stopped')):break
   screen('result');print('SERIAL',serial()[-2800:],flush=True)
  print(call('quit'),flush=True)
 finally:
  if p.poll() is None:p.terminate()
  try:p.wait(5)
  except subprocess.TimeoutExpired:p.kill();p.wait()
