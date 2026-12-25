#!/usr/bin/env python3
"""Install a built Flow AVC preview onto a NEW trial image (regular files only).
The source trial and non-FLOWDATA regions are verified unchanged. Refuses an
existing output or an existing FLOWAVC.EXE. Requires mtools, no real disks.
"""
from pathlib import Path
import argparse
import os
import runpy
import shutil
import struct
import subprocess
import tempfile

NAME = 'FLOWAVC.EXE'

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('trial', type=Path)
    p.add_argument('player', type=Path)
    p.add_argument('output', type=Path)
    p.add_argument('--trial-sha256', required=True)
    p.add_argument('--player-sha256', required=True)
    a = p.parse_args()
    helper = runpy.run_path(str(Path(__file__).with_name('rebuild-trial.py')))
    digest, regular = helper['digest'], helper['regular']
    regular(a.trial); regular(a.player)
    if a.output.exists() or a.output.is_symlink():
        p.error('Output exists; choose a new file.')
    if digest(a.trial) != a.trial_sha256.lower() or digest(a.player) != a.player_sha256.lower():
        p.error('Input hash mismatch.')
    helper['esp_bounds'](a.trial)  # verifies the current primary GPT geometry and CRC
    if not 512 <= a.player.stat().st_size <= 16 * 1024 * 1024:
        p.error('Player size is outside trial bounds.')
    with a.player.open('rb') as f:
        if f.read(2) != b'MZ':
            p.error('Player is not a PE image.')
    with a.trial.open('rb') as f:
        f.seek(512); h=f.read(512); table,count,size=struct.unpack_from('<QII',h,72)
        f.seek(table*512); entries=f.read(count*size)
    bounds=[]
    for i in range(0,len(entries),size):
        e=entries[i:i+size]
        if e[56:128].decode('utf-16-le').rstrip('\0') == 'FlowData':
            lo,hi=struct.unpack_from('<QQ',e,32);bounds.append((lo*512,(hi+1)*512))
    if len(bounds)!=1:
        p.error('Expected exactly one FlowData partition.')
    start,end=bounds[0]
    before,after=digest(a.trial,0,start),digest(a.trial,end)
    with tempfile.TemporaryDirectory(dir=a.output.parent,prefix='.flow-avc-stage-') as d:
        tmp=Path(d)/'trial.img'; readback=Path(d)/NAME
        shutil.copyfile(a.trial,tmp)
        fat=f'{tmp}@@{start}'
        listing=subprocess.run(['mdir','-b','-i',fat,'::/'],text=True,capture_output=True,check=True).stdout
        if any(line.rstrip('/').split('/')[-1].upper()==NAME for line in listing.splitlines()):
            p.error('FLOWAVC.EXE already exists; refusing replacement.')
        subprocess.run(['mcopy','-n','-i',fat,str(a.player),f'::/{NAME}'],check=True)
        subprocess.run(['mcopy','-i',fat,f'::/{NAME}',str(readback)],check=True)
        if digest(readback)!=a.player_sha256.lower():
            raise ValueError('Staged player readback mismatch')
        if digest(tmp,0,start)!=before or digest(tmp,end)!=after or digest(a.trial)!=a.trial_sha256.lower():
            raise ValueError('Unexpected disk or source modification')
        os.link(tmp,a.output)  # exclusive creation, no overwrite
    print('Verified player readback SHA-256:',a.player_sha256.lower())
    print('New trial SHA-256:',digest(a.output))

if __name__=='__main__':main()
