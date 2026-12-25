# Flow AVC Preview

This early H.264 player runs as a separate ring-3 program on Flow OS. Its
pinned z264 software decoder never runs inside the kernel. The app opens
videos read-only and does not make network requests. It does not replace
the built-in Motion JPEG player.

On Linux with the repository's Rust toolchain, from the repository root:

```sh
rustup target add x86_64-pc-windows-msvc
CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld \
  cargo build --locked --release --target x86_64-pc-windows-msvc \
  --manifest-path apps/flow-avc-preview/Cargo.toml
cargo build --locked --release --target x86_64-unknown-uefi \
  --manifest-path kernel/Cargo.toml
```

Copy `apps/flow-avc-preview/target/x86_64-pc-windows-msvc/release/flowavc.exe`
and a supported clip to the `FLOWDATA` root. For a reproducible installer trial,

```sh
python3 scripts/stage-flowavc.py input-trial.img flowavc.exe output-trial.img \
  --trial-sha256 EXPECTED_TRIAL_SHA --player-sha256 EXPECTED_PLAYER_SHA
```

The script creates
a separate verified image, refusing duplicate player names and preserving the
original trial and all bytes outside FLOWDATA. In the Flow Terminal, enter
`run flowavc.exe clip.mp4`. Space pauses or resumes while the window is
focused. Use the red window control to close it.

Supported here: silent, progressive 8-bit 4:2:0 Baseline H.264 in `avc1`
MP4, constant frame rate, single-slice pictures and one SPS/PPS, beginning
with an IDR picture. This preview refuses edit lists and composition
reordering. Limits: 640x480, 30 fps, 16 MiB per file, 1 MiB per sample, and
3,600 samples. No audio, streaming, seeking, Main/High profile, or hardware
acceleration. The largest accepted limits are not performance promises.

The reproducible QEMU test makes its own five-second clip and disposable
disk. It checks a broken AVC record, real window paint, end of playback, and
normal process exit. Use matching OVMF code and variables files:

```sh
python3 -B tests/avc_preview_qemu.py \
  --code /usr/share/OVMF/OVMF_CODE_4M.fd \
  --vars /usr/share/OVMF/OVMF_VARS_4M.fd \
  --out /tmp/flow-avc-result
```

The test saves the guest serial log and screenshots. The tested clip was
160x120 at 10 fps; its last displayed frame is numbered 49. This does not
establish broad H.264 conformance or physical hardware performance.
