# Native sample profile without a legacy disk seed

The source snapshot does not include the historical demo executable generation
tools or TLS root-store generator. This optional source-only image profile
provides new small, original sample files generated entirely from the checked-in
standard-library Python code. No external media, downloaded assets or personal
files are required.

```sh
cargo build --release --locked --manifest-path kernel/Cargo.toml
python3 scripts/build-minimal-image.py \
  kernel/target/x86_64-unknown-uefi/release/flow-kernel.efi \
  /path/to/new-native-image.img --native-samples
```

The builder creates fresh GPT/FAT16/FAT32 media, checks the partition bytes,
EFI kernel and each generated sample readback, and refuses existing output.
The extra files are:
- `WAVE.BMP`: original 320×200 24-bit scene.
- `TONE.WAV`: one second, 48 kHz mono, 997 Hz diagnostic tone.
- `SAMPLE.ZIP`: real DEFLATE files, a nested directory and an empty directory.
- `SAMPLE.PDF`: single classic-xref page with filled vector shapes.

The image still excludes all legacy demo PE binaries, the old sample content,
the TLS root store, and third-party programs. Source-built FlowAVC can be
staged separately using the hash-checked script, but this profile does not
automatically stage it or claim full application support.

The new guest test independently generates the same bytes, reads the four
samples from a newly built image, boots the image without networking, opens the
actual native Photos and Files UI and plays the WAV through virtual HDA.
The image is snapshot-protected and its SHA-256 is checked before/after.

```sh
python3 tests/source_samples_qemu.py --code /path/to/OVMF_CODE_4M.fd \
  --vars /path/to/OVMF_VARS_4M.fd --trial /path/to/new-native-image.img \
  --out /path/to/new-evidence-directory
```

This is a source-owned native fixture profile, not the complete recovered trial
and not a physical-device support claim.

The Stage 9 baseline (48e6fe84) guest successfully displayed the generated
BMP scene and PDF colors, verified all three ZIP records and CRCs, captured
0.999 s at 997.22 Hz from the generated 997 Hz WAV, and preserved the source-only
disk SHA-256. No external or legacy content was used.

## Optional source-built native video worker

To include the native Video app's existing optional AVC worker without any
legacy image seed, build it from the checked-in Rust source and stage the
exact binary after creating the minimal image:

```sh
CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld \
  cargo build --locked --release --target x86_64-pc-windows-msvc \
  --manifest-path apps/flow-avc-preview/Cargo.toml
PLAYER=apps/flow-avc-preview/target/x86_64-pc-windows-msvc/release/flowavc.exe
TRIAL=/path/to/new-native-image.img
STAGED=/path/to/new-native-video-image.img
python3 scripts/stage-flowavc.py "$TRIAL" "$PLAYER" "$STAGED" \
  --trial-sha256 "$(sha256sum "$TRIAL" | cut -d' ' -f1)" \
  --player-sha256 "$(sha256sum "$PLAYER" | cut -d' ' -f1)"
```

This creates a new image and reads back the worker bytes; the original
source-built image remains unchanged. The staged profile still has no
legacy demo binaries, TLS root store or downloaded third-party programs.
The source-only sample test continues to verify the four native fixtures.
To exercise the staged worker through native Video itself on a disposable
copy of this exact profile, use:

```sh
python3 tests/avc_preview_qemu.py --native \
  --code /path/to/OVMF_CODE_4M.fd --vars /path/to/OVMF_VARS_4M.fd \
  --profile-trial "$STAGED" \
  --profile-sha256 "$(sha256sum "$STAGED" | cut -d' ' -f1)" \
  --out /path/to/new-evidence-directory
```

This optional test verifies the original kernel/worker readback hashes,
adds only synthetic H.264/AAC test clips to a new copy and checks that the
original profile hash is unchanged. It is not a general media or hardware
compatibility test.

The source profile with staged worker passed the real native Video test:
invalid AVC configuration refused, actual held-frame pause and resumed
playback, playback ended normally, and independent WAV capture contained
4.98 seconds at 996 Hz from the generated 997 Hz tone (DMA resumed at
frame 94464). The source image SHA-256 was unchanged. Its four independent
native sample checks also passed. QEMU only.
