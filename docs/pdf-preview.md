# Native multi-page PDF text preview

This is Flow's original bounded, read-only preview in Files, **not PdfCraft** and not a full PDF renderer.

Select a PDF, press Space or click Preview (or double-click): for a supported PDF at most 256 KiB, Files follows the classic xref table and validates the catalog's ordered page tree, then reads the selected page's content stream(s) and displays ASCII string operands of text operators in stream order. Prev/Next buttons and Left/Right keys navigate pages; Up/Down and PageUp/PageDown scroll within a page. The page counter is calculated from real leaf pages and checked against every /Count, not guessed or blindly trusted. The original read-only file is held as a bounded snapshot until closed. It does not show layout or guarantee glyph-to-text mapping. It never runs JavaScript, opens links, edits, exports or writes the input. An unsupported or malformed structure is refused.

Supported: classic single-revision xref tables with at most 1024 object slots, ordinary page tree up to 16 levels and 256 pages with duplicate/cycle and parent-link checks, at most 16 content streams per page with a total decoded budget of 64 KiB (including stream separators), direct or indirect stream lengths, unfiltered bytes, a single zlib /FlateDecode layer (header, exact raw DEFLATE stream and Adler-32 verified), ASCII85Decode or ASCIIHexDecode alone or followed by FlateDecode. Filter names may be a single name or a supported ordered array; only absent/null DecodeParms are supported. The intermediate ASCII-decoded compressed bytes and final decoded bytes must fit the same fixed 64 KiB scratch budget for a two-layer filter. PDF name escapes (#hh) are validated and compared using decoded spellings, including security-critical trailer names. An indirect /Contents array is accepted. Supports PDF literal and hex strings in Tj/TJ/'/" inside BT/ET. Output is limited to the 4 KiB preview (including heading). The input and decoded data buffers are fixed size. All streams of a page are joined before lexing so a text operation can span adjacent streams. A blank, unsupported or damaged content stream is reported on that page; the verified page count remains usable and the user can move to other pages. An invalid page tree is refused whole. Existing PDF files remain unchanged.

Not supported: cross-reference streams, object-stream or incremental revisions, encrypted or password-protected files, scanned pages/images, font maps, non-ASCII glyphs, XObjects, PDF editing or complete rendering. It refuses inline-image content rather than lexing arbitrary binary data as operators. It is a development milestone, not a full compatibility claim.

Host checks use the actual native preview module and Flow's raw DEFLATE decoder:

```sh
python3 tests/pdf_preview_host.py
cargo check --manifest-path kernel/Cargo.toml
```

The real PdfCraft is a separate upstream open source Rust project:
https://github.com/storytold/pdfcraft
Its recommended desktop build uses eframe/egui over wgpu and a substantial std-based application/engine workspace, as documented at https://github.com/storytold/pdfcraft/blob/main/docs/architecture.md. A native multi-page text preview cannot substitute for PdfCraft's rich editing and rendering. Flow will need a tested OS/runtime/graphics compatibility path or a separately engineered port; the upstream app was not run in Flow.

Previous first-page version guest QEMU verification: Files Preview of a valid independently generated 650-byte PDF with FlateDecode displayed the two expected text lines. A matching PDF with a corrupted stream checksum was explicitly refused; the guest remained responsive. The multi-page change has host tests for nested/out-of-physical-order page trees, exact page counts, page-local content refusal, duplicate/cyclic/damaged trees, page limits and cross-stream text objects, and a UEFI cargo check. The later navigation version was guest-tested with a synthetic three-page PDF (first/next/last/previous, exact page counters and content). The filter/name compatibility expansion has host regression tests and independently generated compressed two-page ReportLab PDF coverage; the new compatibility expansion itself is not yet guest-tested.
