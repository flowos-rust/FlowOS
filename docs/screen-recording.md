# Native Flow screen recorder (bounded preview)

A real capture path in the kernel desktop, not the Cap Windows application.
Open Terminal while the desktop is unlocked:

- `record` or `record start`: start capturing the composited screen,
  including the cursor and the red REC indicator. No network or external
  process is used.
- `record long`: longer silent desktop recording, same dimensions and rate.
- `record stop`: save the frames already collected, if any.
- `record cancel`: discard the unsaved frames and wipe the capture buffer.
- `record status`: report active/idle and frame count.

320×200, aspect-preserving, nearest-neighbor frames are sampled
from actually presented native canvas frames, nominally two frames per
second (100 Hz kernel PIT, 50 ticks between samples). `record long` uses the
same resolution and speed with a limit of **40 frames / 20 seconds**,
instead of the quick mode's ten / five seconds. A slow renderer may sample
fewer frames; it never invents unseen frames. Capture ends at the selected
frame count, or after 1,000 PIT ticks (quick) / 4,000 ticks (long).
Playback is always **silent**. The live REC badge shows captured frames
against the selected limit. The indicator stays above
the native windows and Video fullscreen. Locking, switching to account
settings, or an exclusive foreign program owning scanout discards the
entire unsaved recording rather than capturing hidden/stale pixels.

Output is uncompressed bottom-up BGR24 AVI with a real RIFF header,
`movi` frame chunks and an `idx1` index. The maximum possible file is
7,681,192 bytes in long mode (quick remains 1,920,472 bytes). The recording-only, fixed-name storage door accepts this
bounded larger file; the generic whole-file 2 MiB limit remains unchanged.
It selects the first free name `REC00001.AVI`–`REC00999.AVI` at FLOWDATA's
root; the create-only FAT writer independently refuses a collision.
No other path is accepted. Fresh clusters receive bytes before the
directory entry is published, and success requires a disk flush. The
bounded RAM buffer is cleared after success, failure, or cancellation;
nothing is written during capture. A disk failure during publication is
not an atomic transaction: no success is claimed without a flush. It never
runs automatically or captures in the background after locking.

Open the saved file from Files or by `video REC00001.AVI` (substitute
the actual filename). Flow Video accepts **bottom-up 24-bit BI_RGB DIB
AVI** as well as its earlier Motion JPEG/AVC paths; it validates dimensions,
planes, bit depth, format header, frame ranges and exact padded frame sizes,
then decodes BGR to the existing RGB display buffer. Top-down/paletted or
other raw formats remain unsupported.

Host validation:

```sh
python3 tests/screen_record_host.py
```

This compiles the exact source encoder/parser, exercises invalid bounds,
orientation/color conversion, partial/full AVI headers, 300 mutated inputs,
and uses FFmpeg/FFprobe to independently decode the full valid 40-frame,
20-second fixture. Both frame-count limits also round-trip through the
native parser.

Actual guest validation (use only synthetic disposable regular images):

```sh
python3 tests/screen_record_qemu.py --qemu /path/to/qemu-system-x86_64 \
  --firmware /path/to/qemu/share --code /path/to/OVMF_CODE.fd \
  --vars /path/to/OVMF_VARS.fd --trial /path/to/synthetic.img --out rec-test
```

This creates a disposable image copy, seeds a marker at the first output
name, drives native Terminal/desktop input, opens the exact saved file in
Flow Video, verifies normal end, tests cancel/no overwrite, extracts the
AVI, and independently decodes the actual changing captured frames.
The default test exercises long mode and requires more than 10 seconds
of saved playback and an AVI larger than 2 MiB; pass `--quick` for the
previous five-second mode.

Not yet a full screen recording application: no high
resolution, recordings beyond the bounded 20-second mode, streamed
capture, audio, editing, encoding/compression, real hardware testing,
or verified compatibility with Cap. The capability remains a bounded source-built preview.
