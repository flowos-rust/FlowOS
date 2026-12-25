#!/usr/bin/env bash
# Run the exact no_std kernel MP3 decoder on generated test signals.
# Needs Rust 1.89+ and FFmpeg with libmp3lame. No music or external media.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf -- "$TMP"' EXIT
TARGET="$(rustc -vV | sed -n 's/^host: //p')"
FF="${FFMPEG:-ffmpeg}"
"$FF" -v error -f lavfi -i "sine=frequency=523:sample_rate=44100:duration=2.7" -f lavfi -i "sine=frequency=811:sample_rate=44100:duration=2.7" -filter_complex '[0:a][1:a]amerge=inputs=2[a]' -map '[a]' -c:a libmp3lame -b:a 128k -write_xing 0 "$TMP/stereo.mp3"
"$FF" -v error -f lavfi -i "sine=frequency=330:sample_rate=22050:duration=1.1" -c:a libmp3lame -b:a 48k -write_xing 0 "$TMP/mono.mp3"
"$FF" -v error -f lavfi -i "sine=frequency=650:sample_rate=48000:duration=21" -ac 2 -c:a libmp3lame -b:a 160k -write_xing 0 "$TMP/long.mp3"
"$FF" -v error -f lavfi -i "sine=frequency=430:sample_rate=32000:duration=1.2" -ac 2 -c:a libmp3lame -q:a 3 "$TMP/vbr.mp3"
cargo build --release --locked --manifest-path "$ROOT/tools/mp3-regression/Cargo.toml" --target "$TARGET" --target-dir "$TMP/target"
for f in "$TMP/"*.mp3; do
  "$TMP/target/$TARGET/release/flow-mp3-regression" "$f" "$f.pcm"
  "$FF" -v error -i "$f" -f s16le -acodec pcm_s16le -ac 2 "$f.ffmpeg.pcm"
done
"$TMP/target/$TARGET/release/mutate" "$TMP/stereo.mp3"
python3 - "$TMP" <<'PY'
import array, pathlib, math, sys
for p in pathlib.Path(sys.argv[1]).glob('*.mp3'):
    a=array.array('h'); a.frombytes(open(str(p)+'.pcm','rb').read())
    b=array.array('h'); b.frombytes(open(str(p)+'.ffmpeg.pcm','rb').read())
    if sys.byteorder != 'little': a.byteswap(); b.byteswap()
    if p.name=='vbr.mp3':
        print(p.name, 'Xing metadata/encoder padding retained, gapless not claimed')
        continue
    assert len(a)==len(b), 'reference frame count mismatch'
    xx=sum(v*v for v in a); yy=sum(v*v for v in b); xy=sum(u*v for u,v in zip(a,b))
    corr=xy/math.sqrt(xx*yy)
    print(p.name, 'PCM correlation vs FFmpeg:',corr)
    assert corr>0.9999
PY
