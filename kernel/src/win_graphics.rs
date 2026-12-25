// ---- DXGI / Direct2D / DirectWrite / DWM / COM class factories ------------
//
// The next Windows interface surface in front of rustyfiles itself,
// built original from the published ABI shapes only: no Microsoft
// code, DLL, SDK, header or font, and no rustyfiles/GPUI code.
// GUIDs, structure layouts and vtable orders below are the public
// facts a program compiles against; every implementation is ours.
// WIC lives in win_wic.rs and OLE in win_ole.rs, included after
// this file by win32.rs.
//
// What is real here, bounded and stated:
// - DXGI: one factory (also Factory1), one adapter and one output
//   describing the display Flow is actually driving (VirtIO-GPU,
//   Bochs/QXL/SVGA II, or the UEFI GOP framebuffer), its real
//   resolution, one display mode, private data, parent queries and
//   window association.  A D3D11 texture also answers
//   QueryInterface(IID_IDXGISurface) (and GetBuffer with that
//   IID): the surface is bound to that texture (bounded
//   1600x854), seeded from its backing, and Direct2D drawing
//   over it is flushed back into the texture on EndDraw, a
//   writable Unmap, or Present -- a CPU copy through the pool,
//   stated plainly, not GPU rendering.  GetDesc/Map/Unmap are
//   real and it can be shared back as a bitmap.  The factory also creates a real
//   windowed swap chain on the program's own window (one back
//   buffer object for a count of one or two, B8G8R8A8/X8,
//   discard/sequential/flip effects, Present copying the
//   buffer into the window client bitmap, ResizeBuffers
//   remaking it) -- the GPUI-shaped start, with
//   D3D11CreateDevice beside it.  No software adapter, no
//   gamma/ownership takeover, no fullscreen switch: those
//   entries are E_NOTIMPL, never fake success.
// - Direct2D: one factory; HWND, DXGI-surface, WIC-bitmap and
//   compatible render targets (one of each kind at a time);
//   solid-colour and bitmap brushes (clamp/wrap/mirror, nearest/
//   linear) with opacity and transform; clear, lines, rectangles,
//   rounded rectangles and ellipses with stroke width,
//   axis-aligned clip, transform (translation and positive scale;
//   rotation/shear are refused and the old transform kept), DPI,
//   tags, antialias modes, DrawText / DrawTextLayout /
//   DrawGlyphRun through DirectWrite below, and bitmaps (four, up
//   to 512x512, straight alpha inside) from memory, from a WIC
//   source, or shared from the DXGI surface, drawn scaled with
//   transparency and copied between bitmaps/targets/memory.
//   Geometry (rectangle, rounded rectangle, ellipse, group,
//   transformed and path with lines, cubic/quadratic Beziers and
//   arcs), linear/radial gradient brushes, stroke styles, layers
//   with bounds/geometric mask/opacity/opacity brush, and opacity
//   masks are real in win_geometry.rs, bounded and stated there.
//   Meshes, drawing-state blocks and DC targets do not exist and
//   answer E_NOTIMPL by name.
// - DirectWrite: one factory, text formats and text layouts over
//   Flow's own baked font (Latin + shaped Arabic, the same glyphs
//   GDI TextOutW draws), measured with the same advances that are
//   drawn, wrapped and aligned, with metrics, line metrics,
//   minimum width, hit testing, cluster metrics and
//   hit-test-range rectangles; and the real font collection:
//   Flow Sans and Flow Mono with Arabic names, four faces each
//   (regular, real bold, italic shear, bold italic), localized
//   names, font/glyph metrics, glyph indices and glyph runs.
//   Font fallback is internal and honest: a requested family
//   Flow does not carry (Segoe UI, say) falls back to Flow Sans
//   for Arabic and English, and a mono family gets Flow Mono
//   for Latin/digits with Flow Sans Arabic -- the collection
//   still reports the absent family absent, and the
//   IDWriteFontFallback interface itself does not exist yet.
//   No font files, glyph outlines, typography or inline objects.
// - DWM: composition is really on (the desktop compositor draws
//   every window), window attributes are stored per program and
//   the caption/text/border colours, corner preference and
//   blur-behind are composited by desktop.rs; extended-frame
//   bounds and caption-button bounds are the window's real
//   geometry, timing comes from the real present counters and
//   PIT clock, and DwmFlush waits for the next composition tick
//   boundary the kernel can prove.  Thumbnails, iconic bitmaps
//   and present parameters do not exist.
// - COM class factories: CoGetClassObject / CoCreateInstance can
//   really make the Direct2D and DirectWrite factories and the
//   WIC imaging factory, with IClassFactory::CreateInstance and
//   LockServer.  Every other class is REGDB_E_CLASSNOTREG.
//
// The whole COM surface (Direct3D included) is held by one program
// at a time, as directx.rs states: object headers live at the same
// addresses in both programs, so a second program's factory
// creation is refused by name until the first releases its last
// object or ends.  All arithmetic is integer fixed point; the
// kernel never touches the FPU for a program's floats.

const DXGI_ERROR_NOT_FOUND: u64 = 0x887a_0002;
const REGDB_E_CLASSNOTREG: u64 = 0x8004_0154;
const CLASS_E_NOAGGREGATION: u64 = 0x8004_0110;
const CO_E_NOTINITIALIZED: u64 = 0x8004_01f0;

const IID_DXGI_FACTORY: [u8; 16] = dx_guid(
    0x7b71_66ec, 0x21c7, 0x44ae,
    [0xb2, 0x1a, 0xc9, 0xae, 0x32, 0x1a, 0xe3, 0x69],
);
const IID_DXGI_FACTORY1: [u8; 16] = dx_guid(
    0x770a_ae78, 0xf26f, 0x4dba,
    [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
);
const IID_DXGI_ADAPTER: [u8; 16] = dx_guid(
    0x2411_e7e1, 0x12ac, 0x4ccf,
    [0xbd, 0x14, 0x97, 0x98, 0xe8, 0x53, 0x4d, 0xc0],
);
const IID_DXGI_ADAPTER1: [u8; 16] = dx_guid(
    0x2903_8f61, 0x3839, 0x4626,
    [0x91, 0xfd, 0x08, 0x68, 0x79, 0x01, 0x1a, 0x05],
);
const IID_DXGI_OUTPUT: [u8; 16] = dx_guid(
    0xae02_eedb, 0xc735, 0x4690,
    [0x8d, 0x52, 0x5a, 0x8d, 0xc2, 0x02, 0x13, 0xaa],
);
const IID_D2D_FACTORY: [u8; 16] = dx_guid(
    0x0615_2247, 0x6f50, 0x465a,
    [0x92, 0x45, 0x11, 0x8b, 0xfd, 0x3b, 0x60, 0x07],
);
const IID_D2D_RESOURCE: [u8; 16] = dx_guid(
    0x2cd9_0691, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_RENDER_TARGET: [u8; 16] = dx_guid(
    0x2cd9_0694, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_HWND_TARGET: [u8; 16] = dx_guid(
    0x2cd9_0698, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_BRUSH: [u8; 16] = dx_guid(
    0x2cd9_06a8, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_SOLID_BRUSH: [u8; 16] = dx_guid(
    0x2cd9_06a9, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_DWRITE_FACTORY: [u8; 16] = dx_guid(
    0xb859_ee5a, 0xd838, 0x4b5b,
    [0xa2, 0xe8, 0x1a, 0xdc, 0x7d, 0x93, 0xdb, 0x48],
);
const IID_DWRITE_TEXT_FORMAT: [u8; 16] = dx_guid(
    0x9c90_6818, 0x31d7, 0x4fd3,
    [0xa1, 0x51, 0x7c, 0x5e, 0x22, 0x5d, 0xb5, 0x5a],
);
const IID_DWRITE_TEXT_LAYOUT: [u8; 16] = dx_guid(
    0x5373_7037, 0x6d14, 0x410b,
    [0x9b, 0xfe, 0x0b, 0x18, 0x2b, 0xb7, 0x09, 0x61],
);
const IID_CLASS_FACTORY: [u8; 16] = dx_guid(
    0x0000_0001, 0x0000, 0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);

// The font/bitmap/surface layer's published interface GUIDs.
const IID_DXGI_SURFACE: [u8; 16] = dx_guid(
    0xcafc_b56c, 0x6ac3, 0x4889,
    [0xbf, 0x47, 0x9e, 0x23, 0xbb, 0xd2, 0x60, 0xec],
);
const IID_D2D_IMAGE: [u8; 16] = dx_guid(
    0x6501_9f75, 0x8da2, 0x497c,
    [0xb3, 0x2c, 0xdf, 0xa3, 0x4e, 0x48, 0xed, 0xe6],
);
const IID_D2D_BITMAP: [u8; 16] = dx_guid(
    0xa229_6057, 0xea42, 0x4099,
    [0x98, 0x3b, 0x53, 0x9f, 0xb6, 0x50, 0x54, 0x26],
);
const IID_D2D_BITMAP_BRUSH: [u8; 16] = dx_guid(
    0x2cd9_06aa, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
// Geometry/gradient/layer interface GUIDs (published ABI facts).
const IID_D2D_GEOMETRY: [u8; 16] = dx_guid(
    0x2cd9_06a1, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_RECT_GEOMETRY: [u8; 16] = dx_guid(
    0x2cd9_06a2, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_ROUNDED_GEOMETRY: [u8; 16] = dx_guid(
    0x2cd9_06a3, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_ELLIPSE_GEOMETRY: [u8; 16] = dx_guid(
    0x2cd9_06a4, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_PATH_GEOMETRY: [u8; 16] = dx_guid(
    0x2cd9_06a5, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_GEOMETRY_GROUP: [u8; 16] = dx_guid(
    0x2cd9_06a6, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_TRANSFORMED_GEOMETRY: [u8; 16] = dx_guid(
    0x2cd9_06bb, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_GRADIENT_STOPS: [u8; 16] = dx_guid(
    0x2cd9_06a7, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_LINEAR_BRUSH: [u8; 16] = dx_guid(
    0x2cd9_06ab, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_RADIAL_BRUSH: [u8; 16] = dx_guid(
    0x2cd9_06ac, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_LAYER: [u8; 16] = dx_guid(
    0x2cd9_069b, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_STROKE_STYLE: [u8; 16] = dx_guid(
    0x2cd9_069d, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_SIMPLE_SINK: [u8; 16] = dx_guid(
    0x2cd9_069e, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_GEOMETRY_SINK: [u8; 16] = dx_guid(
    0x2cd9_069f, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_D2D_BITMAP_TARGET: [u8; 16] = dx_guid(
    0x2cd9_0695, 0x12e2, 0x11dc,
    [0x9f, 0xed, 0x00, 0x11, 0x43, 0xa0, 0x55, 0xf9],
);
const IID_DW_LOCALIZED: [u8; 16] = dx_guid(
    0x0825_6209, 0x099a, 0x4b34,
    [0xb8, 0x6d, 0xc2, 0x2b, 0x11, 0x0e, 0x77, 0x71],
);
const IID_DW_COLLECTION: [u8; 16] = dx_guid(
    0xa84c_ee02, 0x3eea, 0x4eee,
    [0xa8, 0x27, 0x87, 0xc1, 0xa0, 0x2a, 0x0f, 0xcc],
);
const IID_DW_FONT_LIST: [u8; 16] = dx_guid(
    0x1a0d_8438, 0x1d97, 0x4ec1,
    [0xae, 0xf9, 0xa2, 0xfb, 0x86, 0xed, 0x6a, 0xcb],
);
const IID_DW_FONT_FAMILY: [u8; 16] = dx_guid(
    0xda20_d8ef, 0x812a, 0x4c43,
    [0x98, 0x02, 0x62, 0xec, 0x4a, 0xbd, 0x7a, 0xdd],
);
const IID_DW_FONT: [u8; 16] = dx_guid(
    0xacd1_6696, 0x8c14, 0x4f5d,
    [0x87, 0x7e, 0xfe, 0x3f, 0xc1, 0xd3, 0x27, 0x37],
);
const IID_DW_FONT_FACE: [u8; 16] = dx_guid(
    0x5f49_804d, 0x7024, 0x4d43,
    [0xbf, 0xa9, 0xd2, 0x59, 0x84, 0xf5, 0x38, 0x49],
);

#[derive(Clone, Copy)]
struct GfxPrivate {
    used: bool,
    guid: [u8; 16],
    len: usize,
    data: [u8; 64],
    /// A private-data interface's object slot, or DX_NONE.  The
    /// reference it holds is real and released with the entry.
    iface: usize,
}
const NO_GFX_PRIVATE: GfxPrivate = GfxPrivate {
    used: false, guid: [0; 16], len: 0, data: [0; 64], iface: DX_NONE,
};

#[derive(Clone, Copy)]
struct GfxBrush {
    /// D2D1_COLOR_F bit patterns, exactly as set.
    color: [u32; 4],
    opacity: u32,
    /// Fixed-point (1/256) matrix: m11, m12, m21, m22, dx, dy.
    transform: [i32; 6],
}
const NO_GFX_BRUSH: GfxBrush = GfxBrush {
    color: [0, 0, 0, 0x3f80_0000],
    opacity: 0x3f80_0000,
    transform: [256, 0, 0, 256, 0, 0],
};

/// Which pixels a render target draws into: the program
/// window's client bitmap, the one DXGI surface, the compatible
/// target's own bitmap, or a WIC bitmap's pixels.
const GFX_TARGET_HWND: u32 = 0;
const GFX_TARGET_SURFACE: u32 = 1;
const GFX_TARGET_BITMAP: u32 = 2;
const GFX_TARGET_WIC: u32 = 3;
const GFX_TARGET_LAYER: u32 = 4;

/// One pushed Direct2D layer on a target: its device-space
/// content bounds, the clip it replaced, and the mask/opacity
/// state PopLayer composites with.  Mask, opacity brush and the
/// layer object itself hold real references while pushed.
#[derive(Clone, Copy)]
struct GfxLayerUse {
    bounds: [i32; 4], // device pixels, x0 y0 x1 y1
    w: i32,
    h: i32,
    prev_clip: Option<[i32; 4]>,
    prev_clip_depth: usize,
    opacity: i32, // fixed 1/256, 0..=256
    mask: usize,
    mask_transform: [i32; 6],
    mask_antialias: u32,
    opacity_brush: usize,
    layer: usize,
}
const NO_GFX_LAYER_USE: GfxLayerUse = GfxLayerUse {
    bounds: [0; 4], w: 0, h: 0, prev_clip: None, prev_clip_depth: 0,
    opacity: 256, mask: DX_NONE,
    mask_transform: [256, 0, 0, 256, 0, 0], mask_antialias: 0,
    opacity_brush: DX_NONE, layer: DX_NONE,
};

#[derive(Clone, Copy)]
struct GfxTarget {
    kind: u32,
    /// For a WIC target: which WIC bitmap slot's pixels.
    wic_slot: usize,
    drawing: bool,
    dpi_x: i32, // fixed 1/256
    dpi_y: i32,
    transform: [i32; 6],
    antialias: u32,
    text_antialias: u32,
    tags: [u64; 2],
    clip: Option<[i32; 4]>, // fixed 1/256, device space
    clip_stack: [Option<[i32; 4]>; 4],
    clip_depth: usize,
    layer_stack: [GfxLayerUse; 2],
    layer_depth: usize,
    present_options: u32,
    pixel_format: u32,
    alpha_mode: u32,
    draws: u64,
    pixel_w: i32,
    pixel_h: i32,
    text_params: [u32; 5],
}
const NO_GFX_TARGET: GfxTarget = GfxTarget {
    kind: GFX_TARGET_HWND,
    wic_slot: DX_NONE,
    drawing: false,
    dpi_x: 96 * 256,
    dpi_y: 96 * 256,
    transform: [256, 0, 0, 256, 0, 0],
    antialias: 0,
    text_antialias: 0,
    tags: [0, 0],
    clip: None,
    clip_stack: [None; 4],
    clip_depth: 0,
    layer_stack: [NO_GFX_LAYER_USE; 2],
    layer_depth: 0,
    present_options: 0,
    pixel_format: 0,
    alpha_mode: 0,
    draws: 0,
    pixel_w: 0,
    pixel_h: 0,
    // gamma 1.8, enhanced contrast 0.5, ClearType level 1.0,
    // flat pixel geometry, default rendering mode.
    text_params: [0x3fe6_6666, 0x3f00_0000, 0x3f80_0000, 0, 0],
};

#[derive(Clone, Copy)]
struct GfxTextFormat {
    family: [u16; 32],
    family_len: usize,
    locale: [u16; 16],
    locale_len: usize,
    weight: u32,
    style: u32,
    stretch: u32,
    size: u32, // float bits, DIPs
    align: u32,
    para_align: u32,
    wrap: u32,
    reading: u32,
    flow: u32,
    tab: u32, // float bits
    trim_mode: u32,
    trim_delim: u32,
    trim_count: u32,
    line_method: u32,
    line_spacing: u32, // float bits
    line_baseline: u32,
}
const NO_GFX_FORMAT: GfxTextFormat = GfxTextFormat {
    family: [0; 32], family_len: 0,
    locale: [0; 16], locale_len: 0,
    weight: 400, style: 0, stretch: 5,
    size: 0x4180_0000, // 16.0
    align: 0, para_align: 0, wrap: 0, reading: 0, flow: 0,
    tab: 0, trim_mode: 0, trim_delim: 0, trim_count: 0,
    line_method: 0, line_spacing: 0, line_baseline: 0,
};

#[derive(Clone, Copy)]
struct GfxTextLayout {
    text: [u16; 192],
    len: usize,
    format_slot: usize,
    format: GfxTextFormat,
    max_w: u32, // float bits
    max_h: u32,
    /// Whole-range overrides; zero means "the format's".
    size: u32,
    weight: u32,
    style: u32,
    stretch: u32,
    underline: bool,
    strike: bool,
    family: [u16; 32],
    family_len: usize,
    locale: [u16; 16],
    locale_len: usize,
}
const NO_GFX_LAYOUT: GfxTextLayout = GfxTextLayout {
    text: [0; 192], len: 0, format_slot: DX_NONE,
    format: NO_GFX_FORMAT,
    max_w: 0, max_h: 0, size: 0, weight: 0, style: 0, stretch: 0,
    underline: false, strike: false,
    family: [0; 32], family_len: 0, locale: [0; 16], locale_len: 0,
};

/// One Direct2D bitmap: straight-alpha RGBA pixels in the pool
/// below, with the format/DPI the program created it at.  A
/// shared bitmap over the DXGI surface reads the surface pool
/// instead of its own (shared = true) and never copies.
#[derive(Clone, Copy)]
struct GfxBitmap {
    w: i32,
    h: i32,
    format: u32,
    alpha_mode: u32,
    dpi_x: i32,
    dpi_y: i32,
    shared: bool,
}
const NO_GFX_BITMAP: GfxBitmap = GfxBitmap {
    w: 0, h: 0, format: 0, alpha_mode: 0, dpi_x: 96 * 256,
    dpi_y: 96 * 256, shared: false,
};
const GFX_BITMAP_MAX: i32 = 512;

#[derive(Clone, Copy)]
struct GfxBitmapBrush {
    bitmap: usize,
    extend_x: u32,
    extend_y: u32,
    interp: u32,
    opacity: u32,
    transform: [i32; 6],
}
const NO_GFX_BITMAP_BRUSH: GfxBitmapBrush = GfxBitmapBrush {
    bitmap: DX_NONE, extend_x: 0, extend_y: 0, interp: 0,
    opacity: 0x3f80_0000, transform: [256, 0, 0, 256, 0, 0],
};

/// The one DXGI surface: straight-alpha RGBA in its pool, bound
/// to one D3D11 texture whose backing seeds the pool and takes
/// the pool back on EndDraw / writable Unmap / Present.  The
/// surface holds a reference to its texture.  Alpha is written
/// through for B8G8R8A8 and forced opaque for B8G8R8X8.
#[derive(Clone, Copy)]
struct GfxSurface {
    w: i32,
    h: i32,
    mapped: bool,
    map_flags: u32,
    /// The heap-arena block Map lent the program, or -1.
    map_block: i32,
    /// The D3D11 texture slot this surface names, or DX_NONE.
    texture: usize,
    format: u32,
    /// Pool holds drawing not yet flushed into the texture.
    dirty: bool,
}
const NO_GFX_SURFACE: GfxSurface = GfxSurface {
    w: 0, h: 0, mapped: false, map_flags: 0, map_block: -1,
    texture: DX_NONE, format: 87, dirty: false,
};
const GFX_SURFACE_MAX_W: i32 = 1600;
const GFX_SURFACE_MAX_H: i32 = 854;

/// A DirectWrite font identity: which of Flow's two families,
/// and the weight/style the renderer really distinguishes.
#[derive(Clone, Copy)]
struct GfxFont {
    family: u32,
    weight: u32,
    style: u32,
}
const NO_GFX_FONT: GfxFont = GfxFont { family: 0, weight: 400, style: 0 };

/// A localized-strings view: what it names (0 family, 1 face,
/// 2 informational) and for which family/font/id.
#[derive(Clone, Copy)]
struct GfxLocalized {
    kind: u32,
    family: u32,
    weight: u32,
    style: u32,
    info: u32,
}
const NO_GFX_LOCALIZED: GfxLocalized = GfxLocalized {
    kind: 0, family: 0, weight: 400, style: 0, info: 0,
};

/// Direct2D geometry, flattened at 1/256 DIP.  A path keeps its
/// figures and flattened points (curves/arcs subdivided by the
/// sink); rectangle/rounded/ellipse keep their parameters and
/// flatten on use; group/transformed hold source references.
/// Bounded: four geometries, 1024 points and 16 figures each,
/// four group sources.  Segment flags ride the point each segment
/// ends at (force-unstroked / force-round-join).
const GFX_GEOM_NONE: u32 = 0;
const GFX_GEOM_RECT: u32 = 1;
const GFX_GEOM_ROUNDED: u32 = 2;
const GFX_GEOM_ELLIPSE: u32 = 3;
const GFX_GEOM_GROUP: u32 = 4;
const GFX_GEOM_TRANSFORMED: u32 = 5;
const GFX_GEOM_PATH: u32 = 6;
const GFX_GEOM_MAX_POINTS: usize = 1024;
const GFX_GEOM_MAX_FIGURES: usize = 16;

#[derive(Clone, Copy)]
struct GfxFigure {
    start: u16,
    count: u16,
    closed: bool,
    hollow: bool,
}
const NO_GFX_FIGURE: GfxFigure = GfxFigure {
    start: 0, count: 0, closed: false, hollow: false,
};

#[derive(Clone, Copy)]
struct GfxGeometry {
    kind: u32,
    fill_mode: u32, // 0 alternate, 1 winding
    rect: [i32; 4],
    radius: [i32; 2],
    center: [i32; 2],
    sources: [usize; 4],
    source_count: usize,
    transform: [i32; 6],
    figures: [GfxFigure; GFX_GEOM_MAX_FIGURES],
    figure_count: usize,
    points: [[i32; 2]; GFX_GEOM_MAX_POINTS],
    point_flags: [u32; GFX_GEOM_MAX_POINTS],
    point_count: usize,
    segment_count: usize,
    /// Path only: 0 fresh, 1 sink open, 2 closed for good.
    path_state: u32,
}
const NO_GFX_GEOMETRY: GfxGeometry = GfxGeometry {
    kind: GFX_GEOM_NONE, fill_mode: 0, rect: [0; 4], radius: [0; 2],
    center: [0; 2], sources: [DX_NONE; 4], source_count: 0,
    transform: [256, 0, 0, 256, 0, 0],
    figures: [NO_GFX_FIGURE; GFX_GEOM_MAX_FIGURES], figure_count: 0,
    points: [[0; 2]; GFX_GEOM_MAX_POINTS],
    point_flags: [0; GFX_GEOM_MAX_POINTS], point_count: 0,
    segment_count: 0, path_state: 0,
};

#[derive(Clone, Copy)]
struct GfxSink {
    geometry: usize,
    fill_mode: u32,
    segment_flags: u32,
    in_figure: bool,
    current: [i32; 2],
    closed: bool,
    error: bool,
}
const NO_GFX_SINK: GfxSink = GfxSink {
    geometry: DX_NONE, fill_mode: 0, segment_flags: 0,
    in_figure: false, current: [0; 2], closed: false, error: false,
};

/// One gradient-stop collection: at most 16 stops, stored sorted
/// by position as Direct2D paints them.  Each stop is its
/// position and colour float bit patterns, exactly as set.
#[derive(Clone, Copy)]
struct GfxGradientStops {
    count: usize,
    stops: [[u32; 5]; 16],
    gamma: u32,
    extend: u32,
}
const NO_GFX_GRADIENT_STOPS: GfxGradientStops = GfxGradientStops {
    count: 0, stops: [[0; 5]; 16], gamma: 0, extend: 0,
};

#[derive(Clone, Copy)]
struct GfxGradientBrush {
    radial: bool,
    collection: usize,
    opacity: u32, // float bits
    transform: [i32; 6],
    /// Linear: start, end.  Radial: centre, origin offset.
    a: [i32; 2],
    b: [i32; 2],
    radius: [i32; 2], // radial only, fixed 1/256
}
const NO_GFX_GRADIENT_BRUSH: GfxGradientBrush = GfxGradientBrush {
    radial: false, collection: DX_NONE, opacity: 0x3f80_0000,
    transform: [256, 0, 0, 256, 0, 0], a: [0; 2], b: [0; 2],
    radius: [0; 2],
};

#[derive(Clone, Copy)]
struct GfxLayer {
    size: [i32; 2], // DIPs, fixed 1/256
    in_use: bool,
}
const NO_GFX_LAYER: GfxLayer = GfxLayer { size: [0; 2], in_use: false };

/// One stroke style: caps, join, miter limit, dash style/offset
/// and at most 16 custom dash lengths (float bits, in stroke
/// widths, exactly as set).
#[derive(Clone, Copy)]
struct GfxStrokeStyle {
    start_cap: u32,
    end_cap: u32,
    dash_cap: u32,
    line_join: u32,
    miter_limit: u32, // float bits
    dash_style: u32,
    dash_offset: u32, // float bits
    dash_count: usize,
    dashes: [u32; 16],
}
const NO_GFX_STROKE_STYLE: GfxStrokeStyle = GfxStrokeStyle {
    start_cap: 0, end_cap: 0, dash_cap: 0, line_join: 0,
    miter_limit: 0x4120_0000, // 10.0
    dash_style: 0, dash_offset: 0, dash_count: 0, dashes: [0; 16],
};

struct GfxState {
    /// 1 once CreateDXGIFactory1 made the factory, else 0.
    dxgi_version: u32,
    assoc_hwnd: u64,
    assoc_flags: u32,
    d2d_type: u32,
    d2d_debug: u32,
    dwrite_type: u32,
    brushes: [GfxBrush; 8],
    target: GfxTarget,
    surface_target: GfxTarget,
    bitmap_target: GfxTarget,
    bitmaps: [GfxBitmap; 4],
    bitmap_brushes: [GfxBitmapBrush; 2],
    surface: GfxSurface,
    /// Which family each family object names; the matching-font
    /// list's family and filter; each font/face object's font.
    families: [u32; 2],
    list_family: u32,
    list_weight: u32,
    list_style: u32,
    fonts: [GfxFont; 4],
    faces: [GfxFont; 4],
    localized: [GfxLocalized; 4],
    formats: [GfxTextFormat; 2],
    layouts: [GfxTextLayout; 2],
    geometries: [GfxGeometry; 4],
    sinks: [GfxSink; 2],
    gradient_stops: [GfxGradientStops; 2],
    gradient_brushes: [GfxGradientBrush; 2],
    layers: [GfxLayer; 2],
    stroke_styles: [GfxStrokeStyle; 2],
    private: [GfxPrivate; DX_SLOTS],
    class_lock: i32,
    dwm_flushes: u64,
}
const NO_GFX: GfxState = GfxState {
    dxgi_version: 0,
    assoc_hwnd: 0,
    assoc_flags: 0,
    d2d_type: 0,
    d2d_debug: 0,
    dwrite_type: 0,
    brushes: [NO_GFX_BRUSH; 8],
    target: NO_GFX_TARGET,
    surface_target: NO_GFX_TARGET,
    bitmap_target: NO_GFX_TARGET,
    bitmaps: [NO_GFX_BITMAP; 4],
    bitmap_brushes: [NO_GFX_BITMAP_BRUSH; 2],
    surface: NO_GFX_SURFACE,
    families: [0; 2],
    list_family: 0,
    list_weight: 400,
    list_style: 0,
    fonts: [NO_GFX_FONT; 4],
    faces: [NO_GFX_FONT; 4],
    localized: [NO_GFX_LOCALIZED; 4],
    formats: [NO_GFX_FORMAT; 2],
    layouts: [NO_GFX_LAYOUT; 2],
    geometries: [NO_GFX_GEOMETRY; 4],
    sinks: [NO_GFX_SINK; 2],
    gradient_stops: [NO_GFX_GRADIENT_STOPS; 2],
    gradient_brushes: [NO_GFX_GRADIENT_BRUSH; 2],
    layers: [NO_GFX_LAYER; 2],
    stroke_styles: [NO_GFX_STROKE_STYLE; 2],
    private: [NO_GFX_PRIVATE; DX_SLOTS],
    class_lock: 0,
    dwm_flushes: 0,
};

// Pixel pools, kernel BSS, bounded and stated: four Direct2D
// bitmaps of at most 512x512, one DXGI surface of at most
// 1600x854, and the compatible target's bitmap of at most
// 512x512 -- straight-alpha RGBA throughout.  Metadata lives in
// GfxState, so the owner's reset clears every claim; pixels are
// overwritten on creation and never read for a dead object.
static mut GFX_BITMAP_PIXELS: [u8; 4 * 512 * 512 * 4] =
    [0; 4 * 512 * 512 * 4];
static mut GFX_SURFACE_PIXELS: [u8; 1600 * 854 * 4] =
    [0; 1600 * 854 * 4];
static mut GFX_COMPAT_PIXELS: [u8; 512 * 512 * 4] =
    [0; 512 * 512 * 4];
/// Two pushed-layer buffers at the window canvas ceiling
/// (1600x854), straight-alpha RGBA.  A layer is cleared over its
/// content bounds on PushLayer and composited on PopLayer; the
/// pixels are never read for a layer that is not pushed.
const GFX_LAYER_MAX_W: i32 = 1600;
const GFX_LAYER_MAX_H: i32 = 854;
static mut GFX_LAYER_PIXELS: [u8; 2 * 1600 * 854 * 4] =
    [0; 2 * 1600 * 854 * 4];

fn build_gfx_vtables<F: Fn(u64, u64, &[(u64, usize)])>(table: &F) {
    // IDXGIFactory1: private data 3-5, GetParent 6, EnumAdapters 7,
    // Make/GetWindowAssociation 8/9, CreateSwapChain 10 (windowed,
    // on the program's own window), EnumAdapters1 12, IsCurrent 13.
    // CreateSoftwareAdapter (11) stays E_NOTIMPL.
    table(VT_DXGI_FACTORY, 14, &[
        (3, M_DXGI_SET_PRIVATE), (4, M_DXGI_SET_PRIVATE_IFACE),
        (5, M_DXGI_GET_PRIVATE), (6, M_DXGI_GET_PARENT),
        (7, M_DXGI_ENUM_ADAPTERS), (8, M_DXGI_MAKE_ASSOC),
        (9, M_DXGI_GET_ASSOC), (10, M_DXGI_CREATE_SWAP),
        (12, M_DXGI_ENUM_ADAPTERS1), (13, M_DXGI_IS_CURRENT),
    ]);
    // IDXGIAdapter1: EnumOutputs 7, GetDesc 8,
    // CheckInterfaceSupport 9, GetDesc1 10.
    table(VT_DXGI_ADAPTER, 11, &[
        (3, M_DXGI_SET_PRIVATE), (4, M_DXGI_SET_PRIVATE_IFACE),
        (5, M_DXGI_GET_PRIVATE), (6, M_DXGI_GET_PARENT),
        (7, M_DXGI_ENUM_OUTPUTS), (8, M_DXGI_ADAPTER_DESC),
        (9, M_DXGI_CHECK_SUPPORT), (10, M_DXGI_ADAPTER_DESC1),
    ]);
    // IDXGIOutput: GetDesc 7, GetDisplayModeList 8,
    // FindClosestMatchingMode 9, WaitForVBlank 10,
    // GetFrameStatistics 18.  Ownership, gamma and display-surface
    // takeover (11-17) stay E_NOTIMPL.
    table(VT_DXGI_OUTPUT, 19, &[
        (3, M_DXGI_SET_PRIVATE), (4, M_DXGI_SET_PRIVATE_IFACE),
        (5, M_DXGI_GET_PRIVATE), (6, M_DXGI_GET_PARENT),
        (7, M_DXGI_OUTPUT_DESC), (8, M_DXGI_MODE_LIST),
        (9, M_DXGI_CLOSEST_MODE), (10, M_DXGI_WAIT_VBLANK),
        (18, M_DXGI_FRAME_STATS),
    ]);
    // ID2D1Factory: ReloadSystemMetrics 3, GetDesktopDpi 4,
    // geometry 5-10, CreateStrokeStyle 11,
    // CreateWicBitmapRenderTarget 13, CreateHwndRenderTarget 14,
    // CreateDxgiSurfaceRenderTarget 15.  Drawing state blocks (12)
    // and DC targets (16) stay E_NOTIMPL.
    table(VT_D2D_FACTORY, 17, &[
        (3, M_D2D_RELOAD_METRICS), (4, M_D2D_DESKTOP_DPI),
        (5, M_D2D_CREATE_RECT_GEOMETRY),
        (6, M_D2D_CREATE_ROUNDED_GEOMETRY),
        (7, M_D2D_CREATE_ELLIPSE_GEOMETRY),
        (8, M_D2D_CREATE_GEOMETRY_GROUP),
        (9, M_D2D_CREATE_TRANSFORMED_GEOMETRY),
        (10, M_D2D_CREATE_PATH_GEOMETRY),
        (11, M_D2D_CREATE_STROKE_STYLE),
        (13, M_D2D_CREATE_WIC_TARGET), (14, M_D2D_CREATE_HWND_TARGET),
        (15, M_D2D_CREATE_SURFACE_TARGET),
    ]);
    // ID2D1HwndRenderTarget: the render-target methods Flow
    // really draws with, at their published indexes, plus its
    // own three.  Meshes (14/24), drawing-state save/restore
    // (43/44) stay E_NOTIMPL.
    table(VT_D2D_TARGET, 60, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_CREATE_BITMAP), (5, M_D2D_CREATE_BITMAP_WIC),
        (6, M_D2D_CREATE_SHARED_BITMAP), (7, M_D2D_CREATE_BITMAP_BRUSH), (8, M_D2D_CREATE_BRUSH),
        (9, M_D2D_CREATE_GRADIENT_STOPS),
        (10, M_D2D_CREATE_LINEAR_BRUSH), (11, M_D2D_CREATE_RADIAL_BRUSH),
        (12, M_D2D_CREATE_COMPATIBLE), (13, M_D2D_CREATE_LAYER),
        (15, M_D2D_DRAW_LINE), (16, M_D2D_DRAW_RECT),
        (17, M_D2D_FILL_RECT), (18, M_D2D_DRAW_ROUNDED), (19, M_D2D_FILL_ROUNDED),
        (20, M_D2D_DRAW_ELLIPSE), (21, M_D2D_FILL_ELLIPSE),
        (22, M_D2D_DRAW_GEOMETRY), (23, M_D2D_FILL_GEOMETRY),
        (25, M_D2D_FILL_OPACITY_MASK), (26, M_D2D_DRAW_BITMAP),
        (27, M_D2D_DRAW_TEXT), (28, M_D2D_DRAW_LAYOUT), (29, M_D2D_DRAW_GLYPH_RUN),
        (30, M_D2D_SET_TRANSFORM), (31, M_D2D_GET_TRANSFORM), (32, M_D2D_SET_AA),
        (33, M_D2D_GET_AA), (34, M_D2D_SET_TEXT_AA), (35, M_D2D_GET_TEXT_AA),
        (36, M_D2D_SET_TEXT_PARAMS), (37, M_D2D_GET_TEXT_PARAMS), (38, M_D2D_SET_TAGS),
        (39, M_D2D_GET_TAGS), (40, M_D2D_PUSH_LAYER),
        (41, M_D2D_POP_LAYER), (42, M_D2D_FLUSH), (45, M_D2D_PUSH_CLIP),
        (46, M_D2D_POP_CLIP), (47, M_D2D_CLEAR), (48, M_D2D_BEGIN_DRAW),
        (49, M_D2D_END_DRAW), (50, M_D2D_PIXEL_FORMAT), (51, M_D2D_SET_DPI),
        (52, M_D2D_GET_DPI), (53, M_D2D_GET_SIZE), (54, M_D2D_GET_PIXEL_SIZE),
        (55, M_D2D_MAX_BITMAP), (56, M_D2D_IS_SUPPORTED),
        (57, M_D2D_CHECK_WINDOW), (58, M_D2D_RESIZE),
        (59, M_D2D_GET_HWND),
    ]);
    // The DXGI-surface (or WIC-bitmap) render target: the same
    // render-target methods over its own pixels.
    table(VT_D2D_SURFACE_TARGET, 57, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_CREATE_BITMAP), (5, M_D2D_CREATE_BITMAP_WIC),
        (6, M_D2D_CREATE_SHARED_BITMAP), (7, M_D2D_CREATE_BITMAP_BRUSH), (8, M_D2D_CREATE_BRUSH),
        (9, M_D2D_CREATE_GRADIENT_STOPS),
        (10, M_D2D_CREATE_LINEAR_BRUSH), (11, M_D2D_CREATE_RADIAL_BRUSH),
        (12, M_D2D_CREATE_COMPATIBLE), (13, M_D2D_CREATE_LAYER),
        (15, M_D2D_DRAW_LINE), (16, M_D2D_DRAW_RECT),
        (17, M_D2D_FILL_RECT), (18, M_D2D_DRAW_ROUNDED), (19, M_D2D_FILL_ROUNDED),
        (20, M_D2D_DRAW_ELLIPSE), (21, M_D2D_FILL_ELLIPSE),
        (22, M_D2D_DRAW_GEOMETRY), (23, M_D2D_FILL_GEOMETRY),
        (25, M_D2D_FILL_OPACITY_MASK), (26, M_D2D_DRAW_BITMAP),
        (27, M_D2D_DRAW_TEXT), (28, M_D2D_DRAW_LAYOUT), (29, M_D2D_DRAW_GLYPH_RUN),
        (30, M_D2D_SET_TRANSFORM), (31, M_D2D_GET_TRANSFORM), (32, M_D2D_SET_AA),
        (33, M_D2D_GET_AA), (34, M_D2D_SET_TEXT_AA), (35, M_D2D_GET_TEXT_AA),
        (36, M_D2D_SET_TEXT_PARAMS), (37, M_D2D_GET_TEXT_PARAMS), (38, M_D2D_SET_TAGS),
        (39, M_D2D_GET_TAGS), (40, M_D2D_PUSH_LAYER),
        (41, M_D2D_POP_LAYER), (42, M_D2D_FLUSH), (45, M_D2D_PUSH_CLIP),
        (46, M_D2D_POP_CLIP), (47, M_D2D_CLEAR), (48, M_D2D_BEGIN_DRAW),
        (49, M_D2D_END_DRAW), (50, M_D2D_PIXEL_FORMAT), (51, M_D2D_SET_DPI),
        (52, M_D2D_GET_DPI), (53, M_D2D_GET_SIZE), (54, M_D2D_GET_PIXEL_SIZE),
        (55, M_D2D_MAX_BITMAP), (56, M_D2D_IS_SUPPORTED),
    ]);
    // ID2D1BitmapRenderTarget: the same, plus GetBitmap 57.
    table(VT_D2D_BITMAP_TARGET, 58, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_CREATE_BITMAP), (5, M_D2D_CREATE_BITMAP_WIC),
        (6, M_D2D_CREATE_SHARED_BITMAP), (7, M_D2D_CREATE_BITMAP_BRUSH), (8, M_D2D_CREATE_BRUSH),
        (9, M_D2D_CREATE_GRADIENT_STOPS),
        (10, M_D2D_CREATE_LINEAR_BRUSH), (11, M_D2D_CREATE_RADIAL_BRUSH),
        (12, M_D2D_CREATE_COMPATIBLE), (13, M_D2D_CREATE_LAYER),
        (15, M_D2D_DRAW_LINE), (16, M_D2D_DRAW_RECT),
        (17, M_D2D_FILL_RECT), (18, M_D2D_DRAW_ROUNDED), (19, M_D2D_FILL_ROUNDED),
        (20, M_D2D_DRAW_ELLIPSE), (21, M_D2D_FILL_ELLIPSE),
        (22, M_D2D_DRAW_GEOMETRY), (23, M_D2D_FILL_GEOMETRY),
        (25, M_D2D_FILL_OPACITY_MASK), (26, M_D2D_DRAW_BITMAP),
        (27, M_D2D_DRAW_TEXT), (28, M_D2D_DRAW_LAYOUT), (29, M_D2D_DRAW_GLYPH_RUN),
        (30, M_D2D_SET_TRANSFORM), (31, M_D2D_GET_TRANSFORM), (32, M_D2D_SET_AA),
        (33, M_D2D_GET_AA), (34, M_D2D_SET_TEXT_AA), (35, M_D2D_GET_TEXT_AA),
        (36, M_D2D_SET_TEXT_PARAMS), (37, M_D2D_GET_TEXT_PARAMS), (38, M_D2D_SET_TAGS),
        (39, M_D2D_GET_TAGS), (40, M_D2D_PUSH_LAYER),
        (41, M_D2D_POP_LAYER), (42, M_D2D_FLUSH), (45, M_D2D_PUSH_CLIP),
        (46, M_D2D_POP_CLIP), (47, M_D2D_CLEAR), (48, M_D2D_BEGIN_DRAW),
        (49, M_D2D_END_DRAW), (50, M_D2D_PIXEL_FORMAT), (51, M_D2D_SET_DPI),
        (52, M_D2D_GET_DPI), (53, M_D2D_GET_SIZE), (54, M_D2D_GET_PIXEL_SIZE),
        (55, M_D2D_MAX_BITMAP), (56, M_D2D_IS_SUPPORTED),
        (57, M_D2D_GET_BITMAP),
    ]);
    // ID2D1Bitmap: GetFactory 3, GetSize 4, GetPixelSize 5,
    // GetPixelFormat 6, GetDpi 7, CopyFromBitmap 8,
    // CopyFromRenderTarget 9, CopyFromMemory 10.
    table(VT_D2D_BITMAP, 11, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_BITMAP_SIZE),
        (5, M_D2D_BITMAP_PIXEL_SIZE), (6, M_D2D_PIXEL_FORMAT),
        (7, M_D2D_GET_DPI), (8, M_D2D_COPY_FROM_BITMAP),
        (9, M_D2D_COPY_FROM_TARGET), (10, M_D2D_COPY_FROM_MEMORY),
    ]);
    // ID2D1BitmapBrush: the brush methods 3-7, then extend modes,
    // interpolation and the bitmap itself, 8-15.
    table(VT_D2D_BITMAP_BRUSH, 16, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_BRUSH_SET_OPACITY),
        (5, M_D2D_BRUSH_SET_TRANSFORM), (6, M_D2D_BRUSH_GET_OPACITY),
        (7, M_D2D_BRUSH_GET_TRANSFORM), (8, M_D2D_BB_SET_EXT_X),
        (9, M_D2D_BB_SET_EXT_Y), (10, M_D2D_BB_SET_INTERP),
        (11, M_D2D_BB_SET_BITMAP), (12, M_D2D_BB_GET_EXT_X),
        (13, M_D2D_BB_GET_EXT_Y), (14, M_D2D_BB_GET_INTERP),
        (15, M_D2D_GET_BITMAP),
    ]);
    // IDXGISurface: private data 3-5, GetParent 6, GetDevice 7,
    // GetDesc 8, Map 9, Unmap 10.
    table(VT_DXGI_SURFACE, 11, &[
        (3, M_DXGI_SET_PRIVATE), (4, M_DXGI_SET_PRIVATE_IFACE),
        (5, M_DXGI_GET_PRIVATE), (6, M_DXGI_GET_PARENT),
        (7, M_DXGI_SURFACE_DEVICE), (8, M_DXGI_SURFACE_DESC),
        (9, M_DXGI_SURFACE_MAP), (10, M_DXGI_SURFACE_UNMAP),
    ]);
    // ID2D1SolidColorBrush: GetFactory 3, SetOpacity 4,
    // SetTransform 5, GetOpacity 6, GetTransform 7, SetColor 8,
    // GetColor 9.
    table(VT_D2D_BRUSH, 10, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_BRUSH_SET_OPACITY),
        (5, M_D2D_BRUSH_SET_TRANSFORM), (6, M_D2D_BRUSH_GET_OPACITY),
        (7, M_D2D_BRUSH_GET_TRANSFORM), (8, M_D2D_BRUSH_SET_COLOR),
        (9, M_D2D_BRUSH_GET_COLOR),
    ]);
    // IDWriteFactory: GetSystemFontCollection 3,
    // CreateTextFormat 15, CreateTextLayout 18.  Custom
    // collections/loaders, font files, rendering params,
    // typography, GDI interop, trimming signs, analyzers, number
    // substitution and glyph-run analysis stay E_NOTIMPL.
    table(VT_DWRITE_FACTORY, 24, &[
        (3, M_DW_SYSTEM_COLLECTION), (15, M_DW_CREATE_FORMAT),
        (18, M_DW_CREATE_LAYOUT),
    ]);
    // IDWriteTextFormat: setters 3-10, getters 11-27.
    table(VT_DWRITE_FORMAT, 28, &[
        (3, M_DW_SET_ALIGN), (4, M_DW_SET_PARA_ALIGN),
        (5, M_DW_SET_WRAP), (6, M_DW_SET_READING),
        (7, M_DW_SET_FLOW), (8, M_DW_SET_TAB),
        (9, M_DW_SET_TRIMMING), (10, M_DW_SET_LINE_SPACING),
        (11, M_DW_GET_ALIGN), (12, M_DW_GET_PARA_ALIGN),
        (13, M_DW_GET_WRAP), (14, M_DW_GET_READING),
        (15, M_DW_GET_FLOW), (16, M_DW_GET_TAB),
        (17, M_DW_GET_TRIMMING), (18, M_DW_GET_LINE_SPACING),
        (19, M_DW_GET_COLLECTION), (20, M_DW_FAMILY_LEN),
        (21, M_DW_FAMILY_NAME), (22, M_DW_WEIGHT),
        (23, M_DW_STYLE), (24, M_DW_STRETCH), (25, M_DW_SIZE),
        (26, M_DW_LOCALE_LEN), (27, M_DW_LOCALE_NAME),
    ]);
    // IDWriteTextLayout: the format methods 3-27, then its own.
    // Drawing-effect/inline-object/typography setters accept only
    // clearing (NULL); their getters and Draw stay E_NOTIMPL.
    // Cluster metrics (60) and hit-test-range (64) are real.
    table(VT_DWRITE_LAYOUT, 68, &[
        (3, M_DW_SET_ALIGN), (4, M_DW_SET_PARA_ALIGN),
        (5, M_DW_SET_WRAP), (6, M_DW_SET_READING),
        (7, M_DW_SET_FLOW), (8, M_DW_SET_TAB),
        (9, M_DW_SET_TRIMMING), (10, M_DW_SET_LINE_SPACING),
        (11, M_DW_GET_ALIGN), (12, M_DW_GET_PARA_ALIGN),
        (13, M_DW_GET_WRAP), (14, M_DW_GET_READING),
        (15, M_DW_GET_FLOW), (16, M_DW_GET_TAB),
        (17, M_DW_GET_TRIMMING), (18, M_DW_GET_LINE_SPACING),
        (19, M_DW_GET_COLLECTION), (20, M_DW_FAMILY_LEN),
        (21, M_DW_FAMILY_NAME), (22, M_DW_WEIGHT),
        (23, M_DW_STYLE), (24, M_DW_STRETCH), (25, M_DW_SIZE),
        (26, M_DW_LOCALE_LEN), (27, M_DW_LOCALE_NAME),
        (28, M_DW_SET_MAX_W), (29, M_DW_SET_MAX_H),
        (30, M_DW_SET_COLLECTION), (31, M_DW_LAYOUT_SET_FAMILY),
        (32, M_DW_LAYOUT_SET_WEIGHT), (33, M_DW_LAYOUT_SET_STYLE),
        (34, M_DW_LAYOUT_SET_STRETCH), (35, M_DW_LAYOUT_SET_SIZE),
        (36, M_DW_LAYOUT_SET_UNDERLINE), (37, M_DW_LAYOUT_SET_STRIKE),
        (38, M_DW_SET_EFFECT), (39, M_DW_SET_INLINE),
        (40, M_DW_SET_TYPOGRAPHY), (41, M_DW_LAYOUT_SET_LOCALE),
        (42, M_DW_GET_MAX_W), (43, M_DW_GET_MAX_H),
        (44, M_DW_GET_COLLECTION), (45, M_DW_LAYOUT_FAMILY_LEN),
        (46, M_DW_LAYOUT_FAMILY_NAME), (47, M_DW_LAYOUT_GET_WEIGHT),
        (48, M_DW_LAYOUT_GET_STYLE), (49, M_DW_LAYOUT_GET_STRETCH),
        (50, M_DW_LAYOUT_GET_SIZE), (51, M_DW_LAYOUT_GET_UNDERLINE),
        (52, M_DW_LAYOUT_GET_STRIKE), (56, M_DW_LAYOUT_LOCALE_LEN),
        (57, M_DW_LAYOUT_LOCALE_NAME), (59, M_DW_LINE_METRICS),
        (60, M_DW_CLUSTER_METRICS),
        (61, M_DW_MIN_WIDTH), (62, M_DW_HIT_POINT),
        (63, M_DW_HIT_POS), (64, M_DW_HIT_RANGE),
        (65, M_DW_METRICS),
        (66, M_DW_OVERHANG), (67, M_DW_GET_LINE_SPACING),
    ]);
    // IClassFactory: CreateInstance 3, LockServer 4.
    table(VT_CLASS_FACTORY, 5, &[
        (3, M_CLASS_CREATE), (4, M_CLASS_LOCK),
    ]);
    // IDWriteFontCollection: GetFontFamilyCount 3, GetFontFamily
    // 4, FindFamilyName 5, GetFontFromFontFace 6.
    table(VT_DW_COLLECTION, 7, &[
        (3, M_DW_FAMILY_COUNT), (4, M_DW_GET_FAMILY),
        (5, M_DW_FIND_FAMILY), (6, M_DW_FONT_FROM_FACE),
    ]);
    // IDWriteFontFamily: the font-list methods 3-5, then
    // GetFamilyNames 6, GetFirstMatchingFont 7, GetMatchingFonts 8.
    table(VT_DW_FAMILY, 9, &[
        (3, M_DW_LIST_COLLECTION), (4, M_DW_FONT_COUNT),
        (5, M_DW_GET_FONT), (6, M_DW_FAMILY_NAMES),
        (7, M_DW_FIRST_MATCHING), (8, M_DW_MATCHING_FONTS),
    ]);
    // IDWriteFontList: GetFontCollection 3, GetFontCount 4,
    // GetFont 5.
    table(VT_DW_FONT_LIST, 6, &[
        (3, M_DW_LIST_COLLECTION), (4, M_DW_FONT_COUNT),
        (5, M_DW_GET_FONT),
    ]);
    // IDWriteFont: GetFontFamily 3 through CreateFontFace 13.
    table(VT_DW_FONT, 14, &[
        (3, M_DW_FONT_FAMILY), (4, M_DW_FONT_WEIGHT),
        (5, M_DW_FONT_STRETCH), (6, M_DW_FONT_STYLE),
        (7, M_DW_IS_SYMBOL), (8, M_DW_FACE_NAMES),
        (9, M_DW_INFO_STRINGS), (10, M_DW_SIMULATIONS),
        (11, M_DW_FONT_METRICS), (12, M_DW_HAS_CHARACTER),
        (13, M_DW_CREATE_FACE),
    ]);
    // IDWriteFontFace: GetType 3 through
    // GetGdiCompatibleGlyphMetrics 17.
    table(VT_DW_FACE, 18, &[
        (3, M_DW_FACE_TYPE), (4, M_DW_FACE_FILES),
        (5, M_DW_FACE_INDEX), (6, M_DW_SIMULATIONS),
        (7, M_DW_IS_SYMBOL), (8, M_DW_FONT_METRICS),
        (9, M_DW_GLYPH_COUNT), (10, M_DW_DESIGN_GLYPH_METRICS),
        (11, M_DW_GLYPH_INDICES), (12, M_DW_FONT_TABLE),
        (13, M_DW_RELEASE_TABLE), (14, M_DW_GLYPH_OUTLINE),
        (15, M_DW_RENDERING_MODE), (16, M_DW_GDI_METRICS),
        (17, M_DW_GDI_GLYPH_METRICS),
    ]);
    // IDWriteLocalizedStrings: GetCount 3 through GetString 8.
    table(VT_DW_LOCALIZED, 9, &[
        (3, M_DW_LOC_COUNT), (4, M_DW_LOC_FIND),
        (5, M_DW_LOC_NAME_LEN), (6, M_DW_LOC_NAME),
        (7, M_DW_LOC_STRING_LEN), (8, M_DW_LOC_STRING),
    ]);
    // ID2D1Geometry and its kinds, one shared table: GetFactory 3,
    // bounds/hit/measure 4-16, kind-specific 17-20 by kind.
    // Tessellate/Combine dispatch and refuse by name (a caller
    // sink / boolean clipping Flow does not do yet).
    table(VT_D2D_GEOMETRY, 21, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_GEOMETRY_BOUNDS),
        (5, M_D2D_GEOMETRY_WIDENED_BOUNDS),
        (6, M_D2D_GEOMETRY_STROKE_CONTAINS),
        (7, M_D2D_GEOMETRY_FILL_CONTAINS),
        (8, M_D2D_GEOMETRY_COMPARE), (9, M_D2D_GEOMETRY_SIMPLIFY),
        (10, M_D2D_GEOMETRY_TESSELLATE), (11, M_D2D_GEOMETRY_COMBINE),
        (12, M_D2D_GEOMETRY_OUTLINE), (13, M_D2D_GEOMETRY_AREA),
        (14, M_D2D_GEOMETRY_LENGTH),
        (15, M_D2D_GEOMETRY_POINT_AT_LENGTH),
        (16, M_D2D_GEOMETRY_WIDEN),
        (17, M_D2D_GEOMETRY_SPECIFIC_17),
        (18, M_D2D_GEOMETRY_SPECIFIC_18),
        (19, M_D2D_GEOMETRY_SPECIFIC_19),
        (20, M_D2D_GEOMETRY_SPECIFIC_20),
    ]);
    // ID2D1GeometrySink: simplified sink 3-9, then line/Bezier/
    // quadratic/arc 10-14.
    table(VT_D2D_GEOMETRY_SINK, 15, &[
        (3, M_D2D_SINK_SET_FILL_MODE),
        (4, M_D2D_SINK_SET_SEGMENT_FLAGS),
        (5, M_D2D_SINK_BEGIN_FIGURE), (6, M_D2D_SINK_ADD_LINES),
        (7, M_D2D_SINK_ADD_BEZIERS), (8, M_D2D_SINK_END_FIGURE),
        (9, M_D2D_SINK_CLOSE), (10, M_D2D_SINK_ADD_LINE),
        (11, M_D2D_SINK_ADD_BEZIER), (12, M_D2D_SINK_ADD_QUADRATIC),
        (13, M_D2D_SINK_ADD_QUADRATICS), (14, M_D2D_SINK_ADD_ARC),
    ]);
    // ID2D1GradientStopCollection: GetFactory 3, count/stops/
    // gamma/extend 4-7.
    table(VT_D2D_GRADIENT_STOPS, 8, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_GRADIENT_STOP_COUNT),
        (5, M_D2D_GRADIENT_STOPS_GET), (6, M_D2D_GRADIENT_GAMMA),
        (7, M_D2D_GRADIENT_EXTEND),
    ]);
    // ID2D1LinearGradientBrush: brush methods 3-7, start/end
    // setters and getters 8-11, collection 12.
    table(VT_D2D_LINEAR_BRUSH, 13, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_BRUSH_SET_OPACITY),
        (5, M_D2D_BRUSH_SET_TRANSFORM), (6, M_D2D_BRUSH_GET_OPACITY),
        (7, M_D2D_BRUSH_GET_TRANSFORM), (8, M_D2D_GRADIENT_SET_A),
        (9, M_D2D_GRADIENT_SET_B), (10, M_D2D_GRADIENT_GET_A),
        (11, M_D2D_GRADIENT_GET_B), (12, M_D2D_GRADIENT_COLLECTION),
    ]);
    // ID2D1RadialGradientBrush: brush methods 3-7, centre/offset
    // and radius setters 8-11, getters 12-15, collection 16.
    table(VT_D2D_RADIAL_BRUSH, 17, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_BRUSH_SET_OPACITY),
        (5, M_D2D_BRUSH_SET_TRANSFORM), (6, M_D2D_BRUSH_GET_OPACITY),
        (7, M_D2D_BRUSH_GET_TRANSFORM), (8, M_D2D_GRADIENT_SET_A),
        (9, M_D2D_GRADIENT_SET_B), (10, M_D2D_RADIAL_SET_RADIUS_X),
        (11, M_D2D_RADIAL_SET_RADIUS_Y), (12, M_D2D_GRADIENT_GET_A),
        (13, M_D2D_GRADIENT_GET_B), (14, M_D2D_RADIAL_GET_RADIUS_X),
        (15, M_D2D_RADIAL_GET_RADIUS_Y),
        (16, M_D2D_GRADIENT_COLLECTION),
    ]);
    // ID2D1Layer: GetFactory 3, GetSize 4.
    table(VT_D2D_LAYER, 5, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_LAYER_SIZE),
    ]);
    // ID2D1StrokeStyle: GetFactory 3, caps/miter/join/dash 4-12
    // in the published order.
    table(VT_D2D_STROKE_STYLE, 13, &[
        (3, M_D2D_GET_FACTORY), (4, M_D2D_STROKE_START_CAP),
        (5, M_D2D_STROKE_END_CAP), (6, M_D2D_STROKE_DASH_CAP),
        (7, M_D2D_STROKE_MITER_LIMIT), (8, M_D2D_STROKE_LINE_JOIN),
        (9, M_D2D_STROKE_DASH_OFFSET), (10, M_D2D_STROKE_DASH_STYLE),
        (11, M_D2D_STROKE_DASHES_COUNT), (12, M_D2D_STROKE_DASHES),
    ]);
    build_wic_vtables(&table);
    build_ole_vtables(&table);
}

