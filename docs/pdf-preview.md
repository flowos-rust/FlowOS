# Native first-page PDF text preview

This is Flow's original bounded, read-only preview in Files, **not PdfCraft** and not a full PDF renderer.

Select a PDF, press Space or click Preview (or double-click): for a supported PDF at most 256 KiB, Files follows the classic xref table and catalog's first page, reads its content stream(s), and displays ASCII string operands of the text operators in stream order. It does not show layout or guarantee glyph-to-text mapping. It never runs JavaScript, opens links, edits, exports or writes the input. An unsupported or malformed structure is refused.

Supported: classic single-revision xref tables with at most 1024 object slots, ordinary first-page tree up to 16 levels, at most 16 content streams with a total decoded budget of 64 KiB, direct or indirect stream lengths, unfiltered bytes or a single zlib /FlateDecode layer (header, exact raw DEFLATE stream and Adler-32 verified), PDF literal and hex strings in Tj/TJ/'/" inside BT/ET. Output is limited to the 4 KiB preview (including heading). The input and decoded data buffers are fixed size. Existing PDF files remain unchanged.

Not supported: cross-reference streams, object-stream or incremental revisions, encrypted or password-protected files, scanned pages/images, font maps, non-ASCII glyphs, XObjects, PDF editing or complete rendering. It refuses inline-image content rather than lexing arbitrary binary data as operators. It is a development milestone, not a full compatibility claim.

Host checks use the actual native preview module and Flow's raw DEFLATE decoder:

```sh
python3 tests/pdf_preview_host.py
cargo check --manifest-path kernel/Cargo.toml
```

The real PdfCraft is a separate upstream open source Rust project:
https://github.com/storytold/pdfcraft
Its recommended desktop build uses eframe/egui over wgpu and a substantial std-based application/engine workspace, as documented at https://github.com/storytold/pdfcraft/blob/main/docs/architecture.md. A native first-page text preview cannot substitute for PdfCraft's rich editing and rendering. Flow will need a tested OS/runtime/graphics compatibility path or a separately engineered port; the upstream app was not run in Flow.

Guest QEMU verification: Files Preview of a valid independently generated 650-byte PDF with FlateDecode displayed the two expected text lines. A matching PDF with a corrupted stream checksum was explicitly refused; the guest remained responsive.
