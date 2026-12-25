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

Supported: progressive 8-bit 4:2:0 Baseline H.264 in `avc1` MP4, constant
frame rate, single-slice pictures and one SPS/PPS, beginning with an IDR
picture. The video track can have one identity edit; nonidentity edits and
composition offsets are refused. Limits: 640x480, 30 fps, 16 MiB per file,
1 MiB per video sample, and 3,600 video samples. No streaming, seeking,
Main/High profile, or hardware acceleration. These are file limits, not
performance promises.

The optional sound path takes one AAC-LC `mp4a` track, mono or stereo at
44.1 or 48 kHz, up to 480,000 decoded frames (10 seconds at 48 kHz). It
supports no edit or one simple AAC priming edit (no delayed start), and
trims any sound longer than the picture. The app decodes AAC in ring 3
with pinned `ruaac`; Flow's native PCM API copies only bounded PCM16 into an
optional kernel-owned HD Audio buffer. The finite DMA playback position
sets the picture clock while sound plays. Space pauses both; the red window
control or process exit stops sound. Unsupported/damaged audio or an
unavailable HD Audio device leaves the picture playable and the window
reports that audio is unavailable. No HE-AAC, surround, arbitrary edit lists,
streaming audio or claim of sample-exact synchronization on physical hardware.

The QEMU test generates a five-second clip, a 997 Hz sound and a disposable
disk. It checks a broken AVC record, real window paint, different playing
frames, a held picture and resumed DMA position on Space, a recorded WAV,
end of playback, and normal process exit. Use matching OVMF code and
variables files:

```sh
python3 -B tests/avc_preview_qemu.py \
  --code /usr/share/OVMF/OVMF_CODE_4M.fd \
  --vars /usr/share/OVMF/OVMF_VARS_4M.fd \
  --out /tmp/flow-avc-result
```

The test saves the guest serial log, screenshots and WAV from QEMU's audio
backend. The 160x120, 10 fps test has frames 0 through 49. The WAV check
measures active duration and tone frequency. This does not establish broad
H.264/AAC conformance or physical hardware performance.
