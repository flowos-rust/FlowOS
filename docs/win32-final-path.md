# Win32 final-path subset

`GetFinalPathNameByHandleW` is imported by official RustyFiles 1.2.2 and
1.3.4. Flow now resolves a live caller-owned file handle using the actual
FAT directory entries. On C: it returns normalized file/folder component
names (including long names when opened through an 8.3 alias) with a
`\\?\C:\` prefix. FILE_NAME_OPENED retains the opened spelling.
VOLUME_NAME_NONE omits the drive prefix and starts with a separator.
Counts are UTF-16 units (excluding the NUL on success and including it in
the required-size return). An undersized buffer is not partially written;
bad user memory, stale handles, unknown flags and unsupported namespace
requests fail. The returned verbatim DOS path may be reopened by
CreateFileA/W through the same existing drive/path and storage guards.

This is **not** full Windows path/handle compatibility: handles remain
path-backed, so a moved/deleted file is refused; directory handles,
normalized NTFS hard-link identities, NT/GUID device paths, UNC paths,
names outside the existing FAT display-name/path bounds, and general
Win32 file semantics beyond Flow's existing subset are not implemented
here. D: opened names are supported by the same handle path representation,
but not covered by the FAT guest fixtures.

Build and run the source-only guest fixtures via the existing QEMU harness:

```sh
cargo build --locked --release --manifest-path kernel/Cargo.toml
python3 tests/pe_final_path_qemu.py --code /path/to/OVMF_CODE_4M.fd \
  --vars /path/to/OVMF_VARS_4M.fd --out /path/to/ascii-test
python3 tests/pe_final_path_qemu.py --unicode --code /path/to/OVMF_CODE_4M.fd \
  --vars /path/to/OVMF_VARS_4M.fd --out /path/to/unicode-test
```

The first fixture checks buffer sizes, case-preserved FAT and opened names,
volume-less output, the unsupported flags, guard-page/read-only writes,
reopening the returned path and stale handles. The second creates a
synthetic nested Arabic long filename, opens it through the actual FAT
short alias, and tests the normalized and opened UTF-16 results. Both
boot disposable guest volumes with no host disks or network.

The checksum-pinned official ZIPs can be audited using
`tests/rustyfiles_compat.py`. With preview base 882b2ed and this API,
1.2.2 unresolved static name entries decrease from 588 to 587 of 774
(52 descriptors still exceed the loader limit of 32). For 1.3.4 the
count decreases from 359 to 358 of 517, with 9 descriptors. These counts
are static import names, not a successful launch or app compatibility claim.
