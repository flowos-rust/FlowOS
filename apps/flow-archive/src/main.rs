#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use eframe::egui;
use flate2::read::GzDecoder;
use rfd::FileDialog;
use std::{fs::{self, File, OpenOptions}, io::{self, Read}, path::{Path, PathBuf}, sync::mpsc, thread};
use tar::Archive as TarArchive;
use unrar::Archive as RarArchive;
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

type Res<T> = Result<T, Box<dyn std::error::Error>>;
const MAX_RAR_FILE: u64 = 256 * 1024 * 1024;
#[derive(Clone, Debug)]
struct ArchiveEntry { name: String, size: u64, compressed: Option<u64>, dir: bool }
#[derive(Copy, Clone, Debug, PartialEq)]
enum Kind { Zip, Rar, Seven, Tar, TarGz }
impl Kind {
 fn from(p:&Path)->Res<Self>{
  let s=p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
  if s.ends_with(".zip"){Ok(Self::Zip)}else if s.ends_with(".rar"){Ok(Self::Rar)}else if s.ends_with(".7z"){Ok(Self::Seven)}else if s.ends_with(".tar.gz")||s.ends_with(".tgz"){Ok(Self::TarGz)}else if s.ends_with(".tar"){Ok(Self::Tar)}else{Err("Unsupported format".into())}
 }
 fn name(self)->&'static str { match self {Self::Zip=>"ZIP",Self::Rar=>"RAR",Self::Seven=>"7Z",Self::Tar=>"TAR",Self::TarGz=>"TAR.GZ"} }
}
fn safe_name(s:&str)->Res<PathBuf>{
 let mut out=PathBuf::new(); let s=s.replace('\\',"/");
 if s.starts_with('/') || s.contains(':') || s.contains('\0'){return Err(format!("Unsafe archive path: {s}").into())}
 for part in s.split('/') {
  if part.is_empty()||part=="." {continue}
  if part==".." || part.ends_with('.') || part.ends_with(' ') {return Err(format!("Unsafe archive path: {s}").into())}
  let reserved=part.split('.').next().unwrap_or("").to_uppercase();
  if ["CON","PRN","AUX","NUL","COM1","COM2","COM3","COM4","COM5","COM6","COM7","COM8","COM9","LPT1","LPT2","LPT3","LPT4","LPT5","LPT6","LPT7","LPT8","LPT9"].contains(&reserved.as_str()){return Err(format!("Reserved filename: {part}").into())}
  out.push(part);
 }
 if out.as_os_str().is_empty(){return Err("Empty archive path".into())}
 Ok(out)
}
fn tar_reader(p:&Path,k:Kind)->Res<TarArchive<Box<dyn Read>>> {let f=File::open(p)?;Ok(TarArchive::new(if k==Kind::TarGz {Box::new(GzDecoder::new(f))}else{Box::new(f)}))}
fn read_entries(p:&Path)->Res<Vec<ArchiveEntry>>{
 let k=Kind::from(p)?;let mut out=Vec::new();
 match k {
  Kind::Zip=>{let mut a=ZipArchive::new(File::open(p)?)?;for i in 0..a.len(){let e=a.by_index(i)?;out.push(ArchiveEntry{name:e.name().into(),size:e.size(),compressed:Some(e.compressed_size()),dir:e.is_dir()});}},
  Kind::Tar|Kind::TarGz=>{let mut a=tar_reader(p,k)?;for e in a.entries()?{let e=e?;out.push(ArchiveEntry{name:e.path()?.to_string_lossy().into_owned(),size:e.header().size()?,compressed:None,dir:e.header().entry_type().is_dir()});}},
  Kind::Rar=>{let mut a=RarArchive::new(p).open_for_listing()?;while let Some(h)=a.read_header()?{let e=h.entry();out.push(ArchiveEntry{name:e.filename.to_string_lossy().into_owned(),size:e.unpacked_size,compressed:None,dir:e.is_directory()});a=h.skip()?;}},
  Kind::Seven=>{let f=File::open(p)?;let len=f.metadata()?.len();let a=sevenz_rust::SevenZReader::new(f,len,"".into())?;for e in &a.archive().files{out.push(ArchiveEntry{name:e.name().into(),size:e.size(),compressed:None,dir:e.is_directory()});}},
 }
 Ok(out)
}
fn new_file(p:&Path)->Res<File>{if let Some(parent)=p.parent(){fs::create_dir_all(parent)?}Ok(OpenOptions::new().create_new(true).write(true).open(p)?)}
fn extract(p:&Path,dest:&Path)->Res<usize>{
 // New output directory, no merging into existing files. Validate names before writes.
 let entries=read_entries(p)?; for e in &entries{if e.dir && matches!(e.name.as_str(),""|"."|"./"){continue}safe_name(&e.name)?;}
 let k=Kind::from(p)?;fs::create_dir(dest)?;
 let result=(||->Res<usize>{
  match k {
   Kind::Zip=>{let mut a=ZipArchive::new(File::open(p)?)?;for i in 0..a.len(){let mut e=a.by_index(i)?;if e.unix_mode().map(|m|m&0o170000==0o120000).unwrap_or(false){return Err("Symbolic links not supported".into())}let out=dest.join(safe_name(e.name())?);if e.is_dir(){fs::create_dir_all(out)?}else{io::copy(&mut e,&mut new_file(&out)?)?;}}},
   Kind::Tar|Kind::TarGz=>{let mut a=tar_reader(p,k)?;for e in a.entries()?{let mut e=e?;let kind=e.header().entry_type();if kind.is_dir()&&matches!(e.path()?.to_string_lossy().as_ref(),""|"."|"./"){continue}let out=dest.join(safe_name(&e.path()?.to_string_lossy())?);if kind.is_dir(){fs::create_dir_all(out)?}else if kind.is_file(){io::copy(&mut e,&mut new_file(&out)?)?;}else{return Err("Archive contains a link or special file; aborted".into())}}},
   Kind::Rar=>{let mut a=RarArchive::new(p).open_for_processing()?;while let Some(h)=a.read_header()?{let e=h.entry();let out=dest.join(safe_name(&e.filename.to_string_lossy())?);if e.is_directory(){fs::create_dir_all(out)?;a=h.skip()?}else{if e.unpacked_size>MAX_RAR_FILE{return Err("RAR preview limit: 256 MB per file".into())}let (data,next)=h.read()?;Fs::write_new_compat(&out,&data)?;a=next;}}},
   Kind::Seven=>{let f=File::open(p)?;let len=f.metadata()?.len();let mut r=sevenz_rust::SevenZReader::new(f,len,"".into())?;
    r.for_each_entries(|e,reader|{
      if e.is_directory() && matches!(e.name(),""|"."|"./"){return Ok(true)}
      let out=dest.join(safe_name(e.name()).map_err(|e|sevenz_rust::Error::other(e.to_string()))?);
      if e.is_directory(){fs::create_dir_all(out).map_err(sevenz_rust::Error::io)?;}
      else{let mut f=new_file(&out).map_err(|e|sevenz_rust::Error::other(e.to_string()))?;io::copy(reader,&mut f).map_err(sevenz_rust::Error::io)?;}
      Ok(true)
    })?;},
  }
  Ok(entries.len())
 })();
 if result.is_err(){let _=fs::remove_dir_all(dest);}
 result
}
// File creation for buffered RAR entries; explicitly no overwrite.
trait WriteNew{fn write_new_compat(p:&Path,data:&[u8])->Res<()>;}
struct Fs;
impl WriteNew for Fs{fn write_new_compat(p:&Path,data:&[u8])->Res<()>{use std::io::Write;new_file(p)?.write_all(data)?;Ok(())}}
fn compress(src:&Path,out:&Path)->Res<usize>{
 let src=src.canonicalize()?;let parent=out.parent().ok_or("No output parent")?.canonicalize()?;
 if parent.starts_with(&src){return Err("Save the archive outside the source folder".into())}
 let file=new_file(out)?;let result=(||->Res<usize>{
  let mut z=ZipWriter::new(file);
  let opts=SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
  let mut n=0;
  for e in WalkDir::new(&src).follow_links(false){let e=e?;let path=e.path();let rel=path.strip_prefix(&src)?;let name=rel.to_string_lossy().replace('\\',"/");
   if name.is_empty(){continue}safe_name(&name)?;
   if e.file_type().is_symlink(){return Err(format!("Skipping unsafe symlink is not allowed: {name}").into())}
   if e.file_type().is_dir(){z.add_directory(format!("{name}/"),opts)?}
   else if e.file_type().is_file(){z.start_file(&name,opts)?;io::copy(&mut File::open(path)?,&mut z)?;n+=1}
   else{return Err("Unsupported special file".into())}
  }
  z.finish()?;Ok(n)
 })();if result.is_err(){let _=fs::remove_file(out);}result
}
fn pretty(n:u64)->String{if n>=1024*1024{format!("{:.1} MB",n as f64/1048576.)}else if n>=1024{format!("{:.1} KB",n as f64/1024.)}else{format!("{n} B")}}
fn compress_other(src:&Path,out:&Path,kind:Kind)->Res<usize>{
 if kind==Kind::Zip{return compress(src,out)}
 let src=src.canonicalize()?;let parent=out.parent().ok_or("No output parent")?.canonicalize()?;if parent.starts_with(&src){return Err("Save outside the source folder".into())}
 let mut count=0;for e in WalkDir::new(&src).follow_links(false){let e=e?;if e.path()==src{continue}safe_name(&e.path().strip_prefix(&src)?.to_string_lossy())?;if e.file_type().is_symlink()||(!e.file_type().is_file()&&!e.file_type().is_dir()){return Err("Links or special files not supported".into())}if e.file_type().is_file(){count+=1}}
 let f=new_file(out)?;let result=(||->Res<()>{match kind{Kind::Seven=>{drop(f);sevenz_rust::compress_to_path(&src,out)?;},Kind::TarGz=>{let gz=flate2::write::GzEncoder::new(f,flate2::Compression::default());let mut t=tar::Builder::new(gz);t.append_dir_all(".",&src)?;t.into_inner()?.finish()?;},_=>return Err("Creation format not supported".into())}Ok(())})();if result.is_err(){let _=fs::remove_file(out);}result?;Ok(count)
}
#[derive(Default,Copy,Clone,PartialEq)] enum PackType{#[default] Zip,Seven,TarGz}
impl PackType {fn kind(self)->Kind{match self{Self::Zip=>Kind::Zip,Self::Seven=>Kind::Seven,Self::TarGz=>Kind::TarGz}}fn extension(self)-> &'static str{match self{Self::Zip=>"zip",Self::Seven=>"7z",Self::TarGz=>"tar.gz"}}}
enum Outcome { Open(PathBuf,Vec<ArchiveEntry>), Status(String) }
#[derive(Default)]
struct App {current:Option<PathBuf>,entries:Vec<ArchiveEntry>,status:String,search:String,pack_type:PackType,icon:Option<egui::TextureHandle>,work:Option<mpsc::Receiver<Result<Outcome,String>>>}
impl App{
 fn task(&mut self,ctx:&egui::Context,f:impl FnOnce()->Res<Outcome>+Send+'static){
  let(tx,rx)=mpsc::channel();self.work=Some(rx);self.status="Working...".into();let ctx=ctx.clone();
  thread::spawn(move||{let _=tx.send(f().map_err(|e|e.to_string()));ctx.request_repaint();});
 }
 fn load(&mut self,p:PathBuf,ctx:&egui::Context){self.task(ctx,move||{let e=read_entries(&p)?;Ok(Outcome::Open(p,e))});}
 fn open(&mut self,ctx:&egui::Context){if let Some(p)=FileDialog::new().add_filter("Archives",&["zip","rar","7z","tar","gz","tgz"]).pick_file(){self.load(p,ctx)}}
 fn unpack(&mut self,ctx:&egui::Context){
  if let Some(p)=self.current.clone(){if let Some(folder)=FileDialog::new().set_title("Select extraction location").pick_folder(){
   let name=p.file_name().unwrap_or_default().to_string_lossy();let stem=name.strip_suffix(".tar.gz").unwrap_or_else(||p.file_stem().unwrap_or_default().to_str().unwrap_or("archive"));
   let mut dest=folder.join(format!("{stem} - extracted"));for i in 2..10000{if !dest.exists(){break}dest=folder.join(format!("{stem} - extracted ({i})"))}
   self.task(ctx,move||extract(&p,&dest).map(|n|Outcome::Status(format!("Extracted {n} entries to {}",dest.display()))))
  }}
 }
 fn pack(&mut self,ctx:&egui::Context){
  if let Some(src)=FileDialog::new().set_title("Select a folder to compress").pick_folder(){let typ=self.pack_type;let ext=typ.extension();let kind=typ.kind();if let Some(mut out)=FileDialog::new().set_file_name(format!("archive.{ext}")).add_filter(kind.name(),&[ext]).save_file(){if !out.to_string_lossy().to_lowercase().ends_with(&format!(".{ext}")){out=out.with_file_name(format!("{}.{ext}",out.file_name().unwrap_or_default().to_string_lossy()));}self.task(ctx,move||{compress_other(&src,&out,kind)?;let e=read_entries(&out)?;Ok(Outcome::Open(out,e))})}}
 }
}
impl App{
 fn draw(&mut self,ctx:&egui::Context){
  if let Some(rx)=self.work.as_ref(){match rx.try_recv(){
   Ok(Ok(Outcome::Open(p,e)))=>{self.status=format!("Ready · {} entries",e.len());self.current=Some(p);self.entries=e;self.work=None;},
   Ok(Ok(Outcome::Status(s)))=>{self.status=s;self.work=None;},
   Ok(Err(e))=>{self.status=format!("Error: {e}");self.work=None;},
   Err(mpsc::TryRecvError::Disconnected)=>{self.status="Operation interrupted".into();self.work=None;},
   Err(mpsc::TryRecvError::Empty)=>ctx.request_repaint_after(std::time::Duration::from_millis(100)),
  }}
  let busy=self.work.is_some();
  if self.icon.is_none(){let img=egui::ColorImage::from_rgba_unmultiplied([64,64],include_bytes!("../assets/icon.rgba"));self.icon=Some(ctx.load_texture("flow_archive_icon",img,egui::TextureOptions::LINEAR));}
  let bg=egui::Color32::from_rgb(15,25,42);let blue=egui::Color32::from_rgb(79,167,248);let muted=egui::Color32::from_rgb(151,174,202);
  egui::TopBottomPanel::top("header").frame(egui::Frame::none().fill(egui::Color32::from_rgb(22,40,65)).inner_margin(16.)).show(ctx,|ui|{
   ui.horizontal(|ui|{if let Some(icon)=&self.icon{ui.image((icon.id(),egui::vec2(54.,54.)));}ui.vertical(|ui|{ui.horizontal(|ui|{ui.heading(egui::RichText::new("Flow Archive").size(29.).strong().color(blue));ui.label(egui::RichText::new("  v0.2 preview").color(muted));});ui.label(egui::RichText::new("OPEN · COMPRESS · EXTRACT").size(12.).color(muted));});});
   ui.add_space(12.);ui.horizontal(|ui|{ui.add_enabled_ui(!busy,|ui|{
    if ui.add_sized([136.,40.],egui::Button::new("Open archive")).clicked(){self.open(ctx)}
    egui::ComboBox::from_id_salt("format").selected_text(self.pack_type.kind().name()).width(85.).show_ui(ui,|ui|{ui.selectable_value(&mut self.pack_type,PackType::Zip,"ZIP");ui.selectable_value(&mut self.pack_type,PackType::Seven,"7Z");ui.selectable_value(&mut self.pack_type,PackType::TarGz,"TAR.GZ");});
    if ui.add_sized([136.,40.],egui::Button::new("Compress folder")).clicked(){self.pack(ctx)}
    if ui.add_enabled(self.current.is_some(),egui::Button::new("Extract to...").min_size(egui::vec2(136.,40.)).fill(egui::Color32::from_rgb(31,111,183))).clicked(){self.unpack(ctx)}
   });if busy{ui.spinner();}});
  });
  egui::TopBottomPanel::bottom("status").frame(egui::Frame::none().fill(egui::Color32::from_rgb(22,40,65)).inner_margin(10.)).show(ctx,|ui|{ui.label(if self.status.is_empty(){"Ready"}else{&self.status});});
  egui::CentralPanel::default().frame(egui::Frame::none().fill(bg).inner_margin(16.)).show(ctx,|ui|{
   if let Some(p)=&self.current{
    ui.horizontal(|ui|{ui.label(egui::RichText::new(p.file_name().unwrap_or_default().to_string_lossy()).strong().size(19.));if let Ok(k)=Kind::from(p){ui.label(egui::RichText::new(k.name()).color(blue));}});
    let size=self.entries.iter().map(|x|x.size).fold(0u64,u64::saturating_add);ui.add_space(9.);ui.horizontal(|ui|{for (label,value) in [("ENTRIES",format!("{}",self.entries.len())),("UNPACKED",pretty(size)),("ARCHIVE",p.metadata().map(|m|pretty(m.len())).unwrap_or_else(|_|"—".into()))]{egui::Frame::none().fill(egui::Color32::from_rgb(23,43,68)).rounding(egui::Rounding::same(10.)).inner_margin(12.).show(ui,|ui|{ui.set_min_width(180.);ui.label(egui::RichText::new(label).size(11.).color(muted));ui.label(egui::RichText::new(value).size(22.).strong().color(blue));});}});
    ui.add_space(10.);ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search in archive...").desired_width(f32::INFINITY));ui.add_space(8.);
    let q=self.search.to_lowercase();
    egui::ScrollArea::vertical().show(ui,|ui|{
     egui::Grid::new("archive_grid").striped(true).min_col_width(116.).spacing([24.,12.]).show(ui,|ui|{
      ui.strong("Name");ui.strong("Type");ui.strong("Size");ui.strong("Compressed");ui.end_row();
      for e in &self.entries{if !e.name.to_lowercase().contains(&q){continue}
       let display=if e.name.chars().count()>44{format!("{}…",e.name.chars().take(43).collect::<String>())}else{e.name.clone()};ui.label(egui::RichText::new(display).color(egui::Color32::from_rgb(220,234,250))).on_hover_text(&e.name);ui.label(if e.dir{"Folder"}else{"File"});ui.label(pretty(e.size));ui.label(e.compressed.map(pretty).unwrap_or_else(||"—".into()));ui.end_row();}
     });
    });
   }else{ui.add_space(50.);ui.vertical_centered(|ui|{ui.heading(egui::RichText::new("All your archives, one place").size(25.));ui.add_space(10.);ui.label(egui::RichText::new("Open ZIP, RAR, 7Z, TAR or TAR.GZ · create ZIP, 7Z or TAR.GZ.").color(muted));ui.add_space(18.);if ui.add_enabled(!busy,egui::Button::new("Choose an archive").min_size(egui::vec2(180.,42.))).clicked(){self.open(ctx)}});}
  });
 }
}
fn set_theme(ctx:&egui::Context){let mut v=egui::Visuals::dark();v.panel_fill=egui::Color32::from_rgb(15,25,42);v.override_text_color=Some(egui::Color32::from_rgb(222,235,250));v.widgets.inactive.bg_fill=egui::Color32::from_rgb(35,60,94);v.widgets.inactive.weak_bg_fill=v.widgets.inactive.bg_fill;v.widgets.inactive.rounding=egui::Rounding::same(8.);v.widgets.hovered.bg_fill=egui::Color32::from_rgb(37,104,173);v.widgets.hovered.weak_bg_fill=v.widgets.hovered.bg_fill;v.widgets.hovered.rounding=egui::Rounding::same(8.);ctx.set_visuals(v);}
impl eframe::App for App{fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame){self.draw(ctx);}}
mod snapshot;
fn main()->eframe::Result<()>{
 let args:Vec<String>=std::env::args().collect();
 if let Some(cmd)=args.get(1).map(String::as_str).filter(|x|matches!(*x,"--list"|"--extract"|"--compress")){
  let result=(||->Res<()>{let p=Path::new(args.get(2).ok_or("missing path")?);match cmd{
   "--list"=>{for e in read_entries(p)?{println!("{}\t{}\t{}",e.size,if e.dir{"DIR"}else{"FILE"},e.name)}}
   "--extract"=>{let out=Path::new(args.get(3).ok_or("missing destination")?);println!("{} entries extracted",extract(p,out)?);}
   "--compress"=>{let out=Path::new(args.get(3).ok_or("missing output archive")?);println!("{} files compressed",compress_other(p,out,Kind::from(out)?)?);}
   _=>unreachable!(),
  }Ok(())})();if let Err(e)=result{eprintln!("{e}");std::process::exit(1)}return Ok(())
 }
 if args.get(1).map(|s|s=="--test").unwrap_or(false){if let Err(e)=self_test(&args){eprintln!("FAIL: {e}");std::process::exit(1)}return Ok(())}
 if args.get(1).map(|s|s=="--snapshot").unwrap_or(false){let mut a=App::default();if let Some(p)=args.get(2).filter(|p|p.as_str()!="-"){let p=PathBuf::from(p);a.entries=read_entries(&p).unwrap();a.status=format!("Ready · {} entries",a.entries.len());a.current=Some(p);}snapshot::save(&mut a,Path::new(args.get(3).expect("output"))).unwrap();return Ok(())}
 let initial=args.get(1).map(PathBuf::from);
 let icon=egui::IconData{rgba:include_bytes!("../assets/icon.rgba").to_vec(),width:64,height:64};
 let native=eframe::NativeOptions{viewport:egui::ViewportBuilder::default().with_inner_size([850.,570.]).with_min_inner_size([640.,420.]).with_title("Flow Archive").with_icon(icon),..Default::default()};
 eframe::run_native("Flow Archive",native,Box::new(move |cc|{
  set_theme(&cc.egui_ctx);
  let mut a=App::default();if let Some(p)=initial{a.load(p,&cc.egui_ctx)}Ok(Box::new(a))
 }))
}
fn self_test(args:&[String])->Res<()>{
 let dir=PathBuf::from(args.get(2).ok_or("missing test directory")?);fs::create_dir(&dir)?;
 let src=dir.join("source");fs::create_dir_all(src.join("docs"))?;fs::write(src.join("docs/notes.txt"),b"Flow Archive test; hello!\n")?;fs::write(src.join("image.bin"),vec![47u8;256*1024])?;fs::create_dir(src.join("Empty"))?;
 let zip=dir.join("demo.zip");assert_eq!(compress(&src,&zip)?,2);let list=read_entries(&zip)?;assert_eq!(list.iter().filter(|e|!e.dir).count(),2);extract(&zip,&dir.join("zip-out"))?;assert_eq!(fs::read(dir.join("zip-out/image.bin"))?,fs::read(src.join("image.bin"))?);assert_eq!(fs::read(dir.join("zip-out/docs/notes.txt"))?,fs::read(src.join("docs/notes.txt"))?);println!("PASS ZIP compression, list, extraction, identical bytes");
 assert!(compress(&src,&src.join("bad.zip")).is_err());assert!(!src.join("bad.zip").exists());assert!(compress(&src,&zip).is_err());println!("PASS no overwrite / no recursive output");
 let tgz=dir.join("demo.tar.gz");{let f=File::create(&tgz)?;let gz=flate2::write::GzEncoder::new(f,flate2::Compression::default());let mut builder=tar::Builder::new(gz);builder.append_path_with_name(src.join("docs/notes.txt"),"notes.txt")?;builder.into_inner()?.finish()?;}
 assert_eq!(read_entries(&tgz)?.len(),1);extract(&tgz,&dir.join("tar-out"))?;assert_eq!(fs::read(dir.join("tar-out/notes.txt"))?,fs::read(src.join("docs/notes.txt"))?);println!("PASS TAR.GZ list and extraction");
 let seven=dir.join("demo.7z");compress_other(&src,&seven,Kind::Seven)?;assert!(!read_entries(&seven)?.is_empty());extract(&seven,&dir.join("seven-out"))?;assert!(WalkDir::new(dir.join("seven-out")).into_iter().filter_map(Result::ok).any(|e|e.file_name()=="notes.txt"));println!("PASS 7z compression, list and extraction");
 let tgz2=dir.join("created.tar.gz");compress_other(&src,&tgz2,Kind::TarGz)?;extract(&tgz2,&dir.join("created-tar-out"))?;assert_eq!(fs::read(dir.join("created-tar-out/docs/notes.txt"))?,fs::read(src.join("docs/notes.txt"))?);println!("PASS TAR.GZ compression and extraction");
 if let Some(rar)=args.get(3){let p=Path::new(rar);assert!(!read_entries(p)?.is_empty());extract(p,&dir.join("rar-out"))?;println!("PASS RAR listing and extraction (library fixture)");}
 // Malicious archive names cannot escape the destination.
 let bad=dir.join("unsafe.zip");{let mut z=ZipWriter::new(File::create(&bad)?);z.start_file("../escaped.txt",SimpleFileOptions::default())?;use std::io::Write;z.write_all(b"must not escape")?;z.finish()?;}
 assert!(extract(&bad,&dir.join("bad-out")).is_err());assert!(!dir.join("escaped.txt").exists());assert!(!dir.join("bad-out").exists());println!("PASS path traversal rejection");
 Ok(())
}