fn gfx_supports(slot: usize, iid: &[u8; 16]) -> bool {
    let known: &[[u8; 16]] = match slot {
        DXGI_FACTORY => {
            if dx().gfx.dxgi_version >= 1 {
                &[IID_IUNKNOWN, IID_DXGI_OBJECT, IID_DXGI_FACTORY,
                  IID_DXGI_FACTORY1]
            } else {
                &[IID_IUNKNOWN, IID_DXGI_OBJECT, IID_DXGI_FACTORY]
            }
        }
        DXGI_ADAPTER => &[IID_IUNKNOWN, IID_DXGI_OBJECT, IID_DXGI_ADAPTER,
                          IID_DXGI_ADAPTER1],
        DXGI_OUTPUT => &[IID_IUNKNOWN, IID_DXGI_OBJECT, IID_DXGI_OUTPUT],
        D2D_FACTORY => &[IID_IUNKNOWN, IID_D2D_FACTORY],
        D2D_TARGET => &[IID_IUNKNOWN, IID_D2D_RESOURCE,
                        IID_D2D_RENDER_TARGET, IID_D2D_HWND_TARGET],
        s if (D2D_BRUSHES..DWRITE_FACTORY).contains(&s) => {
            &[IID_IUNKNOWN, IID_D2D_RESOURCE, IID_D2D_BRUSH,
              IID_D2D_SOLID_BRUSH]
        }
        DWRITE_FACTORY => &[IID_IUNKNOWN, IID_DWRITE_FACTORY],
        s if (DWRITE_FORMATS..DWRITE_LAYOUTS).contains(&s) => {
            &[IID_IUNKNOWN, IID_DWRITE_TEXT_FORMAT]
        }
        s if (DWRITE_LAYOUTS..CLASS_FACTORIES).contains(&s) => {
            &[IID_IUNKNOWN, IID_DWRITE_TEXT_FORMAT,
              IID_DWRITE_TEXT_LAYOUT]
        }
        s if (CLASS_FACTORIES..DW_COLLECTION).contains(&s) => {
            &[IID_IUNKNOWN, IID_CLASS_FACTORY]
        }
        DW_COLLECTION => &[IID_IUNKNOWN, IID_DW_COLLECTION],
        s if (DW_FAMILIES..DW_FONT_LIST).contains(&s) => {
            &[IID_IUNKNOWN, IID_DW_FONT_LIST, IID_DW_FONT_FAMILY]
        }
        DW_FONT_LIST => &[IID_IUNKNOWN, IID_DW_FONT_LIST],
        s if (DW_FONTS..DW_FACES).contains(&s) => {
            &[IID_IUNKNOWN, IID_DW_FONT]
        }
        s if (DW_FACES..DW_LOCALIZED).contains(&s) => {
            &[IID_IUNKNOWN, IID_DW_FONT_FACE]
        }
        s if (DW_LOCALIZED..D2D_BITMAPS).contains(&s) => {
            &[IID_IUNKNOWN, IID_DW_LOCALIZED]
        }
        s if (D2D_BITMAPS..D2D_BITMAP_BRUSHES).contains(&s) => {
            &[IID_IUNKNOWN, IID_D2D_RESOURCE, IID_D2D_IMAGE,
              IID_D2D_BITMAP]
        }
        s if (D2D_BITMAP_BRUSHES..DXGI_SURFACE).contains(&s) => {
            &[IID_IUNKNOWN, IID_D2D_RESOURCE, IID_D2D_BRUSH,
              IID_D2D_BITMAP_BRUSH]
        }
        DXGI_SURFACE => &[IID_IUNKNOWN, IID_DXGI_OBJECT,
                          IID_DXGI_SURFACE],
        D2D_SURFACE_TARGET => &[IID_IUNKNOWN, IID_D2D_RESOURCE,
                                IID_D2D_RENDER_TARGET],
        D2D_BITMAP_TARGET => &[IID_IUNKNOWN, IID_D2D_RESOURCE,
                               IID_D2D_RENDER_TARGET,
                               IID_D2D_BITMAP_TARGET],
        s if (D2D_GEOMETRIES..D2D_GRADIENT_STOPS).contains(&s) => {
            match dx().gfx.geometries[s - D2D_GEOMETRIES].kind {
                GFX_GEOM_RECT => &[IID_IUNKNOWN, IID_D2D_RESOURCE,
                    IID_D2D_GEOMETRY, IID_D2D_RECT_GEOMETRY],
                GFX_GEOM_ROUNDED => &[IID_IUNKNOWN, IID_D2D_RESOURCE,
                    IID_D2D_GEOMETRY, IID_D2D_ROUNDED_GEOMETRY],
                GFX_GEOM_ELLIPSE => &[IID_IUNKNOWN, IID_D2D_RESOURCE,
                    IID_D2D_GEOMETRY, IID_D2D_ELLIPSE_GEOMETRY],
                GFX_GEOM_GROUP => &[IID_IUNKNOWN, IID_D2D_RESOURCE,
                    IID_D2D_GEOMETRY, IID_D2D_GEOMETRY_GROUP],
                GFX_GEOM_TRANSFORMED => &[IID_IUNKNOWN,
                    IID_D2D_RESOURCE, IID_D2D_GEOMETRY,
                    IID_D2D_TRANSFORMED_GEOMETRY],
                _ => &[IID_IUNKNOWN, IID_D2D_RESOURCE,
                    IID_D2D_GEOMETRY, IID_D2D_PATH_GEOMETRY],
            }
        }
        s if (D2D_GRADIENT_STOPS..D2D_GRADIENT_BRUSHES).contains(&s) => {
            &[IID_IUNKNOWN, IID_D2D_RESOURCE, IID_D2D_GRADIENT_STOPS]
        }
        s if (D2D_GRADIENT_BRUSHES..D2D_LAYERS).contains(&s) => {
            if dx().gfx.gradient_brushes[s - D2D_GRADIENT_BRUSHES]
                .radial
            {
                &[IID_IUNKNOWN, IID_D2D_RESOURCE, IID_D2D_BRUSH,
                  IID_D2D_RADIAL_BRUSH]
            } else {
                &[IID_IUNKNOWN, IID_D2D_RESOURCE, IID_D2D_BRUSH,
                  IID_D2D_LINEAR_BRUSH]
            }
        }
        s if (D2D_LAYERS..D2D_GEOMETRY_SINKS).contains(&s) => {
            &[IID_IUNKNOWN, IID_D2D_RESOURCE, IID_D2D_LAYER]
        }
        s if (D2D_GEOMETRY_SINKS..D2D_STROKE_STYLES).contains(&s) => {
            &[IID_IUNKNOWN, IID_D2D_SIMPLE_SINK,
              IID_D2D_GEOMETRY_SINK]
        }
        s if (D2D_STROKE_STYLES..OLE_STORAGES).contains(&s) => {
            &[IID_IUNKNOWN, IID_D2D_RESOURCE, IID_D2D_STROKE_STYLE]
        }
        s if (OLE_STORAGES..OLE_ENUM_STATS).contains(&s) => {
            &[IID_IUNKNOWN, IID_STORAGE]
        }
        s if (OLE_ENUM_STATS..OLE_DRAG_DATA).contains(&s) => {
            &[IID_IUNKNOWN, IID_ENUM_STATSTG]
        }
        s if (OLE_DRAG_DATA..OLE_DRAG_ENUMS).contains(&s) => {
            &[IID_IUNKNOWN, IID_DATA_OBJECT]
        }
        s if (OLE_DRAG_ENUMS..DX_COMPUTE_SHADERS).contains(&s) => {
            &[IID_IUNKNOWN, IID_ENUM_FORMAT_ETC]
        }
        s if s >= WIC_FACTORY && s < OLE_DATA => wic_supports(s),
        CLASS_FACTORY_WIC => &[IID_IUNKNOWN, IID_CLASS_FACTORY],
        _ => ole_supports(slot),
    };
    known.contains(iid)
}

/// The last release of a graphics object: its private-data
/// interface and its parent factory/adapter/format references go
/// back, and its bounded state is cleared for the next program.
/// A target going away with layers still pushed: the references
/// PushLayer took (mask, opacity brush, layer object) go back.
fn gfx_release_target_layers(process: usize, target: &GfxTarget) {
    for use_ in &target.layer_stack[..target.layer_depth.min(2)] {
        for held in [use_.mask, use_.opacity_brush, use_.layer] {
            if held != DX_NONE && dx().objects[held].used {
                dx_release(process, held);
            }
        }
        if use_.layer != DX_NONE
            && (D2D_LAYERS..D2D_GEOMETRY_SINKS).contains(&use_.layer)
        {
            dx().gfx.layers[use_.layer - D2D_LAYERS].in_use = false;
        }
    }
}

