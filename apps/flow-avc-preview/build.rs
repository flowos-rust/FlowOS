fn main() {
    for arg in [
        "/entry:flow_entry",
        "/subsystem:windows",
        "/nodefaultlib",
        "/base:0x500000000000",
        "/stack:1048576",
    ] {
        println!("cargo:rustc-link-arg={arg}");
    }
}
