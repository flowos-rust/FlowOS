# Native multi-page PDF text and scanned JPEG preview

This is Flow's original bounded, read-only preview in Files, **not PdfCraft** and not a full PDF renderer.

Select a PDF, press Space or click Preview (or double-click): for a supported PDF at most 2 MiB, Files follows the classic xref table and validates the catalog's ordered page tree, then reads the selected page's content stream(s) and displays ASCII string operands of text operators in stream order. Prev/Next buttons and Left/Right keys navigate pages; Up/Down and PageUp/PageDown scroll within a page. The page counter is calculated from real leaf pages and checked against every /Count, not guessed or blindly trusted. The original read-only file is held as a bounded snapshot until closed. For a strict image-only page, it instead renders the whole single JPEG XObject. Fit page or Fit width (F), vertical scrolling and page navigation work for these pages. General vector layout and glyph-to-text mapping are not supported. It never runs JavaScript, opens links, edits, exports or writes the input. An unsupported or malformed structure is refused.

Supported: classic xref tables with up to eight incremental revisions (newest live/free entries win; all revision xref offsets and EOF verified) with at most 1024 object slots, ordinary page tree up to 16 levels and 256 pages with duplicate/cycle and parent-link checks, at most 16 content streams per page with a total decoded budget of 64 KiB (including stream separators), direct or indirect stream lengths, unfiltered bytes, a single zlib /FlateDecode layer (header, exact raw DEFLATE stream and Adler-32 verified), ASCII85Decode or ASCIIHexDecode alone or followed by FlateDecode. Filter names may be a single name or a supported ordered array; only absent/null DecodeParms are supported. The intermediate ASCII-decoded compressed bytes and final decoded bytes must fit the same fixed 64 KiB scratch budget for a two-layer filter. PDF name escapes (#hh) are validated and compared using decoded spellings, including security-critical trailer names. An indirect /Contents array is accepted. Supports PDF literal and hex strings in Tj/TJ/'/" inside BT/ET. Output is limited to the 4 KiB preview (including heading). The input and decoded data buffers are fixed size. All streams of a page are joined before lexing so a text operation can span adjacent streams. A blank, unsupported or damaged content stream is reported on that page; the verified page count remains usable and the user can move to other pages. An invalid page tree is refused whole. Existing PDF files remain unchanged.

Not supported: cross-reference streams, object streams or hybrid xref revisions, encrypted or password-protected files, arbitrary page graphics, other XObjects and image arrangements, font maps, non-ASCII text glyph extraction, PDF editing or complete rendering. It refuses inline-image content rather than lexing arbitrary binary data as operators. It is a development milestone, not a full compatibility claim.

Host checks use the actual native preview module and Flow's raw DEFLATE decoder:

```sh
python3 tests/pdf_preview_host.py
cargo check --manifest-path kernel/Cargo.toml
```

The real PdfCraft is a separate upstream open source Rust project:
https://github.com/storytold/pdfcraft
Its recommended desktop build uses eframe/egui over wgpu and a substantial std-based application/engine workspace, as documented at https://github.com/storytold/pdfcraft/blob/main/docs/architecture.md. A native multi-page text preview cannot substitute for PdfCraft's rich editing and rendering. Flow will need a tested OS/runtime/graphics compatibility path or a separately engineered port; the upstream app was not run in Flow.

Previous first-page version guest QEMU verification: Files Preview of a valid independently generated 650-byte PDF with FlateDecode displayed the two expected text lines. A matching PDF with a corrupted stream checksum was explicitly refused; the guest remained responsive. The multi-page change has host tests for nested/out-of-physical-order page trees, exact page counts, page-local content refusal, duplicate/cyclic/damaged trees, page limits and cross-stream text objects, and a UEFI cargo check. The later navigation version was guest-tested with a synthetic three-page PDF (first/next/last/previous, exact page counters and content). The filter/name compatibility expansion has host regression tests and independently generated compressed two-page ReportLab PDF coverage; the latter also passed independent ReportLab guest navigation, visible OCR text and page counters.


## Image-only PDF page metadata

The native parser has a separate `page_jpeg` API. It recognizes only a checked full-page baseline JPEG XObject (RGB/Gray 8-bit, exact one `q cm /Name Do Q` command, origin MediaBox, no additional drawing or custom crop, rotation, mask, Decode, annotations or transparency). It returns the page count and the original bounded JPEG byte slice, with width/height verified against the baseline SOF0 header. Limits: 512 KiB per JPEG stream, at most 4096 per dimension and 4,000,000 source pixels, no extra document-sized heap buffers. The actual decoder must still validate the image and dimensions before drawing. The desktop uses a separate bounded document JPEG decoder (source up to 2048×2600, fitted RGB up to 1024×1024, scratch ≤208896 bytes) and checks declared/source dimensions before drawing. Browser/photo/MJPEG source limits remain unchanged. Actual QEMU test renders two independent 1654×2339 JPEG pages, OCR-verified markers and page counters, page/width fit, both page boundaries, and unchanged original trial.

The parser host suite includes PNG-independent Pillow JPEG fixtures, exact byte-range checks, page order, and malformed/revision rejection tests. With an optional explicitly authorized local file (`FLOW_PDF_IMAGE_REFERENCE=/path/to/your.pdf`), the suite compares image byte slices against pypdf without publishing, copying or printing PDF contents. The six-page locally supplied reference passed all six image-slice comparisons and all six pages rendered and navigated forward/backward in the native guest viewer with both boundaries checked (local only); the reference itself is never bundled. This does not claim that the full PdfCraft application or an unrestricted PDF renderer is functional.

## Filled and stroked vector pages (bounded native renderer)

A separate native path renders a whole supported vector-only page into a
768-pixel bounding box. It honors PDF page origin/size, affine `cm` matrices,
`q`/`Q` save/restore, DeviceGray/RGB fill colors, `m l h re` straight-edge
subpaths, `c` cubic Bézier curves and their PDF `v`/`y` control-point
shorthands, `f/F` nonzero and `f*` even-odd winding, implicit closure, and
`n` path reset. The real PDF operator program is parsed and scan-converted
at pixel centers, clipped at the page boundaries. Fit page/width, scrolling
and the existing multi-page navigation apply. All drawing is read-only.

This is not a general renderer: unsupported stroke styles and transforms,
text drawing, images, clipping operators, custom color spaces, annotation, transparency,
rotation/crop (except no-ops), and unknown operators reject the entire vector
result. The existing explicitly labelled text preview remains the fallback.
The empty initial text object emitted by ReportLab (font/leading setup only)
is supported; no text is rasterized. No preview is labelled a vector page
unless every content operation was handled successfully. Limits: 16 saved
graphics states, 512 path edges (including curve subdivisions and implicit
fill closures), 128 path paints,
16,384 tokens, 16,384 curve subdivision visits, four million edge/scanline
checks and eight million pixel writes per page. For cubic curves, adaptive
integer de Casteljau subdivision in transformed fitted coordinates bounds the
error of the control polygon relative to a linear interpolation, including
loops and collinear backtracking. The 1/8-pixel flatness plus bounded integer
midpoint rounding stays below 1/4 fitted pixel per coordinate axis. Recursion depth is limited to
12; exceeding any work/depth/edge budget refuses the entire vector result,
rather than silently drawing an incomplete path.

The solid-stroke subset additionally honors DeviceGray/RGB stroke colors
(`G/RG`), positive line width (`w`), butt/round/projecting square caps (`J`),
miter/round/bevel joins (`j`), miter limit (`M`, 1–100), open/closed stroke
(`S/s`) and combined fill-and-stroke (`B/B*/b/b*`). Stroke colors and all
line parameters participate in the graphics state save/restore.
Subpath boundaries and explicit closes are recorded separately from the
implicit close used for fills: open paths do not acquire a spurious final
edge when stroked. The renderer strokes the flattened centerline by painting
bounded offset quadrilaterals, joins and caps in opaque device colors.
It uses non-antialiased pixel-center coverage; cubic stroke boundaries
are approximated by the bounded flattened polyline. Miter intersections
are checked and become bevel joins beyond the PDF miter limit.
Only similarity transforms (uniform scale, rotation/reflection, translation)
are accepted for strokes. Integer-rounded fitted horizontal/vertical
stroke radii must differ by at most half a fitted pixel; the fitted radius
must be between one subpixel (1/256 pixel) and 512 pixels. The same
edge/scanline and pixel-write budgets include stroke work and overlapping
polygons. Hairlines, dash arrays, nonuniform/sheared stroke transforms,
round dots from isolated zero-length segments, continuing a closed subpath
without a new move, graphics-state changes inside path construction,
and other unsupported content explicitly refuse the vector result.
Text, clipping, images, transparency and arbitrary PDF rendering remain
outside the supported subset; this is not PdfCraft.

Tests: `python3 tests/pdf_vector_host.py` constructs two actual compressed
ReportLab pages, compares raster pixels against independent Poppler
(orientation, winding hole, affine-transformed polygon, rectangle and gray
fill), and two genuine ReportLab cubic curve pages (circles, curved even-odd
hole, and a transformed curved shape). It also compares shorthand `v`/`y`
and a coincident-endpoint loop to Poppler, exercises malformed and over-budget
content, and mutates 250 curve documents.
The existing `tests/pdf_preview_qemu.py` additionally accepts `--vector` for
native Files navigation over the same independent fixture; it checks rendered
colored areas, the white hole and visible page counter, both navigation
boundaries, and unchanged disk hashes. The new `--curves` mode uses the
independent cubic fixture with extra screenshot assertions for a genuinely
curved outer boundary (white rectangle corner, colored circle center and
ring rim, white hole).

The `--strokes` QEMU mode uses independent compressed ReportLab pages with
three cap styles, three join styles, separate open subpaths, a stroked cubic
ellipse and transformed combined fill/stroke. It checks actual colored
pixels, open-path white gaps, round and square cap differences, an unfilled
ellipse interior, distinct fill/stroke colors and visible page navigation.
The host suite independently compares both stroke pages and a separate
mixed/low-miter/close/even-odd stroke fixture to Poppler, verifies miter
fallback and rejection/work limits, and tests 250 stroke structural
mutations plus 125 varied valid-container geometry programs (in addition to
250 prior curve structural mutations).
