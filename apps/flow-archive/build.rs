fn main(){
 if std::env::var("CARGO_CFG_TARGET_OS").as_deref()!=Ok("windows"){return}
 if std::env::var("CARGO_CFG_TARGET_ENV").as_deref()==Ok("gnu"){
  let out=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("icon.o");
  let tool=std::env::var("WINDRES").unwrap_or_else(|_|"x86_64-w64-mingw32-windres".into());
  let status=std::process::Command::new(tool).args(["assets/icon.rc","-O","coff","-o"]).arg(&out).status().expect("windres");
  assert!(status.success());
  println!("cargo:rustc-link-arg={}",out.display());
  println!("cargo:rerun-if-changed=assets/flow-archive.ico");
 }
}
