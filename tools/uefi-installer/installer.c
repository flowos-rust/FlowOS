/* Flow OS UEFI test-disk installer. No host OS modifications.
 * Source is the image pinned by build-media.py. Only an explicitly
 * selected, fully zero-filled disk is eligible. Never erases existing disks.
 */
#include <efi.h>
#include <efilib.h>
#include <efigpt.h>
#ifndef IMAGE_BYTES
#define IMAGE_BYTES 203423744ULL
#endif
#define IMAGE_SECTORS (IMAGE_BYTES/512)
#ifndef IMAGE_CRC
#define IMAGE_CRC 0x8da698f4U
#endif
#define CHUNK (1024*1024)
#define MAX_DISKS 9
static UINT32 ct[256];
static void crc_init(void){ for(UINT32 i=0;i<256;i++){UINT32 c=i;for(int k=0;k<8;k++)c=(c&1)?(c>>1)^0xedb88320U:c>>1;ct[i]=c;} }
static UINT32 crc_update(UINT32 c,const UINT8 *p,UINTN n){while(n--)c=ct[(c^*p++)&255]^(c>>8);return c;}
static UINT32 crc(const void*p,UINTN n){return crc_update(0xffffffffU,p,n)^0xffffffffU;}
static CHAR16 key(void){EFI_INPUT_KEY k;UINTN idx;while(1){uefi_call_wrapper(BS->WaitForEvent,3,1,&ST->ConIn->WaitForKey,&idx);if(!EFI_ERROR(uefi_call_wrapper(ST->ConIn->ReadKeyStroke,2,ST->ConIn,&k))){if(k.ScanCode==SCAN_ESC)return 27;return k.UnicodeChar;}}}
static BOOLEAN typed_install(void){CHAR16 *s=L"INSTALL";for(UINTN i=0;i<7;i++){CHAR16 c=key();if(c!=s[i])return FALSE;Print(L"%c",c);}return key()==L'\r';}
static BOOLEAN zero(const UINT8*p,UINTN n){while(n--)if(*p++)return FALSE;return TRUE;}
static EFI_STATUS rd(EFI_BLOCK_IO*b,EFI_LBA l,UINTN n,void*p){return uefi_call_wrapper(b->ReadBlocks,5,b,b->Media->MediaId,l,n,p);}
static EFI_STATUS wr(EFI_BLOCK_IO*b,EFI_LBA l,UINTN n,void*p){return uefi_call_wrapper(b->WriteBlocks,5,b,b->Media->MediaId,l,n,p);}
static EFI_STATUS seek(EFI_FILE* f,UINT64 p){return uefi_call_wrapper(f->SetPosition,2,f,p);}
static EFI_STATUS readf(EFI_FILE*f,UINTN n,void*p){UINTN actual=n;EFI_STATUS s=uefi_call_wrapper(f->Read,3,f,&actual,p);return EFI_ERROR(s)?s:actual==n?EFI_SUCCESS:EFI_END_OF_FILE;}
static BOOLEAN source_parent(EFI_HANDLE h,EFI_HANDLE boot){
 EFI_DEVICE_PATH *x=DevicePathFromHandle(h),*y=DevicePathFromHandle(boot);
 if(!x||!y)return TRUE; // unknown identity is not eligible
 UINTN a=DevicePathSize(x),b=DevicePathSize(y);
 if(a<4||b<4)return TRUE;
 return a<=b && CompareMem(x,y,a-4)==0;
}
static EFI_STATUS verify_source(EFI_FILE*f,UINT8*buf){
 EFI_STATUS s=seek(f,0);if(EFI_ERROR(s))return s;
 UINT32 c=0xffffffffU;
 for(UINT64 pos=0;pos<IMAGE_BYTES;){UINTN n=(UINTN)((IMAGE_BYTES-pos)>CHUNK?CHUNK:IMAGE_BYTES-pos);s=readf(f,n,buf);if(EFI_ERROR(s))return s;c=crc_update(c,buf,n);pos+=n;}
 UINTN extra=1;s=uefi_call_wrapper(f->Read,3,f,&extra,buf);if(EFI_ERROR(s)||extra)return EFI_COMPROMISED_DATA;
 if((c^0xffffffffU)!=IMAGE_CRC)return EFI_CRC_ERROR;
 return seek(f,0);
}
static EFI_STATUS scan_blank(EFI_BLOCK_IO*b,UINT8*buf){
 UINT64 total=b->Media->LastBlock+1,pos=0,last=0;
 Print(L"Checking entire disk for existing data. No writes yet.\r\n");
 while(pos<total){UINTN n=(UINTN)((total-pos)>CHUNK/512?CHUNK/512:total-pos);EFI_STATUS s=rd(b,pos,n*512,buf);if(EFI_ERROR(s))return s;if(!zero(buf,n*512))return EFI_ACCESS_DENIED;pos+=n;
 if(pos-last>=2097152ULL){Print(L"Checked %lu MiB / %lu MiB\r\n",pos/2048,total/2048);last=pos;}
 EFI_INPUT_KEY k;if(!EFI_ERROR(uefi_call_wrapper(ST->ConIn->ReadKeyStroke,2,ST->ConIn,&k)))if(k.ScanCode==SCAN_ESC)return EFI_ABORTED;
 }return EFI_SUCCESS;
}
static EFI_STATUS install(EFI_BLOCK_IO*b,EFI_FILE*f,UINT8*buf){
 EFI_STATUS s=seek(f,0);if(EFI_ERROR(s))return s;
 for(UINT64 pos=0;pos<IMAGE_BYTES;){UINTN n=(UINTN)((IMAGE_BYTES-pos)>CHUNK?CHUNK:IMAGE_BYTES-pos);s=readf(f,n,buf);if(EFI_ERROR(s))return s;s=wr(b,pos/512,n,buf);if(EFI_ERROR(s))return s;pos+=n;if(pos%(32*CHUNK)==0)Print(L"Written %lu MiB\r\n",pos/CHUNK);}
 s=uefi_call_wrapper(b->FlushBlocks,1,b);if(EFI_ERROR(s))return s;
 Print(L"Verifying copied system...\r\n");
 UINT32 c=0xffffffffU;for(UINT64 pos=0;pos<IMAGE_BYTES;){UINTN n=(UINTN)((IMAGE_BYTES-pos)>CHUNK?CHUNK:IMAGE_BYTES-pos);s=rd(b,pos/512,n,buf);if(EFI_ERROR(s))return s;c=crc_update(c,buf,n);pos+=n;}if((c^0xffffffffU)!=IMAGE_CRC)return EFI_CRC_ERROR;
 // Relocate the secondary GPT to the end of a larger target.
 UINT64 end=b->Media->LastBlock;if(end==IMAGE_SECTORS-1)return EFI_SUCCESS;
 s=rd(b,0,34*512,buf);if(EFI_ERROR(s))return s;
 EFI_PARTITION_TABLE_HEADER* h=(EFI_PARTITION_TABLE_HEADER*)(buf+512);
 if(CompareMem(&h->Header.Signature,"EFI PART",8)||h->Header.HeaderSize!=92||h->NumberOfPartitionEntries!=128||h->SizeOfPartitionEntry!=128||h->PartitionEntryLBA!=2||h->AlternateLBA!=IMAGE_SECTORS-1)return EFI_COMPROMISED_DATA;
 UINT32 oldcrc=h->Header.CRC32;h->Header.CRC32=0;if(crc(h,92)!=oldcrc||crc(buf+1024,32*512)!=h->PartitionEntryArrayCRC32)return EFI_CRC_ERROR;
 h->AlternateLBA=end;h->LastUsableLBA=end-33;h->Header.CRC32=crc(h,92);
 UINT32 protective=end>0xffffffffULL?0xffffffffU:(UINT32)end;CopyMem(buf+446+12,&protective,4);
 // All writes are to the explicitly chosen blank target.
 s=wr(b,0,34*512,buf);if(EFI_ERROR(s))return s;
 UINT8*aligned=buf+65536;CopyMem(aligned,buf+1024,32*512);s=wr(b,end-32,32*512,aligned);if(EFI_ERROR(s))return s;
 h->MyLBA=end;h->AlternateLBA=1;h->PartitionEntryLBA=end-32;h->Header.CRC32=0;h->Header.CRC32=crc(h,92);
 CopyMem(aligned,buf+512,512);s=wr(b,end,512,aligned);if(EFI_ERROR(s))return s;
 // Clear the obsolete backup only if it does not overlap the new backup.
 if(end>=IMAGE_SECTORS+32){SetMem(buf,33*512,0);s=wr(b,IMAGE_SECTORS-33,33*512,buf);if(EFI_ERROR(s))return s;}
 s=uefi_call_wrapper(b->FlushBlocks,1,b);if(EFI_ERROR(s))return s;
 s=rd(b,1,512,buf);if(EFI_ERROR(s))return s;
 h=(EFI_PARTITION_TABLE_HEADER*)buf;oldcrc=h->Header.CRC32;h->Header.CRC32=0;if(h->AlternateLBA!=end||crc(h,92)!=oldcrc)return EFI_CRC_ERROR;
 s=rd(b,end,512,buf);if(EFI_ERROR(s))return s;
 h=(EFI_PARTITION_TABLE_HEADER*)buf;oldcrc=h->Header.CRC32;h->Header.CRC32=0;if(h->MyLBA!=end||h->AlternateLBA!=1||crc(h,92)!=oldcrc)return EFI_CRC_ERROR;
 return EFI_SUCCESS;
}
EFI_STATUS efi_main(EFI_HANDLE image,EFI_SYSTEM_TABLE* st){
 InitializeLib(image,st);crc_init();uefi_call_wrapper(ST->ConOut->ClearScreen,1,ST->ConOut);
 Print(L"FLOW OS - UEFI TEST-DISK INSTALLER\r\n\r\nThis installs the existing Flow OS trial onto a completely blank disk.\r\nNo Windows disk, data disk or boot USB can be erased.\r\nPress ESC to cancel. This is not yet a production OS.\r\n\r\n");
 EFI_STATUS s;EFI_LOADED_IMAGE* li;EFI_FILE_IO_INTERFACE* fs;EFI_FILE *root,*f;EFI_PHYSICAL_ADDRESS mem=0;EFI_HANDLE *hs;UINTN count=0;
 s=uefi_call_wrapper(BS->HandleProtocol,3,image,&LoadedImageProtocol,(void**)&li);if(EFI_ERROR(s))goto fail;
 s=uefi_call_wrapper(BS->HandleProtocol,3,li->DeviceHandle,&FileSystemProtocol,(void**)&fs);if(EFI_ERROR(s))goto fail;
 s=uefi_call_wrapper(fs->OpenVolume,2,fs,&root);if(EFI_ERROR(s))goto fail;
 s=uefi_call_wrapper(root->Open,5,root,&f,L"\\FLOW-OS.IMG",EFI_FILE_MODE_READ,0);if(EFI_ERROR(s))goto fail;
 s=uefi_call_wrapper(BS->AllocatePages,4,AllocateAnyPages,EfiLoaderData,CHUNK/4096,&mem);if(EFI_ERROR(s))goto fail;
 UINT8*buf=(UINT8*)(UINTN)mem;
 Print(L"Verifying source image...\r\n");s=verify_source(f,buf);if(EFI_ERROR(s))goto fail;Print(L"Source checksum OK.\r\n\r\n");
 s=uefi_call_wrapper(BS->LocateHandleBuffer,5,ByProtocol,&BlockIoProtocol,NULL,&count,&hs);if(EFI_ERROR(s))goto fail;
 EFI_BLOCK_IO* disks[MAX_DISKS];UINTN n=0;
 for(UINTN i=0;i<count&&n<MAX_DISKS;i++){EFI_BLOCK_IO*b=NULL;s=uefi_call_wrapper(BS->HandleProtocol,3,hs[i],&BlockIoProtocol,(void**)&b);
  if(EFI_ERROR(s)||!b||!b->Media||!b->Media->MediaPresent||b->Media->LogicalPartition||b->Media->ReadOnly||b->Media->RemovableMedia||b->Media->BlockSize!=512||b->Media->IoAlign>4096||b->Media->LastBlock<IMAGE_SECTORS-1||source_parent(hs[i],li->DeviceHandle))continue;
  s=rd(b,0,CHUNK,buf);if(EFI_ERROR(s)||!zero(buf,CHUNK))continue;
  s=rd(b,b->Media->LastBlock+1-CHUNK/512,CHUNK,buf);if(EFI_ERROR(s)||!zero(buf,CHUNK))continue;
  disks[n++]=b;CHAR16*path=DevicePathToStr(DevicePathFromHandle(hs[i]));Print(L"%d. %lu MiB  %s\r\n",n,(b->Media->LastBlock+1)/2048,path?path:L"Unknown disk");if(path)FreePool(path);
 }
 if(!n){Print(L"No eligible blank disks found. Nothing written.\r\n");goto done;}
 Print(L"Select a dedicated blank test disk (1-%d), or ESC: ",n);CHAR16 c=key();if(c<L'1'||c>L'0'+n)goto cancel;UINTN idx=c-L'1';EFI_BLOCK_IO*b=disks[idx];
 Print(L"%c\r\nSelected disk %d, %lu MiB.\r\nType INSTALL then Enter to confirm: ",c,idx+1,(b->Media->LastBlock+1)/2048);
 if(!typed_install())goto cancel;
 Print(L"\r\n");
 s=scan_blank(b,buf);if(s==EFI_ACCESS_DENIED){Print(L"Disk contains existing data. REFUSED. Nothing written.\r\n");goto done;}if(EFI_ERROR(s))goto fail;
 Print(L"Disk verified completely blank. Installing...\r\n");s=install(b,f,buf);if(EFI_ERROR(s))goto fail;
 Print(L"\r\nINSTALLATION VERIFIED.\r\nRemove installer USB, then restart and boot the dedicated Flow disk.\r\nDo not use this as your daily OS yet.\r\n");goto done;
 cancel:Print(L"\r\nCancelled. Nothing written.\r\n");goto done;
 fail:Print(L"\r\nInstaller stopped: %r. Check disk before retrying.\r\n",s);
 done:Print(L"\r\nPress any key to return to firmware.\r\n");key();return EFI_SUCCESS;
}