fn gfx_release(process: usize, slot: usize, object: DxObject) {
    let private = dx().gfx.private[slot];
    dx().gfx.private[slot] = NO_GFX_PRIVATE;
    if private.iface != DX_NONE && dx().objects[private.iface].used {
        dx_release(process, private.iface);
    }
    match slot {
        DXGI_FACTORY => {
            dx().gfx.dxgi_version = 0;
            dx().gfx.assoc_hwnd = 0;
            dx().gfx.assoc_flags = 0;
        }
        D2D_TARGET => {
            let held = dx().gfx.target;
            dx().gfx.target = NO_GFX_TARGET;
            gfx_release_target_layers(process, &held);
        }
        D2D_SURFACE_TARGET => {
            let held = dx().gfx.surface_target;
            let wic = held.wic_slot;
            dx().gfx.surface_target = NO_GFX_TARGET;
            gfx_release_target_layers(process, &held);
            if wic != DX_NONE && dx().objects[wic].used {
                dx_release(process, wic);
            }
            if held.kind == GFX_TARGET_SURFACE
                && dx().objects[DXGI_SURFACE].used
            {
                dx_release(process, DXGI_SURFACE);
            }
        }
        D2D_BITMAP_TARGET => {
            let held = dx().gfx.bitmap_target;
            dx().gfx.bitmap_target = NO_GFX_TARGET;
            gfx_release_target_layers(process, &held);
        }
        DXGI_SURFACE => {
            let texture = dx().gfx.surface.texture;
            dx().gfx.surface = NO_GFX_SURFACE;
            if texture != DX_NONE && dx().objects[texture].used {
                dx_release(process, texture);
            }
        }
        s if (D2D_BRUSHES..DWRITE_FACTORY).contains(&s) => {
            dx().gfx.brushes[s - D2D_BRUSHES] = NO_GFX_BRUSH;
        }
        s if (D2D_BITMAPS..D2D_BITMAP_BRUSHES).contains(&s) => {
            dx().gfx.bitmaps[s - D2D_BITMAPS] = NO_GFX_BITMAP;
        }
        s if (D2D_BITMAP_BRUSHES..DXGI_SURFACE).contains(&s) => {
            let held = dx().gfx.bitmap_brushes[s - D2D_BITMAP_BRUSHES].bitmap;
            dx().gfx.bitmap_brushes[s - D2D_BITMAP_BRUSHES] =
                NO_GFX_BITMAP_BRUSH;
            if held != DX_NONE && dx().objects[held].used {
                dx_release(process, held);
            }
        }
        s if (DW_FONTS..DW_FACES).contains(&s) => {
            dx().gfx.fonts[s - DW_FONTS] = NO_GFX_FONT;
        }
        s if (DW_FACES..DW_LOCALIZED).contains(&s) => {
            dx().gfx.faces[s - DW_FACES] = NO_GFX_FONT;
        }
        s if (DW_LOCALIZED..D2D_BITMAPS).contains(&s) => {
            dx().gfx.localized[s - DW_LOCALIZED] = NO_GFX_LOCALIZED;
        }
        s if (D2D_GEOMETRIES..D2D_GRADIENT_STOPS).contains(&s) => {
            let sources = dx().gfx.geometries[s - D2D_GEOMETRIES].sources;
            let count =
                dx().gfx.geometries[s - D2D_GEOMETRIES].source_count;
            dx().gfx.geometries[s - D2D_GEOMETRIES] = NO_GFX_GEOMETRY;
            for held in sources[..count.min(4)].iter().copied() {
                if held != DX_NONE && dx().objects[held].used {
                    dx_release(process, held);
                }
            }
        }
        s if (D2D_GRADIENT_STOPS..D2D_GRADIENT_BRUSHES).contains(&s) => {
            dx().gfx.gradient_stops[s - D2D_GRADIENT_STOPS] =
                NO_GFX_GRADIENT_STOPS;
        }
        s if (D2D_GRADIENT_BRUSHES..D2D_LAYERS).contains(&s) => {
            let held =
                dx().gfx.gradient_brushes[s - D2D_GRADIENT_BRUSHES]
                    .collection;
            dx().gfx.gradient_brushes[s - D2D_GRADIENT_BRUSHES] =
                NO_GFX_GRADIENT_BRUSH;
            if held != DX_NONE && dx().objects[held].used {
                dx_release(process, held);
            }
        }
        s if (D2D_LAYERS..D2D_GEOMETRY_SINKS).contains(&s) => {
            dx().gfx.layers[s - D2D_LAYERS] = NO_GFX_LAYER;
        }
        s if (D2D_GEOMETRY_SINKS..D2D_STROKE_STYLES).contains(&s) => {
            let sink = dx().gfx.sinks[s - D2D_GEOMETRY_SINKS];
            dx().gfx.sinks[s - D2D_GEOMETRY_SINKS] = NO_GFX_SINK;
            // A sink released before Close still ends the path:
            // what was written stands, the geometry is closed.
            if sink.geometry != DX_NONE
                && (D2D_GEOMETRIES..D2D_GRADIENT_STOPS)
                    .contains(&sink.geometry)
                && dx().objects[sink.geometry].used
                && dx().gfx.geometries[sink.geometry - D2D_GEOMETRIES]
                    .path_state == 1
            {
                dx().gfx.geometries[sink.geometry - D2D_GEOMETRIES]
                    .path_state = 2;
            }
        }
        s if (D2D_STROKE_STYLES..OLE_STORAGES).contains(&s) => {
            dx().gfx.stroke_styles[s - D2D_STROKE_STYLES] =
                NO_GFX_STROKE_STYLE;
        }
        s if (OLE_STORAGES..OLE_DRAG_DATA).contains(&s) => {
            ole_storage_release(slot)
        }
        s if (OLE_DRAG_DATA..DX_COMPUTE_SHADERS).contains(&s) => {
            drag_data_release(slot)
        }
        s if s >= WIC_FACTORY && s < OLE_DATA => wic_release(process, s),
        s if (OLE_DATA..CLASS_FACTORY_WIC).contains(&s) => {
            ole_release(process, s)
        }
        s if (DWRITE_FORMATS..DWRITE_LAYOUTS).contains(&s) => {
            dx().gfx.formats[s - DWRITE_FORMATS] = NO_GFX_FORMAT;
        }
        s if (DWRITE_LAYOUTS..CLASS_FACTORIES).contains(&s) => {
            dx().gfx.layouts[s - DWRITE_LAYOUTS] = NO_GFX_LAYOUT;
        }
        _ => {}
    }
    if object.resource != DX_NONE && dx().objects[object.resource].used {
        dx_release(process, object.resource);
    }
    // A layout also held the DirectWrite factory itself.
    if (DWRITE_LAYOUTS..CLASS_FACTORIES).contains(&slot)
        && dx().objects[DWRITE_FACTORY].used
    {
        dx_release(process, DWRITE_FACTORY);
    }
}

/// Claim the shared COM surface for this program, or say who holds
/// it.  DWM plain functions never claim it.
fn gfx_claim(process: usize) -> bool {
    match dx().owner {
        None => {
            dx().owner = Some(process);
            true
        }
        Some(owner) => owner == process,
    }
}

fn gfx_refused(what: &[u8]) -> u64 {
    serial::write(b"gfx: ");
    serial::write(what);
    serial::write(b" refused: the other program holds the COM surface\n");
    E_FAIL
}

/// Make (or re-reference) one singleton/bounded object, holding
/// its parent.  Returns its address.
fn gfx_make(process: usize, slot: usize, parent: usize) -> u64 {
    if dx().objects[slot].used {
        dx_addref(slot);
        return dx_address(slot);
    }
    let address = dx_make(process, slot, 0, 0, 0);
    dx().objects[slot].resource = parent;
    if parent != DX_NONE && dx().objects[parent].used {
        dx_addref(parent);
    }
    address
}

fn gfx_out(process: usize, at: u64, value: u64) -> bool {
    at != 0 && range_ok(process, at, 8, true) && dx_out(process, at, value)
}

fn gfx_put32(process: usize, at: u64, value: u32) -> bool {
    at != 0 && copy_to_user(process, at, &value.to_le_bytes())
}

fn gfx_get64(process: usize, at: u64) -> Option<u64> {
    let mut raw = [0u8; 8];
    (at != 0 && copy_from_user(process, at, &mut raw))
        .then(|| u64::from_le_bytes(raw))
}

fn gfx_get32(process: usize, at: u64) -> Option<u32> {
    let mut raw = [0u8; 4];
    (at != 0 && copy_from_user(process, at, &mut raw))
        .then(|| u32::from_le_bytes(raw))
}

// ---- fixed point: a program's floats, without the FPU ----------------------
// Coordinates, sizes and colours are carried at 1/256.  Parsing is
// checked whole: NaN, infinity and anything past the bound are
// refused, never clamped into a different picture silently (the
// one clamp is a colour component to 0..1, which is Direct2D's
// own rule for a colour).

fn gfx_fx(bits: u32) -> Option<i32> {
    let sign = if bits >> 31 != 0 { -1i64 } else { 1 };
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = (bits & 0x7f_ffff) as i64;
    if exp == 0xff {
        return None; // NaN or infinity
    }
    if exp == 0 {
        return Some(0); // zero or a denormal far below 1/256
    }
    // value = (1 + mant/2^23) * 2^(exp-127); fixed = value * 256.
    let shift = exp - 127 + 8 - 23;
    let full = (1i64 << 23) + mant;
    let fixed = if shift >= 0 {
        if shift > 24 {
            return None;
        }
        full.checked_shl(shift as u32)?
    } else if shift < -24 {
        0
    } else {
        (full + (1i64 << (-shift - 1))) >> (-shift)
    };
    let fixed = sign * fixed;
    if !(-2_000_000 * 256..=2_000_000 * 256).contains(&fixed) {
        return None;
    }
    Some(fixed as i32)
}

fn gfx_fx_at(process: usize, at: u64, offset: u64) -> Option<i32> {
    gfx_fx(gfx_get32(process, at.checked_add(offset)?)?)
}

/// A fixed-point value back to float bits, rounded to nearest.
fn gfx_float_bits(fixed: i64) -> u32 {
    if fixed == 0 {
        return 0;
    }
    let sign = if fixed < 0 { 1u32 << 31 } else { 0 };
    let mut value = fixed.unsigned_abs();
    // value is fixed/256; normalise to a 24-bit mantissa.
    let mut exp: i32 = -8;
    while value >= (1 << 24) {
        value = (value + 1) >> 1;
        exp += 1;
    }
    while value < (1 << 23) {
        value <<= 1;
        exp -= 1;
    }
    // value = 1.mantissa * 2^23, real = value/2^23 * 2^(exp+23).
    let biased = exp + 23 + 127;
    if !(1..255).contains(&biased) {
        return sign | 0x7f80_0000;
    }
    sign | ((biased as u32) << 23) | ((value as u32) & 0x7f_ffff)
}

fn gfx_color_at(process: usize, at: u64) -> Option<[u32; 4]> {
    let mut color = [0u32; 4];
    for (i, part) in color.iter_mut().enumerate() {
        *part = gfx_get32(process, at.checked_add((i * 4) as u64)?)?;
        gfx_fx(*part)?;
    }
    Some(color)
}

/// One colour component as 0..=255, Direct2D's clamp included.
fn gfx_component(bits: u32) -> u32 {
    // 0..=255: a full 1.0 component must not overflow its byte.
    gfx_fx(bits).map_or(0, |v| (v.clamp(0, 256) * 255 / 256) as u32)
}

fn gfx_rect_at(process: usize, at: u64) -> Option<[i32; 4]> {
    let mut rect = [0i32; 4];
    for (i, part) in rect.iter_mut().enumerate() {
        *part = gfx_fx_at(process, at, (i * 4) as u64)?;
    }
    Some(rect)
}

fn gfx_matrix_at(process: usize, at: u64) -> Option<[i32; 6]> {
    let mut matrix = [0i32; 6];
    for (i, part) in matrix.iter_mut().enumerate() {
        *part = gfx_fx_at(process, at, (i * 4) as u64)?;
    }
    Some(matrix)
}

fn gfx_put_matrix(process: usize, at: u64, matrix: [i32; 6]) -> bool {
    let mut raw = [0u8; 24];
    for (i, part) in matrix.iter().enumerate() {
        raw[i * 4..i * 4 + 4]
            .copy_from_slice(&gfx_float_bits(*part as i64).to_le_bytes());
    }
    at != 0 && copy_to_user(process, at, &raw)
}

/// Translation and positive scale only: a rotation or shear is
/// refused whole and the caller keeps the old transform, rather
/// than drawing a quietly wrong picture.
fn gfx_matrix_ok(matrix: [i32; 6]) -> bool {
    matrix[1] == 0 && matrix[2] == 0
        && (16..=16 * 256).contains(&matrix[0])
        && (16..=16 * 256).contains(&matrix[3])
}

fn gfx_apply(matrix: [i32; 6], x: i32, y: i32) -> (i32, i32) {
    (
        ((x as i64 * matrix[0] as i64) / 256) as i32 + matrix[4],
        ((y as i64 * matrix[3] as i64) / 256) as i32 + matrix[5],
    )
}

/// A brush/geometry/mask transform may rotate or shear: any
/// invertible affine matrix within bounds is real here, unlike
/// the target transform above.  Entries are 1/256 fixed point.
fn gfx_matrix_affine_ok(matrix: [i32; 6]) -> bool {
    if matrix[..4].iter().any(|v| v.abs() > 64 * 256)
        || matrix[4..].iter().any(|v| v.abs() > 8192 * 256)
    {
        return false;
    }
    let det = matrix[0] as i64 * matrix[3] as i64
        - matrix[1] as i64 * matrix[2] as i64;
    det.abs() >= 256
}

fn gfx_apply_affine(matrix: [i32; 6], x: i32, y: i32) -> (i32, i32) {
    (
        ((x as i64 * matrix[0] as i64 + y as i64 * matrix[2] as i64)
            / 256) as i32 + matrix[4],
        ((x as i64 * matrix[1] as i64 + y as i64 * matrix[3] as i64)
            / 256) as i32 + matrix[5],
    )
}

/// Inverse-apply an affine matrix; None when it does not invert.
fn gfx_unapply_affine(matrix: [i32; 6], x: i32, y: i32)
    -> Option<(i32, i32)>
{
    let det = matrix[0] as i64 * matrix[3] as i64
        - matrix[1] as i64 * matrix[2] as i64;
    if det.abs() < 256 {
        return None;
    }
    let (dx, dy) = ((x - matrix[4]) as i64, (y - matrix[5]) as i64);
    Some((
        ((dx * matrix[3] as i64 - dy * matrix[2] as i64) * 256 / det)
            as i32,
        ((dy * matrix[0] as i64 - dx * matrix[1] as i64) * 256 / det)
            as i32,
    ))
}

fn gfx_wide_string(process: usize, at: u64, out: &mut [u16]) -> Option<usize> {
    if at == 0 {
        return None;
    }
    user_wide_string(process, at, out)
}

