#!/usr/bin/env python3
"""Test the actual no_std archive writer + Flow's decoder on a host.

The browser module is tied to the kernel. Copy only its independent raw
DEFLATE decoder into a temporary Rust module, then include archive.rs
by path. Python's standard ZIP implementation independently inspects
and reads the file produced by the same Rust writer used by Files.
"""
from pathlib import Path
import subprocess
import tempfile
import zipfile
import sys

ROOT = Path(__file__).resolve().parents[1]

RUST = r'''
#[path = "browser_decoder.rs"]
mod browser;
#[path = "ARCHIVE_SOURCE"]
mod archive;
use archive::*;

fn pseudorandom(len: usize) -> Vec<u8> {
    let mut state = 0x1574bba7u32;
    (0..len).map(|_| {
        state ^= state << 13; state ^= state >> 17; state ^= state << 5;
        state as u8
    }).collect()
}

fn main() {
    let mut zip = vec![0; MAX_ARCHIVE];
    let mut out = vec![0; MAX_ENTRY];
    let mut hash = [0; ZIP_HASH_SLOTS];
    let random = pseudorandom(64 * 1024);
    let repeated: Vec<u8> = b"Flow Archive - repeated text\n".repeat(3000);
    let large = vec![b'F'; MAX_ENTRY];
    let files: &[(&[u8], &[u8], u16)] = &[
        (b"REPEAT.TXT", &repeated, 8),
        (b"RANDOM.BIN", &random, 0),
        (b"EMPTY.TXT", b"", 0),
        (b"ONE.TXT", b"F", 0),
        (b"LARGE.DAT", &large, 8),
    ];
    let len = {
        let mut a = ZipBuilder::new(&mut zip);
        for &(name, data, _) in files { a.add_file(name, data, &mut hash).unwrap(); }
        a.finish().unwrap()
    };
    let mut entries = [NO_ENTRY; MAX_ENTRIES];
    let count = parse(&zip[..len], &mut entries, &mut out).unwrap();
    assert_eq!(count, files.len());
    for (i, &(name, data, method)) in files.iter().enumerate() {
        let e = &entries[i];
        assert_eq!(&e.name[..e.name_len], name);
        assert_eq!(e.method, method);
        assert_eq!(extract(&zip[..len], e, &mut out), Ok(data.len()));
        assert_eq!(&out[..data.len()], data);
        assert!(e.stored <= e.size);
    }
    let path = std::env::args().nth(1).unwrap();
    std::fs::write(path, &zip[..len]).unwrap();
    let compressed = entries[0].stored;
    zip[entries[1].at] ^= 1;
    assert!(parse(&zip[..len], &mut entries, &mut out).is_err());
    println!("Five-file roundtrip; large 2 MiB file; STORE, DEFLATE, empty and short; corruption refused; repeat compressed {} -> {} bytes", repeated.len(), compressed);

    let mut a = ZipBuilder::new(&mut zip);
    for name in [b"../X".as_slice(), b"C:/X", b"X\\Y", b"..", b"CON", b"TRAIL.", b"LONGERNAME.TXT"] {
        assert!(a.add_file(name, b"abc", &mut hash).is_err());
    }
    a.add_file(b"SAFE.TXT", b"abc", &mut hash).unwrap();
    assert!(a.add_file(b"safe.txt", b"def", &mut hash).is_err());
    assert!(a.add_file(b"HUGE.BIN", &pseudorandom(MAX_ARCHIVE), &mut hash).is_err());
    assert!(a.add_file(b"LIMIT.BIN", &vec![0; MAX_ENTRY+1], &mut hash).is_err());
    for i in 0..15 { a.add_file(format!("F{}.TXT", i).as_bytes(), b"x", &mut hash).unwrap(); }
    assert!(a.add_file(b"TOO.TXT", b"z", &mut hash).is_err());
    let n = a.finish().unwrap();
    assert_eq!(parse(&zip[..n], &mut entries, &mut out), Ok(16));
    let mut a = ZipBuilder::new(&mut zip);
    assert!(a.finish().is_err());
    let mut a = ZipBuilder::new(&mut zip);
    for i in 0..4 { a.add_file(format!("BIG{}.TXT", i).as_bytes(), &large, &mut hash).unwrap(); }
    assert!(a.add_file(b"TOO.TXT", b"x", &mut hash).is_err());
    let n = a.finish().unwrap();
    assert_eq!(parse(&zip[..n], &mut entries, &mut out), Ok(4));
    println!("Unsafe names, duplicate case-fold, output/input size, entry count, empty archive, total expansion bounds: refused; accepted entries preserved.");
}
'''

with tempfile.TemporaryDirectory(prefix="flow-archive-host-") as directory:
    d = Path(directory)
    browser = (ROOT / "kernel/src/browser.rs").read_text()
    start = browser.index('const GZIP_BAD: &str')
    end = browser.index('/// One whole gzip member', start)
    (d / "browser_decoder.rs").write_text(browser[start:end])
    archive = str(ROOT / "kernel/src/archive.rs").replace("\\", "\\\\")
    (d / "test.rs").write_text(RUST.replace("ARCHIVE_SOURCE", archive))
    exe = d / ("test.exe" if sys.platform == "win32" else "test")
    subprocess.run(["rustc", "--edition=2021", "-O", "-A", "warnings", str(d / "test.rs"), "-o", str(exe)], check=True, cwd=d)
    output = d / "valid.zip"
    subprocess.run([str(exe), str(output)], check=True)
    with zipfile.ZipFile(output) as z:
        assert z.testzip() is None
        assert z.read("REPEAT.TXT") == b"Flow Archive - repeated text\n" * 3000
        assert z.read("LARGE.DAT") == b"F" * (2 * 1024 * 1024)
        assert z.read("EMPTY.TXT") == b"" and z.read("ONE.TXT") == b"F"
        assert z.getinfo("REPEAT.TXT").compress_type == zipfile.ZIP_DEFLATED
        assert z.getinfo("RANDOM.BIN").compress_type == zipfile.ZIP_STORED
    print("Independent Python zipfile interoperability + CRC: PASS")
