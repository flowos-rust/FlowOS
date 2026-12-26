# xtool compatibility checkpoint

The original Flow report names **xtool**, and the existing PE loader
documentation refers to Swift and Apple tools. The matching upstream project is
[xtool-org/xtool](https://github.com/xtool-org/xtool), a Swift-based alternative
to Xcode for iOS workflows. Its [official installation guide](https://xtool.sh/documentation/xtool/installation-linux/)
describes Linux/macOS and Windows through WSL, not a native PE32+ Windows build.

The upstream release checked here is [1.26.0](https://github.com/xtool-org/xtool/releases/tag/1.26.0).
Its x86-64 AppImage is 57,289,208 bytes with SHA-256
`1db531d39dcc96e18d7365b990f4803b896b20bbb5c2b4c9aac4da860460f26d`
(as reported by the release API and independently calculated). Its bytes begin
with a 64-bit little-endian Linux ELF header, not a PE header. The official
release also supplies a macOS package and an ARM64 Linux AppImage.

Flow's present native surface is a bounded PE32+ loader. A Linux AppImage
requires a Linux userland/ABI (or a genuine port); a full iOS workflow also
requires Swift, the iOS SDK, device access, and authorized Apple signing.
Neither a file extension change nor running xtool on a separate Linux host
would make it work natively on Flow.

To reproduce the offline **incompatibility** test, acquire the pinned upstream
AppImage and run with the built Flow kernel and official OVMF firmware:

```sh
python3 tests/xtool_compat_qemu.py /path/to/xtool-x86_64.AppImage \
    --code /path/to/OVMF_CODE_4M.fd --vars /path/to/OVMF_VARS_4M.fd \
    --out /path/to/new-test-output
```

This copies the known release under a disposable .EXE filename solely to
exercise Flow's entry point, refuses unexpected format or hashes, and uses a
network-disabled virtual guest. The test deliberately does not execute the
AppImage on the host, download any Apple SDK, use any account credentials, or
install anything on a real device. A loader rejection is not successful
compatibility. The original upstream binary is not included in this repository.

At the 5168633 source checkpoint, the guest booted normally and reached the
actual run-command loader. It rejected the exact pinned AppImage with
`not a PE executable (no MZ header)`; no EXE process started. This eliminates
the misleading possibility that the official Linux artifact is a native
Windows-compatible executable. Native xtool remains unsupported.
