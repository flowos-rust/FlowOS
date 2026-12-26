#!/usr/bin/env python3
"""Exercise Flow's real no_std ustar and gzip code with independent fixtures.

No kernel mock replaces parsing or decompression. Python's standard tarfile
and gzip writers produce fixtures; extracted bytes are checked by a detached
Rust binary including production archive.rs and browser's original decoder.
"""
from pathlib import Path
import gzip
import io
import random
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]

RUST = r'''
#[path = "browser_decoder.rs"]
mod browser;
#[path = "ARCHIVE_SOURCE"]
mod archive;
use archive::*;

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let mut expanded = vec![0; MAX_TAR_IMAGE];
    let mut output = vec![0; MAX_ENTRY];
    let mut entries = [NO_ENTRY; MAX_ENTRIES];
    let mut steps = [NO_STEP; MAX_PLAN];
    for name in ["one.tar", "one.tgz", "one.tar.gz"] {
        let input = std::fs::read(dir.join(name)).unwrap();
        let data = match Kind::from_name(name.as_bytes()) {
            Some(Kind::Tar) => &input[..],
            Some(Kind::TarGzip) => {
                let n = browser::decode_gzip(&input, &mut expanded).unwrap();
                &expanded[..n]
            }
            _ => panic!("format mismatch"),
        };
        let count = parse_tar(data, &mut entries).unwrap();
        assert_eq!(count, 5);
        let planned = plan(&entries[..count], &mut steps).unwrap();
        assert_eq!(planned, 6);
        let name_prefix = "nested/اسم ملف طويل.txt".as_bytes();
        assert_eq!(&entries[0].name[..entries[0].name_len], name_prefix);
        assert_eq!(extract(data, &entries[0], &mut output), Ok(7));
        assert_eq!(&output[..7], b"outside");
        assert_eq!(&entries[1].name[..entries[1].name_len], b"nested/");
        assert!(entries[1].directory && entries[2].directory);
        assert_eq!(&entries[2].name[..entries[2].name_len], b"nested/empty/");
        assert_eq!(extract(data, &entries[3], &mut output), Ok(0));
        let n = extract(data, &entries[4], &mut output).unwrap();
        assert_eq!(output[..n], b"prefix field data"[..]);
        assert!(entries[4].name_len > 100);
        std::fs::write(dir.join(format!("{name}.extracted")), &output[..n]).unwrap();
        let mut changed = data.to_vec(); changed[entries[0].at] ^= 1;
        assert!(extract(&changed, &entries[0], &mut output).is_err());
        // Raw TAR does not authenticate data; reparsing the changed
        // file is expected to succeed, not imply an embedded data CRC.
        assert!(parse_tar(&changed, &mut entries).is_ok());
    }
    assert_eq!(Kind::from_name(b"File.TAR.Gz"), Some(Kind::TarGzip));
    assert_eq!(Kind::from_name(b"File.TGZ"), Some(Kind::TarGzip));
    assert_eq!(Kind::from_name(b"File.gz"), None);
    assert_eq!(Kind::from_name(b"File.rar"), None);
    let large = std::fs::read(dir.join("large.tgz")).unwrap();
    assert!(large.len() <= MAX_ARCHIVE);
    let n = browser::decode_gzip(&large, &mut expanded).unwrap();
    assert_eq!(parse_tar(&expanded[..n], &mut entries).unwrap(), 1);
    assert_eq!(extract(&expanded[..n], &entries[0], &mut output), Ok(MAX_ENTRY));
    assert!(output.iter().all(|&b| b == b'F'));
    let n = parse_tar(&std::fs::read(dir.join("wide.tar")).unwrap(), &mut entries).unwrap();
    assert!(plan(&entries[..n], &mut steps).is_err());
    let mut malformed = 0;
    let mut mutated = 0;
    for item in std::fs::read_dir(&dir).unwrap() {
        let path = item.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        if name.starts_with("bad-tar-") {
            let data = std::fs::read(&path).unwrap();
            assert!(parse_tar(&data, &mut entries).is_err(), "accepted {:?}", path);
            malformed += 1;
        }
        if name.starts_with("bad-gzip-") {
            let data = std::fs::read(&path).unwrap();
            let r = browser::decode_gzip(&data, &mut expanded)
                .and_then(|n| parse_tar(&expanded[..n], &mut entries));
            assert!(r.is_err(), "accepted {:?}", path);
            malformed += 1;
        }
        if name.starts_with("mutation-") {
            let data = std::fs::read(&path).unwrap();
            if let Ok(n) = parse_tar(&data, &mut entries) {
                // If a mutation affected file data only, TAR cannot detect
                // it. Every accepted entry must remain safe to extract.
                for e in &entries[..n] {
                    assert!(extract(&data, e, &mut output).is_ok());
                }
            }
            mutated += 1;
        }
    }
    println!("Native ustar/TAR.GZ/TGZ: exact names, root and explicit/implicit parents, empty files/folders, prefix field; whole gzip 2 MiB file, bounded tree, {} malformed refusals, {} mutation runs.", malformed, mutated);
}
'''

def make(entries, fmt=tarfile.USTAR_FORMAT):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w", format=fmt) as f:
        for name, data, kind in entries:
            i = tarfile.TarInfo(name)
            i.type = kind
            i.size = len(data)
            i.mtime = 1
            if kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
                i.linkname = "target"
            f.addfile(i, io.BytesIO(data) if data else None)
    return out.getvalue()

def regular(name, data=b"x"):
    return name, data, tarfile.REGTYPE

def directory(name):
    return name, b"", tarfile.DIRTYPE

