# Native MP3 audio preview
The Music app now lists WAV and MP3 files at the FLOWDATA root (first 16);
choose one and **Play**. Terminal: `play SONG.MP3`. The Rust kernel's own HD
Audio driver now decodes MPEG Layer III to stereo PCM16 and feeds its DMA
ring. It is not a Windows player or a conversion command.

**Supported in this preview:** contiguous ordinary CBR/VBR MPEG Layer III
streams, mono/stereo, 8/11.025/16/22.05/32/44.1/48 kHz subject to the actual DAC,
up to 8 MiB compressed data and 15 minutes. A smaller 256 KiB fallback is used
if the optional large RAM allocation fails. WAV remains on the previous PCM16
path. ID3v2 at the front and ID3v1 at the end are skipped. Corrupt headers,
truncation, unsupported layers/free-format/midstream rate or channel changes
and decoder errors are reported explicitly. 12 and 24 kHz need a future
resampler or HDA capability solution. No gapless trim, seek, Stop, folders,
background playback, or hardware support claim yet; the desktop task
still waits during playback as it did for WAV.

The pinned dependency is `nanomp3-core 0.2.0` (MIT OR Apache-2.0, pure Rust,
no allocator, no std; explicit SIMD and Layer I/II disabled).

**Regression test**: `bash scripts/test-mp3.sh` builds the exact
`kernel/src/mp3.rs` for the host and generates synthetic tones with FFmpeg to
check CBR stereo, mono, a 21 s file larger than the old file cache, and 32 kHz
VBR; repeated reset, split/fused output, zero tail, short file rejection,
500 random bit-flip mutations, and PCM correlation against an independent
FFmpeg reference. VBR Xing encoder delay/padding is not removed by Flow,
so the VBR frame count is not claimed gapless.

Guest QEMU: terminal `play stereo.mp3` completed 120,960 logical frames at 44.1 kHz after correcting the HDA base-frequency bit; WAV still played 36,000 frames at 48 kHz. Captured audio had correct pitch but a duplicated duration in slow TCG, so accurate end-to-end playback duration remains unverified; use as an experimental development preview only.
