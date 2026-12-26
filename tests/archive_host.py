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
import struct
import zlib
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
    let directory = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    std::fs::write(directory.join("valid.zip"), &zip[..len]).unwrap();
    let compressed = entries[0].stored;
    zip[entries[1].at] ^= 1;
    assert!(parse(&zip[..len], &mut entries, &mut out).is_err());
    println!("Five-file roundtrip; large 2 MiB file; STORE, DEFLATE, empty and short; corruption refused; repeat compressed {} -> {} bytes", repeated.len(), compressed);

    let mut a = ZipBuilder::new(&mut zip);
    for name in [b"../X".as_slice(), b"C:/X", b"X\\Y", b"..", b"CON", b"TRAIL.", b"/ABS", b"A//B", b"A/../B", b"COM1.txt", b"CON  .txt", b"A\x00B", b"\xff"] {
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
    let a = ZipBuilder::new(&mut zip);
    assert!(a.finish().is_err());
    let mut a = ZipBuilder::new(&mut zip);
    for i in 0..4 { a.add_file(format!("BIG{}.TXT", i).as_bytes(), &large, &mut hash).unwrap(); }
    assert!(a.add_file(b"TOO.TXT", b"x", &mut hash).is_err());
    let n = a.finish().unwrap();
    assert_eq!(parse(&zip[..n], &mut entries, &mut out), Ok(4));
    println!("Unsafe names, duplicate case-fold, output/input size, entry count, empty archive, total expansion bounds: refused; accepted entries preserved.");

    let mut a = ZipBuilder::new(&mut zip);
    a.add_directory("وثائق عربية/".as_bytes(), &mut hash).unwrap();
    a.add_directory("وثائق عربية/مجلد فارغ/".as_bytes(), &mut hash).unwrap();
    a.add_file("وثائق عربية/اسم ملف طويل.txt".as_bytes(), b"Arabic name, actual bytes", &mut hash).unwrap();
    a.add_file(b"IMPLICIT/Sub/Long name with spaces.txt", b"nested", &mut hash).unwrap();
    assert!(a.add_file(b"implicit/sub", b"parent cannot be a file", &mut hash).is_err());
    assert!(a.add_file(b"IMPLICIT/Sub/long name with spaces.TXT", b"duplicate", &mut hash).is_err());
    assert!(a.add_directory(b"IMPLICIT/Sub/Long name with spaces.txt/", &mut hash).is_err());
    assert!(a.add_file(&vec![b'x'; 129], b"too long", &mut hash).is_err());
    assert!(a.add_file(b"A/B/C/D/E/F/G/H/I", b"too deep", &mut hash).is_err());
    let n = a.finish().unwrap();
    assert_eq!(parse(&zip[..n], &mut entries, &mut out), Ok(4));
    let mut steps = [NO_STEP; MAX_PLAN];
    let count = plan(&entries[..4], &mut steps).unwrap();
    assert_eq!(count, 6);
    assert!(steps[0].entry.is_none() && steps[1].entry.is_none());
    assert_eq!(&steps[2].name[..steps[2].name_len], "وثائق عربية/اسم ملف طويل.txt".as_bytes());
    assert_eq!(&steps[3].name[..steps[3].name_len], b"IMPLICIT");
    assert_eq!(&steps[4].name[..steps[4].name_len], b"IMPLICIT/Sub");
    assert_eq!(steps[5].entry, Some(3));
    std::fs::write(directory.join("folders.zip"), &zip[..n]).unwrap();

    let outside = std::fs::read(directory.join("external.zip")).unwrap();
    let n = parse(&outside, &mut entries, &mut out).unwrap();
    assert_eq!(n, 3);
    let count = plan(&entries[..n], &mut steps).unwrap();
    assert_eq!(count, 4);
    assert_eq!(steps[0].entry, None);
    assert_eq!(&steps[0].name[..steps[0].name_len], b"external");
    assert_eq!(&steps[1].name[..steps[1].name_len], b"external/parent");
    assert_eq!(steps[2].entry, Some(0));
    assert_eq!(steps[3].entry, None);
    assert_eq!(extract(&outside, &entries[0], &mut out), Ok(7));
    assert_eq!(&out[..7], b"outside");
    for path in std::fs::read_dir(&directory).unwrap() {
        let path = path.unwrap().path();
        if path.file_name().unwrap().to_string_lossy().starts_with("bad-") {
            let data = std::fs::read(&path).unwrap();
            assert!(parse(&data, &mut entries, &mut out).is_err(), "accepted malformed archive {:?}", path);
        }
    }
    let mut a = ZipBuilder::new(&mut zip);
    for i in 0..16 { a.add_file(format!("A{}/B/C/D/F.TXT", i).as_bytes(), b"test", &mut hash).unwrap(); }
    let n = a.finish().unwrap();
    let count = parse(&zip[..n], &mut entries, &mut out).unwrap();
    assert!(plan(&entries[..count], &mut steps).is_err());
    println!("Nested/empty folders, UTF-8 long Arabic names, explicit and implicit directories, path order, conflicts, malformed ZIPs and bounded extraction plan: PASS");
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
    # An independent producer: DEFLATE, an explicit parent after its
    # child and a DEFLATE-compressed empty directory. No local plan order.
    with zipfile.ZipFile(d / "external.zip", "w", compression=zipfile.ZIP_DEFLATED) as z:
        z.writestr("external/parent/اسم ملف طويل.txt", b"outside")
        z.writestr("external/parent/", b"")
        z.writestr("external/empty/", b"")
    def bad(name, entries):
        with zipfile.ZipFile(d / ("bad-" + name + ".zip"), "w") as z:
            for path, data in entries:
                z.writestr(path, data)
    bad("traversal", [("safe/../bad.txt", b"traverse")])
    bad("absolute", [("/absolute.txt", b"abs")])
    bad("drive", [("C:/abs.txt", b"abs")])
    bad("backslash", [("A\\..\\secret.txt", b"abs")])
    bad("double-slash", [("A//bad.txt", b"abs")])
    bad("device", [("NUL.txt", b"abs")])
    bad("super-device", [("COM².txt", b"abs")])
    bad("bidi", [("picture\u202e.txt", b"abs")])
    bad("dup-case", [("A/one.txt", b"a"), ("a/ONE.TXT", b"b")])
    bad("file-parent", [("parent", b"file"), ("PARENT/child.txt", b"child")])
    bad("directory-file", [("parent/", b""), ("Parent", b"file")])
    bad("directory-payload", [("parent/", b"wrong")])
    bad("too-deep", [("a/b/c/d/e/f/g/h/i", b"deep")])
    bad("too-long", [("x" * 129, b"length")])
    link = zipfile.ZipInfo("link")
    link.create_system = 3
    link.external_attr = (0o120777 << 16)
    bad("symlink", [(link, b"../../outside")])
    dir_non_slash = zipfile.ZipInfo("parent")
    dir_non_slash.external_attr = 0x10
    bad("directory-attributes", [(dir_non_slash, b"")])
    def headers(blob):
        return blob.index(b"PK\x03\x04"), blob.index(b"PK\x01\x02")
    bad("legacy-name", [("اسم.txt", b"text")])
    legacy = d / "bad-legacy-name.zip"
    blob = bytearray(legacy.read_bytes())
    loc, cen = headers(blob)
    struct.pack_into("<H", blob, loc + 6, 0)
    struct.pack_into("<H", blob, cen + 8, 0)
    legacy.write_bytes(blob)
    bad("bad-utf8", [("A.txt", b"text")])
    p = d / "bad-bad-utf8.zip"
    blob = bytearray(p.read_bytes()); loc, cen = headers(blob)
    blob[loc + 30] = blob[cen + 46] = 0xff
    p.write_bytes(blob)
    # Empty second file local header embedded in the first file's
    # stored data. Both individual records and CRCs are valid;
    # their full ranges overlap, even though the second payload is 0.
    def local(name, payload):
        c = zlib.crc32(payload)
        return struct.pack("<4s5H3I2H", b"PK\x03\x04", 20, 0, 0, 0, 33,
            c, len(payload), len(payload), len(name), 0) + name + payload
    def central(name, payload, off):
        c = zlib.crc32(payload)
        return struct.pack("<4s6H3I5H2I", b"PK\x01\x02", 20, 20, 0, 0, 0, 33,
            c, len(payload), len(payload), len(name), 0, 0, 0, 0, 0, off) + name
    inner = local(b"INNER.TXT", b"")
    outer_name = b"OUTER.TXT"
    beginning = local(outer_name, inner)
    cd = central(outer_name, inner, 0) + central(b"INNER.TXT", b"", 30 + len(outer_name))
    tail = struct.pack("<4s4H2IH", b"PK\x05\x06", 0, 0, 2, 2, len(cd), len(beginning), 0)
    (d / "bad-overlap.zip").write_bytes(beginning + cd + tail)
    output = d / "valid.zip"
    subprocess.run([str(exe), str(d)], check=True)
    with zipfile.ZipFile(output) as z:
        assert z.testzip() is None
        assert z.read("REPEAT.TXT") == b"Flow Archive - repeated text\n" * 3000
        assert z.read("LARGE.DAT") == b"F" * (2 * 1024 * 1024)
        assert z.read("EMPTY.TXT") == b"" and z.read("ONE.TXT") == b"F"
        assert z.getinfo("REPEAT.TXT").compress_type == zipfile.ZIP_DEFLATED
        assert z.getinfo("RANDOM.BIN").compress_type == zipfile.ZIP_STORED
    with zipfile.ZipFile(d / "folders.zip") as z:
        assert z.testzip() is None
        assert z.getinfo("وثائق عربية/").is_dir()
        assert z.getinfo("وثائق عربية/مجلد فارغ/").is_dir()
        assert z.read("وثائق عربية/اسم ملف طويل.txt") == b"Arabic name, actual bytes"
        assert z.read("IMPLICIT/Sub/Long name with spaces.txt") == b"nested"
        assert all(info.flag_bits & 0x800 for info in z.infolist())
    print("Independent Python zipfile interoperability + CRC + nested UTF-8/empty folders: PASS")
