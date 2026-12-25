# Native MP3 audio preview
The Music app now lists WAV and MP3 files at the FLOWDATA root (first 16);
choose one and **Play**. Terminal: `play SONG.MP3`. The Rust kernel's own HD
Audio driver now decodes MPEG Layer III to stereo PCM16 and feeds a
finite, non-repeating DMA buffer. It is not a Windows player or a conversion command.

**Supported in this preview:** contiguous ordinary CBR/VBR MPEG Layer III
streams, mono/stereo, 8/11.025/16/22.05/32/44.1/48 kHz subject to the actual DAC,
up to 8 MiB compressed data (256 KiB fallback) and up to 32 MiB decoded
stereo PCM including padding and one second of silence (8 MiB or 256 KiB
PCM fallback). At 44.1 kHz the largest PCM cache holds approximately
3 minutes; a track longer than available memory refuses before playback.
The separate optional caches are allocated at boot only when memory remains
and leave at least 16 MiB unallocated. The current finite-buffer design
avoids repeats observed with a cyclic HDA ring in slow QEMU. WAV remains on the previous PCM16
path. ID3v2 at the front and ID3v1 at the end are skipped. Corrupt headers,
truncation, unsupported layers/free-format/midstream rate or channel changes
and decoder errors are reported before playback. 12 and 24 kHz need a future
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

Guest QEMU: cyclic ring initially duplicated audio in slow TCG. The finite PCM buffer corrected this. At 1280 MiB RAM, the guest acquired 8 MiB compressed and 32 MiB PCM cache, and terminal playback of the generated 2.7 s stereo MP3 completed 120,960 frames at 44.1 kHz. Actual captured active duration was 2.71 s versus 2.74 s including padding; channel tones 524/812 Hz versus source 523/811 Hz, no duplicate. Legacy WAV played 36,000 frames at 48 kHz, tone 660 Hz. The Music list displayed three files. At 768 MiB, the 256 KiB fallback could not hold that fixture; it refused before DMA with zero captured audio and a responsive scheduler. Physical sound and asynchronous streaming of longer tracks remain unverified.
