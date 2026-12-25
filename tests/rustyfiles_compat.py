#!/usr/bin/env python3
"""Read-only audit of an official rustyfiles v1.2.2 x64 portable archive.
Download from upstream release (never execute host EXEs):
https://github.com/gelenmedya/rustyfiles/releases/tag/v1.2.2
Pass the downloaded ZIP. No third-party binary is stored in this repo.
"""
import argparse
import collections
import hashlib
import json
from pathlib import Path
import re
import struct
import zipfile

EXPECTED_ZIP = "712cb569a2acb63660fe49b4ccf4b6dcffb14174b0bc92ea2c56c2ee91f311f7"
EXPECTED_EXE = "f945eabe16e2d3443cc31a87cd46a3a50ea3e982c8358561c6247baa0c07a3d4"
ROOT = Path(__file__).resolve().parent.parent


def read_imports(buf):
    pe = struct.unpack_from("<I", buf, 60)[0]
    assert buf[:2] == b"MZ" and buf[pe:pe+4] == b"PE\0\0"
    machine, sections, _, _, _, opt_size, _ = struct.unpack_from("<HHIIIHH", buf, pe+4)
    opt = pe + 24
    assert machine == 0x8664 and struct.unpack_from("<H", buf, opt)[0] == 0x20b
    section_table = [struct.unpack_from("<8sIIIIIIHHI", buf, opt+opt_size+40*i)
                     for i in range(sections)]

    def offset(rva, size=1):
        for _, _, vaddr, raw_size, ptr, *_ in section_table:
            if vaddr <= rva and rva + size <= vaddr + raw_size:
                point = ptr + rva - vaddr
                assert point + size <= len(buf)
                return point
        raise ValueError(f"unmapped RVA {rva:#x}")

    def string(rva):
        point = offset(rva)
        end = buf.index(0, point, min(point + 256, len(buf)))
        assert offset(rva, end-point+1) == point
        return buf[point:end].decode("ascii")

    imp_rva, imp_len = struct.unpack_from("<II", buf, opt + 112 + 8)
    imported = []
    for rel in range(0, imp_len, 20):
        lookup, _, _, name_rva, iat = struct.unpack_from("<IIIII", buf, offset(imp_rva+rel, 20))
        if (lookup, name_rva, iat) == (0, 0, 0):
            break
        dll = string(name_rva)
        symbols = []
        for i in range(1025):
            thunk = struct.unpack_from("<Q", buf, offset((lookup or iat) + i*8, 8))[0]
            if not thunk:
                break
            symbols.append(f"#{thunk & 0xffff}" if thunk >> 63 else string(thunk+2))
        else:
            raise ValueError("unterminated import table")
        imported.append((dll, symbols))
    else:
        raise ValueError("unterminated import descriptors")
    return {
        "size_bytes": len(buf),
        "image_bytes": struct.unpack_from("<I", buf, opt+56)[0],
        "subsystem": struct.unpack_from("<H", buf, opt+68)[0],
        "section_count": sections,
        "import_descriptors": len(imported),
        "import_names": sum(len(names) for _, names in imported)
    }, imported


def audit(zip_path, repo):
    with zip_path.open("rb") as stream:
        assert hashlib.file_digest(stream, "sha256").hexdigest() == EXPECTED_ZIP, "wrong release digest"
    with zipfile.ZipFile(zip_path) as archive:
        exe = archive.read("current/rustyfiles.exe")
    assert hashlib.sha256(exe).hexdigest() == EXPECTED_EXE
    info, imports = read_imports(exe)
    source = (repo / "kernel/src/pe.rs").read_text()
    static = set((d.lower(), n) for d, n in re.findall(
        r'\(\s*b"([^"]+)",\s*b"([^"]+)",\s*\d+,\s*\d+\s*,?\s*\)', source))
    static.update(("kernel32.dll", n) for n in ("ExitProcess", "ExitThread"))
    for n in ("WaitOnAddress", "WakeByAddressSingle", "WakeByAddressAll"):
        if ("kernel32.dll", n) in static and 'SYNCH_ADDRESS_API_SET' in source:
            static.add(("api-ms-win-core-synch-l1-2-0.dll", n))
    limit = int(re.search(r"MAX_DESCRIPTORS: usize = (\d+)", source)[1])
    unknown = collections.OrderedDict()
    for dll, names in imports:
        unknown.setdefault(dll, []).extend(n for n in names if (dll.lower(), n) not in static)
    return {
        "release_zip_sha256": EXPECTED_ZIP,
        "actual_exe_sha256": EXPECTED_EXE,
        **info,
        "flow_import_descriptor_limit": limit,
        "descriptor_count_exceeds_limit": info["import_descriptors"] > limit,
        "unresolved_in_static_shim_table": sum(map(len, unknown.values())),
        "unresolved_by_dll": {key: val for key, val in unknown.items() if val},
        "caution": "Static table names only, not proof of working Windows behavior. Dynamic exports and loader-dependent behavior require guest tests."
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--repo", type=Path, default=ROOT)
    args = parser.parse_args()
    print(json.dumps(audit(args.archive, args.repo), indent=2))