fn gfx_put_wide(process: usize, at: u64, units: &[u16], capacity: usize) -> bool {
    if at == 0 || capacity == 0 {
        return false;
    }
    let n = units.len().min(capacity - 1);
    let mut raw = [0u8; 256];
    if n * 2 + 2 > raw.len() {
        return false;
    }
    for (i, unit) in units[..n].iter().enumerate() {
        raw[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
    }
    copy_to_user(process, at, &raw[..n * 2 + 2])
}

fn gfx_ascii_wide(text: &[u8], out: &mut [u16]) -> usize {
    let n = text.len().min(out.len());
    for i in 0..n {
        out[i] = text[i] as u16;
    }
    n
}

// ---- DXGI: the display Flow is actually driving ----------------------------

struct GfxDisplay {
    name: [u16; 128],
    vendor: u32,
    device: u32,
    revision: u32,
    dedicated: u64,
    flags: u32,
    luid: u64,
    width: u32,
    height: u32,
    presents: u64,
}

fn gfx_display() -> GfxDisplay {
    let (width, height) = gpu::screen_size();
    let virtio = gpu::status();
    let vga = gpu::vga_status();
    let (cards, card_count) = gpu::display_cards();
    let find_card = |bus: u8, device: u8, function: u8| {
        cards[..card_count].iter().find(|c| {
            c.bus == bus && c.device == device && c.function == function
        }).copied()
    };
    let mut name = [0u16; 128];
    let mut n = 0usize;
    let push = |text: &[u8], name: &mut [u16; 128], n: &mut usize| {
        for &byte in text {
            if *n < 127 {
                name[*n] = byte as u16;
                *n += 1;
            }
        }
    };
    let (vendor, device, revision, dedicated, flags, luid, presents) =
        if virtio.present {
            push(b"Flow VirtIO-GPU", &mut name, &mut n);
            let card = find_card(virtio.bus, virtio.device, virtio.function);
            if let Some(card) = card {
                push(b" (", &mut name, &mut n);
                push(gpu::vendor_name(card.vendor).as_bytes(), &mut name, &mut n);
                push(b")", &mut name, &mut n);
            }
            (
                card.map_or(0, |c| c.vendor as u32),
                card.map_or(0, |c| c.id as u32),
                card.map_or(0, |c| c.revision as u32),
                0, // system memory, no dedicated pool Flow can name
                0,
                ((virtio.bus as u64) << 16)
                    | ((virtio.device as u64) << 8)
                    | virtio.function as u64
                    | 1 << 32,
                virtio.presents,
            )
        } else if vga.present {
            let label: &[u8] = match vga.kind {
                1 => b"Flow QXL (VBE)",
                2 => b"Flow VMware SVGA II",
                _ => b"Flow Bochs VGA",
            };
            push(label, &mut name, &mut n);
            let card = find_card(vga.bus, vga.device, vga.function);
            if let Some(card) = card {
                push(b" (", &mut name, &mut n);
                push(gpu::vendor_name(card.vendor).as_bytes(), &mut name, &mut n);
                push(b")", &mut name, &mut n);
            }
            (
                card.map_or(0, |c| c.vendor as u32),
                card.map_or(0, |c| c.id as u32),
                vga.revision as u32,
                vga.vram,
                0,
                ((vga.bus as u64) << 16)
                    | ((vga.device as u64) << 8)
                    | vga.function as u64
                    | 1 << 32,
                vga.presents,
            )
        } else {
            push(b"Flow UEFI framebuffer (software)", &mut name, &mut n);
            (0, 0, 0, 0, 2, 1 << 32, 0) // DXGI_ADAPTER_FLAG_SOFTWARE
        };
    GfxDisplay {
        name, vendor, device, revision, dedicated, flags, luid,
        width, height, presents,
    }
}

fn gfx_mode(display: &GfxDisplay) -> [u8; 28] {
    // DXGI_MODE_DESC: width, height, refresh (unknown: 0/0, Flow
    // does not measure the panel), B8G8R8X8, scanline unspecified,
    // scaling centred.  One mode: the one on screen.
    let mut raw = [0u8; 28];
    raw[0..4].copy_from_slice(&display.width.to_le_bytes());
    raw[4..8].copy_from_slice(&display.height.to_le_bytes());
    raw[16..20].copy_from_slice(&88u32.to_le_bytes());
    raw[24..28].copy_from_slice(&1u32.to_le_bytes());
    raw
}

fn gfx_dxgi_create(process: usize, a: &[u64; 12], version: u32) -> u64 {
    // CreateDXGIFactory(riid, out) / CreateDXGIFactory1 /
    // CreateDXGIFactory2(flags, riid, out): flags must be zero,
    // Flow has no DXGI debug layer to enable.
    let (riid, out) = if version == 2 {
        if a[0] as u32 != 0 {
            serial::write(b"gfx: CreateDXGIFactory2 flags refused, no DXGI debug layer\n");
            return DXGI_ERROR_UNSUPPORTED;
        }
        (a[1], a[2])
    } else {
        (a[0], a[1])
    };
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    let Some(iid) = dx_iid(process, riid) else {
        return E_POINTER;
    };
    let want_version = if version == 0 { 0 } else { 1 };
    let supported = iid == IID_IUNKNOWN || iid == IID_DXGI_OBJECT
        || iid == IID_DXGI_FACTORY
        || (want_version == 1 && iid == IID_DXGI_FACTORY1);
    if !supported {
        return E_NOINTERFACE;
    }
    if !gfx_claim(process) {
        return gfx_refused(b"CreateDXGIFactory");
    }
    if dx().objects[DXGI_FACTORY].used && want_version > dx().gfx.dxgi_version {
        dx().gfx.dxgi_version = want_version;
    }
    let address = gfx_make(process, DXGI_FACTORY, DX_NONE);
    if dx().gfx.dxgi_version < want_version {
        dx().gfx.dxgi_version = want_version;
    }
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

fn gfx_dxgi_call(process: usize, operation: u64, slot: usize, a: &[u64; 12]) -> u64 {
    match operation {
        847 => { // CreateSwapChain(device, desc, out): windowed
            // on the program's own window, the GPUI-shaped start.
            if slot != DXGI_FACTORY {
                return E_INVALIDARG;
            }
            if a[3] == 0 || !range_ok(process, a[3], 8, true) {
                return E_POINTER;
            }
            gfx_out(process, a[3], 0);
            if dx_object(process, a[1]) != Some(DX_DEVICE)
                || !dx().objects[DX_DEVICE].used
            {
                serial::write(b"gfx: CreateSwapChain refused, not Flow's D3D11 device\n");
                return E_INVALIDARG;
            }
            if dx().objects[DX_SWAP].used {
                serial::write(b"gfx: CreateSwapChain refused, one swap chain at a time\n");
                return DXGI_ERROR_INVALID_CALL;
            }
            let mut desc = [0u8; 72];
            if a[2] == 0 || !copy_from_user(process, a[2], &mut desc) {
                return E_POINTER;
            }
            let gui = &state().gui;
            if word(&desc, 48) != HWND || !gui.exists {
                serial::write(b"gfx: CreateSwapChain refused, desc window is not the program window\n");
                return E_INVALIDARG; // the program's real window
            }
            let (mut width, mut height) = (dword(&desc, 0), dword(&desc, 4));
            if width == 0 {
                width = client_w_of(gui)
                    .clamp(1, GUI_BITMAP_STRIDE as i32) as u32;
            }
            if height == 0 {
                height = client_h_of(gui)
                    .clamp(1, GUI_BITMAP_H as i32) as u32;
            }
            let format = dword(&desc, 16);
            let usage = dword(&desc, 36);
            let buffers = dword(&desc, 40);
            let effect = dword(&desc, 60);
            let flags = dword(&desc, 64);
            if width > GUI_BITMAP_STRIDE as u32
                || height > GUI_BITMAP_H as u32
                || !matches!(format, 87 | DXGI_FORMAT_B8G8R8X8_UNORM)
                || dword(&desc, 20) != 0 // scanline ordering
                || dword(&desc, 24) != 0 // scaling
                || dword(&desc, 28) != 1 // samples
                || dword(&desc, 32) != 0 // quality
                || usage & DXGI_USAGE_RENDER_TARGET_OUTPUT == 0
                || usage & !(DXGI_USAGE_RENDER_TARGET_OUTPUT | 0x10) != 0
                || !(1..=2).contains(&buffers)
                || dword(&desc, 56) != 1 // windowed only here
                || !matches!(effect, 0 | 1 | 3 | 4)
                || flags & !0x2 != 0
            {
                serial::write(b"gfx: CreateSwapChain refused, shape Flow does not do (windowed B8G8R8A8/X8, 1-2 buffers, discard/sequential/flip)\n");
                return E_INVALIDARG;
            }
            let Some(back) = (DX_TEXTURES..DX_VIEWS)
                .find(|&t| !dx().objects[t].used)
            else {
                return E_OUTOFMEMORY;
            };
            let resource = dx_gpu(
                process,
                gpu::OP_CREATE,
                dx_args(&[dx().context as u64, width as u64,
                          height as u64, 2]),
            );
            if resource <= 0 {
                return if resource == -4 { E_OUTOFMEMORY } else { E_FAIL };
            }
            dx().hwnd = HWND;
            dx().presents = 0;
            dx().swap_windowed = true;
            dx().swap_format = format;
            dx().swap_buffers = buffers;
            dx().swap_effect = effect;
            dx().swap_flags = flags;
            dx().back_buffer = back;
            dx_make(process, back, resource, width, height);
            dx().objects[back].bind = D3D11_BIND_RENDER_TARGET;
            dx().objects[back].format = format;
            let swap = dx_make(process, DX_SWAP, 0, width, height);
            // The swap chain holds its buffer; both hold the device.
            dx_addref(DX_DEVICE);
            dx_addref(DX_DEVICE);
            gfx_out(process, a[3], swap);
            serial::write(b"gfx: windowed swap chain ");
            serial::num(width as u64);
            serial::write(b"x");
            serial::num(height as u64);
            serial::write(b" on the program window, buffers=");
            serial::num(buffers as u64);
            serial::write(b"\n");
            S_OK
        }
        500 | 501 => { // EnumAdapters / EnumAdapters1(index, out)
            if a[2] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[2], 0);
            if a[1] as u32 != 0 {
                return DXGI_ERROR_NOT_FOUND;
            }
            let address = gfx_make(process, DXGI_ADAPTER, DXGI_FACTORY);
            if gfx_out(process, a[2], address) { S_OK } else { E_POINTER }
        }
        502 => 1, // IsCurrent: the one adapter never goes stale
        503 => { // MakeWindowAssociation(hwnd, flags)
            let flags = a[2] as u32;
            if flags & !0x7 != 0 {
                return E_INVALIDARG;
            }
            dx().gfx.assoc_hwnd = a[1];
            dx().gfx.assoc_flags = flags;
            S_OK
        }
        504 => { // GetWindowAssociation(out)
            if gfx_out(process, a[1], dx().gfx.assoc_hwnd) {
                S_OK
            } else {
                E_POINTER
            }
        }
        505 => { // EnumOutputs(index, out)
            if a[2] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[2], 0);
            if a[1] as u32 != 0 {
                return DXGI_ERROR_NOT_FOUND;
            }
            let address = gfx_make(process, DXGI_OUTPUT, DXGI_ADAPTER);
            if gfx_out(process, a[2], address) { S_OK } else { E_POINTER }
        }
        506 | 507 => { // GetDesc / GetDesc1(desc)
            let display = gfx_display();
            let size = if operation == 506 { 304 } else { 312 };
            if a[1] == 0 || !range_ok(process, a[1], size, true) {
                return E_POINTER;
            }
            let mut raw = [0u8; 312];
            for (i, unit) in display.name.iter().enumerate() {
                raw[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
            }
            raw[256..260].copy_from_slice(&display.vendor.to_le_bytes());
            raw[260..264].copy_from_slice(&display.device.to_le_bytes());
            // SubSysId stays zero: Flow does not read it.
            raw[268..272].copy_from_slice(&display.revision.to_le_bytes());
            raw[272..280].copy_from_slice(&display.dedicated.to_le_bytes());
            // DedicatedSystemMemory and SharedSystemMemory stay
            // zero: there is no named pool to report.
            raw[296..304].copy_from_slice(&display.luid.to_le_bytes());
            if operation == 507 {
                raw[304..308].copy_from_slice(&display.flags.to_le_bytes());
            }
            if copy_to_user(process, a[1], &raw[..size as usize]) {
                S_OK
            } else {
                E_POINTER
            }
        }
        508 => { // CheckInterfaceSupport(riid, umd version)
            serial::write(b"gfx: IDXGIAdapter::CheckInterfaceSupport refused, Flow's D3D11 device does not bind an adapter\n");
            DXGI_ERROR_UNSUPPORTED
        }
        509 => { // IDXGIOutput::GetDesc(desc)
            let display = gfx_display();
            if a[1] == 0 || !range_ok(process, a[1], 96, true) {
                return E_POINTER;
            }
            let mut raw = [0u8; 96];
            let mut device_name = [0u16; 32];
            let n = gfx_ascii_wide(b"\\\\.\\DISPLAY1", &mut device_name);
            for i in 0..n {
                raw[i * 2..i * 2 + 2]
                    .copy_from_slice(&device_name[i].to_le_bytes());
            }
            raw[64..68].copy_from_slice(&0i32.to_le_bytes());
            raw[68..72].copy_from_slice(&0i32.to_le_bytes());
            raw[72..76].copy_from_slice(&(display.width as i32).to_le_bytes());
            raw[76..80].copy_from_slice(&(display.height as i32).to_le_bytes());
            raw[80..84].copy_from_slice(&1u32.to_le_bytes()); // attached
            raw[84..88].copy_from_slice(&1u32.to_le_bytes()); // identity
            // Monitor stays NULL: Flow has no HMONITOR surface.
            if copy_to_user(process, a[1], &raw) { S_OK } else { E_POINTER }
        }
        510 => { // GetDisplayModeList(format, flags, count, modes)
            let format = a[1] as u32;
            let flags = a[2] as u32;
            if flags & !0x3 != 0 {
                return E_INVALIDARG;
            }
            if !matches!(format, 0 | 28 | 87 | 88) {
                return DXGI_ERROR_UNSUPPORTED;
            }
            let Some(capacity) = gfx_get32(process, a[3]) else {
                return E_POINTER;
            };
            if a[4] != 0 {
                if capacity == 0 {
                    return E_INVALIDARG;
                }
                let display = gfx_display();
                if !copy_to_user(process, a[4], &gfx_mode(&display)) {
                    return E_POINTER;
                }
            }
            if gfx_put32(process, a[3], 1) { S_OK } else { E_POINTER }
        }
        511 => { // FindClosestMatchingMode(match, closest, concerned)
            if a[1] == 0 || a[2] == 0 {
                return E_POINTER;
            }
            if a[3] != 0 && a[3] != dx_address(DXGI_OUTPUT) {
                return E_INVALIDARG;
            }
            let format = gfx_get32(process, a[1] + 16).unwrap_or(0);
            if !matches!(format, 0 | 28 | 87 | 88) {
                return DXGI_ERROR_UNSUPPORTED;
            }
            let display = gfx_display();
            if copy_to_user(process, a[2], &gfx_mode(&display)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        512 => gfx_wait_tick(), // WaitForVBlank
        513 => { // GetFrameStatistics(stats)
            if a[1] == 0 || !range_ok(process, a[1], 40, true) {
                return E_POINTER;
            }
            let display = gfx_display();
            let now = TICKS.load(Ordering::SeqCst) * 100_000;
            let mut raw = [0u8; 40];
            raw[0..4].copy_from_slice(&(display.presents as u32).to_le_bytes());
            raw[4..8].copy_from_slice(&(display.presents as u32).to_le_bytes());
            raw[8..12].copy_from_slice(&(display.presents as u32).to_le_bytes());
            raw[16..24].copy_from_slice(&now.to_le_bytes());
            raw[24..32].copy_from_slice(&now.to_le_bytes());
            if copy_to_user(process, a[1], &raw) { S_OK } else { E_POINTER }
        }
        514 => { // GetParent(riid, out)
            if a[2] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[2], 0);
            let parent = match slot {
                DXGI_ADAPTER => DXGI_FACTORY,
                DXGI_OUTPUT => DXGI_ADAPTER,
                _ => DX_NONE,
            };
            if parent == DX_NONE || !dx().objects[parent].used {
                return E_NOINTERFACE;
            }
            let Some(iid) = dx_iid(process, a[1]) else {
                return E_POINTER;
            };
            if !gfx_supports(parent, &iid) {
                return E_NOINTERFACE;
            }
            dx_addref(parent);
            if gfx_out(process, a[2], dx_address(parent)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        515 => { // SetPrivateData(guid, size, data)
            let Some(guid) = dx_iid(process, a[1]) else {
                return E_POINTER;
            };
            let size = a[2] as u32 as usize;
            if size > 64 {
                serial::write(b"gfx: SetPrivateData over 64 bytes refused\n");
                return E_INVALIDARG;
            }
            let old = dx().gfx.private[slot];
            if old.iface != DX_NONE && dx().objects[old.iface].used {
                dx().gfx.private[slot] = NO_GFX_PRIVATE;
                dx_release(process, old.iface);
            }
            let mut entry = NO_GFX_PRIVATE;
            entry.used = true;
            entry.guid = guid;
            entry.len = size;
            if size > 0 && !copy_from_user(process, a[3], &mut entry.data[..size]) {
                return E_POINTER;
            }
            dx().gfx.private[slot] = entry;
            S_OK
        }
        516 => { // GetPrivateData(guid, size in/out, data)
            let Some(guid) = dx_iid(process, a[1]) else {
                return E_POINTER;
            };
            let Some(capacity) = gfx_get32(process, a[2]) else {
                return E_POINTER;
            };
            let entry = dx().gfx.private[slot];
            if !entry.used || entry.guid != guid {
                gfx_put32(process, a[2], 0);
                return DXGI_ERROR_NOT_FOUND;
            }
            if entry.iface != DX_NONE {
                if capacity < 8 {
                    gfx_put32(process, a[2], 8);
                    return DXGI_ERROR_UNSUPPORTED;
                }
                if !gfx_out(process, a[3], dx_address(entry.iface)) {
                    return E_POINTER;
                }
                dx_addref(entry.iface);
                gfx_put32(process, a[2], 8);
                return S_OK;
            }
            if (capacity as usize) < entry.len {
                gfx_put32(process, a[2], entry.len as u32);
                return DXGI_ERROR_UNSUPPORTED;
            }
            if entry.len > 0
                && !copy_to_user(process, a[3], &entry.data[..entry.len])
            {
                return E_POINTER;
            }
            gfx_put32(process, a[2], entry.len as u32);
            S_OK
        }
        517 => { // SetPrivateDataInterface(guid, unknown)
            let Some(guid) = dx_iid(process, a[1]) else {
                return E_POINTER;
            };
            let old = dx().gfx.private[slot];
            if old.iface != DX_NONE && dx().objects[old.iface].used {
                dx().gfx.private[slot] = NO_GFX_PRIVATE;
                dx_release(process, old.iface);
            }
            if a[2] == 0 {
                dx().gfx.private[slot] = NO_GFX_PRIVATE;
                return S_OK;
            }
            let Some(target) = dx_object(process, a[2]) else {
                serial::write(b"gfx: SetPrivateDataInterface refused, not a Flow COM object\n");
                return E_INVALIDARG;
            };
            dx_addref(target);
            let mut entry = NO_GFX_PRIVATE;
            entry.used = true;
            entry.guid = guid;
            entry.iface = target;
            dx().gfx.private[slot] = entry;
            S_OK
        }
        _ => E_NOTIMPL,
    }
}

/// Wait one PIT tick (10 ms) through the same ring-3 wait the
/// Sleep path uses: the call repeats until its deadline, so the
/// program really waits instead of being told it did.
fn gfx_wait_tick() -> u64 {
    let state = state();
    let me = caller();
    let now = TICKS.load(Ordering::SeqCst);
    let wait = state.waits[me];
    if !(wait.active && wait.kind == 2 && wait.timeout == 10) {
        state.waits[me] = WaitState {
            active: true, kind: 2, handle: 0, handles: [0; 16],
            handle_count: 0, wait_all: false, timeout: 10,
            deadline: now + 1, infinite: false,
            ..NO_WAIT
        };
        return RING3_WAIT;
    }
    if now >= wait.deadline {
        state.waits[me] = NO_WAIT;
        return S_OK;
    }
    RING3_WAIT
}

// ---- DWM: composition Flow really does -------------------------------------

fn gfx_dwm_call(process: usize, state: &mut State, operation: u64, a: &[u64; 12]) -> u64 {
    match operation {
        405 => { // DwmIsCompositionEnabled(out)
            if gfx_put32(process, a[0], 1) { S_OK } else { E_POINTER }
        }
        406 | 407 => gfx_dwm_attribute(process, operation == 407, a),
        408 => { // DwmExtendFrameIntoClientArea(hwnd, margins)
            if a[0] != HWND || !state.gui.exists {
                return E_INVALIDARG;
            }
            let mut margins = [0i32; 4];
            for (i, margin) in margins.iter_mut().enumerate() {
                let Some(raw) = gfx_get32(process, a[1] + (i * 4) as u64) else {
                    return E_POINTER;
                };
                *margin = raw as i32;
                if *margin < -1 || *margin > 512 {
                    return E_INVALIDARG;
                }
            }
            state.gui.dwm_margins = margins;
            state.gui.generation += 1;
            S_OK
        }
        409 => { // DwmFlush: the next composition tick boundary
            let result = gfx_wait_tick();
            if result == S_OK {
                dx().gfx.dwm_flushes += 1;
            }
            result
        }
        410 => { // DwmGetCompositionTimingInfo
            serial::write(b"gfx: DwmGetCompositionTimingInfo refused, Flow does not expose present timing\n");
            E_NOTIMPL
        }
        411 => { // DwmEnableBlurBehindWindow(hwnd, blurbehind)
            if a[0] != HWND || !state.gui.exists {
                return E_INVALIDARG;
            }
            let Some(flags) = gfx_get32(process, a[1]) else {
                return E_POINTER;
            };
            if flags & 0x2 != 0 {
                let region = gfx_get64(process, a[1] + 8).unwrap_or(0);
                if region != 0 {
                    serial::write(b"gfx: DwmEnableBlurBehindWindow region refused, blur is whole-frame\n");
                    return E_NOTIMPL;
                }
            }
            if flags & 0x1 != 0 {
                let enable = gfx_get32(process, a[1] + 4).unwrap_or(0);
                state.gui.dwm_blur = enable != 0;
                state.gui.generation += 1;
            }
            S_OK
        }
        412 => { // DwmGetColorizationColor(out, opaque)
            if !gfx_put32(process, a[0], 0xff2e_a8ff) {
                return E_POINTER;
            }
            if a[1] != 0 && !gfx_put32(process, a[1], 1) {
                return E_POINTER;
            }
            S_OK
        }
        _ => E_NOTIMPL,
    }
}

fn gfx_dwm_attribute(process: usize, set: bool, a: &[u64; 12]) -> u64 {
    let state = state();
    if a[0] != HWND || !state.gui.exists {
        return E_INVALIDARG;
    }
    let attribute = a[1] as u32;
    let at = a[2];
    let size = a[3] as u32;
    let rect_attr = matches!(attribute, 5 | 9);
    if size != if rect_attr { 16 } else { 4 } {
        return E_INVALIDARG;
    }
    if set {
        let Some(value) = gfx_get32(process, at) else {
            return E_POINTER;
        };
        let gui = &mut state.gui;
        match attribute {
            2 if value <= 2 => gui.dwm_attrs[2] = value,
            3 | 11 | 12 => gui.dwm_attrs[attribute as usize] = (value != 0) as u32,
            8 if value <= 2 => gui.dwm_attrs[8] = value,
            13 if value == 0 => {}
            13 => {
                serial::write(b"gfx: DWMWA_CLOAK refused, Flow does not cloak windows\n");
                return E_NOTIMPL;
            }
            20 => gui.dwm_dark = value != 0,
            33 if value <= 3 => gui.dwm_corner = value,
            34 | 35 | 36 => {
                let bit = [4u32, 1, 2][(attribute - 34) as usize];
                if value == 0xffff_ffff {
                    gui.dwm_colors &= !bit;
                } else {
                    match attribute {
                        34 => gui.dwm_border = value,
                        35 => gui.dwm_caption = value,
                        _ => gui.dwm_text = value,
                    }
                    gui.dwm_colors |= bit;
                }
            }
            _ => {
                serial::write(b"gfx: DwmSetWindowAttribute refused for attribute ");
                serial::num(attribute as u64);
                serial::write(b"\n");
                return E_INVALIDARG;
            }
        }
        gui.generation += 1;
        return S_OK;
    }
    let gui = &state.gui;
    if rect_attr {
        let rect: [i32; 4] = if attribute == 5 {
            // The real caption buttons: three circles at the left.
            [12, 17, 90, 31]
        } else {
            [gui.x, gui.y, gui.x + gui.w, gui.y + gui.h]
        };
        let mut raw = [0u8; 16];
        for (i, part) in rect.iter().enumerate() {
            raw[i * 4..i * 4 + 4].copy_from_slice(&part.to_le_bytes());
        }
        return if at != 0 && copy_to_user(process, at, &raw) {
            S_OK
        } else {
            E_POINTER
        };
    }
    let value = match attribute {
        1 => 1,  // non-client rendering is on: Flow draws the frame
        2 => gui.dwm_attrs[2],
        3 => gui.dwm_attrs[3],
        4 => 0,  // the program does not paint the non-client area
        6 => 0,  // frame layout is left-to-right
        7 | 10 => 0, // no iconic representation or bitmap
        8 => gui.dwm_attrs[8],
        11 => gui.dwm_attrs[11],
        12 => gui.dwm_attrs[12],
        13 | 14 => 0, // never cloaked
        15 | 16 | 17 => 0,
        20 => gui.dwm_dark as u32,
        33 => gui.dwm_corner,
        34 => if gui.dwm_colors & 4 != 0 { gui.dwm_border } else { 0xffff_ffff },
        35 => if gui.dwm_colors & 1 != 0 { gui.dwm_caption } else { 0xffff_ffff },
        36 => if gui.dwm_colors & 2 != 0 { gui.dwm_text } else { 0xffff_ffff },
        37 => 1, // visible frame border thickness
        _ => {
            serial::write(b"gfx: DwmGetWindowAttribute refused for attribute ");
            serial::num(attribute as u64);
            serial::write(b"\n");
            return E_INVALIDARG;
        }
    };
    if gfx_put32(process, at, value) { S_OK } else { E_POINTER }
}

// ---- COM class factories ----------------------------------------------------

fn gfx_factory_slot(clsid: &[u8; 16]) -> Option<(usize, usize)> {
    // (factory object slot, class-factory object slot)
    if *clsid == IID_D2D_FACTORY {
        Some((D2D_FACTORY, CLASS_FACTORIES))
    } else if *clsid == IID_DWRITE_FACTORY {
        Some((DWRITE_FACTORY, CLASS_FACTORIES + 1))
    } else if *clsid == CLSID_WIC_FACTORY {
        Some((WIC_FACTORY, CLASS_FACTORY_WIC))
    } else {
        None
    }
}

fn gfx_make_factory(process: usize, slot: usize) -> u64 {
    if slot == D2D_FACTORY && !dx().objects[slot].used {
        dx().gfx.d2d_type = 0;
        dx().gfx.d2d_debug = 0;
    }
    if slot == DWRITE_FACTORY && !dx().objects[slot].used {
        dx().gfx.dwrite_type = 0;
    }
    gfx_make(process, slot, DX_NONE)
}

fn gfx_co_create(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    // CoCreateInstance(clsid, outer, context, riid, out)
    if a[4] == 0 {
        return E_POINTER;
    }
    gfx_out(process, a[4], 0);
    if state.com_count == 0 {
        return CO_E_NOTINITIALIZED;
    }
    let Some(clsid) = dx_iid(process, a[0]) else {
        return E_POINTER;
    };
    let Some((factory, _)) = gfx_factory_slot(&clsid) else {
        serial::write(b"gfx: CoCreateInstance refused, class not registered\n");
        return REGDB_E_CLASSNOTREG;
    };
    if a[1] != 0 {
        return CLASS_E_NOAGGREGATION;
    }
    if a[2] as u32 & 0x1 == 0 {
        // CLSCTX_INPROC_SERVER is the only server Flow has.
        serial::write(b"gfx: CoCreateInstance refused, only in-process servers exist\n");
        return REGDB_E_CLASSNOTREG;
    }
    let Some(iid) = dx_iid(process, a[3]) else {
        return E_POINTER;
    };
    if !gfx_supports(factory, &iid) {
        return E_NOINTERFACE;
    }
    if !gfx_claim(process) {
        return gfx_refused(b"CoCreateInstance");
    }
    let address = gfx_make_factory(process, factory);
    if gfx_out(process, a[4], address) { S_OK } else { E_POINTER }
}

fn gfx_get_class_object(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    // CoGetClassObject(clsid, context, reserved, riid, out)
    if a[4] == 0 {
        return E_POINTER;
    }
    gfx_out(process, a[4], 0);
    if state.com_count == 0 {
        return CO_E_NOTINITIALIZED;
    }
    let Some(clsid) = dx_iid(process, a[0]) else {
        return E_POINTER;
    };
    let Some((_, class_slot)) = gfx_factory_slot(&clsid) else {
        serial::write(b"gfx: CoGetClassObject refused, class not registered\n");
        return REGDB_E_CLASSNOTREG;
    };
    if a[1] as u32 & 0x1 == 0 {
        return REGDB_E_CLASSNOTREG;
    }
    let Some(iid) = dx_iid(process, a[3]) else {
        return E_POINTER;
    };
    if iid != IID_IUNKNOWN && iid != IID_CLASS_FACTORY {
        return E_NOINTERFACE;
    }
    if !gfx_claim(process) {
        return gfx_refused(b"CoGetClassObject");
    }
    let address = gfx_make(process, class_slot, DX_NONE);
    if gfx_out(process, a[4], address) { S_OK } else { E_POINTER }
}

fn gfx_class_call(process: usize, operation: u64, slot: usize, a: &[u64; 12]) -> u64 {
    match operation {
        630 => { // IClassFactory::CreateInstance(outer, riid, out)
            if a[3] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[3], 0);
            if a[1] != 0 {
                return CLASS_E_NOAGGREGATION;
            }
            let factory = if slot == CLASS_FACTORIES {
                D2D_FACTORY
            } else if slot == CLASS_FACTORY_WIC {
                WIC_FACTORY
            } else {
                DWRITE_FACTORY
            };
            let Some(iid) = dx_iid(process, a[2]) else {
                return E_POINTER;
            };
            if !gfx_supports(factory, &iid) {
                return E_NOINTERFACE;
            }
            let address = gfx_make_factory(process, factory);
            if gfx_out(process, a[3], address) { S_OK } else { E_POINTER }
        }
        631 => { // LockServer(lock)
            if a[1] != 0 {
                dx().gfx.class_lock += 1;
            } else {
                dx().gfx.class_lock -= 1;
            }
            S_OK
        }
        _ => E_NOTIMPL,
    }
}

// ---- DirectWrite: Flow's font, measured as drawn ---------------------------

fn gfx_cell(size_bits: u32) -> Option<i32> {
    let fixed = gfx_fx(size_bits)?;
    let cell = (fixed + 128) / 256;
    (6..=72).contains(&cell).then_some(cell)
}

/// Does this requested family name ask for a monospace face?
/// ASCII case-insensitive substring, as family names are.
fn gfx_family_is_mono(family: &[u16]) -> bool {
    let has = |needle: &[u8]| {
        family.windows(needle.len()).any(|w| {
            w.iter().zip(needle.iter()).all(|(a, b)| {
                *a < 128 && (*a as u8).to_ascii_lowercase() == *b
            })
        })
    };
    has(b"mono") || has(b"consola") || has(b"courier")
        || has(b"cascadia") || has(b"code")
}

fn gfx_font(format: &GfxTextFormat, layout: Option<&GfxTextLayout>) -> GdiObject {
    let weight = layout.map_or(0, |l| l.weight);
    let weight = if weight != 0 { weight } else { format.weight };
    let style = layout.map_or(0, |l| l.style);
    let style = if layout.is_some_and(|l| l.style != 0 || l.weight != 0) {
        style
    } else {
        format.style
    };
    let size = layout.map_or(0, |l| l.size);
    let size = if size != 0 { size } else { format.size };
    let family = layout.filter(|l| l.family_len > 0)
        .map_or(&format.family[..format.family_len], |l| &l.family[..l.family_len]);
    // Internal font fallback, one rule for measuring and
    // drawing alike: a mono-named family (Consolas, Courier,
    // Cascadia, monospace, anything with Mono) uses Flow Mono
    // for Latin/digits and Flow Sans for Arabic (wide_glyph
    // picks the Arabic face without the mono bit); every other
    // requested family -- carried or absent, Segoe UI included
    // -- uses Flow Sans.  No absent font is invented: the
    // collection still says Segoe UI is not there.
    let mono = gfx_family_is_mono(family);
    let mut flags = 0;
    if weight >= 600 {
        flags |= FONT_BOLD;
    }
    if style != 0 {
        flags |= FONT_ITALIC;
    }
    if layout.is_some_and(|l| l.underline) {
        flags |= FONT_UNDERLINE;
    }
    if layout.is_some_and(|l| l.strike) {
        flags |= FONT_STRIKE;
    }
    if mono {
        flags |= FONT_MONO;
    }
    font_object(gfx_cell(size).unwrap_or(16), flags)
}

fn gfx_line_rtl(format: &GfxTextFormat, units: &[u16]) -> bool {
    if format.reading == 1 {
        return true;
    }
    // The first strong character decides, as in bidi layout.
    for &c in units {
        if (0x0621..=0x064a).contains(&c) {
            return true;
        }
        if (0x41..=0x5a).contains(&c) || (0x61..=0x7a).contains(&c) {
            return false;
        }
    }
    false
}

fn gfx_line_height(format: &GfxTextFormat, layout: Option<&GfxTextLayout>,
                   text: &[u16]) -> i32 {
    if format.line_method == 1 {
        if let Some(spacing) = gfx_fx(format.line_spacing) {
            let px = (spacing + 128) / 256;
            if (1..=512).contains(&px) {
                return px;
            }
        }
    }
    let cell = gfx_font(format, layout).width;
    if text.iter().any(|&c| c >= 128) {
        cell + cell / 2
    } else {
        cell + cell / 4
    }
}

struct GfxLines {
    lines: [(usize, usize, i32); 32],
    count: usize,
    width: i32,
    height: i32,
    line_h: i32,
}

/// Break text into lines exactly as it will be drawn: explicit
/// newlines, then word wrap (or character wrap for the emergency
/// and character modes) inside the layout width.  Widths are the
/// drawn glyph advances at the format's size, in DIPs.
fn gfx_lines(format: &GfxTextFormat, layout: Option<&GfxTextLayout>,
             text: &[u16], max_w: Option<i32>) -> GfxLines {
    let font = gfx_font(format, layout);
    let line_h = gfx_line_height(format, layout, text);
    let mut out = GfxLines {
        lines: [(0, 0, 0); 32], count: 0, width: 0,
        height: 0, line_h,
    };
    let wrap = format.wrap != 1 && max_w.is_some_and(|w| w > 0);
    let char_wrap = matches!(format.wrap, 2 | 4);
    let push = |out: &mut GfxLines, start: usize, end: usize| {
        let width = wide_width(font, &text[start..end],
                               gfx_line_rtl(format, &text[start..end]));
        if out.count < out.lines.len() {
            out.lines[out.count] = (start, end, width);
        }
        out.count += 1;
        out.width = out.width.max(width);
    };
    let mut p = 0usize;
    loop {
        let end = text[p..].iter().position(|&c| c == 0x0a)
            .map_or(text.len(), |i| p + i);
        if !wrap || end == p {
            push(&mut out, p, end);
        } else {
            let limit = max_w.unwrap_or(i32::MAX);
            let mut start = p;
            while start < end {
                if start > p {
                    while start < end && text[start] == 0x20 {
                        start += 1;
                    }
                }
                if start >= end {
                    break;
                }
                let rtl = gfx_line_rtl(format, &text[start..end]);
                let mut e = start;
                while e < end
                    && wide_width(font, &text[start..=e], rtl) <= limit
                {
                    e += 1;
                }
                if e == start {
                    e = start + 1;
                }
                if e < end && !char_wrap && text[e] != 0x20 {
                    if let Some(sp) = text[start..e].iter()
                        .rposition(|&c| c == 0x20)
                    {
                        if sp > 0 {
                            e = start + sp;
                        }
                    }
                }
                push(&mut out, start, e);
                start = e;
            }
        }
        if end >= text.len() {
            break;
        }
        p = end + 1;
        if p > text.len() {
            break;
        }
        if p == text.len() {
            push(&mut out, p, p);
            break;
        }
    }
    out.height = out.count as i32 * line_h;
    out
}

fn gfx_format_of(slot: usize) -> Option<GfxTextFormat> {
    if (DWRITE_FORMATS..DWRITE_LAYOUTS).contains(&slot) {
        Some(dx().gfx.formats[slot - DWRITE_FORMATS])
    } else if (DWRITE_LAYOUTS..CLASS_FACTORIES).contains(&slot) {
        Some(dx().gfx.layouts[slot - DWRITE_LAYOUTS].format)
    } else {
        None
    }
}

fn gfx_format_store(slot: usize, format: GfxTextFormat) {
    if (DWRITE_FORMATS..DWRITE_LAYOUTS).contains(&slot) {
        dx().gfx.formats[slot - DWRITE_FORMATS] = format;
    } else if (DWRITE_LAYOUTS..CLASS_FACTORIES).contains(&slot) {
        dx().gfx.layouts[slot - DWRITE_LAYOUTS].format = format;
    }
}

fn gfx_dwrite_create_format(process: usize, a: &[u64; 12]) -> u64 {
    // CreateTextFormat(family, collection, weight, style, stretch,
    // size, locale, out)
    if a[8] == 0 {
        return E_POINTER;
    }
    gfx_out(process, a[8], 0);
    if a[2] != 0 && dx_object(process, a[2]) != Some(DW_COLLECTION) {
        serial::write(b"gfx: CreateTextFormat refused, not Flow's font collection\n");
        return E_INVALIDARG;
    }
    let mut format = NO_GFX_FORMAT;
    let Some(family_len) = gfx_wide_string(process, a[1], &mut format.family)
    else {
        return E_INVALIDARG;
    };
    format.family_len = family_len;
    if a[7] != 0 {
        let Some(locale_len) = gfx_wide_string(process, a[7], &mut format.locale)
        else {
            return E_INVALIDARG;
        };
        format.locale_len = locale_len;
    }
    format.weight = a[3] as u32;
    format.style = a[4] as u32;
    format.stretch = a[5] as u32;
    format.size = a[6] as u32;
    if !(100..=1000).contains(&format.weight)
        || format.style > 2
        || !(1..=9).contains(&format.stretch)
        || gfx_cell(format.size).is_none()
    {
        return E_INVALIDARG;
    }
    let Some(slot) = (DWRITE_FORMATS..DWRITE_LAYOUTS)
        .find(|&s| !dx().objects[s].used)
    else {
        serial::write(b"gfx: CreateTextFormat refused, two formats at a time\n");
        return E_OUTOFMEMORY;
    };
    dx().gfx.formats[slot - DWRITE_FORMATS] = format;
    let address = gfx_make(process, slot, DWRITE_FACTORY);
    if gfx_out(process, a[8], address) { S_OK } else { E_POINTER }
}

fn gfx_dwrite_create_layout(process: usize, a: &[u64; 12]) -> u64 {
    // CreateTextLayout(text, length, format, max width, max
    // height, out)
    if a[6] == 0 {
        return E_POINTER;
    }
    gfx_out(process, a[6], 0);
    let Some(format_slot) = dx_object(process, a[3])
        .filter(|s| (DWRITE_FORMATS..DWRITE_LAYOUTS).contains(s))
    else {
        return E_INVALIDARG;
    };
    let length = a[2] as u32 as usize;
    if length > 192 {
        serial::write(b"gfx: CreateTextLayout over 192 units refused\n");
        return E_INVALIDARG;
    }
    let mut raw = [0u16; 192];
    if length > 0 && !user_wide(process, a[1], &mut raw[..length]) {
        return E_POINTER;
    }
    let mut layout = NO_GFX_LAYOUT;
    let mut read = 0;
    while read < length {
        let c = raw[read];
        read += 1;
        layout.text[layout.len] = match c {
            0x0d => {
                if read < length && raw[read] == 0x0a {
                    read += 1;
                }
                0x0a
            }
            0x09 => 0x20,
            c if wide_supported(c) || c == 0x0a => c,
            _ => {
                serial::write(b"gfx: CreateTextLayout refused, script Flow's font does not carry\n");
                return E_INVALIDARG;
            }
        };
        layout.len += 1;
    }
    layout.format_slot = format_slot;
    layout.format = dx().gfx.formats[format_slot - DWRITE_FORMATS];
    layout.max_w = a[4] as u32;
    layout.max_h = a[5] as u32;
    if gfx_fx(layout.max_w).is_none_or(|v| v < 0)
        || gfx_fx(layout.max_h).is_none_or(|v| v < 0)
    {
        return E_INVALIDARG;
    }
    let Some(slot) = (DWRITE_LAYOUTS..CLASS_FACTORIES)
        .find(|&s| !dx().objects[s].used)
    else {
        serial::write(b"gfx: CreateTextLayout refused, two layouts at a time\n");
        return E_OUTOFMEMORY;
    };
    dx().gfx.layouts[slot - DWRITE_LAYOUTS] = layout;
    // A layout holds its format and the factory.
    let address = gfx_make(process, slot, format_slot);
    if dx().objects[DWRITE_FACTORY].used {
        dx_addref(DWRITE_FACTORY);
    }
    if gfx_out(process, a[6], address) { S_OK } else { E_POINTER }
}

fn gfx_range_whole(layout: &GfxTextLayout, process: usize, at: u64) -> bool {
    // DWRITE_TEXT_RANGE { start, length }: only the whole text is
    // one formatting run in Flow; a partial range is refused.
    let start = gfx_get32(process, at).unwrap_or(u32::MAX);
    let length = gfx_get32(process, at + 4).unwrap_or(0);
    start == 0 && length as usize >= layout.len
}

// ---- DirectWrite font collection/family/font/face ---------------------------
//
// Flow's baked font as a real collection: two families (Flow
// Sans, Flow Mono), each with the four faces the renderer
// really distinguishes (regular, bold from the bold bitmaps,
// italic by the same shear GDI applies, bold italic).  Names
// are localized English/Arabic.  Glyph indices are Flow's own:
// 0 is .notdef, 1..=95 printable ASCII, then the Arabic
// presentation forms in arabic_font::CODEPOINTS order.  Design
// metrics are the baked advances scaled to a 2048-unit em, so
// measurement and drawing stay the same numbers.  There is no
// font file and no outline: GetFiles reports none, font tables
// and glyph outlines are refused by name.

const DW_FAMILY_NAMES: [( &[u8], &[u16]); 2] = [
    (b"Flow Sans", &[0x062e, 0x0637, 0x20, 0x0641, 0x0644, 0x0648]),
    (b"Flow Mono",
     &[0x062e, 0x0637, 0x20, 0x0641, 0x0644, 0x0648, 0x20,
       0x062b, 0x0627, 0x0628, 0x062a, 0x20, 0x0627, 0x0644,
       0x0639, 0x0631, 0x0636]),
];
const DW_FACE_KINDS: [(u32, u32); 4] =
    [(400, 0), (700, 0), (400, 2), (700, 2)];

fn dw_name_eq(a: &[u16], b: &[u16]) -> bool {
    let lower = |c: u16| {
        if (0x41..=0x5a).contains(&c) { c + 32 } else { c }
    };
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| lower(*x) == lower(*y))
}

fn dw_face_name(weight: u32, style: u32) -> (&'static [u8], &'static [u16]) {
    match (weight >= 600, style != 0) {
        (false, false) => (b"Regular",
            &[0x0639, 0x0627, 0x062f, 0x064a]),
        (true, false) => (b"Bold",
            &[0x0639, 0x0631, 0x064a, 0x0636]),
        (false, true) => (b"Italic",
            &[0x0645, 0x0627, 0x0626, 0x0644]),
        (true, true) => (b"Bold Italic",
            &[0x0639, 0x0631, 0x064a, 0x0636, 0x20,
              0x0645, 0x0627, 0x0626, 0x0644]),
    }
}

/// The two localized entries a view names: (locale, text).
fn dw_localized_entries(view: GfxLocalized)
    -> [(&'static [u8], [u16; 40], usize); 2]
{
    let mut en = [0u16; 40];
    let mut ar = [0u16; 40];
    let (en_len, ar_len) = match view.kind {
        1 => {
            let (name_en, name_ar) = dw_face_name(view.weight, view.style);
            let n = gfx_ascii_wide(name_en, &mut en);
            ar[..name_ar.len()].copy_from_slice(name_ar);
            (n, name_ar.len())
        }
        2 => {
            // Informational strings: full name, sample text.
            let (fam_en, fam_ar) = DW_FAMILY_NAMES[view.family as usize % 2];
            let (face_en, face_ar) = dw_face_name(view.weight, view.style);
            let mut n = gfx_ascii_wide(fam_en, &mut en);
            if view.info == 14 {
                let sample = b"Flow OS 123";
                n = gfx_ascii_wide(sample, &mut en);
                let text: &[u16] = &[0x0641, 0x0644, 0x0648, 0x20,
                    0x0661, 0x0662, 0x0663];
                ar[..text.len()].copy_from_slice(text);
                (n, text.len())
            } else {
                en[n] = 0x20;
                n += 1 + gfx_ascii_wide(face_en, &mut en[n + 1..]);
                let mut m = fam_ar.len();
                ar[..m].copy_from_slice(fam_ar);
                ar[m] = 0x20;
                m += 1;
                ar[m..m + face_ar.len()].copy_from_slice(face_ar);
                (n, m + face_ar.len())
            }
        }
        _ => {
            let (fam_en, fam_ar) = DW_FAMILY_NAMES[view.family as usize % 2];
            let n = gfx_ascii_wide(fam_en, &mut en);
            ar[..fam_ar.len()].copy_from_slice(fam_ar);
            (n, fam_ar.len())
        }
    };
    [(b"en-us", en, en_len), (b"ar", ar, ar_len)]
}

fn dw_make_localized(process: usize, view: GfxLocalized, out: u64) -> u64 {
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    let Some(free) = gfx_free_slot(DW_LOCALIZED..D2D_BITMAPS) else {
        serial::write(b"gfx: localized strings refused, four views at a time\n");
        return E_OUTOFMEMORY;
    };
    dx().gfx.localized[free - DW_LOCALIZED] = view;
    let address = gfx_make(process, free, DW_COLLECTION);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

fn dw_make_family(process: usize, family: u32, out: u64) -> u64 {
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    if family > 1 {
        return E_INVALIDARG;
    }
    // One object per family while held; re-asking re-references.
    for slot in DW_FAMILIES..DW_FONT_LIST {
        if dx().objects[slot].used
            && dx().gfx.families[slot - DW_FAMILIES] == family
        {
            dx_addref(slot);
            if gfx_out(process, out, dx_address(slot)) {
                return S_OK;
            }
            return E_POINTER;
        }
    }
    let Some(free) = gfx_free_slot(DW_FAMILIES..DW_FONT_LIST) else {
        return E_OUTOFMEMORY;
    };
    dx().gfx.families[free - DW_FAMILIES] = family;
    let address = gfx_make(process, free, DW_COLLECTION);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

fn dw_make_font(process: usize, font: GfxFont, out: u64) -> u64 {
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    for slot in DW_FONTS..DW_FACES {
        let held = dx().gfx.fonts[slot - DW_FONTS];
        if dx().objects[slot].used && held.family == font.family
            && held.weight == font.weight && held.style == font.style
        {
            dx_addref(slot);
            if gfx_out(process, out, dx_address(slot)) {
                return S_OK;
            }
            return E_POINTER;
        }
    }
    let Some(free) = gfx_free_slot(DW_FONTS..DW_FACES) else {
        serial::write(b"gfx: font refused, four fonts at a time\n");
        return E_OUTOFMEMORY;
    };
    dx().gfx.fonts[free - DW_FONTS] = font;
    let address = gfx_make(process, free, DW_COLLECTION);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

fn dw_make_face(process: usize, font: GfxFont, out: u64) -> u64 {
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    let Some(free) = gfx_free_slot(DW_FACES..DW_LOCALIZED) else {
        serial::write(b"gfx: font face refused, four faces at a time\n");
        return E_OUTOFMEMORY;
    };
    dx().gfx.faces[free - DW_FACES] = font;
    let address = gfx_make(process, free, DW_COLLECTION);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

/// The closest real face to a weight/style request.
fn dw_closest(weight: u32, style: u32) -> (u32, u32) {
    (if weight >= 600 { 700 } else { 400 },
     if style != 0 { 2 } else { 0 })
}

fn dw_font_object(font: GfxFont, cell: i32) -> GdiObject {
    let mut flags = 0;
    if font.weight >= 600 {
        flags |= FONT_BOLD;
    }
    if font.style != 0 {
        flags |= FONT_ITALIC;
    }
    if font.family == 1 {
        flags |= FONT_MONO;
    }
    font_object(cell, flags)
}

/// Glyph count: .notdef, printable ASCII, Arabic forms.
fn dw_glyph_count() -> u32 {
    1 + 95 + arabic_font::CODEPOINTS.len() as u32
}

/// Codepoint -> glyph index, 0 (.notdef) when Flow's font does
/// not carry it.  A logical Arabic letter maps to its isolated
/// form, the form shaping starts from.
fn dw_glyph_index(cp: u32) -> u16 {
    if (0x20..=0x7e).contains(&cp) {
        return (cp - 0x20 + 1) as u16;
    }
    if cp <= 0xffff {
        let cp16 = cp as u16;
        if let Some(i) = arabic_font::CODEPOINTS.iter()
            .position(|&c| c == cp16)
        {
            return (96 + i) as u16;
        }
        if wide_supported(cp16) {
            let mut visual = [0u16; 192];
            let n = arabic::visual_order(&[cp16], true, &mut visual);
            if n == 1 {
                if let Some(i) = arabic_font::CODEPOINTS.iter()
                    .position(|&c| c == visual[0])
                {
                    return (96 + i) as u16;
                }
            }
        }
    }
    0
}

/// Glyph index -> the codepoint whose bitmap it is.
fn dw_glyph_codepoint(index: u16) -> Option<u16> {
    match index {
        0 => Some(0x3f), // .notdef draws as '?'
        1..=95 => Some(index - 1 + 0x20),
        _ => arabic_font::CODEPOINTS.get(index as usize - 96).copied(),
    }
}

/// Design metrics at a 2048-unit em, from the baked advances.
fn dw_design_metrics(font: GfxFont, out: &mut [u8; 20]) {
    let _ = font;
    let fields: [u16; 10] = [
        2048, // designUnitsPerEm
        1638, // ascent
        410,  // descent
        0,    // lineGap
        1434, // capHeight
        1024, // xHeight
        (-205i16) as u16, // underlinePosition
        102,  // underlineThickness
        614,  // strikethroughPosition
        102,  // strikethroughThickness
    ];
    for (i, field) in fields.iter().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&field.to_le_bytes());
    }
}

/// One glyph's design metrics, bearings scanned from the baked
/// bitmap itself.
fn dw_glyph_metrics(font: GfxFont, index: u16) -> [i32; 7] {
    let o = dw_font_object(font, 22);
    let Some(cp) = dw_glyph_codepoint(index) else {
        return [0; 7];
    };
    let Some((base, g, reference, _dy)) = wide_glyph(o, cp) else {
        return [0; 7];
    };
    let scale = |v: i32| v * 2048 / reference.max(1);
    let (gw, gh) = (g.width as i32, base.height as i32);
    let ink = |x: i32, y: i32| {
        base.data[g.offset as usize + (y * gw + x) as usize] > 0
    };
    let mut left = gw;
    let mut right = -1;
    let mut top = gh;
    let mut bottom = -1;
    for y in 0..gh {
        for x in 0..gw {
            if ink(x, y) {
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
                bottom = bottom.max(y);
            }
        }
    }
    if right < 0 {
        // A blank glyph (space): advance only.
        return [0, scale(g.advance as i32), 0, 0, 2048, 0, 1638];
    }
    [
        scale(left - 1),
        scale(g.advance as i32),
        scale(g.advance as i32 - (right + 1) + 1),
        scale(top),
        2048,
        scale(gh - bottom - 1),
        1638,
    ]
}

fn gfx_font_call(process: usize, operation: u64, slot: usize,
                 a: &[u64; 12]) -> u64 {
    // The collection.
    if slot == DW_COLLECTION {
        return match operation {
            633 => 2, // GetFontFamilyCount
            634 => dw_make_family(process, a[1] as u32, a[2]),
            635 => { // FindFamilyName(name, index*, exists*)
                if a[2] == 0 || a[3] == 0 {
                    return E_POINTER;
                }
                let mut name = [0u16; 40];
                let Some(len) = gfx_wide_string(process, a[1], &mut name)
                else {
                    return E_INVALIDARG;
                };
                let name = &name[..len];
                let mut found = None;
                for (i, (en, ar)) in DW_FAMILY_NAMES.iter().enumerate() {
                    let mut wide = [0u16; 40];
                    let n = gfx_ascii_wide(en, &mut wide);
                    if dw_name_eq(name, &wide[..n])
                        || name == *ar
                    {
                        found = Some(i as u32);
                    }
                }
                gfx_put32(process, a[2], found.unwrap_or(0));
                gfx_put32(process, a[3], found.is_some() as u32);
                S_OK
            }
            636 => { // GetFontFromFontFace(face, out)
                let Some(face) = dx_object(process, a[1])
                    .filter(|s| (DW_FACES..DW_LOCALIZED).contains(s))
                else {
                    return E_INVALIDARG;
                };
                let font = dx().gfx.faces[face - DW_FACES];
                dw_make_font(process, font, a[2])
            }
            _ => E_NOTIMPL,
        };
    }
    // A family or the matching-font list.
    if (DW_FAMILIES..DW_FONTS).contains(&slot) {
        let (family, list) = if slot == DW_FONT_LIST {
            (dx().gfx.list_family, true)
        } else {
            (dx().gfx.families[slot - DW_FAMILIES], false)
        };
        let kinds: &[(u32, u32)] = if list {
            // The list holds the one closest match; its identity
            // is the stored filter, resolved the same way.
            &[]
        } else {
            &DW_FACE_KINDS
        };
        return match operation {
            637 => { // GetFontCollection(out)
                if a[1] == 0 {
                    return E_POINTER;
                }
                dx_addref(DW_COLLECTION);
                if gfx_out(process, a[1], dx_address(DW_COLLECTION)) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            638 => if list { 1 } else { kinds.len() as u64 },
            639 => { // GetFont(index, out)
                let (weight, style) = if list {
                    if a[1] as u32 != 0 {
                        return E_INVALIDARG;
                    }
                    dw_closest(dx().gfx.list_weight, dx().gfx.list_style)
                } else {
                    let Some(&(w, st)) = kinds.get(a[1] as usize)
                    else {
                        return E_INVALIDARG;
                    };
                    (w, st)
                };
                dw_make_font(process,
                             GfxFont { family, weight, style }, a[2])
            }
            640 if !list => dw_make_localized(process, GfxLocalized {
                kind: 0, family, weight: 400, style: 0, info: 0,
            }, a[1]),
            641 if !list => { // GetFirstMatchingFont(w, stretch, style, out)
                let (weight, style) =
                    dw_closest(a[1] as u32, a[3] as u32);
                dw_make_font(process,
                             GfxFont { family, weight, style }, a[4])
            }
            642 if !list => { // GetMatchingFonts(w, stretch, style, out)
                if a[4] == 0 {
                    return E_POINTER;
                }
                gfx_out(process, a[4], 0);
                if dx().objects[DW_FONT_LIST].used {
                    serial::write(b"gfx: GetMatchingFonts refused, one matching list at a time\n");
                    return E_OUTOFMEMORY;
                }
                dx().gfx.list_family = family;
                dx().gfx.list_weight = a[1] as u32;
                dx().gfx.list_style = a[3] as u32;
                let address = gfx_make(process, DW_FONT_LIST,
                                       DW_COLLECTION);
                if gfx_out(process, a[4], address) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            _ => E_NOTIMPL,
        };
    }
    // A font or a face: same identity, different questions.
    if (DW_FONTS..DW_LOCALIZED).contains(&slot) {
        let is_face = slot >= DW_FACES;
        let font = if is_face {
            dx().gfx.faces[slot - DW_FACES]
        } else {
            dx().gfx.fonts[slot - DW_FONTS]
        };
        return match operation {
            643 if !is_face => dw_make_family(process, font.family, a[1]),
            644 if !is_face => font.weight as u64,
            645 if !is_face => 5, // stretch: normal, the only one
            646 if !is_face => font.style as u64,
            647 => 0, // IsSymbolFont: no
            648 if !is_face => dw_make_localized(process, GfxLocalized {
                kind: 1, family: font.family, weight: font.weight,
                style: font.style, info: 0,
            }, a[1]),
            649 if !is_face => {
                // GetInformationalStrings(id, out, exists*)
                if a[3] == 0 {
                    return E_POINTER;
                }
                let id = a[1] as u32;
                if matches!(id, 10 | 11 | 12 | 13 | 14 | 15) {
                    gfx_put32(process, a[3], 1);
                    let kind = if matches!(id, 11 | 13) { 1 } else { 2 };
                    dw_make_localized(process, GfxLocalized {
                        kind, family: font.family,
                        weight: font.weight, style: font.style,
                        info: id,
                    }, a[2])
                } else {
                    gfx_put32(process, a[3], 0);
                    if a[2] != 0 {
                        gfx_out(process, a[2], 0);
                    }
                    S_OK
                }
            }
            650 => 0, // GetSimulations: none, faces are real
            651 => { // GetMetrics(metrics*): void
                let mut raw = [0u8; 20];
                dw_design_metrics(font, &mut raw);
                if a[1] != 0 {
                    copy_to_user(process, a[1], &raw);
                }
                S_OK
            }
            652 if !is_face => { // HasCharacter(cp, exists*)
                if a[2] == 0 {
                    return E_POINTER;
                }
                gfx_put32(process, a[2],
                          (dw_glyph_index(a[1] as u32) != 0) as u32);
                S_OK
            }
            653 if !is_face => dw_make_face(process, font, a[1]),
            654 if is_face => 5, // GetType: bitmap, baked glyphs
            655 if is_face => { // GetFiles(count*, files): none
                if a[1] == 0 {
                    return E_POINTER;
                }
                gfx_put32(process, a[1], 0);
                serial::write(b"gfx: IDWriteFontFace::GetFiles, Flow's font is baked, no file\n");
                S_OK
            }
            656 if is_face => 0, // GetIndex
            657 if is_face => dw_glyph_count() as u64,
            658 if is_face => {
                // GetDesignGlyphMetrics(indices, count, metrics*,
                // isSideways)
                if a[4] as u32 != 0 {
                    serial::write(b"gfx: sideways glyph metrics refused\n");
                    return E_NOTIMPL;
                }
                let count = a[2] as u32 as usize;
                if count > 256 || a[1] == 0 || a[3] == 0 {
                    return E_INVALIDARG;
                }
                let mut indices = [0u8; 512];
                if !copy_from_user(process, a[1],
                                   &mut indices[..count * 2]) {
                    return E_POINTER;
                }
                let mut raw = [0u8; 256 * 28];
                for i in 0..count {
                    let index = u16::from_le_bytes(
                        [indices[i * 2], indices[i * 2 + 1]]);
                    let metrics = dw_glyph_metrics(font, index);
                    for (j, field) in metrics.iter().enumerate() {
                        raw[i * 28 + j * 4..i * 28 + j * 4 + 4]
                            .copy_from_slice(&field.to_le_bytes());
                    }
                }
                if copy_to_user(process, a[3], &raw[..count * 28]) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            659 if is_face => {
                // GetGlyphIndices(codepoints, count, indices*)
                let count = a[2] as u32 as usize;
                if count > 256 || a[1] == 0 || a[3] == 0 {
                    return E_INVALIDARG;
                }
                let mut points = [0u8; 1024];
                if !copy_from_user(process, a[1],
                                   &mut points[..count * 4]) {
                    return E_POINTER;
                }
                let mut raw = [0u8; 512];
                for i in 0..count {
                    let cp = u32::from_le_bytes([
                        points[i * 4], points[i * 4 + 1],
                        points[i * 4 + 2], points[i * 4 + 3],
                    ]);
                    raw[i * 2..i * 2 + 2]
                        .copy_from_slice(&dw_glyph_index(cp).to_le_bytes());
                }
                if copy_to_user(process, a[3], &raw[..count * 2]) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            660 if is_face => {
                // TryGetFontTable(tag, data**, size*, context**,
                // exists*): baked glyphs carry no tables.
                if a[5] == 0 {
                    return E_POINTER;
                }
                gfx_put32(process, a[5], 0);
                if a[2] != 0 {
                    gfx_out(process, a[2], 0);
                }
                if a[3] != 0 {
                    gfx_put32(process, a[3], 0);
                }
                if a[4] != 0 {
                    gfx_out(process, a[4], 0);
                }
                S_OK
            }
            661 if is_face => S_OK, // ReleaseFontTable: none held
            662 if is_face => {
                serial::write(b"gfx: GetGlyphRunOutline refused, baked bitmap glyphs have no outlines\n");
                E_NOTIMPL
            }
            663 if is_face => {
                // GetRecommendedRenderingMode(em, ppd, measuring,
                // params, mode*)
                if a[5] == 0 {
                    return E_POINTER;
                }
                gfx_put32(process, a[5], 4); // natural
                S_OK
            }
            664 if is_face => {
                // GetGdiCompatibleMetrics(em, ppd, transform*,
                // metrics*)
                if a[4] == 0 {
                    return E_POINTER;
                }
                let mut raw = [0u8; 20];
                dw_design_metrics(font, &mut raw);
                if copy_to_user(process, a[4], &raw) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            665 if is_face => {
                // GetGdiCompatibleGlyphMetrics(em, ppd, transform*,
                // useGdiNatural, indices, count, metrics*, sideways)
                if a[8] as u32 != 0 {
                    serial::write(b"gfx: sideways glyph metrics refused\n");
                    return E_NOTIMPL;
                }
                let count = a[6] as u32 as usize;
                if count > 256 || a[5] == 0 || a[7] == 0 {
                    return E_INVALIDARG;
                }
                let mut indices = [0u8; 512];
                if !copy_from_user(process, a[5],
                                   &mut indices[..count * 2]) {
                    return E_POINTER;
                }
                let mut raw = [0u8; 256 * 28];
                for i in 0..count {
                    let index = u16::from_le_bytes(
                        [indices[i * 2], indices[i * 2 + 1]]);
                    let metrics = dw_glyph_metrics(font, index);
                    for (j, field) in metrics.iter().enumerate() {
                        raw[i * 28 + j * 4..i * 28 + j * 4 + 4]
                            .copy_from_slice(&field.to_le_bytes());
                    }
                }
                if copy_to_user(process, a[7], &raw[..count * 28]) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            _ => E_NOTIMPL,
        };
    }
    // Localized strings.
    let view = dx().gfx.localized[slot - DW_LOCALIZED];
    let entries = dw_localized_entries(view);
    match operation {
        666 => 2,
        667 => { // FindLocaleName(locale, index*, exists*)
            if a[2] == 0 || a[3] == 0 {
                return E_POINTER;
            }
            let mut name = [0u16; 24];
            let Some(len) = gfx_wide_string(process, a[1], &mut name)
            else {
                return E_INVALIDARG;
            };
            let name = &name[..len];
            let mut found = None;
            for (i, (locale, _, _)) in entries.iter().enumerate() {
                let mut wide = [0u16; 24];
                let n = gfx_ascii_wide(locale, &mut wide);
                let exact = dw_name_eq(name, &wide[..n]);
                // "ar-eg" finds "ar"; "en" finds "en-us".
                let prefix = name.len() > 2
                    && name[2] == 0x2d
                    && dw_name_eq(&name[..2], &wide[..2]);
                let bare = name.len() == 2
                    && dw_name_eq(name, &wide[..2]);
                if exact || prefix || bare {
                    found = Some(i as u32);
                    break;
                }
            }
            gfx_put32(process, a[2], found.unwrap_or(0));
            gfx_put32(process, a[3], found.is_some() as u32);
            S_OK
        }
        668 => { // GetLocaleNameLength(index, length*)
            let Some((locale, _, _)) = entries.get(a[1] as usize)
            else {
                return E_INVALIDARG;
            };
            if gfx_put32(process, a[2], locale.len() as u32) {
                S_OK
            } else {
                E_POINTER
            }
        }
        669 => { // GetLocaleName(index, buffer, size)
            let Some((locale, _, _)) = entries.get(a[1] as usize)
            else {
                return E_INVALIDARG;
            };
            let mut wide = [0u16; 24];
            let n = gfx_ascii_wide(locale, &mut wide);
            if gfx_put_wide(process, a[2], &wide[..n],
                            a[3] as u32 as usize) {
                S_OK
            } else {
                E_POINTER
            }
        }
        670 => { // GetStringLength(index, length*)
            let Some((_, _, len)) = entries.get(a[1] as usize) else {
                return E_INVALIDARG;
            };
            if gfx_put32(process, a[2], *len as u32) {
                S_OK
            } else {
                E_POINTER
            }
        }
        671 => { // GetString(index, buffer, size)
            let Some((_, text, len)) = entries.get(a[1] as usize)
            else {
                return E_INVALIDARG;
            };
            if gfx_put_wide(process, a[2], &text[..*len],
                            a[3] as u32 as usize) {
                S_OK
            } else {
                E_POINTER
            }
        }
        _ => E_NOTIMPL,
    }
}

/// ID2D1RenderTarget::DrawGlyphRun(baseline origin, run*, brush,
/// measuring mode): the face's baked glyphs at the run's em
/// size, advances and offsets honoured, RTL runs laid
/// right-to-left from the origin.  Sideways runs are refused.
fn gfx_draw_glyph_run(process: usize, target: &GfxTarget,
                      a: &[u64; 12]) -> u64 {
    if !target.drawing {
        return DXGI_ERROR_INVALID_CALL;
    }
    let (Some(ox), Some(oy)) = (
        gfx_fx(a[1] as u32), gfx_fx((a[1] >> 32) as u32),
    ) else {
        return E_INVALIDARG;
    };
    // DWRITE_GLYPH_RUN: face, emSize, count, indices, advances,
    // offsets, isSideways, bidiLevel.
    let run = a[2];
    if run == 0 || !range_ok(process, run, 48, false) {
        return E_POINTER;
    }
    let face_at = gfx_get64(process, run).unwrap_or(0);
    let em_bits = gfx_get32(process, run + 8).unwrap_or(0);
    let count = gfx_get32(process, run + 12).unwrap_or(0) as usize;
    let indices_at = gfx_get64(process, run + 16).unwrap_or(0);
    let advances_at = gfx_get64(process, run + 24).unwrap_or(0);
    let offsets_at = gfx_get64(process, run + 32).unwrap_or(0);
    let sideways = gfx_get32(process, run + 40).unwrap_or(0);
    let bidi = gfx_get32(process, run + 44).unwrap_or(0);
    if sideways != 0 {
        serial::write(b"gfx: DrawGlyphRun sideways refused\n");
        return E_NOTIMPL;
    }
    if count > 256 || (count > 0 && indices_at == 0) {
        return E_INVALIDARG;
    }
    let Some(face) = dx_object(process, face_at)
        .filter(|s| (DW_FACES..DW_LOCALIZED).contains(s))
    else {
        serial::write(b"gfx: DrawGlyphRun refused, not a Flow font face\n");
        return E_INVALIDARG;
    };
    let Some(cell) = gfx_cell(em_bits) else {
        return E_INVALIDARG;
    };
    let Some(paint) = gfx_paint(process, a[3]) else {
        return E_INVALIDARG;
    };
    let font = dx().gfx.faces[face - DW_FACES];
    let o = dw_font_object(font, cell);
    let mut indices = [0u8; 512];
    if count > 0
        && !copy_from_user(process, indices_at, &mut indices[..count * 2])
    {
        return E_POINTER;
    }
    let mut advances = [0u8; 1024];
    if advances_at != 0
        && !copy_from_user(process, advances_at, &mut advances[..count * 4])
    {
        return E_POINTER;
    }
    let mut offsets = [0u8; 2048];
    if offsets_at != 0
        && !copy_from_user(process, offsets_at, &mut offsets[..count * 8])
    {
        return E_POINTER;
    }
    let canvas = gfx_canvas(target);
    let clip = gfx_clip_px(target, &canvas);
    let (origin_x, origin_y) = gfx_device(target, ox, oy);
    let scale_x = target.transform[0] as i64 * target.dpi_x as i64
        / (96 * 256);
    let scale_y = target.transform[3] as i64 * target.dpi_y as i64
        / (96 * 256);
    let dev_cell = ((cell as i64 * scale_y) / 256).clamp(6, 128) as i32;
    let mut draw_o = o;
    draw_o.width = dev_cell;
    let rtl = bidi & 1 != 0;
    let mut pen = origin_x / 256;
    let baseline = origin_y / 256;
    for i in 0..count {
        let index = u16::from_le_bytes(
            [indices[i * 2], indices[i * 2 + 1]]);
        let Some(cp) = dw_glyph_codepoint(index) else {
            continue;
        };
        let advance = if advances_at != 0 {
            let bits = u32::from_le_bytes([
                advances[i * 4], advances[i * 4 + 1],
                advances[i * 4 + 2], advances[i * 4 + 3],
            ]);
            let dip = gfx_fx(bits).unwrap_or(0);
            (dip as i64 * scale_x / 65536) as i32
        } else {
            match wide_glyph(draw_o, cp) {
                Some((_, g, reference, _)) =>
                    wide_scaled(draw_o, reference, g.advance as i32),
                None => dev_cell / 2,
            }
        };
        let (off_x, off_y) = if offsets_at != 0 {
            let ax = u32::from_le_bytes([
                offsets[i * 8], offsets[i * 8 + 1],
                offsets[i * 8 + 2], offsets[i * 8 + 3],
            ]);
            let ay = u32::from_le_bytes([
                offsets[i * 8 + 4], offsets[i * 8 + 5],
                offsets[i * 8 + 6], offsets[i * 8 + 7],
            ]);
            ((gfx_fx(ax).unwrap_or(0) as i64 * scale_x / 65536) as i32,
             (gfx_fx(ay).unwrap_or(0) as i64 * scale_y / 65536) as i32)
        } else {
            (0, 0)
        };
        let glyph_x = if rtl {
            pen - advance + off_x
        } else {
            pen + off_x
        };
        // Baseline origin: the cell top sits ascent above it.
        let top = baseline - dev_cell * 1638 / 2048 - off_y;
        gfx_draw_glyph_canvas(&canvas, target, &paint, draw_o, cp,
                              glyph_x, top, clip);
        if rtl {
            pen -= advance;
        } else {
            pen += advance;
        }
    }
    S_OK
}

/// One glyph bitmap into any canvas at a cell top-left.
#[allow(clippy::too_many_arguments)]
fn gfx_draw_glyph_canvas(canvas: &GfxCanvas, target: &GfxTarget,
                         paint: &GfxPaint, o: GdiObject, cp: u16,
                         x: i32, y: i32, clip: [i32; 4]) {
    let cell = o.width;
    let Some((base, g, reference, dy)) = wide_glyph(o, cp) else {
        return;
    };
    let (gw, gh) = (g.width as i32, base.height as i32);
    let dw = wide_scaled(o, reference, gw);
    let dh = wide_scaled(o, reference, gh);
    let top = y + dy * cell / reference;
    for ddy in 0..dh {
        let fy = (((ddy * 2 + 1) * gh * 128) / dh - 128)
            .clamp(0, (gh - 1) * 256);
        let (y0, ty) = (fy / 256, (fy % 256) as u32);
        let shear = if o.style & FONT_ITALIC != 0 {
            (dh - 1 - ddy) / 5
        } else {
            0
        };
        for dx in 0..dw {
            let fx = (((dx * 2 + 1) * gw * 128) / dw - 128)
                .clamp(0, (gw - 1) * 256);
            let (x0, tx) = (fx / 256, (fx % 256) as u32);
            let at = |gx: i32, gy: i32| {
                base.data[g.offset as usize
                    + (gy.min(gh - 1) * gw + gx.min(gw - 1)) as usize]
                    as u32
            };
            let up = at(x0, y0) * (256 - tx) + at(x0 + 1, y0) * tx;
            let low = at(x0, y0 + 1) * (256 - tx)
                + at(x0 + 1, y0 + 1) * tx;
            let cover = (up * (256 - ty) + low * ty) / 65536;
            if cover == 0 {
                continue;
            }
            let px = x + dx - wide_scaled(o, reference, 1).min(2)
                + shear;
            let py = top + ddy;
            let (rgb, alpha) = gfx_paint_at(target, paint, px, py);
            gfx_canvas_blend(canvas, px, py, clip, rgb,
                             alpha * cover / 255);
        }
    }
}

fn gfx_dwrite_call(process: usize, operation: u64, slot: usize,
                   a: &[u64; 12]) -> u64 {
    if slot == DWRITE_FACTORY {
        return match operation {
            632 => { // GetSystemFontCollection(out, checkForUpdates)
                if a[1] == 0 {
                    return E_POINTER;
                }
                let address = gfx_make(process, DW_COLLECTION,
                                       DWRITE_FACTORY);
                if gfx_out(process, a[1], address) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            570 => gfx_dwrite_create_format(process, a),
            571 => gfx_dwrite_create_layout(process, a),
            _ => E_NOTIMPL,
        };
    }
    let is_layout = (DWRITE_LAYOUTS..CLASS_FACTORIES).contains(&slot);
    let Some(mut format) = gfx_format_of(slot) else {
        return E_FAIL;
    };
    let layout = is_layout.then(|| dx().gfx.layouts[slot - DWRITE_LAYOUTS]);
    match operation {
        573..=580 => { // format setters
            let value = a[1] as u32;
            let ok = match operation {
                573 if value <= 3 => { format.align = value; true }
                574 if value <= 2 => { format.para_align = value; true }
                575 if value <= 4 => { format.wrap = value; true }
                576 if value <= 1 => { format.reading = value; true }
                577 if value <= 3 => { format.flow = value; true }
                578 if gfx_fx(value).is_some_and(|v| v >= 0) => {
                    format.tab = value; true
                }
                579 => {
                    // SetTrimming(trimming*, delimiter)
                    let mode = gfx_get32(process, a[1]).unwrap_or(99);
                    if mode > 2 {
                        false
                    } else {
                        format.trim_mode = mode;
                        format.trim_delim =
                            gfx_get32(process, a[1] + 4).unwrap_or(0);
                        format.trim_count =
                            gfx_get32(process, a[1] + 8).unwrap_or(0);
                        true
                    }
                }
                580 => {
                    // SetLineSpacing(method, spacing, baseline)
                    if value > 2
                        || gfx_fx(a[2] as u32).is_none()
                        || gfx_fx(a[3] as u32).is_none()
                    {
                        false
                    } else {
                        format.line_method = value;
                        format.line_spacing = a[2] as u32;
                        format.line_baseline = a[3] as u32;
                        true
                    }
                }
                _ => false,
            };
            if !ok {
                return E_INVALIDARG;
            }
            gfx_format_store(slot, format);
            S_OK
        }
        581 => format.align as u64,
        582 => format.para_align as u64,
        583 => format.wrap as u64,
        584 => format.reading as u64,
        585 => format.flow as u64,
        586 => format.tab as u64,
        587 => { // GetTrimming(trimming*, delimiter)
            let mut raw = [0u8; 12];
            raw[0..4].copy_from_slice(&format.trim_mode.to_le_bytes());
            raw[4..8].copy_from_slice(&format.trim_delim.to_le_bytes());
            raw[8..12].copy_from_slice(&format.trim_count.to_le_bytes());
            if a[1] == 0 || !copy_to_user(process, a[1], &raw) {
                return E_POINTER;
            }
            if a[2] != 0 && !gfx_out(process, a[2], 0) {
                return E_POINTER;
            }
            S_OK
        }
        588 => { // GetLineSpacing(method*, spacing*, baseline*)
            if !gfx_put32(process, a[1], format.line_method)
                || !gfx_put32(process, a[2], format.line_spacing)
                || !gfx_put32(process, a[3], format.line_baseline)
            {
                return E_POINTER;
            }
            S_OK
        }
        589 => { // GetFontCollection(out): Flow's collection
            if a[1] == 0 {
                return E_POINTER;
            }
            let address = gfx_make(process, DW_COLLECTION,
                                   DWRITE_FACTORY);
            if gfx_out(process, a[1], address) { S_OK } else { E_POINTER }
        }
        590 => (format.family_len + 1) as u64,
        591 => {
            if gfx_put_wide(process, a[1], &format.family[..format.family_len],
                            a[2] as u32 as usize) {
                S_OK
            } else {
                E_POINTER
            }
        }
        592 => format.weight as u64,
        593 => format.style as u64,
        594 => format.stretch as u64,
        595 => format.size as u64,
        596 => (format.locale_len + 1) as u64,
        597 => {
            if gfx_put_wide(process, a[1], &format.locale[..format.locale_len],
                            a[2] as u32 as usize) {
                S_OK
            } else {
                E_POINTER
            }
        }
        _ if !is_layout => E_NOTIMPL,
        598 | 599 => { // SetMaxWidth / SetMaxHeight
            let value = a[1] as u32;
            if gfx_fx(value).is_none_or(|v| v < 0) {
                return E_INVALIDARG;
            }
            let layout = &mut dx().gfx.layouts[slot - DWRITE_LAYOUTS];
            if operation == 598 {
                layout.max_w = value;
            } else {
                layout.max_h = value;
            }
            S_OK
        }
        600 => layout.map_or(0, |l| l.max_w) as u64,
        601 => layout.map_or(0, |l| l.max_h) as u64,
        602 => { // GetMetrics(metrics)
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            let max_w = (gfx_fx(layout.max_w).unwrap_or(0) + 128) / 256;
            let lines = gfx_lines(&format, Some(&layout),
                                  &layout.text[..layout.len],
                                  (max_w > 0).then_some(max_w));
            let trailing = lines.lines[..lines.count.min(32)].iter()
                .map(|&(s, e, w)| {
                    let font = gfx_font(&format, Some(&layout));
                    let mut t = e;
                    while t > s && layout.text[t - 1] == 0x20 {
                        t -= 1;
                    }
                    w + wide_width(font, &layout.text[t..e], false)
                })
                .max().unwrap_or(0);
            let arabic = layout.text[..layout.len].iter().any(|&c| c >= 128);
            let latin = layout.text[..layout.len].iter()
                .any(|&c| (0x41..=0x5a).contains(&c) || (0x61..=0x7a).contains(&c));
            let mut raw = [0u8; 36];
            let put_f = |raw: &mut [u8; 36], at: usize, px: i32| {
                raw[at..at + 4].copy_from_slice(
                    &gfx_float_bits(px as i64 * 256).to_le_bytes());
            };
            put_f(&mut raw, 8, lines.width);
            put_f(&mut raw, 12, trailing.max(lines.width));
            put_f(&mut raw, 16, lines.height);
            put_f(&mut raw, 20, max_w);
            put_f(&mut raw, 24,
                  (gfx_fx(layout.max_h).unwrap_or(0) + 128) / 256);
            raw[28..32].copy_from_slice(
                &((arabic && latin) as u32).to_le_bytes());
            raw[32..36].copy_from_slice(&(lines.count as u32).to_le_bytes());
            if a[1] == 0 || !copy_to_user(process, a[1], &raw) {
                E_POINTER
            } else {
                S_OK
            }
        }
        603 => { // DetermineMinWidth(out)
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            let font = gfx_font(&format, Some(&layout));
            let text = &layout.text[..layout.len];
            let mut widest = 0;
            let mut start = 0;
            for i in 0..=text.len() {
                if i == text.len() || text[i] == 0x20 || text[i] == 0x0a {
                    if i > start {
                        widest = widest.max(wide_width(
                            font, &text[start..i],
                            gfx_line_rtl(&format, &text[start..i])));
                    }
                    start = i + 1;
                }
            }
            if gfx_put32(process, a[1],
                         gfx_float_bits(widest as i64 * 256)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        604 => gfx_hit_point(process, &format, layout, a),
        605 => gfx_hit_position(process, &format, layout, a),
        850 => gfx_cluster_metrics(process, &format, layout, a),
        851 => gfx_hit_range(process, &format, layout, a),
        606 => { // GetLineMetrics(metrics, max, count*)
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            let max_w = (gfx_fx(layout.max_w).unwrap_or(0) + 128) / 256;
            let lines = gfx_lines(&format, Some(&layout),
                                  &layout.text[..layout.len],
                                  (max_w > 0).then_some(max_w));
            let capacity = a[2] as u32 as usize;
            if a[1] != 0 {
                let cell = gfx_font(&format, Some(&layout)).width;
                for i in 0..lines.count.min(capacity).min(32) {
                    let (s, e, _) = lines.lines[i];
                    let mut trailing = 0usize;
                    while e - trailing > s
                        && layout.text[e - trailing - 1] == 0x20
                    {
                        trailing += 1;
                    }
                    let newline = (e < layout.len && layout.text[e] == 0x0a)
                        as u32;
                    let mut raw = [0u8; 24];
                    raw[0..4].copy_from_slice(
                        &((e - s) as u32 + newline).to_le_bytes());
                    raw[4..8].copy_from_slice(
                        &(trailing as u32).to_le_bytes());
                    raw[8..12].copy_from_slice(&newline.to_le_bytes());
                    raw[12..16].copy_from_slice(&gfx_float_bits(
                        lines.line_h as i64 * 256).to_le_bytes());
                    raw[16..20].copy_from_slice(&gfx_float_bits(
                        (cell - cell / 5) as i64 * 256).to_le_bytes());
                    if !copy_to_user(process, a[1] + (i * 24) as u64, &raw) {
                        return E_POINTER;
                    }
                }
            }
            if gfx_put32(process, a[3], lines.count as u32) {
                S_OK
            } else {
                E_POINTER
            }
        }
        625 => { // GetOverhangMetrics(metrics)
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            let max_w = (gfx_fx(layout.max_w).unwrap_or(0) + 128) / 256;
            let max_h = (gfx_fx(layout.max_h).unwrap_or(0) + 128) / 256;
            let lines = gfx_lines(&format, Some(&layout),
                                  &layout.text[..layout.len],
                                  (max_w > 0).then_some(max_w));
            let mut raw = [0u8; 16];
            raw[8..12].copy_from_slice(&gfx_float_bits(
                (lines.width - max_w).max(0) as i64 * 256).to_le_bytes());
            raw[12..16].copy_from_slice(&gfx_float_bits(
                (lines.height - max_h).max(0) as i64 * 256).to_le_bytes());
            if a[1] == 0 || !copy_to_user(process, a[1], &raw) {
                E_POINTER
            } else {
                S_OK
            }
        }
        607..=614 | 626..=629 => {
            let layout_now = layout.unwrap_or(NO_GFX_LAYOUT);
            // Range setters: (value, range) except family/locale
            // (name, range); effect/inline/typography/collection
            // accept only NULL, clearing what was never set.
            if matches!(operation, 626 | 627 | 628 | 629) {
                if operation == 629
                    && (a[1] == 0
                        || dx_object(process, a[1]) == Some(DW_COLLECTION))
                {
                    return S_OK;
                }
                if a[1] != 0 {
                    serial::write(b"gfx: layout effect/typography/inline/collection refused\n");
                    return E_NOTIMPL;
                }
                return S_OK;
            }
            if !gfx_range_whole(&layout_now, process, a[2]) {
                serial::write(b"gfx: partial-range layout formatting refused, whole text only\n");
                return E_NOTIMPL;
            }
            let stored = &mut dx().gfx.layouts[slot - DWRITE_LAYOUTS];
            match operation {
                607 => {
                    if gfx_cell(a[1] as u32).is_none() {
                        return E_INVALIDARG;
                    }
                    stored.size = a[1] as u32;
                }
                608 => stored.underline = a[1] != 0,
                609 => stored.strike = a[1] != 0,
                610 => {
                    if !(100..=1000).contains(&(a[1] as u32)) {
                        return E_INVALIDARG;
                    }
                    stored.weight = a[1] as u32;
                }
                611 => {
                    if a[1] as u32 > 2 {
                        return E_INVALIDARG;
                    }
                    stored.style = a[1] as u32;
                }
                612 => {
                    if !(1..=9).contains(&(a[1] as u32)) {
                        return E_INVALIDARG;
                    }
                    stored.stretch = a[1] as u32;
                }
                613 => {
                    let mut family = [0u16; 32];
                    let Some(n) = gfx_wide_string(process, a[1], &mut family)
                    else {
                        return E_INVALIDARG;
                    };
                    stored.family = family;
                    stored.family_len = n;
                }
                _ => {
                    let mut locale = [0u16; 16];
                    let Some(n) = gfx_wide_string(process, a[1], &mut locale)
                    else {
                        return E_INVALIDARG;
                    };
                    stored.locale = locale;
                    stored.locale_len = n;
                }
            }
            S_OK
        }
        615 => {
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            (if layout.size != 0 { layout.size } else { format.size }) as u64
        }
        616 => layout.is_some_and(|l| l.underline) as u64,
        617 => layout.is_some_and(|l| l.strike) as u64,
        618 => {
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            (if layout.weight != 0 { layout.weight } else { format.weight })
                as u64
        }
        619 => {
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            (if layout.weight != 0 || layout.style != 0 {
                layout.style
            } else {
                format.style
            }) as u64
        }
        620 => {
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            (if layout.stretch != 0 { layout.stretch } else { format.stretch })
                as u64
        }
        621 => {
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            (if layout.family_len > 0 {
                layout.family_len
            } else {
                format.family_len
            } + 1) as u64
        }
        622 => {
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            let (family, len) = if layout.family_len > 0 {
                (&layout.family, layout.family_len)
            } else {
                (&format.family, format.family_len)
            };
            if gfx_put_wide(process, a[2], &family[..len],
                            a[3] as u32 as usize) {
                S_OK
            } else {
                E_POINTER
            }
        }
        623 => {
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            (if layout.locale_len > 0 {
                layout.locale_len
            } else {
                format.locale_len
            } + 1) as u64
        }
        624 => {
            let layout = layout.unwrap_or(NO_GFX_LAYOUT);
            let (locale, len) = if layout.locale_len > 0 {
                (&layout.locale, layout.locale_len)
            } else {
                (&format.locale, format.locale_len)
            };
            if gfx_put_wide(process, a[2], &locale[..len],
                            a[3] as u32 as usize) {
                S_OK
            } else {
                E_POINTER
            }
        }
        _ => E_NOTIMPL,
    }
}


/// Where a line starts inside its box, DWRITE_TEXT_ALIGNMENT
/// whole: leading (0) is the reading start -- left for LTR,
/// right for RTL -- trailing (1) the other edge, center (2),
/// justified (3) the leading edge (Flow does not stretch
/// spaces).  Drawing and every hit test share this, so a
/// measured rectangle is where the glyphs really are.
fn gfx_align_offset(format: &GfxTextFormat, rtl: bool,
                    box_w: i32, width: i32) -> i32 {
    match format.align {
        1 => if rtl { 0 } else { (box_w - width).max(0) },
        2 => ((box_w - width) / 2).max(0),
        _ => if rtl { (box_w - width).max(0) } else { 0 },
    }
}

fn gfx_layout_lines(format: &GfxTextFormat, layout: &GfxTextLayout)
    -> (GfxLines, i32)
{
    let max_w = (gfx_fx(layout.max_w).unwrap_or(0) + 128) / 256;
    let lines = gfx_lines(format, Some(layout),
                          &layout.text[..layout.len],
                          (max_w > 0).then_some(max_w));
    let box_w = if max_w > 0 { max_w } else { lines.width };
    (lines, box_w)
}

/// GetClusterMetrics(metrics, max, count*): one cluster a
/// character in Flow's shaping (Arabic letters keep their own
/// advances joined or not), width the drawn advance, flags
/// saying whitespace, newline, right-to-left and where a line
/// may wrap.  The count is answered whole even when the
/// caller's array is short, as DirectWrite does.
fn gfx_cluster_metrics(process: usize, format: &GfxTextFormat,
                       layout: Option<GfxTextLayout>,
                       a: &[u64; 12]) -> u64 {
    let layout = layout.unwrap_or(NO_GFX_LAYOUT);
    let capacity = a[2] as u32 as usize;
    if a[1] != 0 {
        let (widths, _) = gfx_char_widths(format, &layout, 0, layout.len);
        for i in 0..layout.len.min(capacity) {
            let c = layout.text[i];
            let width = if c == 0x0a { 0 } else { widths[i] };
            let rtl = (0x0590..=0x08ff).contains(&c);
            let mut flags = 0u16;
            if c == 0x20 || c == 0x0a {
                flags |= 1; // canWrapLineAfter
            }
            if c == 0x20 {
                flags |= 2; // isWhitespace
            }
            if c == 0x0a {
                flags |= 4; // isNewline
            }
            if rtl {
                flags |= 16; // isRightToLeft
            }
            let mut raw = [0u8; 8];
            raw[0..4].copy_from_slice(
                &gfx_float_bits(width as i64 * 256).to_le_bytes());
            raw[4..6].copy_from_slice(&1u16.to_le_bytes());
            raw[6..8].copy_from_slice(&flags.to_le_bytes());
            if !copy_to_user(process, a[1] + (i * 8) as u64, &raw) {
                return E_POINTER;
            }
        }
    }
    if gfx_put32(process, a[3], layout.len as u32) {
        S_OK
    } else {
        E_POINTER
    }
}

/// HitTestTextRange(position, length, origin x, origin y,
/// metrics, max, count*): one rectangle a line the range
/// touches, at the drawn alignment, RTL mirrored.  The count
/// is answered whole even when the array is short.
fn gfx_hit_range(process: usize, format: &GfxTextFormat,
                 layout: Option<GfxTextLayout>, a: &[u64; 12]) -> u64 {
    let layout = layout.unwrap_or(NO_GFX_LAYOUT);
    let start = (a[1] as u32 as usize).min(layout.len);
    let end = start.saturating_add(a[2] as u32 as usize)
        .min(layout.len);
    let (Some(ox), Some(oy)) =
        (gfx_fx(a[3] as u32), gfx_fx(a[4] as u32))
    else {
        return E_INVALIDARG;
    };
    let (ox, oy) = ((ox + 128) / 256, (oy + 128) / 256);
    let (lines, box_w) = gfx_layout_lines(format, &layout);
    let capacity = a[6] as u32 as usize;
    let mut count = 0usize;
    for i in 0..lines.count.min(32) {
        let (ls, le, width) = lines.lines[i];
        let (seg_start, seg_end) = (start.max(ls), end.min(le));
        if seg_start >= seg_end && !(start == end && start >= ls
            && start <= le)
        {
            continue;
        }
        let rtl = gfx_line_rtl(format, &layout.text[ls..le]);
        let (widths, _) = gfx_char_widths(format, &layout, ls, le);
        let pen = |at: usize| -> i32 {
            widths[..at.saturating_sub(ls).min(widths.len())]
                .iter().sum()
        };
        let (p0, p1) = (pen(seg_start), pen(seg_end));
        let x0 = gfx_align_offset(format, rtl, box_w, width);
        let left = ox + x0 + if rtl { width - p1 } else { p0 };
        if a[5] != 0 && count < capacity {
            if !gfx_hit_metrics(
                process, a[5] + (count * 32) as u64, seg_start,
                false, true, left, oy + i as i32 * lines.line_h,
                p1 - p0, lines.line_h)
            {
                return E_POINTER;
            }
        }
        count += 1;
    }
    if gfx_put32(process, a[7], count as u32) {
        S_OK
    } else {
        E_POINTER
    }
}

fn gfx_hit_metrics(process: usize, at: u64, position: usize, trailing: bool,
                   inside: bool, left: i32, top: i32, width: i32,
                   height: i32) -> bool {
    let mut raw = [0u8; 32];
    raw[0..4].copy_from_slice(&(position as u32).to_le_bytes());
    raw[4..8].copy_from_slice(&1u32.to_le_bytes());
    raw[8..12].copy_from_slice(&(trailing as u32).to_le_bytes());
    raw[12..16].copy_from_slice(&(inside as u32).to_le_bytes());
    for (i, px) in [left, top, width, height].iter().enumerate() {
        raw[16 + i * 4..20 + i * 4].copy_from_slice(
            &gfx_float_bits(*px as i64 * 256).to_le_bytes());
    }
    at != 0 && copy_to_user(process, at, &raw)
}

fn gfx_char_widths(format: &GfxTextFormat, layout: &GfxTextLayout,
                   start: usize, end: usize) -> ([i32; 192], usize) {
    let font = gfx_font(format, Some(layout));
    let mut widths = [0i32; 192];
    // Shaped advances: each character's width is what the
    // shaped line grows by when it is added, so Arabic joins
    // and marks measure as drawn and the widths add up to
    // the line's measured width.
    let rtl = gfx_line_rtl(format, &layout.text[start..end]);
    let mut pen = 0;
    for i in start..end {
        let grown = wide_width(font, &layout.text[start..i + 1], rtl);
        widths[i - start] = (grown - pen).max(0);
        pen = pen.max(grown);
    }
    (widths, end - start)
}

fn gfx_hit_point(process: usize, format: &GfxTextFormat,
                 layout: Option<GfxTextLayout>, a: &[u64; 12]) -> u64 {
    // HitTestPoint(x, y, trailing*, inside*, metrics*)
    let layout = layout.unwrap_or(NO_GFX_LAYOUT);
    let (Some(x), Some(y)) = (gfx_fx(a[1] as u32), gfx_fx(a[2] as u32)) else {
        return E_INVALIDARG;
    };
    let (x, y) = ((x + 128) / 256, (y + 128) / 256);
    let max_w = (gfx_fx(layout.max_w).unwrap_or(0) + 128) / 256;
    let lines = gfx_lines(format, Some(&layout),
                          &layout.text[..layout.len],
                          (max_w > 0).then_some(max_w));
    let line_index = if lines.line_h > 0 {
        (y / lines.line_h).clamp(0, lines.count.max(1) as i32 - 1) as usize
    } else {
        0
    };
    let (start, end, width) = lines.lines[line_index.min(31)];
    let rtl = gfx_line_rtl(format, &layout.text[start..end]);
    let (widths, count) = gfx_char_widths(format, &layout, start, end);
    let box_w = if max_w > 0 { max_w } else { lines.width };
    let x0 = gfx_align_offset(format, rtl, box_w, width);
    // Walk from the line's starting edge in reading order.
    let from_edge = if rtl { x0 + width - x } else { x - x0 };
    let mut pen = 0;
    let mut position = end;
    let mut trailing = false;
    let mut char_left = width;
    let mut char_width = 0;
    for i in 0..count {
        if from_edge < pen + widths[i] {
            position = start + i;
            trailing = from_edge >= pen + widths[i] / 2;
            char_left = x0 + if rtl { width - pen - widths[i] } else { pen };
            char_width = widths[i];
            break;
        }
        pen += widths[i];
    }
    if position == end && count > 0 {
        trailing = true;
        char_left = x0 + if rtl { 0 } else { width - widths[count - 1] };
        char_width = widths[count - 1];
        position = end - 1;
    }
    let inside = x >= x0 && x < x0 + width.max(1)
        && y >= line_index as i32 * lines.line_h
        && y < (line_index as i32 + 1) * lines.line_h;
    if !gfx_put32(process, a[3], trailing as u32)
        || !gfx_put32(process, a[4], inside as u32)
        || !gfx_hit_metrics(process, a[5], position, trailing, inside,
                            char_left, line_index as i32 * lines.line_h,
                            char_width, lines.line_h)
    {
        return E_POINTER;
    }
    S_OK
}

fn gfx_hit_position(process: usize, format: &GfxTextFormat,
                    layout: Option<GfxTextLayout>, a: &[u64; 12]) -> u64 {
    // HitTestTextPosition(position, trailing, x*, y*, metrics*)
    let layout = layout.unwrap_or(NO_GFX_LAYOUT);
    let position = (a[1] as u32 as usize).min(layout.len);
    let trailing = a[2] != 0;
    let max_w = (gfx_fx(layout.max_w).unwrap_or(0) + 128) / 256;
    let lines = gfx_lines(format, Some(&layout),
                          &layout.text[..layout.len],
                          (max_w > 0).then_some(max_w));
    let mut found = (0usize, 0usize, 0usize, 0i32);
    for i in 0..lines.count.min(32) {
        let (start, end, width) = lines.lines[i];
        if position >= start && position <= end {
            found = (i, start, end, width);
            break;
        }
        found = (i, start, end, width);
    }
    let (line_index, start, end, width) = found;
    let rtl = gfx_line_rtl(format, &layout.text[start..end]);
    let (widths, _) = gfx_char_widths(format, &layout, start, end);
    let mut pen = 0;
    for i in start..position.min(end) {
        pen += widths[i - start];
    }
    let char_width = if position < end {
        widths[position - start]
    } else {
        0
    };
    if trailing {
        pen += char_width;
    }
    let box_w = if max_w > 0 { max_w } else { lines.width };
    let x0 = gfx_align_offset(format, rtl, box_w, width);
    let x = x0 + if rtl { width - pen } else { pen };
    let y = line_index as i32 * lines.line_h;
    if !gfx_put32(process, a[3], gfx_float_bits(x as i64 * 256))
        || !gfx_put32(process, a[4], gfx_float_bits(y as i64 * 256))
        || !gfx_hit_metrics(process, a[5], position, trailing, true,
                            if rtl { x - char_width } else { x - if trailing { char_width } else { 0 } },
                            y, char_width, lines.line_h)
    {
        return E_POINTER;
    }
    S_OK
}

// ---- Direct2D: drawing into the program window -----------------------------

fn gfx_client_size() -> (i32, i32) {
    let gui = &state().gui;
    let target = dx().gfx.target;
    let w = if target.pixel_w > 0 { target.pixel_w } else { client_w_of(gui) };
    let h = if target.pixel_h > 0 { target.pixel_h } else { client_h_of(gui) };
    (w.clamp(0, GUI_BITMAP_STRIDE as i32), h.clamp(0, GUI_BITMAP_H as i32))
}

fn gfx_surface() -> &'static mut [u32] {
    let gui = &state().gui;
    let buffer = if gui.painting {
        1 - gui.bitmap_front
    } else {
        gui.bitmap_front
    };
    let at = unsafe {
        (*ptr::addr_of!(GUI_SURFACES))[active_slot()][buffer.min(1)]
    };
    surface_slice(at)
}

/// The target state behind a target slot, copied out.
fn gfx_target_of(slot: usize) -> Option<GfxTarget> {
    match slot {
        D2D_TARGET => Some(dx().gfx.target),
        D2D_SURFACE_TARGET => Some(dx().gfx.surface_target),
        D2D_BITMAP_TARGET => Some(dx().gfx.bitmap_target),
        _ => None,
    }
}

fn gfx_target_mut(slot: usize) -> Option<&'static mut GfxTarget> {
    match slot {
        D2D_TARGET => Some(&mut dx().gfx.target),
        D2D_SURFACE_TARGET => Some(&mut dx().gfx.surface_target),
        D2D_BITMAP_TARGET => Some(&mut dx().gfx.bitmap_target),
        _ => None,
    }
}

/// A free slot in a bounded range, or None when all are held.
fn gfx_free_slot(mut range: core::ops::Range<usize>) -> Option<usize> {
    range.find(|&s| !dx().objects[s].used)
}

/// Where a target's pixels live and how big they are.  The HWND
/// target is the window client bitmap; the others are the
/// straight-alpha RGBA pools (or a WIC bitmap's pixels).
#[derive(Clone, Copy)]
struct GfxCanvas {
    kind: u32,
    wic_slot: usize,
    w: i32,
    h: i32,
    /// Device-pixel origin of this canvas: nonzero only for a
    /// pushed layer, whose buffer starts at its content bounds.
    ox: i32,
    oy: i32,
}

fn gfx_canvas(target: &GfxTarget) -> GfxCanvas {
    if target.layer_depth > 0 {
        let use_ = target.layer_stack[target.layer_depth.min(2) - 1];
        return GfxCanvas {
            kind: GFX_TARGET_LAYER,
            wic_slot: target.layer_depth.min(2) - 1,
            w: use_.w, h: use_.h, ox: use_.bounds[0], oy: use_.bounds[1],
        };
    }
    gfx_canvas_underlying(target)
}

/// The canvas below any pushed layers.
fn gfx_canvas_underlying(target: &GfxTarget) -> GfxCanvas {
    match target.kind {
        GFX_TARGET_SURFACE => GfxCanvas {
            kind: target.kind, wic_slot: DX_NONE,
            w: dx().gfx.surface.w, h: dx().gfx.surface.h, ox: 0, oy: 0,
        },
        GFX_TARGET_BITMAP => GfxCanvas {
            kind: target.kind, wic_slot: DX_NONE,
            w: target.pixel_w, h: target.pixel_h, ox: 0, oy: 0,
        },
        GFX_TARGET_WIC => {
            let (w, h) = wic_source_size(target.wic_slot);
            GfxCanvas {
                kind: target.kind, wic_slot: target.wic_slot, w, h,
                ox: 0, oy: 0,
            }
        }
        _ => {
            let (w, h) = gfx_client_size();
            GfxCanvas {
                kind: GFX_TARGET_HWND, wic_slot: DX_NONE, w, h,
                ox: 0, oy: 0,
            }
        }
    }
}

/// One straight-alpha RGBA pixel of a pool canvas, by kind.
fn gfx_pool_pixel(kind: u32, wic_slot: usize, x: i32, y: i32)
    -> Option<[u8; 4]>
{
    let (pool, stride): (&[u8], i32) = match kind {
        GFX_TARGET_SURFACE => unsafe {
            (&*ptr::addr_of!(GFX_SURFACE_PIXELS), GFX_SURFACE_MAX_W)
        },
        GFX_TARGET_BITMAP => unsafe {
            (&*ptr::addr_of!(GFX_COMPAT_PIXELS), GFX_BITMAP_MAX)
        },
        GFX_TARGET_WIC => return wic_pixel(wic_slot, x, y),
        GFX_TARGET_LAYER => unsafe {
            let pool = &*ptr::addr_of!(GFX_LAYER_PIXELS);
            let base = wic_slot.min(1) * 1600 * 854 * 4;
            (&pool[base..base + 1600 * 854 * 4], GFX_LAYER_MAX_W)
        },
        _ => return None,
    };
    if x < 0 || y < 0 || x >= stride {
        return None;
    }
    let at = (y * stride + x) as usize * 4;
    pool.get(at..at + 4).map(|p| [p[0], p[1], p[2], p[3]])
}

fn gfx_pool_set(kind: u32, wic_slot: usize, x: i32, y: i32, px: [u8; 4]) {
    let (pool, stride): (&mut [u8], i32) = match kind {
        GFX_TARGET_SURFACE => unsafe {
            (&mut *ptr::addr_of_mut!(GFX_SURFACE_PIXELS), GFX_SURFACE_MAX_W)
        },
        GFX_TARGET_BITMAP => unsafe {
            (&mut *ptr::addr_of_mut!(GFX_COMPAT_PIXELS), GFX_BITMAP_MAX)
        },
        GFX_TARGET_WIC => {
            wic_set_pixel(wic_slot, x, y, px);
            return;
        }
        GFX_TARGET_LAYER => unsafe {
            let pool = &mut *ptr::addr_of_mut!(GFX_LAYER_PIXELS);
            let base = wic_slot.min(1) * 1600 * 854 * 4;
            (&mut pool[base..base + 1600 * 854 * 4], GFX_LAYER_MAX_W)
        },
        _ => return,
    };
    if x < 0 || y < 0 || x >= stride {
        return;
    }
    let at = (y * stride + x) as usize * 4;
    if at + 4 <= pool.len() {
        pool[at..at + 4].copy_from_slice(&px);
    }
}

/// Read one canvas pixel as straight RGBA.  The window canvas's
/// zero is transparent glass; anything drawn is opaque there.
fn gfx_canvas_get(canvas: &GfxCanvas, x: i32, y: i32) -> [u8; 4] {
    let (x, y) = (x - canvas.ox, y - canvas.oy);
    if canvas.kind == GFX_TARGET_HWND {
        if x < 0 || y < 0 || x >= canvas.w || y >= canvas.h {
            return [0; 4];
        }
        let pixels = gfx_surface();
        let at = y as usize * GUI_BITMAP_STRIDE + x as usize;
        let v = pixels.get(at).copied().unwrap_or(0);
        if v == 0 {
            [0; 4]
        } else {
            [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
        }
    } else if x < 0 || y < 0 || x >= canvas.w || y >= canvas.h {
        [0; 4]
    } else {
        gfx_pool_pixel(canvas.kind, canvas.wic_slot, x, y)
            .unwrap_or([0; 4])
    }
}

/// Replace one canvas pixel whole (Clear, copies).
fn gfx_canvas_set(canvas: &GfxCanvas, x: i32, y: i32, px: [u8; 4]) {
    let (x, y) = (x - canvas.ox, y - canvas.oy);
    if x < 0 || y < 0 || x >= canvas.w || y >= canvas.h {
        return;
    }
    if canvas.kind == GFX_TARGET_HWND {
        let pixels = gfx_surface();
        let at = y as usize * GUI_BITMAP_STRIDE + x as usize;
        if at < pixels.len() {
            pixels[at] = if px[3] == 0 {
                0
            } else {
                // Resolve over the glass the compositor shows.
                let a = px[3] as u32;
                let mix = |src: u8, dst: u32|
                    (src as u32 * a + dst * (255 - a)) / 255;
                0xff00_0000 | mix(px[0], 0x0c) << 16
                    | mix(px[1], 0x1a) << 8 | mix(px[2], 0x36)
            };
        }
    } else {
        gfx_pool_set(canvas.kind, canvas.wic_slot, x, y, px);
    }
}

/// Blend one colour over a canvas pixel, straight alpha.
fn gfx_canvas_blend(canvas: &GfxCanvas, x: i32, y: i32, clip: [i32; 4],
                    rgb: [u32; 3], alpha: u32) {
    if alpha == 0 || x < 0 || y < 0 || x >= canvas.w || y >= canvas.h
        || x < clip[0] || y < clip[1] || x >= clip[2] || y >= clip[3]
    {
        return;
    }
    let a = alpha.min(256);
    if canvas.kind == GFX_TARGET_HWND {
        let pixels = gfx_surface();
        gfx_blend(pixels, x, y, canvas.w, canvas.h, clip, rgb, a);
        return;
    }
    let dst = gfx_canvas_get(canvas, x, y);
    let da = dst[3] as u32;
    let out_a = a + da * (256 - a) / 256;
    if out_a == 0 {
        gfx_canvas_set(canvas, x, y, [0; 4]);
        return;
    }
    let mix = |src: u32, dst: u8| -> u8 {
        ((src * a + dst as u32 * da * (256 - a) / 256) / out_a)
            .min(255) as u8
    };
    gfx_canvas_set(canvas, x, y, [
        mix(rgb[0], dst[0]), mix(rgb[1], dst[1]), mix(rgb[2], dst[2]),
        (out_a * 255 / 256) as u8,
    ]);
}

/// One blended pixel.  The surface's zero is Flow glass; a
/// translucent colour over glass is resolved against the glass
/// colour the compositor really shows, because the compositor
/// itself takes the surface as opaque-or-glass.
fn gfx_blend(pixels: &mut [u32], x: i32, y: i32, w: i32, h: i32,
             clip: [i32; 4], rgb: [u32; 3], alpha: u32) {
    if alpha == 0 || x < 0 || y < 0 || x >= w || y >= h
        || x < clip[0] || y < clip[1] || x >= clip[2] || y >= clip[3]
    {
        return;
    }
    let at = y as usize * GUI_BITMAP_STRIDE + x as usize;
    if at >= pixels.len() {
        return;
    }
    let dst = pixels[at];
    let (dr, dg, db) = if dst == 0 {
        (0x0c, 0x1a, 0x36) // the glass under the client area
    } else {
        ((dst >> 16) & 0xff, (dst >> 8) & 0xff, dst & 0xff)
    };
    let a = alpha.min(256);
    let mix = |src: u32, dst: u32| (src * a + dst * (256 - a)) / 256;
    pixels[at] = 0xff00_0000
        | mix(rgb[0], dr) << 16
        | mix(rgb[1], dg) << 8
        | mix(rgb[2], db);
}

struct GfxPaint {
    rgb: [u32; 3],
    alpha: u32,
    /// A bitmap brush's bitmap slot, or DX_NONE.
    bitmap: usize,
    /// A gradient brush's slot, or DX_NONE.
    gradient: usize,
    extend_x: u32,
    extend_y: u32,
    interp: u32,
    transform: [i32; 6],
}

fn gfx_paint(process: usize, at: u64) -> Option<GfxPaint> {
    let slot = dx_object(process, at)?;
    if (D2D_BRUSHES..DWRITE_FACTORY).contains(&slot) {
        let brush = dx().gfx.brushes[slot - D2D_BRUSHES];
        let alpha = (gfx_fx(brush.color[3]).unwrap_or(0).clamp(0, 256)
            * gfx_fx(brush.opacity).unwrap_or(0).clamp(0, 256) / 256)
            as u32;
        return Some(GfxPaint {
            rgb: [
                gfx_component(brush.color[0]),
                gfx_component(brush.color[1]),
                gfx_component(brush.color[2]),
            ],
            alpha,
            bitmap: DX_NONE,
            gradient: DX_NONE,
            extend_x: 0,
            extend_y: 0,
            interp: 0,
            transform: brush.transform,
        });
    }
    if (D2D_BITMAP_BRUSHES..DXGI_SURFACE).contains(&slot) {
        let brush = dx().gfx.bitmap_brushes[slot - D2D_BITMAP_BRUSHES];
        if brush.bitmap == DX_NONE || !dx().objects[brush.bitmap].used {
            return None;
        }
        let alpha = gfx_fx(brush.opacity).unwrap_or(0).clamp(0, 256)
            as u32;
        return Some(GfxPaint {
            rgb: [0; 3],
            alpha,
            bitmap: brush.bitmap,
            gradient: DX_NONE,
            extend_x: brush.extend_x,
            extend_y: brush.extend_y,
            interp: brush.interp,
            transform: brush.transform,
        });
    }
    if (D2D_GRADIENT_BRUSHES..D2D_LAYERS).contains(&slot) {
        let brush =
            dx().gfx.gradient_brushes[slot - D2D_GRADIENT_BRUSHES];
        if brush.collection == DX_NONE
            || !dx().objects[brush.collection].used
        {
            return None;
        }
        let alpha = gfx_fx(brush.opacity).unwrap_or(0).clamp(0, 256)
            as u32;
        return Some(GfxPaint {
            rgb: [0; 3],
            alpha,
            bitmap: DX_NONE,
            gradient: slot,
            extend_x: 0,
            extend_y: 0,
            interp: 0,
            transform: brush.transform,
        });
    }
    None
}

/// One bitmap pixel, straight RGBA; a shared bitmap reads the
/// surface pool it shares.
fn gfx_bitmap_pixel(slot: usize, x: i32, y: i32) -> [u8; 4] {
    let bitmap = dx().gfx.bitmaps[slot - D2D_BITMAPS];
    if x < 0 || y < 0 || x >= bitmap.w || y >= bitmap.h {
        return [0; 4];
    }
    if bitmap.shared {
        return gfx_pool_pixel(GFX_TARGET_SURFACE, DX_NONE, x, y)
            .unwrap_or([0; 4]);
    }
    let pool = unsafe { &*ptr::addr_of!(GFX_BITMAP_PIXELS) };
    let base = (slot - D2D_BITMAPS) * 512 * 512 * 4;
    let at = base + (y * GFX_BITMAP_MAX + x) as usize * 4;
    [pool[at], pool[at + 1], pool[at + 2], pool[at + 3]]
}

fn gfx_bitmap_set(slot: usize, x: i32, y: i32, px: [u8; 4]) {
    let bitmap = dx().gfx.bitmaps[slot - D2D_BITMAPS];
    if x < 0 || y < 0 || x >= bitmap.w || y >= bitmap.h {
        return;
    }
    if bitmap.shared {
        gfx_pool_set(GFX_TARGET_SURFACE, DX_NONE, x, y, px);
        return;
    }
    let pool = unsafe { &mut *ptr::addr_of_mut!(GFX_BITMAP_PIXELS) };
    let base = (slot - D2D_BITMAPS) * 512 * 512 * 4;
    let at = base + (y * GFX_BITMAP_MAX + x) as usize * 4;
    pool[at..at + 4].copy_from_slice(&px);
}

/// Sample a bitmap at fixed-point pixel coordinates with the
/// brush's extend modes: clamp, wrap or mirror, nearest or
/// linear.  Coordinates outside a clamped edge take the edge.
fn gfx_bitmap_sample(slot: usize, fx: i32, fy: i32,
                     extend_x: u32, extend_y: u32, interp: u32)
    -> [u8; 4]
{
    let bitmap = dx().gfx.bitmaps[slot - D2D_BITMAPS];
    let wrap = |v: i32, size: i32, mode: u32| -> i32 {
        if size <= 0 {
            return 0;
        }
        match mode {
            1 => v.rem_euclid(size * 256),
            2 => {
                let period = size * 512;
                let m = v.rem_euclid(period);
                if m >= size * 256 { period - m } else { m }
            }
            _ => v.clamp(0, size * 256 - 1),
        }
    };
    let fx = wrap(fx, bitmap.w, extend_x);
    let fy = wrap(fy, bitmap.h, extend_y);
    if interp == 0 {
        return gfx_bitmap_pixel(slot, fx / 256, fy / 256);
    }
    // Linear between pixel centres.
    let (x0, tx) = (fx / 256, (fx % 256) as u32);
    let (y0, ty) = (fy / 256, (fy % 256) as u32);
    let at = |x: i32, y: i32| {
        gfx_bitmap_pixel(slot,
            wrap(x * 256, bitmap.w, extend_x) / 256,
            wrap(y * 256, bitmap.h, extend_y) / 256)
    };
    let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1),
                        at(x0 + 1, y0 + 1));
    let mut out = [0u8; 4];
    for i in 0..4 {
        // Premultiplied interpolation: colour weighted by alpha,
        // so a transparent neighbour cannot halo the edge.
        let pa = |p: [u8; 4]| p[i] as u32 * p[3] as u32 / 255;
        let top = if i == 3 {
            a[3] as u32 * (256 - tx) + b[3] as u32 * tx
        } else {
            pa(a) * (256 - tx) + pa(b) * tx
        };
        let low = if i == 3 {
            c[3] as u32 * (256 - tx) + d[3] as u32 * tx
        } else {
            pa(c) * (256 - tx) + pa(d) * tx
        };
        let v = (top * (256 - ty) + low * ty) / 65536;
        out[i] = v.min(255) as u8;
    }
    if out[3] > 0 {
        for i in 0..3 {
            out[i] = (out[i] as u32 * 255 / out[3] as u32).min(255) as u8;
        }
    }
    out
}

/// The colour a paint gives at a device pixel of a target: a
/// solid colour, or the bitmap brush sampled through the inverse
/// target and brush transforms at the bitmap's own DPI.
fn gfx_paint_at(target: &GfxTarget, paint: &GfxPaint, x: i32, y: i32)
    -> ([u32; 3], u32)
{
    if paint.bitmap == DX_NONE && paint.gradient == DX_NONE {
        return (paint.rgb, paint.alpha);
    }
    // Device fixed-point centre -> target DIPs (undo DPI, then
    // the target transform) -> brush space (undo brush transform,
    // rotation and shear included).
    let undo = |dev: i32, dpi: i32, scale: i32, shift: i32| -> i32 {
        let dip = dev as i64 * 96 * 256 / dpi.max(1) as i64;
        ((dip - shift as i64) * 256 / scale.max(1) as i64) as i32
    };
    let bx = undo(x * 256 + 128, target.dpi_x,
                  target.transform[0], target.transform[4]);
    let by = undo(y * 256 + 128, target.dpi_y,
                  target.transform[3], target.transform[5]);
    let Some((ux, uy)) = gfx_unapply_affine(paint.transform, bx, by)
    else {
        return ([0; 3], 0);
    };
    if paint.gradient != DX_NONE {
        return gfx_gradient_at(paint, ux, uy);
    }
    let bitmap = dx().gfx.bitmaps[paint.bitmap - D2D_BITMAPS];
    let fx = (ux as i64 * bitmap.dpi_x as i64 / (96 * 256)) as i32;
    let fy = (uy as i64 * bitmap.dpi_y as i64 / (96 * 256)) as i32;
    let px = gfx_bitmap_sample(paint.bitmap, fx, fy,
                               paint.extend_x, paint.extend_y,
                               paint.interp);
    ([px[0] as u32, px[1] as u32, px[2] as u32],
     paint.alpha * px[3] as u32 / 255)
}

/// DIP fixed-point to device fixed-point through the target
/// transform and DPI.
fn gfx_device(target: &GfxTarget, x: i32, y: i32) -> (i32, i32) {
    let (tx, ty) = gfx_apply(target.transform, x, y);
    (
        (tx as i64 * target.dpi_x as i64 / (96 * 256)) as i32,
        (ty as i64 * target.dpi_y as i64 / (96 * 256)) as i32,
    )
}

/// The target clip in device pixels, intersected with the
/// canvas's own device rectangle (a layer's bounds).
fn gfx_clip_px(target: &GfxTarget, canvas: &GfxCanvas) -> [i32; 4] {
    let bounds = [canvas.ox, canvas.oy,
                  canvas.ox + canvas.w, canvas.oy + canvas.h];
    match target.clip {
        None => bounds,
        Some(clip) => [
            (clip[0] / 256).max(bounds[0]),
            (clip[1] / 256).max(bounds[1]),
            ((clip[2] + 255) / 256).min(bounds[2]),
            ((clip[3] + 255) / 256).min(bounds[3]),
        ],
    }
}

/// Fill a device-space region, 2x2 supersampled when the target
/// antialiases per-primitive.  `inside` takes device fixed-point.
fn gfx_fill<F: Fn(i32, i32) -> bool>(target: &GfxTarget, paint: &GfxPaint,
                                     bbox: [i32; 4], inside: F) {
    gfx_fill_opacity(target, paint, None, bbox, inside)
}

/// Fill with an optional opacity brush: its alpha at each pixel
/// multiplies the paint's, as FillGeometry's third argument does.
fn gfx_fill_opacity<F: Fn(i32, i32) -> bool>(
    target: &GfxTarget, paint: &GfxPaint,
    opacity: Option<&GfxPaint>, bbox: [i32; 4], inside: F,
) {
    let canvas = gfx_canvas(target);
    let clip = gfx_clip_px(target, &canvas);
    let x0 = (bbox[0] / 256 - 1).max(clip[0]);
    let y0 = (bbox[1] / 256 - 1).max(clip[1]);
    let x1 = ((bbox[2] + 255) / 256 + 1).min(clip[2]);
    let y1 = ((bbox[3] + 255) / 256 + 1).min(clip[3]);
    let aa = target.antialias == 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let coverage = if aa {
                let mut hits = 0u32;
                for (ox, oy) in [(64, 64), (192, 64), (64, 192), (192, 192)] {
                    if inside(x * 256 + ox, y * 256 + oy) {
                        hits += 1;
                    }
                }
                hits * 64
            } else if inside(x * 256 + 128, y * 256 + 128) {
                256
            } else {
                0
            };
            if coverage > 0 {
                let (rgb, alpha) = gfx_paint_at(target, paint, x, y);
                let alpha = match opacity {
                    Some(brush) => {
                        alpha * gfx_paint_at(target, brush, x, y).1
                            / 256
                    }
                    None => alpha,
                };
                gfx_canvas_blend(&canvas, x, y, clip, rgb,
                                 alpha * coverage / 256);
            }
        }
    }
}

fn gfx_rounded_inside(rect: [i32; 4], rx: i32, ry: i32, x: i32, y: i32) -> bool {
    if x < rect[0] || y < rect[1] || x >= rect[2] || y >= rect[3] {
        return false;
    }
    let rx = rx.min((rect[2] - rect[0]) / 2).max(0);
    let ry = ry.min((rect[3] - rect[1]) / 2).max(0);
    if rx == 0 || ry == 0 {
        return true;
    }
    let cx = if x < rect[0] + rx {
        rect[0] + rx
    } else if x >= rect[2] - rx {
        rect[2] - rx
    } else {
        return true;
    };
    let cy = if y < rect[1] + ry {
        rect[1] + ry
    } else if y >= rect[3] - ry {
        rect[3] - ry
    } else {
        return true;
    };
    let dx = (x - cx) as i64;
    let dy = (y - cy) as i64;
    dx * dx * (ry as i64 * ry as i64) + dy * dy * (rx as i64 * rx as i64)
        <= (rx as i64 * ry as i64) * (rx as i64 * ry as i64)
}

/// One shaped line into any canvas, glyph by glyph with the
/// same sampling wide_draw uses, blended at the paint's alpha
/// (a bitmap brush samples per pixel).  The window canvas keeps
/// wide_draw for the opaque solid case it always drew.
#[allow(clippy::too_many_arguments)]
fn gfx_draw_line_canvas(canvas: &GfxCanvas, target: &GfxTarget,
                        paint: &GfxPaint, o: GdiObject, x: i32,
                        y: i32, units: &[u16], rtl: bool,
                        clip: [i32; 4]) {
    let cell = o.width;
    let mut visual = [0u16; 192];
    let glyphs: &[u16] = if units.iter().all(|&c| c < 128) {
        units
    } else {
        let n = arabic::visual_order(units, rtl, &mut visual);
        &visual[..n]
    };
    let mut pen = x;
    for &cp in glyphs {
        let Some((base, g, reference, dy)) = wide_glyph(o, cp) else {
            continue;
        };
        let dw = wide_scaled(o, reference, g.width as i32);
        let dh = wide_scaled(o, reference, base.height as i32);
        let top = y + dy * cell / reference;
        let cached = glyph_coverage(o, cp, base, g, reference);
        for ddy in 0..dh {
            let shear = if o.style & FONT_ITALIC != 0 {
                (dh - 1 - ddy) / 5
            } else {
                0
            };
            for dx in 0..dw {
                let cover = match cached {
                    Some((bytes, cdw, _)) =>
                        bytes[(ddy * cdw + dx) as usize] as u32,
                    None => glyph_alpha(base, g, dw, dh, dx, ddy),
                };
                if cover == 0 {
                    continue;
                }
                let px = pen + dx - wide_scaled(o, reference, 1).min(2)
                    + shear;
                let py = top + ddy;
                let (rgb, alpha) = gfx_paint_at(target, paint, px, py);
                gfx_canvas_blend(canvas, px, py, clip, rgb,
                                 alpha * cover / 255);
            }
        }
        pen += wide_scaled(o, reference, g.advance as i32);
    }
    for (flag, ly) in [(FONT_UNDERLINE, y + cell - 2),
                       (FONT_STRIKE, y + cell / 2)] {
        if o.style & flag != 0 {
            let width = wide_width(o, units, rtl);
            for px in x..x + width {
                let (rgb, alpha) = gfx_paint_at(target, paint, px, ly);
                gfx_canvas_blend(canvas, px, ly, clip, rgb, alpha);
                if cell >= 28 {
                    let (rgb, alpha) =
                        gfx_paint_at(target, paint, px, ly + 1);
                    gfx_canvas_blend(canvas, px, ly + 1, clip, rgb,
                                     alpha);
                }
            }
        }
    }
}

fn gfx_draw_text(process: usize, target: &GfxTarget,
                 origin: (i32, i32), rect: Option<[i32; 4]>,
                 format: GfxTextFormat, layout: Option<GfxTextLayout>,
                 text: &[u16], paint: &GfxPaint) {
    let target = *target;
    let canvas = gfx_canvas(&target);
    let clip = gfx_clip_px(&target, &canvas);
    let max_w_dip = rect.map(|r| (r[2] - r[0]) / 256)
        .or_else(|| layout.and_then(|l| {
            let v = (gfx_fx(l.max_w).unwrap_or(0) + 128) / 256;
            (v > 0).then_some(v)
        }));
    let lines = gfx_lines(&format, layout.as_ref(), text, max_w_dip);
    // Device scale from transform and DPI, applied to the font
    // cell so measured and drawn sizes stay together.
    let scale_x = target.transform[0] as i64 * target.dpi_x as i64
        / (96 * 256);
    let scale_y = target.transform[3] as i64 * target.dpi_y as i64
        / (96 * 256);
    let base_font = gfx_font(&format, layout.as_ref());
    let cell = ((base_font.width as i64 * scale_y) / 256).clamp(6, 96) as i32;
    let mut font = base_font;
    font.width = cell;
    let line_h = ((lines.line_h as i64 * scale_y) / 256).max(1) as i32;
    let (origin_x, origin_y) = gfx_device(&target, origin.0, origin.1);
    let (origin_x, origin_y) = (origin_x / 256, origin_y / 256);
    let box_w = rect.map(|r| {
        let (x0, _) = gfx_device(&target, r[0], r[1]);
        let (x1, _) = gfx_device(&target, r[2], r[3]);
        (x1 - x0) / 256
    }).unwrap_or_else(|| {
        (max_w_dip.unwrap_or(lines.width) as i64 * scale_x / 256) as i32
    });
    let box_h = rect.map(|r| {
        let (_, y0) = gfx_device(&target, r[0], r[1]);
        let (_, y1) = gfx_device(&target, r[2], r[3]);
        (y1 - y0) / 256
    }).unwrap_or(lines.height);
    let total_h = lines.count as i32 * line_h;
    let mut y = origin_y + match format.para_align {
        1 => ((box_h - total_h) / 2).max(0),
        2 => (box_h - total_h).max(0),
        _ => 0,
    };
    let colorref = paint.rgb[0] | paint.rgb[1] << 8 | paint.rgb[2] << 16;
    for i in 0..lines.count.min(32) {
        let (start, end, width_dip) = lines.lines[i];
        let width = (width_dip as i64 * scale_x / 256) as i32;
        let rtl = gfx_line_rtl(&format, &text[start..end]);
        // Alignment in device pixels, same rule the hit tests
        // measure with (gfx_align_offset, scaled here).
        let x = origin_x + match format.align {
            1 => if rtl { 0 } else { (box_w - width).max(0) },
            2 => ((box_w - width) / 2).max(0),
            _ => if rtl { (box_w - width).max(0) } else { 0 },
        };
        if canvas.kind == GFX_TARGET_HWND && paint.bitmap == DX_NONE
            && paint.gradient == DX_NONE && paint.alpha >= 256
        {
            let pixels = gfx_surface();
            wide_draw(pixels, canvas.w, canvas.h, font, x, y + (line_h - cell) / 2,
                      &text[start..end], rtl, colorref, 0, false,
                      (clip[0], clip[1], clip[2], clip[3]));
        } else {
            gfx_draw_line_canvas(&canvas, &target, paint, font, x,
                                 y + (line_h - cell) / 2,
                                 &text[start..end], rtl, clip);
        }
        y += line_h;
    }
    let _ = process;
}

fn gfx_d2d_create_factory(process: usize, a: &[u64; 12]) -> u64 {
    // D2D1CreateFactory(type, riid, options, out)
    if a[3] == 0 {
        return E_POINTER;
    }
    gfx_out(process, a[3], 0);
    if a[0] as u32 > 1 {
        return E_INVALIDARG;
    }
    let debug = if a[2] != 0 {
        gfx_get32(process, a[2]).unwrap_or(99)
    } else {
        0
    };
    if debug > 3 {
        return E_INVALIDARG;
    }
    let Some(iid) = dx_iid(process, a[1]) else {
        return E_POINTER;
    };
    if iid != IID_IUNKNOWN && iid != IID_D2D_FACTORY {
        return E_NOINTERFACE;
    }
    if !gfx_claim(process) {
        return gfx_refused(b"D2D1CreateFactory");
    }
    let fresh = !dx().objects[D2D_FACTORY].used;
    let address = gfx_make(process, D2D_FACTORY, DX_NONE);
    if fresh {
        dx().gfx.d2d_type = a[0] as u32;
        dx().gfx.d2d_debug = debug;
    }
    if gfx_out(process, a[3], address) { S_OK } else { E_POINTER }
}

fn gfx_dwrite_create_factory(process: usize, a: &[u64; 12]) -> u64 {
    // DWriteCreateFactory(type, riid, out)
    if a[2] == 0 {
        return E_POINTER;
    }
    gfx_out(process, a[2], 0);
    if a[0] as u32 > 1 {
        return E_INVALIDARG;
    }
    let Some(iid) = dx_iid(process, a[1]) else {
        return E_POINTER;
    };
    if iid != IID_IUNKNOWN && iid != IID_DWRITE_FACTORY {
        return E_NOINTERFACE;
    }
    if !gfx_claim(process) {
        return gfx_refused(b"DWriteCreateFactory");
    }
    let fresh = !dx().objects[DWRITE_FACTORY].used;
    let address = gfx_make(process, DWRITE_FACTORY, DX_NONE);
    if fresh {
        dx().gfx.dwrite_type = a[0] as u32;
    }
    if gfx_out(process, a[2], address) { S_OK } else { E_POINTER }
}

fn gfx_d2d_create_target(process: usize, a: &[u64; 12]) -> u64 {
    // CreateHwndRenderTarget(render props, hwnd props, out)
    if a[3] == 0 {
        return E_POINTER;
    }
    gfx_out(process, a[3], 0);
    if dx().objects[D2D_TARGET].used {
        serial::write(b"gfx: CreateHwndRenderTarget refused, one render target at a time\n");
        return E_OUTOFMEMORY;
    }
    if !state().gui.exists {
        serial::write(b"gfx: CreateHwndRenderTarget refused, no window yet\n");
        return DXGI_ERROR_INVALID_CALL;
    }
    let mut target = NO_GFX_TARGET;
    if a[1] != 0 {
        let kind = gfx_get32(process, a[1]).unwrap_or(99);
        let format = gfx_get32(process, a[1] + 4).unwrap_or(99);
        let alpha = gfx_get32(process, a[1] + 8).unwrap_or(99);
        let dpi_x = gfx_fx_at(process, a[1], 12).unwrap_or(-1);
        let dpi_y = gfx_fx_at(process, a[1], 16).unwrap_or(-1);
        let usage = gfx_get32(process, a[1] + 20).unwrap_or(99);
        // minLevel is read from the same struct tail when present.
        let level = gfx_get32(process, a[1] + 24).unwrap_or(0);
        if kind == 1 {
            serial::write(b"gfx: hardware Direct2D target refused, Flow draws in software\n");
            return DXGI_ERROR_UNSUPPORTED;
        }
        if kind > 2 || !matches!(format, 0 | 28 | 87 | 88) || alpha > 2
            || usage > 1 || level != 0
        {
            serial::write(b"gfx: CreateHwndRenderTarget properties refused\n");
            return DXGI_ERROR_UNSUPPORTED;
        }
        if dpi_x != 0 {
            if !(48 * 256..=480 * 256).contains(&dpi_x) {
                return E_INVALIDARG;
            }
            target.dpi_x = dpi_x;
        }
        if dpi_y != 0 {
            if !(48 * 256..=480 * 256).contains(&dpi_y) {
                return E_INVALIDARG;
            }
            target.dpi_y = dpi_y;
        }
        target.pixel_format = format;
        target.alpha_mode = alpha;
    }
    if a[2] == 0 {
        return E_POINTER;
    }
    let hwnd = gfx_get64(process, a[2]).unwrap_or(0);
    if hwnd != HWND {
        serial::write(b"gfx: CreateHwndRenderTarget refused, not this program's window\n");
        return E_INVALIDARG;
    }
    let pixel_w = gfx_get32(process, a[2] + 8).unwrap_or(0) as i32;
    let pixel_h = gfx_get32(process, a[2] + 12).unwrap_or(0) as i32;
    let present = gfx_get32(process, a[2] + 16).unwrap_or(99);
    if present > 3 {
        return E_INVALIDARG;
    }
    if pixel_w < 0 || pixel_h < 0
        || pixel_w > GUI_BITMAP_STRIDE as i32
        || pixel_h > GUI_BITMAP_H as i32
    {
        return E_INVALIDARG;
    }
    target.pixel_w = pixel_w;
    target.pixel_h = pixel_h;
    target.present_options = present;
    dx().gfx.target = target;
    let address = gfx_make(process, D2D_TARGET, D2D_FACTORY);
    if gfx_out(process, a[3], address) { S_OK } else { E_POINTER }
}

/// Parse D2D1_BITMAP_PROPERTIES at `at` (0 = defaults): format,
/// alpha mode, dpiX, dpiY.  Only the formats Flow stores are
/// accepted; anything else is named, never silently converted.
fn gfx_bitmap_props(process: usize, at: u64)
    -> Option<(u32, u32, i32, i32)>
{
    if at == 0 {
        return Some((87, 1, 96 * 256, 96 * 256));
    }
    let format = gfx_get32(process, at)?;
    let alpha = gfx_get32(process, at + 4)?;
    let dpi_x = gfx_fx_at(process, at, 8)?;
    let dpi_y = gfx_fx_at(process, at, 12)?;
    // B8G8R8A8 87, R8G8B8A8 28, B8G8R8X8 88; alpha premultiplied
    // 1, straight 2, ignore 3 (0 = unknown reads as premultiplied
    // for a bitmap the program fills itself).
    if !matches!(format, 87 | 28 | 88) || alpha > 3 {
        serial::write(b"gfx: bitmap format refused, Flow stores B8G8R8A8/R8G8B8A8/B8G8R8X8\n");
        return None;
    }
    let dpi = |v: i32| if v == 0 { 96 * 256 } else { v };
    if !(24 * 256..=960 * 256).contains(&dpi(dpi_x))
        || !(24 * 256..=960 * 256).contains(&dpi(dpi_y))
    {
        return None;
    }
    Some((format, if alpha == 0 { 1 } else { alpha },
          dpi(dpi_x), dpi(dpi_y)))
}

/// Convert one stored-format pixel to straight RGBA.
fn gfx_pixel_in(format: u32, alpha_mode: u32, raw: [u8; 4]) -> [u8; 4] {
    let (r, g, b, a) = if format == 28 {
        (raw[0], raw[1], raw[2], raw[3])
    } else {
        (raw[2], raw[1], raw[0], raw[3])
    };
    match alpha_mode {
        3 => [r, g, b, 255], // ignore
        1 => { // premultiplied -> straight
            if a == 0 {
                [0; 4]
            } else {
                let un = |v: u8| {
                    (v as u32 * 255 / a as u32).min(255) as u8
                };
                [un(r), un(g), un(b), a]
            }
        }
        _ => [r, g, b, a],
    }
}

/// Convert straight RGBA back to a stored format.
fn gfx_pixel_out(format: u32, alpha_mode: u32, px: [u8; 4]) -> [u8; 4] {
    let [r, g, b, a] = px;
    let (r, g, b, a) = match alpha_mode {
        3 => (r, g, b, 255),
        1 => {
            let pre = |v: u8| (v as u32 * a as u32 / 255) as u8;
            (pre(r), pre(g), pre(b), a)
        }
        _ => (r, g, b, a),
    };
    if format == 28 { [r, g, b, a] } else { [b, g, r, a] }
}

/// Claim a free bitmap slot with this shape, or say why not.
fn gfx_claim_bitmap(process: usize, w: i32, h: i32, format: u32,
                    alpha_mode: u32, dpi_x: i32, dpi_y: i32,
                    shared: bool) -> Option<usize> {
    if w <= 0 || h <= 0 || w > GFX_BITMAP_MAX || h > GFX_BITMAP_MAX {
        serial::write(b"gfx: bitmap refused, Flow bitmaps are at most 512x512\n");
        return None;
    }
    let Some(free) = gfx_free_slot(D2D_BITMAPS..D2D_BITMAP_BRUSHES)
    else {
        serial::write(b"gfx: bitmap refused, four bitmaps at a time\n");
        return None;
    };
    dx().gfx.bitmaps[free - D2D_BITMAPS] = GfxBitmap {
        w, h, format, alpha_mode, dpi_x, dpi_y, shared,
    };
    gfx_make(process, free, D2D_FACTORY);
    Some(free)
}

/// Seed the surface pool from its texture's backing (BGRA ->
/// straight RGBA).  A CPU copy, stated plainly.
fn gfx_surface_seed(process: usize) -> bool {
    let surface = dx().gfx.surface;
    if surface.texture == DX_NONE || !dx().objects[surface.texture].used {
        return true;
    }
    let object = dx().objects[surface.texture];
    if object.gpu <= 0 || object.width as i32 != surface.w
        || object.height as i32 != surface.h
    {
        return false;
    }
    let (w, h) = (surface.w as usize, surface.h as usize);
    let done = gpu::visit_program_resource(
        process, dx().context as u64, object.gpu as u64, false,
        &|bytes| {
            let pool = unsafe { &mut *ptr::addr_of_mut!(GFX_SURFACE_PIXELS) };
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    let o = (y * GFX_SURFACE_MAX_W as usize + x) * 4;
                    pool[o] = bytes[i + 2];
                    pool[o + 1] = bytes[i + 1];
                    pool[o + 2] = bytes[i];
                    pool[o + 3] = if surface.format == 88 { 255 } else { bytes[i + 3] };
                }
            }
            true
        });
    if done == 0 {
        dx().gfx.surface.dirty = false;
        true
    } else {
        false
    }
}

/// Flush the surface pool into its texture's backing (RGBA ->
/// BGRA; alpha through for 87, opaque for 88) and transfer it.
fn gfx_surface_flush(process: usize) -> bool {
    let surface = dx().gfx.surface;
    if surface.texture == DX_NONE || !dx().objects[surface.texture].used {
        dx().gfx.surface.dirty = false;
        return true;
    }
    let object = dx().objects[surface.texture];
    if object.gpu <= 0 || object.width as i32 != surface.w
        || object.height as i32 != surface.h
    {
        return false;
    }
    let (w, h) = (surface.w as usize, surface.h as usize);
    let done = gpu::visit_program_resource(
        process, dx().context as u64, object.gpu as u64, true,
        &|bytes| {
            let pool = unsafe { &*ptr::addr_of!(GFX_SURFACE_PIXELS) };
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    let o = (y * GFX_SURFACE_MAX_W as usize + x) * 4;
                    bytes[i] = pool[o + 2];
                    bytes[i + 1] = pool[o + 1];
                    bytes[i + 2] = pool[o];
                    bytes[i + 3] = if surface.format == 88 { 255 } else { pool[o + 3] };
                }
            }
            true
        });
    if done == 0 {
        dx().gfx.surface.dirty = false;
        true
    } else {
        false
    }
}

/// IDXGISurface bound to one D3D11 texture.  Map lends the
/// program a heap-arena copy at the surface pitch, seeded from
/// the texture; a writable Unmap takes it back through the pool
/// into the texture whole.
fn gfx_surface_call(process: usize, state: &mut State, operation: u64,
                    a: &[u64; 12]) -> u64 {
    match operation {
        514 | 515 | 516 | 517 => {
            // Private data and GetParent share the DXGI code;
            // the surface's parent is the adapter when it exists.
            if operation == 514 {
                if a[2] == 0 {
                    return E_POINTER;
                }
                gfx_out(process, a[2], 0);
                if !dx().objects[DXGI_ADAPTER].used {
                    return E_NOINTERFACE;
                }
                let Some(iid) = dx_iid(process, a[1]) else {
                    return E_POINTER;
                };
                if !gfx_supports(DXGI_ADAPTER, &iid) {
                    return E_NOINTERFACE;
                }
                dx_addref(DXGI_ADAPTER);
                if gfx_out(process, a[2], dx_address(DXGI_ADAPTER)) {
                    return S_OK;
                }
                return E_POINTER;
            }
            gfx_dxgi_call(process, operation, DXGI_SURFACE, a)
        }
        699 => { // GetDevice(riid, out)
            if a[2] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[2], 0);
            if !dx().objects[DX_DEVICE].used {
                serial::write(b"gfx: IDXGISurface::GetDevice refused, no D3D11 device\n");
                return E_NOINTERFACE;
            }
            let Some(iid) = dx_iid(process, a[1]) else {
                return E_POINTER;
            };
            if !dx_supports(DX_DEVICE, &iid) {
                return E_NOINTERFACE;
            }
            dx_addref(DX_DEVICE);
            if gfx_out(process, a[2], dx_address(DX_DEVICE)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        696 => { // GetDesc(desc): DXGI_SURFACE_DESC, 20 bytes
            if a[1] == 0 || !range_ok(process, a[1], 20, true) {
                return E_POINTER;
            }
            let surface = dx().gfx.surface;
            let mut raw = [0u8; 20];
            raw[0..4].copy_from_slice(&(surface.w as u32).to_le_bytes());
            raw[4..8].copy_from_slice(&(surface.h as u32).to_le_bytes());
            raw[8..12].copy_from_slice(&surface.format.to_le_bytes());
            raw[12..16].copy_from_slice(&1u32.to_le_bytes());
            if copy_to_user(process, a[1], &raw) { S_OK } else { E_POINTER }
        }
        697 => { // Map(mapped rect*, flags)
            let surface = dx().gfx.surface;
            if surface.mapped {
                return DXGI_ERROR_INVALID_CALL;
            }
            let flags = a[2] as u32;
            if flags & !0x7 != 0 || flags & 0x3 == 0 {
                return E_INVALIDARG;
            }
            if a[1] == 0 || !range_ok(process, a[1], 16, true) {
                return E_POINTER;
            }
            let pitch = surface.w * 4;
            let bytes = (pitch * surface.h) as usize;
            let Some(block) = global_alloc(process, state, bytes, 0)
            else {
                serial::write(b"gfx: IDXGISurface::Map refused, no arena block that large\n");
                return E_OUTOFMEMORY;
            };
            state.globals[block].locks = 1;
            let address = global_address(&state.globals[block]);
            if flags & 0x4 == 0 {
                // Not discard: the program reads what is there,
                // seeded from the texture, in B8G8R8A8 order.
                if !gfx_surface_seed(process) {
                    return E_FAIL;
                }
                let mut row = [0u8; 1600 * 4];
                for y in 0..surface.h {
                    for x in 0..surface.w {
                        let px = gfx_pool_pixel(GFX_TARGET_SURFACE,
                                                DX_NONE, x, y)
                            .unwrap_or([0; 4]);
                        let i = (x * 4) as usize;
                        row[i] = px[2];
                        row[i + 1] = px[1];
                        row[i + 2] = px[0];
                        row[i + 3] = px[3];
                    }
                    if !copy_to_user(process,
                                     address + (y * pitch) as u64,
                                     &row[..pitch as usize]) {
                        global_free_record(state, block);
                        return E_POINTER;
                    }
                }
            }
            let mut raw = [0u8; 16];
            raw[0..4].copy_from_slice(&pitch.to_le_bytes());
            raw[8..16].copy_from_slice(&address.to_le_bytes());
            if !copy_to_user(process, a[1], &raw) {
                global_free_record(state, block);
                return E_POINTER;
            }
            dx().gfx.surface.mapped = true;
            dx().gfx.surface.map_flags = flags;
            dx().gfx.surface.map_block = block as i32;
            S_OK
        }
        698 => { // Unmap
            let surface = dx().gfx.surface;
            if !surface.mapped {
                return DXGI_ERROR_INVALID_CALL;
            }
            let block = surface.map_block as usize;
            if surface.map_flags & 0x2 != 0 && block < state.globals.len()
                && state.globals[block].used
            {
                let address = global_address(&state.globals[block]);
                let pitch = surface.w * 4;
                let mut row = [0u8; 1600 * 4];
                for y in 0..surface.h {
                    if !copy_from_user(process,
                                       address + (y * pitch) as u64,
                                       &mut row[..pitch as usize]) {
                        return E_POINTER;
                    }
                    for x in 0..surface.w {
                        let i = (x * 4) as usize;
                        gfx_pool_set(GFX_TARGET_SURFACE, DX_NONE, x, y,
                                     [row[i + 2], row[i + 1], row[i],
                                      row[i + 3]]);
                    }
                }
                dx().gfx.surface.dirty = true;
                if !gfx_surface_flush(process) {
                    return E_FAIL;
                }
            }
            if block < state.globals.len() && state.globals[block].used {
                global_free_record(state, block);
            }
            dx().gfx.surface.mapped = false;
            dx().gfx.surface.map_flags = 0;
            dx().gfx.surface.map_block = -1;
            S_OK
        }
        _ => E_NOTIMPL,
    }
}

/// QueryInterface(IDXGISurface) on a D3D11 texture, or
/// GetBuffer with that IID: the one surface binds to that
/// texture, holds a reference to it, and seeds its pool from
/// the texture's backing.  A different texture while the
/// surface lives is refused by name.
fn gfx_surface_from_texture(process: usize, texture: usize, out: u64)
    -> u64
{
    let object = dx().objects[texture];
    let (w, h) = (object.width as i32, object.height as i32);
    if w <= 0 || h <= 0 || w > GFX_SURFACE_MAX_W || h > GFX_SURFACE_MAX_H {
        serial::write(b"gfx: IDXGISurface refused, texture over 1600x854\n");
        return E_OUTOFMEMORY;
    }
    if dx().objects[DXGI_SURFACE].used {
        if dx().gfx.surface.texture == texture {
            dx().gfx.surface.w = w;
            dx().gfx.surface.h = h;
            dx().gfx.surface.format = object.format;
            if !gfx_surface_seed(process) {
                return E_FAIL;
            }
            dx_addref(DXGI_SURFACE);
            if gfx_out(process, out, dx_address(DXGI_SURFACE)) {
                return S_OK;
            }
            return E_POINTER;
        }
        serial::write(b"gfx: IDXGISurface refused, one surface bound to another texture at a time\n");
        return E_OUTOFMEMORY;
    }
    dx().gfx.surface = GfxSurface {
        w, h, mapped: false, map_flags: 0, map_block: -1,
        texture, format: object.format, dirty: false,
    };
    dx_addref(texture);
    if !gfx_surface_seed(process) {
        dx().gfx.surface = NO_GFX_SURFACE;
        dx_release(process, texture);
        return E_FAIL;
    }
    let address = gfx_make(process, DXGI_SURFACE, DX_NONE);
    if gfx_out(process, out, address) {
        S_OK
    } else {
        E_POINTER
    }
}

fn gfx_d2d_call(process: usize, state: &mut State, operation: u64,
                slot: usize, a: &[u64; 12]) -> u64 {
    if (757..=824).contains(&operation) {
        return gfx_geometry_call(process, state, operation, slot, a);
    }
    if slot == D2D_FACTORY {
        return match operation {
            520 => S_OK, // ReloadSystemMetrics: DPI is fixed 96
            521 => { // GetDesktopDpi(x*, y*)
                let bits = gfx_float_bits(96 * 256);
                if a[1] != 0 && !gfx_put32(process, a[1], bits) {
                    return E_POINTER;
                }
                if a[2] != 0 && !gfx_put32(process, a[2], bits) {
                    return E_POINTER;
                }
                S_OK
            }
            522 => gfx_d2d_create_target(process, a),
            694 => { // CreateDxgiSurfaceRenderTarget(surface, props, out)
                if a[3] == 0 {
                    return E_POINTER;
                }
                gfx_out(process, a[3], 0);
                if dx_object(process, a[1]) != Some(DXGI_SURFACE) {
                    return E_INVALIDARG;
                }
                if dx().objects[D2D_SURFACE_TARGET].used {
                    serial::write(b"gfx: CreateDxgiSurfaceRenderTarget refused, one surface/WIC target at a time\n");
                    return E_OUTOFMEMORY;
                }
                if a[2] != 0 {
                    let format = gfx_get32(process, a[2] + 4).unwrap_or(99);
                    if format != 0 && format != dx().gfx.surface.format {
                        serial::write(b"gfx: surface target format refused, not the surface format\n");
                        return E_INVALIDARG;
                    }
                }
                let mut target = NO_GFX_TARGET;
                target.kind = GFX_TARGET_SURFACE;
                target.pixel_format = dx().gfx.surface.format;
                target.alpha_mode = 1;
                target.pixel_w = dx().gfx.surface.w;
                target.pixel_h = dx().gfx.surface.h;
                dx().gfx.surface_target = target;
                dx_addref(DXGI_SURFACE);
                let address = gfx_make(process, D2D_SURFACE_TARGET,
                                       D2D_FACTORY);
                if gfx_out(process, a[3], address) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            695 => { // CreateWicBitmapRenderTarget(wic bitmap, props, out)
                if a[3] == 0 {
                    return E_POINTER;
                }
                gfx_out(process, a[3], 0);
                let Some(wic) = dx_object(process, a[1])
                    .filter(|s| (WIC_BITMAPS..WIC_LOCKS).contains(s))
                else {
                    serial::write(b"gfx: CreateWicBitmapRenderTarget refused, not a WIC bitmap\n");
                    return E_INVALIDARG;
                };
                if dx().objects[D2D_SURFACE_TARGET].used {
                    serial::write(b"gfx: CreateWicBitmapRenderTarget refused, one surface/WIC target at a time\n");
                    return E_OUTOFMEMORY;
                }
                let (w, h) = wic_source_size(wic);
                let mut target = NO_GFX_TARGET;
                target.kind = GFX_TARGET_WIC;
                target.wic_slot = wic;
                target.pixel_format = 87;
                target.alpha_mode = 1;
                target.pixel_w = w;
                target.pixel_h = h;
                dx().gfx.surface_target = target;
                dx_addref(wic);
                let address = gfx_make(process, D2D_SURFACE_TARGET,
                                       D2D_FACTORY);
                if gfx_out(process, a[3], address) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            _ => E_NOTIMPL,
        };
    }
    if (D2D_BRUSHES..DWRITE_FACTORY).contains(&slot) {
        let index = slot - D2D_BRUSHES;
        return match operation {
            523 => gfx_get_factory(process, a),
            525 => { // SetOpacity(float)
                if gfx_fx(a[1] as u32).is_some() {
                    dx().gfx.brushes[index].opacity = a[1] as u32;
                }
                S_OK
            }
            526 => dx().gfx.brushes[index].opacity as u64,
            527 => { // SetTransform(matrix*)
                if let Some(matrix) = gfx_matrix_at(process, a[1]) {
                    if gfx_matrix_affine_ok(matrix) {
                        dx().gfx.brushes[index].transform = matrix;
                    } else {
                        serial::write(b"gfx: brush transform refused, not invertible or out of bounds\n");
                    }
                }
                S_OK
            }
            528 => {
                let matrix = dx().gfx.brushes[index].transform;
                if gfx_put_matrix(process, a[1], matrix) { S_OK } else { E_POINTER }
            }
            529 => { // SetColor(color*)
                if let Some(color) = gfx_color_at(process, a[1]) {
                    dx().gfx.brushes[index].color = color;
                }
                S_OK
            }
            530 => { // GetColor(): a 16-byte struct return, so the
                // hidden return pointer is argument zero and `this`
                // argument one (gfx_call routes it that way).
                let color = dx().gfx.brushes[index].color;
                let mut raw = [0u8; 16];
                for (i, part) in color.iter().enumerate() {
                    raw[i * 4..i * 4 + 4].copy_from_slice(&part.to_le_bytes());
                }
                if a[0] != 0 && copy_to_user(process, a[0], &raw) {
                    a[0]
                } else {
                    0
                }
            }
            _ => E_NOTIMPL,
        };
    }
    if (D2D_GRADIENT_BRUSHES..D2D_LAYERS).contains(&slot) {
        return gfx_geometry_call(process, state, operation, slot, a);
    }
    if (D2D_BITMAP_BRUSHES..DXGI_SURFACE).contains(&slot) {
        let index = slot - D2D_BITMAP_BRUSHES;
        return match operation {
            523 => gfx_get_factory(process, a),
            525 => {
                if gfx_fx(a[1] as u32).is_some() {
                    dx().gfx.bitmap_brushes[index].opacity = a[1] as u32;
                }
                S_OK
            }
            526 => dx().gfx.bitmap_brushes[index].opacity as u64,
            527 => {
                if let Some(matrix) = gfx_matrix_at(process, a[1]) {
                    if gfx_matrix_affine_ok(matrix) {
                        dx().gfx.bitmap_brushes[index].transform = matrix;
                    } else {
                        serial::write(b"gfx: brush transform refused, not invertible or out of bounds\n");
                    }
                }
                S_OK
            }
            528 => {
                let matrix = dx().gfx.bitmap_brushes[index].transform;
                if gfx_put_matrix(process, a[1], matrix) { S_OK } else { E_POINTER }
            }
            686 => {
                if a[1] as u32 <= 2 {
                    dx().gfx.bitmap_brushes[index].extend_x = a[1] as u32;
                }
                S_OK
            }
            687 => {
                if a[1] as u32 <= 2 {
                    dx().gfx.bitmap_brushes[index].extend_y = a[1] as u32;
                }
                S_OK
            }
            688 => {
                if a[1] as u32 <= 1 {
                    dx().gfx.bitmap_brushes[index].interp = a[1] as u32;
                }
                S_OK
            }
            689 => { // SetBitmap(bitmap)
                let held = dx().gfx.bitmap_brushes[index].bitmap;
                let next = if a[1] == 0 {
                    DX_NONE
                } else {
                    match dx_object(process, a[1])
                        .filter(|s| (D2D_BITMAPS..D2D_BITMAP_BRUSHES)
                            .contains(s))
                    {
                        Some(s) => s,
                        None => return E_INVALIDARG,
                    }
                };
                if next != DX_NONE {
                    dx_addref(next);
                }
                dx().gfx.bitmap_brushes[index].bitmap = next;
                if held != DX_NONE && dx().objects[held].used {
                    dx_release(process, held);
                }
                S_OK
            }
            690 => dx().gfx.bitmap_brushes[index].extend_x as u64,
            691 => dx().gfx.bitmap_brushes[index].extend_y as u64,
            692 => dx().gfx.bitmap_brushes[index].interp as u64,
            693 => { // GetBitmap(out)
                let held = dx().gfx.bitmap_brushes[index].bitmap;
                if held == DX_NONE {
                    if gfx_out(process, a[1], 0) { S_OK } else { E_POINTER }
                } else {
                    dx_addref(held);
                    if gfx_out(process, a[1], dx_address(held)) {
                        S_OK
                    } else {
                        E_POINTER
                    }
                }
            }
            _ => E_NOTIMPL,
        };
    }
    if (D2D_BITMAPS..D2D_BITMAP_BRUSHES).contains(&slot) {
        let bitmap = dx().gfx.bitmaps[slot - D2D_BITMAPS];
        return match operation {
            523 => gfx_get_factory(process, a),
            679 => { // GetSize() DIPs packed
                let dip_w = bitmap.w as i64 * 96 * 256 * 256
                    / bitmap.dpi_x.max(1) as i64;
                let dip_h = bitmap.h as i64 * 96 * 256 * 256
                    / bitmap.dpi_y.max(1) as i64;
                gfx_float_bits(dip_w) as u64
                    | ((gfx_float_bits(dip_h) as u64) << 32)
            }
            680 => bitmap.w as u32 as u64
                | ((bitmap.h as u32 as u64) << 32),
            554 => bitmap.format as u64
                | ((bitmap.alpha_mode as u64) << 32),
            556 => { // GetDpi(x*, y*)
                if a[1] != 0 {
                    gfx_put32(process, a[1],
                              gfx_float_bits(bitmap.dpi_x as i64));
                }
                if a[2] != 0 {
                    gfx_put32(process, a[2],
                              gfx_float_bits(bitmap.dpi_y as i64));
                }
                S_OK
            }
            683 => { // CopyFromBitmap(dest point*, bitmap, src rect*)
                let Some(src) = dx_object(process, a[2])
                    .filter(|s| (D2D_BITMAPS..D2D_BITMAP_BRUSHES)
                        .contains(s))
                else {
                    return E_INVALIDARG;
                };
                let (dx0, dy0) = if a[1] == 0 {
                    (0, 0)
                } else {
                    (gfx_get32(process, a[1]).unwrap_or(0) as i32,
                     gfx_get32(process, a[1] + 4).unwrap_or(0) as i32)
                };
                let src_bitmap = dx().gfx.bitmaps[src - D2D_BITMAPS];
                let (sx0, sy0, sx1, sy1) = if a[3] == 0 {
                    (0, 0, src_bitmap.w, src_bitmap.h)
                } else {
                    (gfx_get32(process, a[3]).unwrap_or(0) as i32,
                     gfx_get32(process, a[3] + 4).unwrap_or(0) as i32,
                     gfx_get32(process, a[3] + 8).unwrap_or(0) as i32,
                     gfx_get32(process, a[3] + 12).unwrap_or(0) as i32)
                };
                for y in sy0..sy1 {
                    for x in sx0..sx1 {
                        let px = gfx_bitmap_pixel(src, x, y);
                        gfx_bitmap_set(slot, dx0 + x - sx0,
                                       dy0 + y - sy0, px);
                    }
                }
                S_OK
            }
            684 => { // CopyFromRenderTarget(dest point*, target, src rect*)
                let Some(target_slot) = dx_object(process, a[2])
                    .filter(|s| gfx_target_of(*s).is_some())
                else {
                    return E_INVALIDARG;
                };
                let target = gfx_target_of(target_slot).unwrap();
                let canvas = gfx_canvas(&target);
                let (dx0, dy0) = if a[1] == 0 {
                    (0, 0)
                } else {
                    (gfx_get32(process, a[1]).unwrap_or(0) as i32,
                     gfx_get32(process, a[1] + 4).unwrap_or(0) as i32)
                };
                let (sx0, sy0, sx1, sy1) = if a[3] == 0 {
                    (0, 0, canvas.w, canvas.h)
                } else {
                    (gfx_get32(process, a[3]).unwrap_or(0) as i32,
                     gfx_get32(process, a[3] + 4).unwrap_or(0) as i32,
                     gfx_get32(process, a[3] + 8).unwrap_or(0) as i32,
                     gfx_get32(process, a[3] + 12).unwrap_or(0) as i32)
                };
                for y in sy0..sy1 {
                    for x in sx0..sx1 {
                        let px = gfx_canvas_get(&canvas, x, y);
                        gfx_bitmap_set(slot, dx0 + x - sx0,
                                       dy0 + y - sy0, px);
                    }
                }
                S_OK
            }
            685 => { // CopyFromMemory(dst rect*, src, pitch)
                let (x0, y0, x1, y1) = if a[1] == 0 {
                    (0, 0, bitmap.w, bitmap.h)
                } else {
                    (gfx_get32(process, a[1]).unwrap_or(0) as i32,
                     gfx_get32(process, a[1] + 4).unwrap_or(0) as i32,
                     gfx_get32(process, a[1] + 8).unwrap_or(0) as i32,
                     gfx_get32(process, a[1] + 12).unwrap_or(0) as i32)
                };
                let pitch = a[3] as u32 as i32;
                if a[2] == 0 || pitch < (x1 - x0) * 4 || x1 <= x0
                    || y1 <= y0
                {
                    return E_INVALIDARG;
                }
                let mut row = [0u8; 512 * 4];
                for y in y0..y1 {
                    let at = a[2] + ((y - y0) * pitch) as u64;
                    let bytes = ((x1 - x0) * 4) as usize;
                    if !copy_from_user(process, at, &mut row[..bytes]) {
                        return E_POINTER;
                    }
                    for x in x0..x1 {
                        let i = ((x - x0) * 4) as usize;
                        let raw = [row[i], row[i + 1], row[i + 2],
                                   row[i + 3]];
                        gfx_bitmap_set(slot, x, y,
                            gfx_pixel_in(bitmap.format,
                                         bitmap.alpha_mode, raw));
                    }
                }
                S_OK
            }
            _ => E_NOTIMPL,
        };
    }
    if slot == DXGI_SURFACE {
        return gfx_surface_call(process, state, operation, a);
    }
    // A render target: window, surface/WIC, or compatible bitmap.
    let Some(target) = gfx_target_of(slot) else {
        return E_NOTIMPL;
    };
    match operation {
        523 => gfx_get_factory(process, a),
        672 => { // CreateBitmap(size, src, pitch, props, out)
            if a[5] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[5], 0);
            let w = a[1] as u32 as i32;
            let h = (a[1] >> 32) as u32 as i32;
            let Some((format, alpha, dpi_x, dpi_y)) =
                gfx_bitmap_props(process, a[4])
            else {
                return E_INVALIDARG;
            };
            let pitch = a[3] as u32 as i32;
            if a[2] != 0 && pitch < w * 4 {
                return E_INVALIDARG;
            }
            let Some(bitmap_slot) = gfx_claim_bitmap(
                process, w, h, format, alpha, dpi_x, dpi_y, false)
            else {
                return E_OUTOFMEMORY;
            };
            let mut row = [0u8; 512 * 4];
            for y in 0..h {
                if a[2] == 0 {
                    for x in 0..w {
                        gfx_bitmap_set(bitmap_slot, x, y, [0; 4]);
                    }
                    continue;
                }
                let at = a[2] + (y * pitch) as u64;
                if !copy_from_user(process, at,
                                   &mut row[..(w * 4) as usize]) {
                    dx_release(process, bitmap_slot);
                    return E_POINTER;
                }
                for x in 0..w {
                    let i = (x * 4) as usize;
                    let raw = [row[i], row[i + 1], row[i + 2],
                               row[i + 3]];
                    gfx_bitmap_set(bitmap_slot, x, y,
                                   gfx_pixel_in(format, alpha, raw));
                }
            }
            if gfx_out(process, a[5], dx_address(bitmap_slot)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        673 => { // CreateBitmapFromWicBitmap(wic source, props, out)
            if a[3] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[3], 0);
            let Some(wic) = dx_object(process, a[1])
                .filter(|s| wic_is_source(*s))
            else {
                serial::write(b"gfx: CreateBitmapFromWicBitmap refused, not a WIC bitmap source\n");
                return E_INVALIDARG;
            };
            let Some((format, alpha, dpi_x, dpi_y)) =
                gfx_bitmap_props(process, a[2])
            else {
                return E_INVALIDARG;
            };
            let (w, h) = wic_source_size(wic);
            let Some(bitmap_slot) = gfx_claim_bitmap(
                process, w, h, format, alpha, dpi_x, dpi_y, false)
            else {
                return E_OUTOFMEMORY;
            };
            for y in 0..h {
                for x in 0..w {
                    let px = wic_pixel(wic, x, y).unwrap_or([0; 4]);
                    gfx_bitmap_set(bitmap_slot, x, y, px);
                }
            }
            if gfx_out(process, a[3], dx_address(bitmap_slot)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        674 => { // CreateSharedBitmap(riid, data, props, out)
            if a[4] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[4], 0);
            let Some(iid) = dx_iid(process, a[1]) else {
                return E_POINTER;
            };
            if iid != IID_DXGI_SURFACE
                || dx_object(process, a[2]) != Some(DXGI_SURFACE)
            {
                serial::write(b"gfx: CreateSharedBitmap refused, only the DXGI surface is shared\n");
                return E_INVALIDARG;
            }
            let Some((format, alpha, dpi_x, dpi_y)) =
                gfx_bitmap_props(process, a[3])
            else {
                return E_INVALIDARG;
            };
            let (w, h) = (dx().gfx.surface.w, dx().gfx.surface.h);
            let Some(bitmap_slot) = gfx_claim_bitmap(
                process, w, h, format, alpha, dpi_x, dpi_y, true)
            else {
                return E_OUTOFMEMORY;
            };
            if gfx_out(process, a[4], dx_address(bitmap_slot)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        675 => { // CreateBitmapBrush(bitmap, brush props, props, out)
            if a[4] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[4], 0);
            let Some(bitmap_slot) = dx_object(process, a[1])
                .filter(|s| (D2D_BITMAPS..D2D_BITMAP_BRUSHES)
                    .contains(s))
            else {
                return E_INVALIDARG;
            };
            let mut brush = NO_GFX_BITMAP_BRUSH;
            brush.bitmap = bitmap_slot;
            if a[2] != 0 {
                brush.extend_x = gfx_get32(process, a[2]).unwrap_or(99);
                brush.extend_y = gfx_get32(process, a[2] + 4).unwrap_or(99);
                brush.interp = gfx_get32(process, a[2] + 8).unwrap_or(99);
                if brush.extend_x > 2 || brush.extend_y > 2
                    || brush.interp > 1
                {
                    return E_INVALIDARG;
                }
            }
            if a[3] != 0 {
                let opacity = gfx_get32(process, a[3])
                    .unwrap_or(0x3f80_0000);
                if gfx_fx(opacity).is_none() {
                    return E_INVALIDARG;
                }
                brush.opacity = opacity;
                if let Some(matrix) = gfx_matrix_at(process, a[3] + 4) {
                    if !gfx_matrix_affine_ok(matrix) {
                        serial::write(b"gfx: brush transform refused, not invertible or out of bounds\n");
                        return E_INVALIDARG;
                    }
                    brush.transform = matrix;
                }
            }
            let Some(free) = gfx_free_slot(D2D_BITMAP_BRUSHES..DXGI_SURFACE)
            else {
                serial::write(b"gfx: CreateBitmapBrush refused, two bitmap brushes at a time\n");
                return E_OUTOFMEMORY;
            };
            dx().gfx.bitmap_brushes[free - D2D_BITMAP_BRUSHES] = brush;
            dx_addref(bitmap_slot);
            let address = gfx_make(process, free, D2D_FACTORY);
            if gfx_out(process, a[4], address) { S_OK } else { E_POINTER }
        }
        524 => { // CreateSolidColorBrush(color, props, out)
            if a[3] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[3], 0);
            let Some(color) = gfx_color_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            let mut brush = NO_GFX_BRUSH;
            brush.color = color;
            if a[2] != 0 {
                let opacity = gfx_get32(process, a[2]).unwrap_or(0x3f80_0000);
                if gfx_fx(opacity).is_none() {
                    return E_INVALIDARG;
                }
                brush.opacity = opacity;
                if let Some(matrix) = gfx_matrix_at(process, a[2] + 4) {
                    if !gfx_matrix_affine_ok(matrix) {
                        serial::write(b"gfx: brush transform refused, not invertible or out of bounds\n");
                        return E_INVALIDARG;
                    }
                    brush.transform = matrix;
                }
            }
            let Some(free) = (D2D_BRUSHES..DWRITE_FACTORY)
                .find(|&s| !dx().objects[s].used)
            else {
                serial::write(b"gfx: CreateSolidColorBrush refused, eight brushes at a time\n");
                return E_OUTOFMEMORY;
            };
            dx().gfx.brushes[free - D2D_BRUSHES] = brush;
            let address = gfx_make(process, free, D2D_FACTORY);
            if gfx_out(process, a[3], address) { S_OK } else { E_POINTER }
        }
        678 => { // CreateCompatibleRenderTarget(size, pixel size,
            // format, options, out)
            if a[5] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[5], 0);
            if dx().objects[D2D_BITMAP_TARGET].used {
                serial::write(b"gfx: CreateCompatibleRenderTarget refused, one compatible target at a time\n");
                return E_OUTOFMEMORY;
            }
            let (mut w, mut h) = (target.pixel_w, target.pixel_h);
            if a[2] != 0 {
                w = gfx_get32(process, a[2]).unwrap_or(0) as i32;
                h = gfx_get32(process, a[2] + 4).unwrap_or(0) as i32;
            } else if a[1] != 0 {
                let dip_w = gfx_fx_at(process, a[1], 0).unwrap_or(0);
                let dip_h = gfx_fx_at(process, a[1], 4).unwrap_or(0);
                w = (dip_w as i64 * target.dpi_x as i64
                    / (96 * 256 * 256)) as i32;
                h = (dip_h as i64 * target.dpi_y as i64
                    / (96 * 256 * 256)) as i32;
            }
            if w <= 0 || h <= 0 || w > GFX_BITMAP_MAX
                || h > GFX_BITMAP_MAX
            {
                serial::write(b"gfx: CreateCompatibleRenderTarget refused, at most 512x512\n");
                return E_OUTOFMEMORY;
            }
            if a[4] as u32 & !1 != 0 {
                return E_INVALIDARG;
            }
            let mut compat = target;
            compat.kind = GFX_TARGET_BITMAP;
            compat.wic_slot = DX_NONE;
            compat.drawing = false;
            compat.clip = None;
            compat.clip_stack = [None; 4];
            compat.clip_depth = 0;
            compat.layer_stack = [NO_GFX_LAYER_USE; 2];
            compat.layer_depth = 0;
            compat.transform = [256, 0, 0, 256, 0, 0];
            compat.pixel_w = w;
            compat.pixel_h = h;
            compat.pixel_format = 87;
            compat.alpha_mode = 1;
            dx().gfx.bitmap_target = compat;
            // A fresh compatible bitmap starts transparent unless
            // the program asked to initialise it from this target.
            let canvas = gfx_canvas(&compat);
            let source = gfx_canvas(&target);
            for y in 0..h {
                for x in 0..w {
                    let px = if a[4] as u32 & 1 != 0 {
                        gfx_canvas_get(&source, x, y)
                    } else {
                        [0; 4]
                    };
                    gfx_canvas_set(&canvas, x, y, px);
                }
            }
            let address = gfx_make(process, D2D_BITMAP_TARGET,
                                   D2D_FACTORY);
            if gfx_out(process, a[5], address) { S_OK } else { E_POINTER }
        }
        693 => { // ID2D1BitmapRenderTarget::GetBitmap(out)
            if slot != D2D_BITMAP_TARGET {
                return E_NOTIMPL;
            }
            if a[1] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[1], 0);
            let (w, h) = (target.pixel_w, target.pixel_h);
            let Some(bitmap_slot) = gfx_claim_bitmap(
                process, w, h, 87, 1, target.dpi_x, target.dpi_y,
                false)
            else {
                return E_OUTOFMEMORY;
            };
            let canvas = gfx_canvas(&target);
            for y in 0..h {
                for x in 0..w {
                    gfx_bitmap_set(bitmap_slot, x, y,
                                   gfx_canvas_get(&canvas, x, y));
                }
            }
            if gfx_out(process, a[1], dx_address(bitmap_slot)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        531 => { // BeginDraw
            if !target.drawing && target.kind == GFX_TARGET_SURFACE {
                // Composite over whatever D3D last drew into the
                // texture: reseed the pool before drawing.
                if !gfx_surface_seed(process) {
                    return E_FAIL;
                }
                dx().gfx.surface.dirty = true;
            }
            let held = gfx_target_mut(slot).unwrap();
            if !held.drawing {
                held.drawing = true;
                held.draws += 1;
            }
            S_OK
        }
        532 => { // EndDraw(tag1*, tag2*)
            if target.layer_depth > 0 {
                serial::write(b"gfx: EndDraw refused, a layer is still pushed; PopLayer first\n");
                return DXGI_ERROR_INVALID_CALL;
            }
            if a[1] != 0 {
                gfx_out(process, a[1], target.tags[0]);
            }
            if a[2] != 0 {
                gfx_out(process, a[2], target.tags[1]);
            }
            let was = target.drawing;
            gfx_target_mut(slot).unwrap().drawing = false;
            if was && target.kind == GFX_TARGET_SURFACE
                && !gfx_surface_flush(process)
            {
                return E_FAIL;
            }
            if was && target.kind == GFX_TARGET_HWND {
                let (w, h) = gfx_client_size();
                let gui = &mut state.gui;
                gui.bitmap_w = w;
                gui.bitmap_h = h;
                gui.generation += 1;
            }
            S_OK
        }
        533 => { // Clear(color*)
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            let canvas = gfx_canvas(&target);
            let clip = gfx_clip_px(&target, &canvas);
            if a[1] == 0 {
                for y in clip[1]..clip[3] {
                    for x in clip[0]..clip[2] {
                        gfx_canvas_set(&canvas, x, y, [0; 4]);
                    }
                }
                return S_OK;
            }
            let Some(color) = gfx_color_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            let px = [
                gfx_component(color[0]) as u8,
                gfx_component(color[1]) as u8,
                gfx_component(color[2]) as u8,
                (gfx_fx(color[3]).unwrap_or(0).clamp(0, 256) * 255
                    / 256) as u8,
            ];
            for y in clip[1]..clip[3] {
                for x in clip[0]..clip[2] {
                    gfx_canvas_set(&canvas, x, y, px);
                }
            }
            S_OK
        }
        534 => { // DrawLine(p0, p1, brush, width, style): the two
            // points are 8-byte structs, packed in their registers.
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
                gfx_fx(a[1] as u32), gfx_fx((a[1] >> 32) as u32),
                gfx_fx(a[2] as u32), gfx_fx((a[2] >> 32) as u32),
            ) else {
                return E_INVALIDARG;
            };
            let Some(paint) = gfx_paint(process, a[3]) else {
                return E_INVALIDARG;
            };
            let width = gfx_fx(a[4] as u32).unwrap_or(256).max(1);
            if a[5] != 0 {
                return gfx_stroke_line(process, &target, [x0, y0],
                                       [x1, y1], &paint, width, a[5]);
            }
            let (x0, y0) = gfx_device(&target, x0, y0);
            let (x1, y1) = gfx_device(&target, x1, y1);
            let half = width / 2 + 128;
            let bbox = [
                x0.min(x1) - half, y0.min(y1) - half,
                x0.max(x1) + half, y0.max(y1) + half,
            ];
            let (dx, dy) = ((x1 - x0) as i64, (y1 - y0) as i64);
            let len2 = dx * dx + dy * dy;
            gfx_fill(&target, &paint, bbox, |x, y| {
                let (px, py) = ((x - x0) as i64, (y - y0) as i64);
                let t = if len2 == 0 {
                    0
                } else {
                    (px * dx + py * dy).clamp(0, len2)
                };
                let (qx, qy) = if len2 == 0 {
                    (0, 0)
                } else {
                    (dx * t / len2, dy * t / len2)
                };
                let (ex, ey) = (px - qx, py - qy);
                ex * ex + ey * ey <= (half as i64) * (half as i64)
            });
            S_OK
        }
        535 | 536 | 537 | 538 | 539 | 540 => {
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            gfx_d2d_shape(process, operation, &target, a)
        }
        676 => { // DrawBitmap(bitmap, dest rect*, opacity, interp,
            // source rect*)
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            let Some(bitmap_slot) = dx_object(process, a[1])
                .filter(|s| (D2D_BITMAPS..D2D_BITMAP_BRUSHES)
                    .contains(s))
            else {
                return E_INVALIDARG;
            };
            let bitmap = dx().gfx.bitmaps[bitmap_slot - D2D_BITMAPS];
            let opacity = gfx_fx(a[3] as u32).unwrap_or(256)
                .clamp(0, 256) as u32;
            let interp = a[4] as u32;
            if interp > 1 {
                return E_INVALIDARG;
            }
            // Source rectangle in the bitmap's DIPs.
            let (sx0, sy0, sx1, sy1) = if a[5] == 0 {
                (0, 0,
                 bitmap.w * 256 * 96 * 256 / bitmap.dpi_x.max(1),
                 bitmap.h * 256 * 96 * 256 / bitmap.dpi_y.max(1))
            } else {
                let Some(rect) = gfx_rect_at(process, a[5]) else {
                    return E_INVALIDARG;
                };
                (rect[0], rect[1], rect[2], rect[3])
            };
            let (dx0, dy0, dx1, dy1) = if a[2] == 0 {
                (0, 0, sx1 - sx0, sy1 - sy0)
            } else {
                let Some(rect) = gfx_rect_at(process, a[2]) else {
                    return E_INVALIDARG;
                };
                (rect[0], rect[1], rect[2], rect[3])
            };
            if sx1 <= sx0 || sy1 <= sy0 || dx1 <= dx0 || dy1 <= dy0 {
                return S_OK;
            }
            let (ex0, ey0) = gfx_device(&target, dx0, dy0);
            let (ex1, ey1) = gfx_device(&target, dx1, dy1);
            let canvas = gfx_canvas(&target);
            let clip = gfx_clip_px(&target, &canvas);
            let x0 = (ex0 / 256).max(clip[0]);
            let y0 = (ey0 / 256).max(clip[1]);
            let x1 = ((ex1 + 255) / 256).min(clip[2]);
            let y1 = ((ey1 + 255) / 256).min(clip[3]);
            for y in y0..y1 {
                for x in x0..x1 {
                    // Device pixel centre back to source DIPs,
                    // then to bitmap pixels at its DPI.
                    let u = sx0 as i64 + (x as i64 * 256 + 128
                        - ex0 as i64) * (sx1 - sx0) as i64
                        / (ex1 - ex0).max(1) as i64;
                    let v = sy0 as i64 + (y as i64 * 256 + 128
                        - ey0 as i64) * (sy1 - sy0) as i64
                        / (ey1 - ey0).max(1) as i64;
                    let fx = (u * bitmap.dpi_x as i64
                        / (96 * 256)) as i32;
                    let fy = (v * bitmap.dpi_y as i64
                        / (96 * 256)) as i32;
                    if fx < 0 || fy < 0
                        || fx >= bitmap.w * 256
                        || fy >= bitmap.h * 256
                    {
                        continue;
                    }
                    let px = gfx_bitmap_sample(bitmap_slot, fx, fy,
                                               0, 0, interp);
                    gfx_canvas_blend(&canvas, x, y, clip,
                        [px[0] as u32, px[1] as u32, px[2] as u32],
                        opacity * px[3] as u32 / 255);
                }
            }
            S_OK
        }
        677 => gfx_draw_glyph_run(process, &target, a),
        541 => { // DrawText(text, len, format, rect, brush, options, measuring)
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            let length = a[2] as u32 as usize;
            if length > 192 {
                serial::write(b"gfx: DrawText over 192 units refused\n");
                return E_INVALIDARG;
            }
            let mut text = [0u16; 192];
            if length > 0 && !user_wide(process, a[1], &mut text[..length]) {
                return E_POINTER;
            }
            let mut clean = [0u16; 192];
            let mut len = 0;
            let mut read = 0;
            while read < length {
                let c = text[read];
                read += 1;
                clean[len] = match c {
                    0x0d => {
                        if read < length && text[read] == 0x0a {
                            read += 1;
                        }
                        0x0a
                    }
                    0x09 => 0x20,
                    c if wide_supported(c) || c == 0x0a => c,
                    _ => {
                        serial::write(b"gfx: DrawText refused, script Flow's font does not carry\n");
                        return E_INVALIDARG;
                    }
                };
                len += 1;
            }
            let Some(format_slot) = dx_object(process, a[3])
                .filter(|s| (DWRITE_FORMATS..CLASS_FACTORIES).contains(s))
            else {
                return E_INVALIDARG;
            };
            let Some(format) = gfx_format_of(format_slot) else {
                return E_INVALIDARG;
            };
            let Some(rect) = gfx_rect_at(process, a[4]) else {
                return E_INVALIDARG;
            };
            let Some(paint) = gfx_paint(process, a[5]) else {
                return E_INVALIDARG;
            };
            if a[6] as u32 & 0x4 != 0 {
                serial::write(b"gfx: DrawText colour-font option ignored, Flow font is monochrome\n");
            }
            gfx_draw_text(process, &target, (rect[0], rect[1]),
                          Some(rect), format, None, &clean[..len],
                          &paint);
            S_OK
        }
        542 => { // DrawTextLayout(origin, layout, brush, options)
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            // The origin point travels by value, packed in one
            // register: two float bit patterns, not a pointer.
            let (Some(ox), Some(oy)) = (
                gfx_fx(a[1] as u32),
                gfx_fx((a[1] >> 32) as u32),
            ) else {
                return E_INVALIDARG;
            };
            let origin = [ox, oy];
            let Some(layout_slot) = dx_object(process, a[2])
                .filter(|s| (DWRITE_LAYOUTS..CLASS_FACTORIES).contains(s))
            else {
                return E_INVALIDARG;
            };
            let layout = dx().gfx.layouts[layout_slot - DWRITE_LAYOUTS];
            let Some(paint) = gfx_paint(process, a[3]) else {
                return E_INVALIDARG;
            };
            gfx_draw_text(process, &target, (origin[0], origin[1]),
                          None, layout.format, Some(layout),
                          &layout.text[..layout.len], &paint);
            S_OK
        }
        543 => { // SetTransform(matrix*)
            if let Some(matrix) = gfx_matrix_at(process, a[1]) {
                if gfx_matrix_ok(matrix) {
                    gfx_target_mut(slot).unwrap().transform = matrix;
                } else {
                    serial::write(b"gfx: SetTransform refused, rotation/shear not drawn\n");
                }
            }
            S_OK
        }
        544 => {
            if gfx_put_matrix(process, a[1], target.transform) {
                S_OK
            } else {
                E_POINTER
            }
        }
        545 => {
            if a[1] as u32 <= 1 {
                gfx_target_mut(slot).unwrap().antialias = a[1] as u32;
            }
            S_OK
        }
        546 => target.antialias as u64,
        547 => {
            if a[1] as u32 <= 3 {
                gfx_target_mut(slot).unwrap().text_antialias =
                    a[1] as u32;
            }
            S_OK
        }
        548 => target.text_antialias as u64,
        565 => { // SetTextRenderingParams(params)
            if a[1] == 0 {
                gfx_target_mut(slot).unwrap().text_params =
                    NO_GFX_TARGET.text_params;
                return S_OK;
            }
            serial::write(b"gfx: SetTextRenderingParams refused, no rendering-params object\n");
            E_NOTIMPL
        }
        566 => { // GetTextRenderingParams(out): none set
            if gfx_out(process, a[1], 0) { S_OK } else { E_POINTER }
        }
        549 => {
            gfx_target_mut(slot).unwrap().tags = [a[1], a[2]];
            S_OK
        }
        550 => {
            if a[1] != 0 {
                gfx_out(process, a[1], target.tags[0]);
            }
            if a[2] != 0 {
                gfx_out(process, a[2], target.tags[1]);
            }
            S_OK
        }
        551 => { // Flush(tag1*, tag2*)
            if a[1] != 0 {
                gfx_out(process, a[1], target.tags[0]);
            }
            if a[2] != 0 {
                gfx_out(process, a[2], target.tags[1]);
            }
            if target.kind == GFX_TARGET_HWND {
                state.gui.generation += 1;
            }
            S_OK
        }
        552 => { // PushAxisAlignedClip(rect, antialias)
            let Some(rect) = gfx_rect_at(process, a[1]) else {
                return S_OK;
            };
            let (x0, y0) = gfx_device(&target, rect[0], rect[1]);
            let (x1, y1) = gfx_device(&target, rect[2], rect[3]);
            let clip = [x0, y0, x1, y1];
            let held = gfx_target_mut(slot).unwrap();
            if held.clip_depth >= held.clip_stack.len() {
                serial::write(b"gfx: PushAxisAlignedClip refused, four clips deep\n");
                return S_OK;
            }
            held.clip_stack[held.clip_depth] = held.clip;
            held.clip_depth += 1;
            held.clip = Some(match target.clip {
                None => clip,
                Some(old) => [
                    old[0].max(clip[0]), old[1].max(clip[1]),
                    old[2].min(clip[2]), old[3].min(clip[3]),
                ],
            });
            S_OK
        }
        553 => { // PopAxisAlignedClip: back to the clip before
            let held = gfx_target_mut(slot).unwrap();
            if held.clip_depth > 0 {
                held.clip_depth -= 1;
                held.clip = held.clip_stack[held.clip_depth];
                held.clip_stack[held.clip_depth] = None;
            } else {
                held.clip = None;
            }
            S_OK
        }
        554 => (target.pixel_format as u64)
            | ((target.alpha_mode as u64) << 32),
        555 => { // SetDpi(x, y) floats
            let (Some(x), Some(y)) =
                (gfx_fx(a[1] as u32), gfx_fx(a[2] as u32))
            else {
                return S_OK;
            };
            if (48 * 256..=480 * 256).contains(&x)
                && (48 * 256..=480 * 256).contains(&y)
            {
                let held = gfx_target_mut(slot).unwrap();
                held.dpi_x = x;
                held.dpi_y = y;
            }
            S_OK
        }
        556 => { // GetDpi(x*, y*)
            if a[1] != 0 {
                gfx_put32(process, a[1], gfx_float_bits(target.dpi_x as i64));
            }
            if a[2] != 0 {
                gfx_put32(process, a[2], gfx_float_bits(target.dpi_y as i64));
            }
            S_OK
        }
        557 => { // GetSize() packed D2D1_SIZE_F
            let canvas = gfx_canvas_underlying(&target);
            let dip_w = canvas.w as i64 * 96 * 256 * 256
                / target.dpi_x.max(1) as i64;
            let dip_h = canvas.h as i64 * 96 * 256 * 256
                / target.dpi_y.max(1) as i64;
            gfx_float_bits(dip_w) as u64
                | ((gfx_float_bits(dip_h) as u64) << 32)
        }
        558 => { // GetPixelSize() packed D2D1_SIZE_U
            let canvas = gfx_canvas_underlying(&target);
            canvas.w as u32 as u64 | ((canvas.h as u32 as u64) << 32)
        }
        559 => GFX_BITMAP_MAX as u64,
        560 => { // IsSupported(props)
            if a[1] == 0 {
                return 1;
            }
            let kind = gfx_get32(process, a[1]).unwrap_or(99);
            let format = gfx_get32(process, a[1] + 4).unwrap_or(99);
            let alpha = gfx_get32(process, a[1] + 8).unwrap_or(99);
            let usage = gfx_get32(process, a[1] + 20).unwrap_or(99);
            (kind != 1 && kind <= 2
                && matches!(format, 0 | 28 | 87 | 88)
                && alpha <= 3 && usage <= 1) as u64
        }
        561 => { // CheckWindowState
            if slot != D2D_TARGET {
                return E_NOTIMPL;
            }
            let gui = &state.gui;
            if gui.exists && gui.visible && !gui.minimized { 0 } else { 1 }
        }
        562 => { // Resize(size*)
            if slot != D2D_TARGET {
                return E_NOTIMPL;
            }
            let w = gfx_get32(process, a[1]).unwrap_or(0) as i32;
            let h = gfx_get32(process, a[1] + 4).unwrap_or(0) as i32;
            if w < 0 || h < 0
                || w > GUI_BITMAP_STRIDE as i32
                || h > GUI_BITMAP_H as i32
            {
                return E_INVALIDARG;
            }
            let held = gfx_target_mut(slot).unwrap();
            held.pixel_w = w;
            held.pixel_h = h;
            S_OK
        }
        563 => {
            if slot == D2D_TARGET { HWND } else { E_NOTIMPL }
        }
        _ => E_NOTIMPL,
    }
}

fn gfx_get_factory(process: usize, a: &[u64; 12]) -> u64 {
    if a[1] == 0 {
        return E_POINTER;
    }
    if !dx().objects[D2D_FACTORY].used {
        gfx_out(process, a[1], 0);
        return E_FAIL;
    }
    dx_addref(D2D_FACTORY);
    if gfx_out(process, a[1], dx_address(D2D_FACTORY)) {
        S_OK
    } else {
        E_POINTER
    }
}

fn gfx_d2d_shape(process: usize, operation: u64, target: &GfxTarget,
                 a: &[u64; 12]) -> u64 {
    // Rect/rounded/ellipse: shape pointer, brush, then stroke
    // width (float, draw only) and stroke style.
    let stroke = matches!(operation, 535 | 537 | 539);
    let Some(paint) = gfx_paint(process, a[2]) else {
        return E_INVALIDARG;
    };
    let width = if stroke {
        gfx_fx(a[3] as u32).unwrap_or(256).max(1)
    } else {
        0
    };
    if stroke && a[4] != 0 {
        return gfx_stroke_shape(process, operation, target, a,
                                &paint, width);
    }
    match operation {
        535 | 536 => {
            let Some(rect) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            let (x0, y0) = gfx_device(target, rect[0], rect[1]);
            let (x1, y1) = gfx_device(target, rect[2], rect[3]);
            let dev = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
            if operation == 536 {
                gfx_fill(target, &paint, dev, |x, y| {
                    x >= dev[0] && y >= dev[1] && x < dev[2] && y < dev[3]
                });
            } else {
                let half = width / 2;
                let outer = [dev[0] - half, dev[1] - half,
                             dev[2] + half, dev[3] + half];
                let inner = [dev[0] + half, dev[1] + half,
                             dev[2] - half, dev[3] - half];
                gfx_fill(target, &paint, outer, |x, y| {
                    x >= outer[0] && y >= outer[1]
                        && x < outer[2] && y < outer[3]
                        && !(x >= inner[0] && y >= inner[1]
                             && x < inner[2] && y < inner[3])
                });
            }
            S_OK
        }
        537 | 538 => {
            // D2D1_ROUNDED_RECT { rect, radiusX, radiusY }
            let Some(rect) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            let (Some(rx), Some(ry)) = (
                gfx_fx_at(process, a[1], 16),
                gfx_fx_at(process, a[1], 20),
            ) else {
                return E_INVALIDARG;
            };
            let (x0, y0) = gfx_device(target, rect[0], rect[1]);
            let (x1, y1) = gfx_device(target, rect[2], rect[3]);
            let dev = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
            let scale = target.dpi_x as i64 / 96;
            let (drx, dry) = (
                (rx as i64 * scale / 256) as i32,
                (ry as i64 * scale / 256) as i32,
            );
            if operation == 538 {
                gfx_fill(target, &paint, dev, |x, y| {
                    gfx_rounded_inside(dev, drx, dry, x, y)
                });
            } else {
                let half = width / 2;
                let outer = [dev[0] - half, dev[1] - half,
                             dev[2] + half, dev[3] + half];
                let inner = [dev[0] + half, dev[1] + half,
                             dev[2] - half, dev[3] - half];
                gfx_fill(target, &paint, outer, |x, y| {
                    gfx_rounded_inside(outer, drx + half, dry + half, x, y)
                        && !gfx_rounded_inside(inner, (drx - half).max(0),
                                               (dry - half).max(0), x, y)
                });
            }
            S_OK
        }
        _ => {
            // D2D1_ELLIPSE { point, radiusX, radiusY }
            let Some(shape) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            let (cx, cy) = gfx_device(target, shape[0], shape[1]);
            let scale_x = target.transform[0] as i64 * target.dpi_x as i64
                / (96 * 256);
            let scale_y = target.transform[3] as i64 * target.dpi_y as i64
                / (96 * 256);
            let rx = (shape[2] as i64 * scale_x / 256).max(1) as i32;
            let ry = (shape[3] as i64 * scale_y / 256).max(1) as i32;
            let inside = |x: i32, y: i32, rx: i32, ry: i32| {
                let dx = (x - cx) as i64;
                let dy = (y - cy) as i64;
                dx * dx * (ry as i64 * ry as i64)
                    + dy * dy * (rx as i64 * rx as i64)
                    <= (rx as i64 * ry as i64) * (rx as i64 * ry as i64)
            };
            if operation == 540 {
                gfx_fill(target, &paint,
                         [cx - rx, cy - ry, cx + rx, cy + ry],
                         |x, y| inside(x, y, rx, ry));
            } else {
                let half = width / 2;
                gfx_fill(target, &paint,
                         [cx - rx - half, cy - ry - half,
                          cx + rx + half, cy + ry + half],
                         |x, y| {
                             inside(x, y, rx + half, ry + half)
                                 && !inside(x, y, (rx - half).max(1),
                                            (ry - half).max(1))
                         });
            }
            S_OK
        }
    }
}

// ---- dispatch ----------------------------------------------------------------

fn gfx_call(process: usize, state: &mut State, operation: u64,
            a: &[u64; 12]) -> u64 {
    match operation {
        400 => return gfx_dxgi_create(process, a, 0),
        401 => return gfx_dxgi_create(process, a, 1),
        402 => return gfx_dxgi_create(process, a, 2),
        403 => return gfx_d2d_create_factory(process, a),
        404 => return gfx_dwrite_create_factory(process, a),
        405..=412 => return gfx_dwm_call(process, state, operation, a),
        413 => return gfx_get_class_object(process, state, a),
        414..=428 | 825..=827 => return ole_plain(process, state, operation, a),
        _ => {}
    }
    // A COM method: the object must be a live graphics object of
    // the program holding the COM surface.
    if dx().owner != Some(process) {
        return E_FAIL;
    }
    // GetColor's hidden struct-return pointer shifts `this` one
    // argument along; every other method has it first.
    let this = if operation == 530 { a[1] } else { a[0] };
    let Some(slot) = dx_object(process, this)
        .filter(|s| *s >= DXGI_FACTORY)
    else {
        return E_FAIL;
    };
    match slot {
        DXGI_FACTORY | DXGI_ADAPTER | DXGI_OUTPUT => {
            gfx_dxgi_call(process, operation, slot, a)
        }
        D2D_FACTORY | D2D_TARGET | D2D_SURFACE_TARGET
        | D2D_BITMAP_TARGET | DXGI_SURFACE => {
            gfx_d2d_call(process, state, operation, slot, a)
        }
        s if (D2D_BRUSHES..DWRITE_FACTORY).contains(&s) => {
            gfx_d2d_call(process, state, operation, slot, a)
        }
        s if (D2D_BITMAPS..DXGI_SURFACE).contains(&s) => {
            gfx_d2d_call(process, state, operation, slot, a)
        }
        DWRITE_FACTORY => gfx_dwrite_call(process, operation, slot, a),
        s if (DWRITE_FORMATS..CLASS_FACTORIES).contains(&s) => {
            gfx_dwrite_call(process, operation, slot, a)
        }
        s if (CLASS_FACTORIES..DW_COLLECTION).contains(&s)
            || s == CLASS_FACTORY_WIC =>
        {
            gfx_class_call(process, operation, slot, a)
        }
        s if (DW_COLLECTION..D2D_BITMAPS).contains(&s) => {
            gfx_font_call(process, operation, slot, a)
        }
        s if (WIC_FACTORY..OLE_DATA).contains(&s) => {
            wic_call(process, state, operation, slot, a)
        }
        s if (OLE_STORAGES..OLE_DRAG_DATA).contains(&s) => {
            ole_storage_call(process, state, operation, slot, a)
        }
        s if (OLE_DRAG_DATA..DX_COMPUTE_SHADERS).contains(&s) => {
            drag_data_call(process, state, operation, slot, a)
        }
        s if s >= D2D_GEOMETRIES => {
            gfx_geometry_call(process, state, operation, slot, a)
        }
        _ => ole_call(process, state, operation, slot, a),
    }
}
