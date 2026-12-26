#!/usr/bin/env python3
"""Generate small, original, deterministic native-app fixtures.

Standard library only. No media downloads, legacy image, third-party assets
or account data. The WAV is a diagnostic tone, not a music recording.
"""
from pathlib import Path
import argparse
import io
import math
import struct
import wave
import zipfile


def bitmap():
    width, height = 320, 200
    rows = []
    for y in range(height-1, -1, -1):  # bottom-up, BGR, 24 bits
        row = bytearray()
        for x in range(width):
            if (x-240)**2+(y-50)**2 <= 24**2:
                r, g, b = 255, 200, 80
            elif y < 103 + 11*math.sin(x/32):
                r, g, b = 14+y//3, 35+y//2, 96+y
            elif y < 147 + 9*math.sin(x/29):
                r, g, b = 15, 115+((x+y)//7)%30, 185
            else:
                r, g, b = 20, 74+((x+y)//8)%35, 147
            row.extend((b,g,r))
        rows.append(row)
    pixels = b"".join(rows)
    return struct.pack("<2sIHHI", b"BM", len(pixels)+54, 0, 0, 54) + struct.pack(
        "<IiiHHIIiiII", 40, width, height, 1, 24, 0, len(pixels), 2835, 2835, 0, 0
    ) + pixels


def tone():
    stream = io.BytesIO()
    rate = 48000
    frames = rate
    samples = bytearray()
    for n in range(frames):
        fade = min(1.0, n/480, (frames-1-n)/480)
        samples.extend(struct.pack("<h", round(11000*fade*math.sin(2*math.pi*997*n/rate))))
    with wave.open(stream, "wb") as output:
        output.setnchannels(1)
        output.setsampwidth(2)
        output.setframerate(rate)
        output.writeframes(samples)
    return stream.getvalue()


ARCHIVE_CONTENTS = {
    "HELLO.TXT": b"Flow OS source-built archive sample.\n",
    "NEST/NOTES.TXT": b"Nested native ZIP fixture.\n"*16,
    "EMPTY/": b"",
}


def archive():
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w") as z:
        for name, data in ARCHIVE_CONTENTS.items():
            entry = zipfile.ZipInfo(name, date_time=(2026,1,1,0,0,0))
            entry.create_system = 3
            entry.external_attr = ((0o40755 if name.endswith("/") else 0o100644) << 16)
            if name.endswith("/"):
                entry.external_attr |= 0x10
            entry.compress_type = zipfile.ZIP_STORED if name.endswith("/") else zipfile.ZIP_DEFLATED
            z.writestr(entry, data)
    return stream.getvalue()


def document():
    # A single bounded vector-page fixture supported by the native viewer.
    content = b"0.1 0.45 0.8 rg 20 20 160 100 re f\n1 0.65 0.16 rg 80 55 80 90 re f\n"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 180] /Contents 4 0 R /Resources << >> >>",
        b"<< /Length " + str(len(content)).encode() + b" >>\nstream\n"+content+b"endstream",
    ]
    data = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for n, obj in enumerate(objects, 1):
        offsets.append(len(data))
        data.extend(str(n).encode()+b" 0 obj\n"+obj+b"\nendobj\n")
    xref = len(data)
    data.extend(b"xref\n0 5\n0000000000 65535 f \n")
    for offset in offsets[1:]:
        data.extend(f"{offset:010d} 00000 n \n".encode())
    data.extend(b"trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n"+str(xref).encode()+b"\n%%EOF\n")
    return bytes(data)


def generate(directory):
    directory = Path(directory)
    samples = {"WAVE.BMP": bitmap(), "TONE.WAV": tone(),
               "SAMPLE.ZIP": archive(), "SAMPLE.PDF": document()}
    paths = []
    for name, content in samples.items():
        path = directory / name
        with path.open("xb") as file:
            file.write(content)
        paths.append(path)
    return paths


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("output", type=Path)
    a = p.parse_args()
    a.output.mkdir(parents=True, exist_ok=False)
    for path in generate(a.output):
        print(path, path.stat().st_size)


if __name__ == "__main__":
    main()