def checksum(blob, at=0):
    blob[at+148:at+156] = b"        "
    total = sum(blob[at:at+512])
    blob[at+148:at+156] = f"{total:06o}\0 ".encode("ascii")

with tempfile.TemporaryDirectory(prefix="flow-tar-host-") as directory_path:
    d = Path(directory_path)
    browser = (ROOT / "kernel/src/browser.rs").read_text()
    start = browser.index("const GZIP_BAD: &str")
    end = browser.index("// ---- PNG pictures", start)
    (d / "browser_decoder.rs").write_text(browser[start:end])
    archive = str(ROOT / "kernel/src/archive.rs").replace("\\", "\\\\")
    (d / "test.rs").write_text(RUST.replace("ARCHIVE_SOURCE", archive))
    exe = d / ("test.exe" if sys.platform == "win32" else "test")
    subprocess.run(["rustc", "--edition=2021", "-O", "-A", "warnings", str(d / "test.rs"), "-o", str(exe)], check=True)
    long_path = ("a" * 80) + "/" + ("b" * 30) + ".txt"
    raw = make([directory("."), regular("./nested/اسم ملف طويل.txt", b"outside"),
                directory("./nested"), directory("./nested/empty"),
                regular("./empty.txt", b""), regular(long_path, b"prefix field data")])
    (d / "one.tar").write_bytes(raw)
    with gzip.GzipFile(filename="original.tar", fileobj=(g := io.BytesIO()), mode="wb", mtime=0) as f:
        f.write(raw)
    (d / "one.tgz").write_bytes(g.getvalue())
    (d / "one.tar.gz").write_bytes(gzip.compress(raw, mtime=0))
    # A true 2 MiB entry is accepted in a compressed TAR with bounded
    # header/padding overhead. No entire 8 MiB output buffer.
    (d / "large.tgz").write_bytes(gzip.compress(make([regular("LARGE.BIN", b"F" * 2097152)]), mtime=0))
    (d / "wide.tar").write_bytes(make([regular(f"a{i}/b/c/d/e") for i in range(16)]))
    simple = make([regular("safe.txt", b"abc")])
    def bad(name, data):
        (d / ("bad-tar-" + name)).write_bytes(data)
    for name in ["../evil", "a/../evil", "/abs", "C:/x", "a\\b", "a//b", "NUL.txt", "COM².txt", "a\u202e.txt", "a/b/c/d/e/f/g/h/i", "a"*129 + "/x", "././name"]:
        # Ustar prefix accepts long component only if divisible into
        # tar records; long invalid name above uses a separate prefix.
        bad(str(len(list(d.glob("bad-tar-*")))), make([regular(name)]))
    bad("duplicate", make([regular("a.txt"), regular("A.TXT")]))
    bad("parent-conflict", make([regular("Parent"), regular("parent/x")]))
    bad("dir-conflict", make([directory("parent"), regular("Parent")]))
    bad("directory-data", make([("DIR", b"abc", tarfile.DIRTYPE)]))
    for typ in [tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.CHRTYPE, tarfile.BLKTYPE, tarfile.FIFOTYPE, tarfile.GNUTYPE_SPARSE]:
        bad("type-" + typ.hex(), make([("target", b"", typ)]))
    bad("gnu", make([regular("x")], tarfile.GNU_FORMAT))
    bad("pax", make([regular("x" * 120)], tarfile.PAX_FORMAT))
    bad("entry-count", make([regular(f"n{i}") for i in range(17)]))
    bad("entry-size", make([regular("large", b"x" * 2097153)]))
    bad("empty", make([]))
    bad("no-end", simple[:1024])
    bad("one-end-block", simple[:1536])
    bad("trailing-nonzero", simple + b"z" + bytes(511))
    for name, at, byte, update in [
        ("checksum", 0, 65, False), ("magic", 257, 0, True),
        ("base256-size", 124, 128, True), ("octal-size", 125, ord("8"), True),
        ("hidden-name", 20, 65, True), ("garbage-tail", 510, 65, True),
        ("padding", 515, 65, False), ("linkname", 157, 65, True)]:
        m = bytearray(simple); m[at] = byte
        if update: checksum(m)
        bad(name, m)
    oversized = make([regular("a", b"Z"*2097152), regular("b", b"W"*32768)])
    compressed = gzip.compress(raw, mtime=0)
    def badgz(name, content):
        (d / ("bad-gzip-" + name)).write_bytes(content)
    badgz("expanded-cap", gzip.compress(oversized, mtime=0))
    badgz("two-members", compressed + compressed)
    badgz("trailing", compressed + b"x")
    badgz("non-tar", gzip.compress(b"hello", mtime=0))
    badgz("invalid-tar", gzip.compress(simple[:1024], mtime=0))
    m = bytearray(compressed); m[-8] ^= 1; badgz("crc", m)
    m = bytearray(compressed); m[-4] ^= 1; badgz("isize", m)
    badgz("truncated", compressed[:-1])
    rng = random.Random(0x46544F53)
    for i in range(250):
        m = bytearray(simple)
        for _ in range(rng.randint(1, 5)):
            m[rng.randrange(len(m))] = rng.randrange(256)
        (d / f"mutation-{i}").write_bytes(m)
    subprocess.run([str(exe), str(d)], check=True)
    for name in ("one.tar", "one.tgz", "one.tar.gz"):
        with tarfile.open(d / name, "r:*") as t:
            assert t.extractfile(long_path).read() == (d / (name + ".extracted")).read_bytes()
            assert t.extractfile("./nested/اسم ملف طويل.txt").read() == b"outside"
    print("Independent Python tarfile/gzip interoperability: PASS")
