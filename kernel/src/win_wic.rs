// ---- WIC: decode a supported image file to pixels --------------------------
//
// The Windows Imaging Component surface a program uses to get
// from a file to a Direct2D bitmap: the imaging factory (the
// real CLSID_WICImagingFactory), a decoder over a guarded
// FLOWDATA file or a stream, its one frame, a format converter
// and a scaler, a writable bitmap with Lock, and IWICStream.
// Decoding is Flow's own checked decoders (BMP, PNG, baseline
// JPEG, GIF first frame) with transparency kept; TIFF, WebP
// and the rest are refused by name.  Sources are bounded: a
// decoded frame at most 800x600, a bitmap at most 512x512,
// two of each at a time.  Metadata, palettes, colour contexts
// and encoders do not exist and answer E_NOTIMPL.

const CLSID_WIC_FACTORY: [u8; 16] = dx_guid(
    0xcaca_f262, 0x9370, 0x4615,
    [0xa1, 0x3b, 0x9f, 0x55, 0x39, 0xda, 0x4c, 0x0a],
);
const IID_WIC_FACTORY: [u8; 16] = dx_guid(
    0xec5e_c8a9, 0xc395, 0x4314,
    [0x9c, 0x77, 0x54, 0xd7, 0xa9, 0x35, 0xff, 0x70],
);
const IID_WIC_DECODER: [u8; 16] = dx_guid(
    0x9edd_e9e7, 0x8dee, 0x47ea,
    [0x99, 0xdf, 0xe6, 0xfa, 0xf2, 0xed, 0x44, 0xbf],
);
const IID_WIC_SOURCE: [u8; 16] = dx_guid(
    0x0000_0120, 0xa8f2, 0x4877,
    [0xba, 0x0a, 0xfd, 0x2b, 0x66, 0x45, 0xfb, 0x94],
);
const IID_WIC_FRAME: [u8; 16] = dx_guid(
    0x3b16_811b, 0x6a43, 0x4ec9,
    [0xa8, 0x13, 0x3d, 0x93, 0x0c, 0x13, 0xb9, 0x40],
);
const IID_WIC_CONVERTER: [u8; 16] = dx_guid(
    0x0000_0301, 0xa8f2, 0x4877,
    [0xba, 0x0a, 0xfd, 0x2b, 0x66, 0x45, 0xfb, 0x94],
);
const IID_WIC_SCALER: [u8; 16] = dx_guid(
    0x0000_0302, 0xa8f2, 0x4877,
    [0xba, 0x0a, 0xfd, 0x2b, 0x66, 0x45, 0xfb, 0x94],
);
const IID_WIC_BITMAP: [u8; 16] = dx_guid(
    0x0000_0121, 0xa8f2, 0x4877,
    [0xba, 0x0a, 0xfd, 0x2b, 0x66, 0x45, 0xfb, 0x94],
);
const IID_WIC_LOCK: [u8; 16] = dx_guid(
    0x0000_0123, 0xa8f2, 0x4877,
    [0xba, 0x0a, 0xfd, 0x2b, 0x66, 0x45, 0xfb, 0x94],
);
const IID_WIC_STREAM: [u8; 16] = dx_guid(
    0x135f_f860, 0x22b7, 0x4ddf,
    [0xb0, 0xf6, 0x21, 0x8f, 0x4f, 0x29, 0x9a, 0x43],
);

const WIC_CONTAINER_BMP: [u8; 16] = dx_guid(
    0x0af1_d87e, 0xfcfe, 0x4188,
    [0xbd, 0xeb, 0xa7, 0x90, 0x64, 0x71, 0xcb, 0xe3],
);
const WIC_CONTAINER_JPEG: [u8; 16] = dx_guid(
    0x19e4_a5aa, 0x5662, 0x4fc5,
    [0xa0, 0xc0, 0x17, 0x58, 0x02, 0x8e, 0x10, 0x57],
);
const WIC_CONTAINER_PNG: [u8; 16] = dx_guid(
    0x1b7c_faf4, 0x713f, 0x473c,
    [0xbb, 0xcd, 0x61, 0x37, 0x42, 0x5f, 0xae, 0xaf],
);
const WIC_CONTAINER_GIF: [u8; 16] = dx_guid(
    0x1f8a_5601, 0x7d4d, 0x4cbd,
    [0x9c, 0x82, 0x1b, 0xc8, 0xd4, 0xee, 0xb9, 0x1a],
);

/// The pixel formats Flow converts between, by GUID tail:
/// 24bppBGR, 24bppRGB, 32bppBGR, 32bppBGRA, 32bppPBGRA,
/// 32bppRGBA.  Anything else is refused by name.
fn wic_format_guid(kind: u32) -> [u8; 16] {
    match kind {
        0 => dx_guid(0x6fdd_c324, 0x4e03, 0x4bfe,
                     [0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9, 0x0c]),
        1 => dx_guid(0x6fdd_c324, 0x4e03, 0x4bfe,
                     [0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9, 0x0d]),
        2 => dx_guid(0x6fdd_c324, 0x4e03, 0x4bfe,
                     [0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9, 0x0e]),
        3 => dx_guid(0x6fdd_c324, 0x4e03, 0x4bfe,
                     [0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9, 0x0f]),
        4 => dx_guid(0x6fdd_c324, 0x4e03, 0x4bfe,
                     [0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9, 0x10]),
        _ => dx_guid(0xf5c7_ad2d, 0x6a8d, 0x43dd,
                     [0xa7, 0xa8, 0xa2, 0x99, 0x35, 0x26, 0x1a, 0xe9]),
    }
}

fn wic_format_kind(guid: &[u8; 16]) -> Option<u32> {
    (0..6).find(|&kind| wic_format_guid(kind) == *guid)
}

fn wic_format_bpp(kind: u32) -> usize {
    if kind <= 1 { 3 } else { 4 }
}

/// Straight RGBA to a WIC format's bytes.
fn wic_pixel_out(kind: u32, px: [u8; 4], out: &mut [u8]) {
    let [r, g, b, a] = px;
    match kind {
        0 => out[..3].copy_from_slice(&[b, g, r]),
        1 => out[..3].copy_from_slice(&[r, g, b]),
        2 => out[..4].copy_from_slice(&[b, g, r, 255]),
        3 => out[..4].copy_from_slice(&[b, g, r, a]),
        4 => {
            let pre = |v: u8| (v as u32 * a as u32 / 255) as u8;
            out[..4].copy_from_slice(&[pre(b), pre(g), pre(r), a]);
        }
        _ => out[..4].copy_from_slice(&[r, g, b, a]),
    }
}

/// A WIC format's bytes back to straight RGBA.
fn wic_pixel_in(kind: u32, raw: &[u8]) -> [u8; 4] {
    match kind {
        0 => [raw[2], raw[1], raw[0], 255],
        1 => [raw[0], raw[1], raw[2], 255],
        2 => [raw[2], raw[1], raw[0], 255],
        3 => [raw[2], raw[1], raw[0], raw[3]],
        4 => {
            let a = raw[3];
            if a == 0 {
                [0; 4]
            } else {
                let un = |v: u8| (v as u32 * 255 / a as u32).min(255) as u8;
                [un(raw[2]), un(raw[1]), un(raw[0]), a]
            }
        }
        _ => [raw[0], raw[1], raw[2], raw[3]],
    }
}

const WIC_FRAME_MAX_W: i32 = 800;
const WIC_FRAME_MAX_H: i32 = 600;

#[derive(Clone, Copy)]
struct WicDecoder {
    /// 0 none, 1 BMP, 2 JPEG, 3 PNG, 4 GIF.
    container: u32,
    w: i32,
    h: i32,
    ready: bool,
}
const NO_WIC_DECODER: WicDecoder = WicDecoder {
    container: 0, w: 0, h: 0, ready: false,
};

#[derive(Clone, Copy)]
struct WicSource {
    /// The slot this source reads (frame/converter/scaler), or
    /// DX_NONE for a frame/bitmap with its own pool.
    source: usize,
    w: i32,
    h: i32,
    /// Pixel format kind for a converter; 3 (BGRA) otherwise.
    format: u32,
    interp: u32,
    ready: bool,
    dpi_x: u64, // double bits, 0 = the display's 96
    dpi_y: u64,
}
const NO_WIC_SOURCE: WicSource = WicSource {
    source: DX_NONE, w: 0, h: 0, format: 3, interp: 0,
    ready: false, dpi_x: 0, dpi_y: 0,
};

#[derive(Clone, Copy)]
struct WicLock {
    bitmap: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    flags: u32,
    block: i32,
}
const NO_WIC_LOCK: WicLock = WicLock {
    bitmap: DX_NONE, x: 0, y: 0, w: 0, h: 0, flags: 0, block: -1,
};

static mut WIC_DECODERS_STATE: [WicDecoder; 2] = [NO_WIC_DECODER; 2];
static mut WIC_SOURCES_STATE: [WicSource; 8] = [NO_WIC_SOURCE; 8];
static mut WIC_LOCKS_STATE: [WicLock; 2] = [NO_WIC_LOCK; 2];
// Decoded frames (2 x 800x600) and writable bitmaps (2 x
// 512x512), straight RGBA; the file buffer and decode scratch
// the decoders work in.
static mut WIC_FRAME_PIXELS: [u8; 2 * 800 * 600 * 4] =
    [0; 2 * 800 * 600 * 4];
static mut WIC_BITMAP_PIXELS: [u8; 2 * 512 * 512 * 4] =
    [0; 2 * 512 * 512 * 4];
static mut WIC_FILE_BYTES: [u8; 1024 * 1024] = [0; 1024 * 1024];
static mut WIC_SCRATCH: [u8; browser::PNG_SCRATCH] =
    [0; browser::PNG_SCRATCH];

/// Source-state index for frame/converter/scaler/bitmap slots.
fn wic_source_index(slot: usize) -> Option<usize> {
    match slot {
        s if (WIC_FRAMES..WIC_CONVERTERS).contains(&s) => {
            Some(s - WIC_FRAMES)
        }
        s if (WIC_CONVERTERS..WIC_SCALERS).contains(&s) => {
            Some(2 + s - WIC_CONVERTERS)
        }
        s if (WIC_SCALERS..WIC_BITMAPS).contains(&s) => {
            Some(4 + s - WIC_SCALERS)
        }
        s if (WIC_BITMAPS..WIC_LOCKS).contains(&s) => {
            Some(6 + s - WIC_BITMAPS)
        }
        _ => None,
    }
}

fn wic_source_state(slot: usize) -> Option<WicSource> {
    wic_source_index(slot)
        .map(|i| unsafe { (*ptr::addr_of!(WIC_SOURCES_STATE))[i] })
}

fn wic_is_source(slot: usize) -> bool {
    wic_source_state(slot).is_some_and(|s| s.ready)
}

fn wic_source_size(slot: usize) -> (i32, i32) {
    wic_source_state(slot).map_or((0, 0), |s| (s.w, s.h))
}

/// One pixel of any WIC source, straight RGBA, resolving
/// converter/scaler chains to the pool that holds the pixels.
fn wic_pixel(slot: usize, x: i32, y: i32) -> Option<[u8; 4]> {
    let source = wic_source_state(slot)?;
    if !source.ready || x < 0 || y < 0 || x >= source.w || y >= source.h {
        return None;
    }
    if (WIC_FRAMES..WIC_CONVERTERS).contains(&slot) {
        let pool = unsafe { &*ptr::addr_of!(WIC_FRAME_PIXELS) };
        let base = (slot - WIC_FRAMES) * 800 * 600 * 4;
        let at = base + (y * WIC_FRAME_MAX_W + x) as usize * 4;
        return Some([pool[at], pool[at + 1], pool[at + 2], pool[at + 3]]);
    }
    if (WIC_BITMAPS..WIC_LOCKS).contains(&slot) {
        let pool = unsafe { &*ptr::addr_of!(WIC_BITMAP_PIXELS) };
        let base = (slot - WIC_BITMAPS) * 512 * 512 * 4;
        let at = base + (y * 512 + x) as usize * 4;
        return Some([pool[at], pool[at + 1], pool[at + 2], pool[at + 3]]);
    }
    if (WIC_CONVERTERS..WIC_SCALERS).contains(&slot) {
        // Conversion happens on the way out; the pixel itself is
        // the source's, converted and back would lose alpha
        // precision, so a converter over a converter reads
        // through.  CopyPixels applies the format.
        return wic_pixel(source.source, x, y);
    }
    // A scaler: nearest or bilinear over the source, premultiplied.
    let (sw, sh) = wic_source_size(source.source);
    if sw <= 0 || sh <= 0 {
        return None;
    }
    if source.interp == 0 {
        let sx = x * sw / source.w.max(1);
        let sy = y * sh / source.h.max(1);
        return wic_pixel(source.source, sx, sy);
    }
    let fx = ((x * 2 + 1) * sw * 128 / source.w.max(1) - 128)
        .clamp(0, (sw - 1) * 256);
    let fy = ((y * 2 + 1) * sh * 128 / source.h.max(1) - 128)
        .clamp(0, (sh - 1) * 256);
    let (x0, tx) = (fx / 256, (fx % 256) as u32);
    let (y0, ty) = (fy / 256, (fy % 256) as u32);
    let at = |gx: i32, gy: i32| {
        wic_pixel(source.source, gx.min(sw - 1), gy.min(sh - 1))
            .unwrap_or([0; 4])
    };
    let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1),
                        at(x0 + 1, y0 + 1));
    let mut out = [0u8; 4];
    for i in 0..4 {
        let pa = |p: [u8; 4]| p[i] as u32 * p[3] as u32 / 255;
        let (top, low) = if i == 3 {
            (a[3] as u32 * (256 - tx) + b[3] as u32 * tx,
             c[3] as u32 * (256 - tx) + d[3] as u32 * tx)
        } else {
            (pa(a) * (256 - tx) + pa(b) * tx,
             pa(c) * (256 - tx) + pa(d) * tx)
        };
        out[i] = ((top * (256 - ty) + low * ty) / 65536).min(255) as u8;
    }
    if out[3] > 0 {
        for i in 0..3 {
            out[i] = (out[i] as u32 * 255 / out[3] as u32).min(255) as u8;
        }
    }
    Some(out)
}

fn wic_set_pixel(slot: usize, x: i32, y: i32, px: [u8; 4]) {
    if !(WIC_BITMAPS..WIC_LOCKS).contains(&slot) {
        return;
    }
    let source = wic_source_state(slot).unwrap_or(NO_WIC_SOURCE);
    if x < 0 || y < 0 || x >= source.w || y >= source.h {
        return;
    }
    let pool = unsafe { &mut *ptr::addr_of_mut!(WIC_BITMAP_PIXELS) };
    let base = (slot - WIC_BITMAPS) * 512 * 512 * 4;
    let at = base + (y * 512 + x) as usize * 4;
    pool[at..at + 4].copy_from_slice(&px);
}

fn build_wic_vtables<F: Fn(u64, u64, &[(u64, usize)])>(table: &F) {
    // IWICImagingFactory: the creation doors Flow really has.
    table(VT_WIC_FACTORY, 28, &[
        (3, M_WIC_DECODER_FILE), (4, M_WIC_DECODER_STREAM),
        (10, M_WIC_CREATE_CONVERTER), (11, M_WIC_CREATE_SCALER),
        (14, M_WIC_CREATE_STREAM), (17, M_WIC_CREATE_BITMAP),
        (18, M_WIC_BITMAP_FROM_SOURCE), (19, M_WIC_BITMAP_FROM_RECT),
        (20, M_WIC_BITMAP_FROM_MEMORY),
    ]);
    // IWICBitmapDecoder.
    table(VT_WIC_DECODER, 14, &[
        (3, M_WIC_QUERY_CAPABILITY), (4, M_WIC_DECODER_INIT),
        (5, M_WIC_CONTAINER_FORMAT), (12, M_WIC_FRAME_COUNT),
        (13, M_WIC_GET_FRAME),
    ]);
    // IWICBitmapFrameDecode: source methods 3-7, the rest
    // (metadata, colour contexts, thumbnail) stay E_NOTIMPL.
    table(VT_WIC_FRAME, 11, &[
        (3, M_WIC_SOURCE_SIZE), (4, M_WIC_SOURCE_FORMAT),
        (5, M_WIC_SOURCE_RESOLUTION), (6, M_WIC_COPY_PALETTE),
        (7, M_WIC_COPY_PIXELS),
    ]);
    // IWICFormatConverter.
    table(VT_WIC_CONVERTER, 10, &[
        (3, M_WIC_SOURCE_SIZE), (4, M_WIC_SOURCE_FORMAT),
        (5, M_WIC_SOURCE_RESOLUTION), (6, M_WIC_COPY_PALETTE),
        (7, M_WIC_COPY_PIXELS), (8, M_WIC_CONVERTER_INIT),
        (9, M_WIC_CAN_CONVERT),
    ]);
    // IWICBitmapScaler.
    table(VT_WIC_SCALER, 9, &[
        (3, M_WIC_SOURCE_SIZE), (4, M_WIC_SOURCE_FORMAT),
        (5, M_WIC_SOURCE_RESOLUTION), (6, M_WIC_COPY_PALETTE),
        (7, M_WIC_COPY_PIXELS), (8, M_WIC_SCALER_INIT),
    ]);
    // IWICBitmap.
    table(VT_WIC_BITMAP, 11, &[
        (3, M_WIC_SOURCE_SIZE), (4, M_WIC_SOURCE_FORMAT),
        (5, M_WIC_SOURCE_RESOLUTION), (6, M_WIC_COPY_PALETTE),
        (7, M_WIC_COPY_PIXELS), (8, M_WIC_BITMAP_LOCK),
        (9, M_WIC_SET_PALETTE), (10, M_WIC_SET_RESOLUTION),
    ]);
    // IWICBitmapLock.
    table(VT_WIC_LOCK, 7, &[
        (3, M_WIC_SOURCE_SIZE), (4, M_WIC_LOCK_STRIDE),
        (5, M_WIC_LOCK_DATA), (6, M_WIC_SOURCE_FORMAT),
    ]);
    // IWICStream: the IStream methods, then its initialisers.
    table(VT_WIC_STREAM, 18, &[
        (3, M_OLE_STREAM_READ), (4, M_OLE_STREAM_WRITE),
        (5, M_OLE_STREAM_SEEK), (6, M_OLE_STREAM_SET_SIZE),
        (7, M_OLE_STREAM_COPY_TO), (8, M_OLE_STREAM_COMMIT),
        (9, M_OLE_STREAM_REVERT), (10, M_OLE_STREAM_LOCK_REGION),
        (11, M_OLE_STREAM_UNLOCK_REGION), (12, M_OLE_STREAM_STAT),
        (13, M_OLE_STREAM_CLONE), (14, M_WIC_STREAM_FROM_STREAM),
        (15, M_WIC_STREAM_FROM_FILE), (16, M_WIC_STREAM_FROM_MEMORY),
        (17, M_WIC_STREAM_FROM_REGION),
    ]);
}

fn wic_supports(slot: usize) -> &'static [[u8; 16]] {
    match slot {
        WIC_FACTORY => &[IID_IUNKNOWN, IID_WIC_FACTORY],
        s if (WIC_DECODERS..WIC_FRAMES).contains(&s) => {
            &[IID_IUNKNOWN, IID_WIC_DECODER]
        }
        s if (WIC_FRAMES..WIC_CONVERTERS).contains(&s) => {
            &[IID_IUNKNOWN, IID_WIC_SOURCE, IID_WIC_FRAME]
        }
        s if (WIC_CONVERTERS..WIC_SCALERS).contains(&s) => {
            &[IID_IUNKNOWN, IID_WIC_SOURCE, IID_WIC_CONVERTER]
        }
        s if (WIC_SCALERS..WIC_BITMAPS).contains(&s) => {
            &[IID_IUNKNOWN, IID_WIC_SOURCE, IID_WIC_SCALER]
        }
        s if (WIC_BITMAPS..WIC_LOCKS).contains(&s) => {
            &[IID_IUNKNOWN, IID_WIC_SOURCE, IID_WIC_BITMAP]
        }
        s if (WIC_LOCKS..WIC_STREAMS).contains(&s) => {
            &[IID_IUNKNOWN, IID_WIC_LOCK]
        }
        _ => &[IID_IUNKNOWN, IID_SEQUENTIAL_STREAM, IID_STREAM,
                IID_WIC_STREAM],
    }
}

fn wic_release(process: usize, slot: usize) {
    if (WIC_DECODERS..WIC_FRAMES).contains(&slot) {
        unsafe {
            (*ptr::addr_of_mut!(WIC_DECODERS_STATE))[slot - WIC_DECODERS] =
                NO_WIC_DECODER;
        }
    }
    if let Some(index) = wic_source_index(slot) {
        let source = unsafe { (*ptr::addr_of!(WIC_SOURCES_STATE))[index] };
        unsafe {
            (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[index] = NO_WIC_SOURCE;
        }
        if source.source != DX_NONE && dx().objects[source.source].used {
            dx_release(process, source.source);
        }
    }
    if (WIC_LOCKS..WIC_STREAMS).contains(&slot) {
        let lock = unsafe {
            (*ptr::addr_of!(WIC_LOCKS_STATE))[slot - WIC_LOCKS]
        };
        // A write lock released without being read back still
        // lands: the program wrote through the pointer it held.
        if lock.flags & 2 != 0 && lock.block >= 0 {
            let state = state();
            let block = lock.block as usize;
            if block < state.globals.len() && state.globals[block].used {
                let address = global_address(&state.globals[block]);
                let stride = lock.w * 4;
                let mut row = [0u8; 512 * 4];
                for y in 0..lock.h {
                    if copy_from_user(process,
                                      address + (y * stride) as u64,
                                      &mut row[..stride as usize]) {
                        for x in 0..lock.w {
                            let i = (x * 4) as usize;
                            wic_set_pixel(lock.bitmap, lock.x + x,
                                          lock.y + y,
                                          [row[i + 2], row[i + 1],
                                           row[i], row[i + 3]]);
                        }
                    }
                }
                global_free_record(state, block);
            }
        } else if lock.block >= 0 {
            let state = state();
            let block = lock.block as usize;
            if block < state.globals.len() && state.globals[block].used {
                global_free_record(state, block);
            }
        }
        unsafe {
            (*ptr::addr_of_mut!(WIC_LOCKS_STATE))[slot - WIC_LOCKS] =
                NO_WIC_LOCK;
        }
        if lock.bitmap != DX_NONE && dx().objects[lock.bitmap].used {
            dx_release(process, lock.bitmap);
        }
    }
    if (WIC_STREAMS..OLE_DATA).contains(&slot) {
        ole_release(process, slot);
    }
}

/// Decode image bytes into a decoder slot's frame pool.
/// Returns the container kind, or None with the reason named.
fn wic_decode_into(decoder_slot: usize, bytes: &[u8]) -> Option<u32> {
    let index = decoder_slot - WIC_DECODERS;
    let container = if bytes.starts_with(b"BM") {
        1
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        2
    } else if bytes.starts_with(&[137, 80, 78, 71]) {
        3
    } else if bytes.starts_with(b"GIF8") {
        4
    } else {
        serial::write(b"wic: decoder refused, only BMP/PNG/JPEG/GIF decode here\n");
        return None;
    };
    let frame_slot = WIC_FRAMES + index;
    if container == 1 {
        let Ok(bmp) = media::parse_bmp(bytes) else {
            serial::write(b"wic: BMP refused by Flow's checked decoder\n");
            return None;
        };
        let (w, h) = (bmp.width as i32, bmp.height as i32);
        if w > WIC_FRAME_MAX_W || h > WIC_FRAME_MAX_H {
            serial::write(b"wic: picture refused, frames are at most 800x600\n");
            return None;
        }
        // Stage through the source state so wic_set_pixel's
        // bounds agree, then write the pool directly.
        unsafe {
            (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[index] = WicSource {
                source: DX_NONE, w, h, format: 3, interp: 0,
                ready: true, dpi_x: 0, dpi_y: 0,
            };
        }
        let pool = unsafe { &mut *ptr::addr_of_mut!(WIC_FRAME_PIXELS) };
        let base = index * 800 * 600 * 4;
        for y in 0..h {
            for x in 0..w {
                let (r, g, b) = media::bmp_pixel(bmp, bytes,
                                                 x as u32, y as u32)
                    .unwrap_or((0, 0, 0));
                let at = base + (y * WIC_FRAME_MAX_W + x) as usize * 4;
                pool[at..at + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        unsafe {
            (*ptr::addr_of_mut!(WIC_DECODERS_STATE))[index] = WicDecoder {
                container, w, h, ready: true,
            };
        }
        let _ = frame_slot;
        return Some(container);
    }
    // PNG/JPEG/GIF through the RGBA door, fitted whole.
    let mut body = unsafe { &mut *ptr::addr_of_mut!(WIC_FILE_BYTES) };
    if bytes.len() > body.len() {
        serial::write(b"wic: picture file refused, over 1 MiB\n");
        return None;
    }
    body[..bytes.len()].copy_from_slice(bytes);
    let scratch = unsafe { &mut *ptr::addr_of_mut!(WIC_SCRATCH) };
    // Decode tight into this decoder's own frame pool (the fit
    // never enlarges past 800x600), then spread the rows to the
    // pool's 800-wide stride bottom-up, in place.
    let pool = unsafe { &mut *ptr::addr_of_mut!(WIC_FRAME_PIXELS) };
    let base = index * 800 * 600 * 4;
    let (w, h) = {
        let tight = &mut pool[base..base + 800 * 600 * 4];
        let result = browser::decode_picture_rgba_fit(
            &mut body[..bytes.len()], scratch, tight,
            WIC_FRAME_MAX_W as usize, WIC_FRAME_MAX_H as usize, 1);
        match result {
            Ok((_, _, dw, dh)) => (dw as i32, dh as i32),
            Err(why) => {
                serial::write(b"wic: picture refused: ");
                serial::write(why.as_bytes());
                serial::write(b"\n");
                return None;
            }
        }
    };
    if w < WIC_FRAME_MAX_W {
        for y in (0..h).rev() {
            let src = base + (y * w) as usize * 4;
            let dst = base + (y * WIC_FRAME_MAX_W) as usize * 4;
            pool.copy_within(src..src + (w * 4) as usize, dst);
        }
    }
    unsafe {
        (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[index] = WicSource {
            source: DX_NONE, w, h, format: 3, interp: 0,
            ready: true, dpi_x: 0, dpi_y: 0,
        };
        (*ptr::addr_of_mut!(WIC_DECODERS_STATE))[index] = WicDecoder {
            container, w, h, ready: true,
        };
    }
    Some(container)
}

/// Read a whole guarded file into the WIC file buffer.
fn wic_read_file(state: &State, path: &[u8]) -> Option<usize> {
    let mut normalized = [0u8; 64];
    let cwd = state.cwd;
    let cwd_len = state.cwd_len;
    let path_len = normalize(path, &cwd[..cwd_len], &mut normalized)
        .ok()?;
    if !hdrop_path_ok(&normalized[..path_len]) {
        return None;
    }
    let (directory, size) = storage::path_info(&normalized[..path_len])?;
    if directory || size as usize > 1024 * 1024 {
        serial::write(b"wic: picture file refused, over 1 MiB\n");
        return None;
    }
    let body = unsafe { &mut *ptr::addr_of_mut!(WIC_FILE_BYTES) };
    let mut read = 0usize;
    while read < size as usize {
        let want = (size as usize - read).min(64 * 1024);
        match storage::read_file_at(&normalized[..path_len], read,
                                    &mut body[read..read + want]) {
            Some(n) if n > 0 => read += n,
            _ => return None,
        }
    }
    Some(read)
}

fn wic_make_decoder(process: usize, out: u64) -> Option<usize> {
    if out == 0 {
        return None;
    }
    gfx_out(process, out, 0);
    let Some(free) = gfx_free_slot(WIC_DECODERS..WIC_FRAMES) else {
        serial::write(b"wic: decoder refused, two decoders at a time\n");
        return None;
    };
    unsafe {
        (*ptr::addr_of_mut!(WIC_DECODERS_STATE))[free - WIC_DECODERS] =
            NO_WIC_DECODER;
        (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[free - WIC_DECODERS] =
            NO_WIC_SOURCE;
    }
    gfx_make(process, free, WIC_FACTORY);
    Some(free)
}

fn wic_call(process: usize, state: &mut State, operation: u64,
            slot: usize, a: &[u64; 12]) -> u64 {
    if slot == WIC_FACTORY {
        return wic_factory_call(process, state, operation, a);
    }
    if (WIC_DECODERS..WIC_FRAMES).contains(&slot) {
        let decoder = unsafe {
            (*ptr::addr_of!(WIC_DECODERS_STATE))[slot - WIC_DECODERS]
        };
        return match operation {
            709 => { // QueryCapability(stream, capability*)
                if a[2] == 0 {
                    return E_POINTER;
                }
                // Can decode same-format: the one capability
                // Flow's decoders really have here.
                gfx_put32(process, a[2], 0x1);
                S_OK
            }
            710 => { // Initialize(stream, cache options)
                if decoder.ready {
                    return DXGI_ERROR_INVALID_CALL;
                }
                let Some(index) = dx_object(process, a[1])
                    .and_then(ole_stream_index)
                else {
                    return E_INVALIDARG;
                };
                let stream = ole_stream_state(index);
                let bytes = &ole_stream_pool(index)[..stream.len];
                // Decode from a copy: the pool is the stream's.
                let body = unsafe { &mut *ptr::addr_of_mut!(WIC_FILE_BYTES) };
                if bytes.len() > body.len() {
                    return E_OUTOFMEMORY;
                }
                body[..bytes.len()].copy_from_slice(bytes);
                let len = bytes.len();
                let body = unsafe { &*ptr::addr_of!(WIC_FILE_BYTES) };
                if wic_decode_into(slot, &body[..len]).is_some() {
                    S_OK
                } else {
                    E_INVALIDARG
                }
            }
            711 => { // GetContainerFormat(guid*)
                if a[1] == 0 {
                    return E_POINTER;
                }
                let guid = match decoder.container {
                    1 => WIC_CONTAINER_BMP,
                    2 => WIC_CONTAINER_JPEG,
                    3 => WIC_CONTAINER_PNG,
                    4 => WIC_CONTAINER_GIF,
                    _ => return DXGI_ERROR_INVALID_CALL,
                };
                if copy_to_user(process, a[1], &guid) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            712 => { // GetFrameCount(count*)
                if decoder.ready {
                    if gfx_put32(process, a[1], 1) { S_OK } else { E_POINTER }
                } else {
                    DXGI_ERROR_INVALID_CALL
                }
            }
            713 => { // GetFrame(index, out)
                if a[2] == 0 {
                    return E_POINTER;
                }
                gfx_out(process, a[2], 0);
                if !decoder.ready || a[1] as u32 != 0 {
                    return E_INVALIDARG;
                }
                let frame = WIC_FRAMES + (slot - WIC_DECODERS);
                if dx().objects[frame].used {
                    dx_addref(frame);
                    if gfx_out(process, a[2], dx_address(frame)) {
                        return S_OK;
                    }
                    return E_POINTER;
                }
                let address = gfx_make(process, frame, slot);
                if gfx_out(process, a[2], address) { S_OK } else { E_POINTER }
            }
            _ => E_NOTIMPL,
        };
    }
    if (WIC_STREAMS..OLE_DATA).contains(&slot) {
        return match operation {
            740 => { // InitializeFromIStream(stream)
                let Some(index) = dx_object(process, a[1])
                    .and_then(ole_stream_index)
                else {
                    return E_INVALIDARG;
                };
                let source = ole_stream_state(index);
                let mut bounce = [0u8; 8192];
                let mine = ole_stream_index(slot).unwrap();
                let mut done = 0usize;
                while done < source.len {
                    let n = (source.len - done).min(bounce.len());
                    bounce[..n].copy_from_slice(
                        &ole_stream_pool(index)[done..done + n]);
                    ole_stream_pool(mine)[done..done + n]
                        .copy_from_slice(&bounce[..n]);
                    done += n;
                }
                unsafe {
                    let held =
                        &mut (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[mine];
                    *held = NO_OLE_STREAM;
                    held.len = source.len;
                }
                S_OK
            }
            741 => { // InitializeFromFilename(name, access)
                let mut raw = [0u8; 64];
                let Ok(n) = wide_path(process, a[1], &mut raw) else {
                    return STG_E_FILENOTFOUND;
                };
                // Load through a claimed OLE stream shape, then
                // move its state onto this WIC stream object.
                let mut out = [0u8; 8];
                let _ = out;
                let mode = if a[2] as u32 & 0x8000_0000 != 0
                    || a[2] as u32 & 1 != 0
                {
                    0
                } else {
                    2
                };
                // The file lands in this stream's own pool.
                let mut normalized = [0u8; 64];
                let cwd = state.cwd;
                let cwd_len = state.cwd_len;
                let Ok(path_len) = normalize(&raw[..n],
                                             &cwd[..cwd_len],
                                             &mut normalized)
                else {
                    return STG_E_FILENOTFOUND;
                };
                if !hdrop_path_ok(&normalized[..path_len]) {
                    return STG_E_ACCESSDENIED;
                }
                let Some((false, size)) =
                    storage::path_info(&normalized[..path_len])
                else {
                    return STG_E_FILENOTFOUND;
                };
                if size as usize > OLE_STREAM_MAX {
                    serial::write(b"wic: stream file refused, over 512 KiB\n");
                    return E_OUTOFMEMORY;
                }
                let mine = ole_stream_index(slot).unwrap();
                let mut read = 0usize;
                while read < size as usize {
                    let want = (size as usize - read).min(64 * 1024);
                    let pool = ole_stream_pool(mine);
                    match storage::read_file_at(
                        &normalized[..path_len], read,
                        &mut pool[read..read + want]) {
                        Some(got) if got > 0 => read += got,
                        _ => return STG_E_ACCESSDENIED,
                    }
                }
                unsafe {
                    let held =
                        &mut (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[mine];
                    *held = NO_OLE_STREAM;
                    held.kind = 1;
                    held.len = read;
                    held.writable = mode != 0;
                    held.path = normalized;
                    held.path_len = path_len;
                }
                S_OK
            }
            742 => { // InitializeFromMemory(buffer, size)
                let size = a[2] as u32 as usize;
                if size > OLE_STREAM_MAX || (size > 0 && a[1] == 0) {
                    return E_INVALIDARG;
                }
                let mine = ole_stream_index(slot).unwrap();
                if size > 0
                    && !copy_from_user(process, a[1],
                                       &mut ole_stream_pool(mine)[..size])
                {
                    return E_POINTER;
                }
                unsafe {
                    let held =
                        &mut (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[mine];
                    *held = NO_OLE_STREAM;
                    held.len = size;
                }
                S_OK
            }
            743 => { // InitializeFromIStreamRegion(stream, offset, max)
                let Some(index) = dx_object(process, a[1])
                    .and_then(ole_stream_index)
                else {
                    return E_INVALIDARG;
                };
                let source = ole_stream_state(index);
                let offset = a[2] as usize;
                let max = a[3] as usize;
                if offset > source.len {
                    return E_INVALIDARG;
                }
                let size = max.min(source.len - offset);
                let mut bounce = [0u8; 8192];
                let mine = ole_stream_index(slot).unwrap();
                let mut done = 0usize;
                while done < size {
                    let n = (size - done).min(bounce.len());
                    bounce[..n].copy_from_slice(
                        &ole_stream_pool(index)
                            [offset + done..offset + done + n]);
                    ole_stream_pool(mine)[done..done + n]
                        .copy_from_slice(&bounce[..n]);
                    done += n;
                }
                unsafe {
                    let held =
                        &mut (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[mine];
                    *held = NO_OLE_STREAM;
                    held.len = size;
                }
                S_OK
            }
            _ => ole_stream_call(process, state, operation, slot, a),
        };
    }
    if (WIC_LOCKS..WIC_STREAMS).contains(&slot) {
        let lock = unsafe {
            (*ptr::addr_of!(WIC_LOCKS_STATE))[slot - WIC_LOCKS]
        };
        return match operation {
            714 => { // GetSize(w*, h*)
                if !gfx_put32(process, a[1], lock.w as u32)
                    || !gfx_put32(process, a[2], lock.h as u32)
                {
                    return E_POINTER;
                }
                S_OK
            }
            726 => { // GetStride(stride*)
                if gfx_put32(process, a[1], (lock.w * 4) as u32) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            727 => { // GetDataPointer(size*, data**)
                if a[2] == 0 {
                    return E_POINTER;
                }
                let block = lock.block as usize;
                if lock.block < 0 || block >= state.globals.len()
                    || !state.globals[block].used
                {
                    return E_FAIL;
                }
                let address = global_address(&state.globals[block]);
                if (a[1] != 0
                        && !gfx_put32(process, a[1],
                                      (lock.w * lock.h * 4) as u32))
                    || !gfx_out(process, a[2], address)
                {
                    return E_POINTER;
                }
                S_OK
            }
            715 => { // GetPixelFormat(guid*)
                if a[1] == 0 {
                    return E_POINTER;
                }
                if copy_to_user(process, a[1], &wic_format_guid(3)) {
                    S_OK
                } else {
                    E_POINTER
                }
            }
            _ => E_NOTIMPL,
        };
    }
    // A bitmap source: frame, converter, scaler or bitmap.
    let Some(source) = wic_source_state(slot) else {
        return E_NOTIMPL;
    };
    match operation {
        714 => { // GetSize(w*, h*)
            if !source.ready {
                return DXGI_ERROR_INVALID_CALL;
            }
            if !gfx_put32(process, a[1], source.w as u32)
                || !gfx_put32(process, a[2], source.h as u32)
            {
                return E_POINTER;
            }
            S_OK
        }
        715 => { // GetPixelFormat(guid*)
            if a[1] == 0 {
                return E_POINTER;
            }
            if copy_to_user(process, a[1],
                            &wic_format_guid(source.format)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        716 => { // GetResolution(dpiX double*, dpiY double*)
            // What SetResolution stored, else 96, the display's own.
            let fallback = 0x4058_0000_0000_0000u64; // 96.0
            let bits_x = if source.dpi_x != 0 {
                source.dpi_x
            } else {
                fallback
            };
            let bits_y = if source.dpi_y != 0 {
                source.dpi_y
            } else {
                fallback
            };
            if a[1] != 0 && !gfx_out(process, a[1], bits_x) {
                return E_POINTER;
            }
            if a[2] != 0 && !gfx_out(process, a[2], bits_y) {
                return E_POINTER;
            }
            S_OK
        }
        717 => {
            serial::write(b"wic: CopyPalette refused, decoded pixels carry no palette\n");
            E_NOTIMPL
        }
        718 => { // CopyPixels(rect*, stride, buffer size, buffer)
            if !source.ready {
                return DXGI_ERROR_INVALID_CALL;
            }
            let (x0, y0, w, h) = if a[1] == 0 {
                (0, 0, source.w, source.h)
            } else {
                (gfx_get32(process, a[1]).unwrap_or(0) as i32,
                 gfx_get32(process, a[1] + 4).unwrap_or(0) as i32,
                 gfx_get32(process, a[1] + 8).unwrap_or(0) as i32,
                 gfx_get32(process, a[1] + 12).unwrap_or(0) as i32)
            };
            let stride = a[2] as u32 as usize;
            let capacity = a[3] as u32 as usize;
            let bpp = wic_format_bpp(source.format);
            if w <= 0 || h <= 0 || x0 < 0 || y0 < 0
                || x0 + w > source.w || y0 + h > source.h
                || stride < w as usize * bpp
                || capacity < stride * (h as usize - 1) + w as usize * bpp
                || a[4] == 0
            {
                return E_INVALIDARG;
            }
            let mut row = [0u8; 800 * 4];
            for y in 0..h {
                for x in 0..w {
                    let px = wic_pixel(slot, x0 + x, y0 + y)
                        .unwrap_or([0; 4]);
                    wic_pixel_out(source.format, px,
                                  &mut row[x as usize * bpp..]);
                }
                if !copy_to_user(process,
                                 a[4] + (y as usize * stride) as u64,
                                 &row[..w as usize * bpp]) {
                    return E_POINTER;
                }
            }
            S_OK
        }
        719 if (WIC_CONVERTERS..WIC_SCALERS).contains(&slot) => {
            // Initialize(source, format*, dither, palette,
            // alpha threshold, palette type)
            let Some(src) = dx_object(process, a[1])
                .filter(|s| wic_is_source(*s))
            else {
                return E_INVALIDARG;
            };
            let Some(guid) = dx_iid(process, a[2]) else {
                return E_POINTER;
            };
            let Some(kind) = wic_format_kind(&guid) else {
                serial::write(b"wic: converter format refused, Flow converts BGR/RGB/BGRA/PBGRA/RGBA\n");
                return E_INVALIDARG;
            };
            if a[3] as u32 != 0 {
                serial::write(b"wic: converter dithering refused\n");
                return E_NOTIMPL;
            }
            if a[4] != 0 {
                serial::write(b"wic: converter palette refused\n");
                return E_NOTIMPL;
            }
            let (w, h) = wic_source_size(src);
            let index = wic_source_index(slot).unwrap();
            let old = unsafe {
                (*ptr::addr_of!(WIC_SOURCES_STATE))[index]
            };
            if old.source != DX_NONE && dx().objects[old.source].used {
                dx_release(process, old.source);
            }
            dx_addref(src);
            unsafe {
                (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[index] = WicSource {
                    source: src, w, h, format: kind, interp: 0,
                    ready: true, dpi_x: 0, dpi_y: 0,
                };
            }
            S_OK
        }
        720 if (WIC_CONVERTERS..WIC_SCALERS).contains(&slot) => {
            // CanConvert(src format*, dst format*, can*)
            if a[3] == 0 {
                return E_POINTER;
            }
            let src = dx_iid(process, a[1]);
            let dst = dx_iid(process, a[2]);
            let can = src.is_some_and(|g| wic_format_kind(&g).is_some())
                && dst.is_some_and(|g| wic_format_kind(&g).is_some());
            gfx_put32(process, a[3], can as u32);
            S_OK
        }
        721 if (WIC_SCALERS..WIC_BITMAPS).contains(&slot) => {
            // Initialize(source, width, height, interpolation)
            let Some(src) = dx_object(process, a[1])
                .filter(|s| wic_is_source(*s))
            else {
                return E_INVALIDARG;
            };
            let (w, h) = (a[2] as u32 as i32, a[3] as u32 as i32);
            let interp = a[4] as u32;
            if w <= 0 || h <= 0 || w > 1600 || h > 1200 {
                return E_INVALIDARG;
            }
            if interp > 1 {
                serial::write(b"wic: scaler interpolation refused, nearest and linear only\n");
                return E_NOTIMPL;
            }
            let index = wic_source_index(slot).unwrap();
            let old = unsafe {
                (*ptr::addr_of!(WIC_SOURCES_STATE))[index]
            };
            if old.source != DX_NONE && dx().objects[old.source].used {
                dx_release(process, old.source);
            }
            dx_addref(src);
            unsafe {
                (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[index] = WicSource {
                    source: src, w, h,
                    format: wic_source_state(src)
                        .map_or(3, |s| s.format),
                    interp, ready: true, dpi_x: 0, dpi_y: 0,
                };
            }
            S_OK
        }
        722 if (WIC_BITMAPS..WIC_LOCKS).contains(&slot) => {
            // Lock(rect*, flags, out)
            if a[3] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[3], 0);
            let flags = a[2] as u32;
            if flags & !0x3 != 0 || flags == 0 {
                return E_INVALIDARG;
            }
            let (x, y, w, h) = if a[1] == 0 {
                (0, 0, source.w, source.h)
            } else {
                (gfx_get32(process, a[1]).unwrap_or(0) as i32,
                 gfx_get32(process, a[1] + 4).unwrap_or(0) as i32,
                 gfx_get32(process, a[1] + 8).unwrap_or(0) as i32,
                 gfx_get32(process, a[1] + 12).unwrap_or(0) as i32)
            };
            if w <= 0 || h <= 0 || x < 0 || y < 0
                || x + w > source.w || y + h > source.h
            {
                return E_INVALIDARG;
            }
            let Some(free) = gfx_free_slot(WIC_LOCKS..WIC_STREAMS)
            else {
                serial::write(b"wic: Lock refused, two locks at a time\n");
                return E_OUTOFMEMORY;
            };
            let bytes = (w * h * 4) as usize;
            let Some(block) = global_alloc(process, state, bytes, 0)
            else {
                return E_OUTOFMEMORY;
            };
            state.globals[block].locks = 1;
            let address = global_address(&state.globals[block]);
            let stride = w * 4;
            let mut row = [0u8; 512 * 4];
            for ry in 0..h {
                for rx in 0..w {
                    let px = wic_pixel(slot, x + rx, y + ry)
                        .unwrap_or([0; 4]);
                    let i = (rx * 4) as usize;
                    row[i] = px[2];
                    row[i + 1] = px[1];
                    row[i + 2] = px[0];
                    row[i + 3] = px[3];
                }
                if !copy_to_user(process,
                                 address + (ry * stride) as u64,
                                 &row[..stride as usize]) {
                    global_free_record(state, block);
                    return E_POINTER;
                }
            }
            dx_addref(slot);
            unsafe {
                (*ptr::addr_of_mut!(WIC_LOCKS_STATE))[free - WIC_LOCKS] =
                    WicLock {
                        bitmap: slot, x, y, w, h, flags,
                        block: block as i32,
                    };
            }
            let made = gfx_make(process, free, DX_NONE);
            if gfx_out(process, a[3], made) { S_OK } else { E_POINTER }
        }
        723 if (WIC_BITMAPS..WIC_LOCKS).contains(&slot) => {
            serial::write(b"wic: SetPalette refused, bitmaps carry no palette\n");
            E_NOTIMPL
        }
        724 if (WIC_BITMAPS..WIC_LOCKS).contains(&slot) => {
            // SetResolution(dpiX, dpiY): the doubles arrive as
            // bits and are stored whole for GetResolution.
            let index = wic_source_index(slot).unwrap();
            unsafe {
                let held =
                    &mut (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[index];
                held.dpi_x = a[1];
                held.dpi_y = a[2];
            }
            S_OK
        }
        _ => E_NOTIMPL,
    }
}

fn wic_factory_call(process: usize, state: &mut State, operation: u64,
                    a: &[u64; 12]) -> u64 {
    match operation {
        700 => { // CreateDecoderFromFilename(name, vendor, access,
            // metadata options, out)
            let mut raw = [0u8; 64];
            let Ok(n) = wide_path(process, a[1], &mut raw) else {
                return STG_E_FILENOTFOUND;
            };
            let Some(decoder) = wic_make_decoder(process, a[5]) else {
                return if a[5] == 0 { E_POINTER } else { E_OUTOFMEMORY };
            };
            let Some(len) = wic_read_file(state, &raw[..n]) else {
                dx_release(process, decoder);
                return STG_E_FILENOTFOUND;
            };
            let body = unsafe { &*ptr::addr_of!(WIC_FILE_BYTES) };
            if wic_decode_into(decoder, &body[..len]).is_none() {
                dx_release(process, decoder);
                return E_INVALIDARG;
            }
            if gfx_out(process, a[5], dx_address(decoder)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        701 => { // CreateDecoderFromStream(stream, vendor, options, out)
            let Some(decoder) = wic_make_decoder(process, a[4]) else {
                return if a[4] == 0 { E_POINTER } else { E_OUTOFMEMORY };
            };
            let Some(index) = dx_object(process, a[1])
                .and_then(ole_stream_index)
            else {
                dx_release(process, decoder);
                return E_INVALIDARG;
            };
            let stream = ole_stream_state(index);
            let body = unsafe { &mut *ptr::addr_of_mut!(WIC_FILE_BYTES) };
            if stream.len > body.len() {
                dx_release(process, decoder);
                return E_OUTOFMEMORY;
            }
            body[..stream.len]
                .copy_from_slice(&ole_stream_pool(index)[..stream.len]);
            let len = stream.len;
            let body = unsafe { &*ptr::addr_of!(WIC_FILE_BYTES) };
            if wic_decode_into(decoder, &body[..len]).is_none() {
                dx_release(process, decoder);
                return E_INVALIDARG;
            }
            if gfx_out(process, a[4], dx_address(decoder)) {
                S_OK
            } else {
                E_POINTER
            }
        }
        702 | 703 => { // CreateFormatConverter / CreateBitmapScaler
            if a[1] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[1], 0);
            let range = if operation == 702 {
                WIC_CONVERTERS..WIC_SCALERS
            } else {
                WIC_SCALERS..WIC_BITMAPS
            };
            let Some(free) = gfx_free_slot(range) else {
                serial::write(b"wic: converter/scaler refused, two at a time\n");
                return E_OUTOFMEMORY;
            };
            let index = wic_source_index(free).unwrap();
            unsafe {
                (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[index] =
                    NO_WIC_SOURCE;
            }
            let address = gfx_make(process, free, WIC_FACTORY);
            if gfx_out(process, a[1], address) { S_OK } else { E_POINTER }
        }
        704 => { // CreateStream(out)
            if a[1] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[1], 0);
            let Some(free) = gfx_free_slot(WIC_STREAMS..OLE_DATA)
            else {
                serial::write(b"wic: stream refused, two WIC streams at a time\n");
                return E_OUTOFMEMORY;
            };
            let index = ole_stream_index(free).unwrap();
            unsafe {
                (*ptr::addr_of_mut!(OLE_STREAMS_STATE))[index] =
                    NO_OLE_STREAM;
            }
            let address = gfx_make(process, free, WIC_FACTORY);
            if gfx_out(process, a[1], address) { S_OK } else { E_POINTER }
        }
        705 => { // CreateBitmap(w, h, format*, cache, out)
            if a[5] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[5], 0);
            let (w, h) = (a[1] as u32 as i32, a[2] as u32 as i32);
            let Some(guid) = dx_iid(process, a[3]) else {
                return E_POINTER;
            };
            let Some(kind) = wic_format_kind(&guid) else {
                serial::write(b"wic: bitmap format refused, Flow stores BGRA/RGBA family\n");
                return E_INVALIDARG;
            };
            wic_make_bitmap(process, w, h, kind, a[5], |_, _, _| [0; 4])
        }
        706 => { // CreateBitmapFromSource(source, cache, out)
            if a[3] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[3], 0);
            let Some(src) = dx_object(process, a[1])
                .filter(|s| wic_is_source(*s))
            else {
                return E_INVALIDARG;
            };
            let (w, h) = wic_source_size(src);
            let kind = wic_source_state(src).map_or(3, |s| s.format);
            wic_make_bitmap(process, w, h, kind, a[3],
                            |x, y, _| wic_pixel(src, x, y)
                                .unwrap_or([0; 4]))
        }
        707 => { // CreateBitmapFromSourceRect(source, x, y, w, h, out)
            if a[6] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[6], 0);
            let Some(src) = dx_object(process, a[1])
                .filter(|s| wic_is_source(*s))
            else {
                return E_INVALIDARG;
            };
            let (x0, y0) = (a[2] as u32 as i32, a[3] as u32 as i32);
            let (w, h) = (a[4] as u32 as i32, a[5] as u32 as i32);
            let (sw, sh) = wic_source_size(src);
            if x0 < 0 || y0 < 0 || x0 + w > sw || y0 + h > sh {
                return E_INVALIDARG;
            }
            let kind = wic_source_state(src).map_or(3, |s| s.format);
            wic_make_bitmap(process, w, h, kind, a[6],
                            |x, y, _| wic_pixel(src, x0 + x, y0 + y)
                                .unwrap_or([0; 4]))
        }
        708 => { // CreateBitmapFromMemory(w, h, format*, stride,
            // buffer size, buffer, out)
            if a[7] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[7], 0);
            let (w, h) = (a[1] as u32 as i32, a[2] as u32 as i32);
            let Some(guid) = dx_iid(process, a[3]) else {
                return E_POINTER;
            };
            let Some(kind) = wic_format_kind(&guid) else {
                return E_INVALIDARG;
            };
            let stride = a[4] as u32 as usize;
            let capacity = a[5] as u32 as usize;
            let bpp = wic_format_bpp(kind);
            if w <= 0 || h <= 0 || stride < w as usize * bpp
                || capacity < stride * (h as usize - 1) + w as usize * bpp
                || a[6] == 0
            {
                return E_INVALIDARG;
            }
            // Read rows through a bounce into the claimed bitmap.
            let result = wic_make_bitmap(process, w, h, kind, a[7],
                                         |_, _, _| [0; 4]);
            if result != S_OK {
                return result;
            }
            let slot = dx_object(process,
                                 gfx_get64(process, a[7]).unwrap_or(0))
                .unwrap_or(WIC_BITMAPS);
            let mut row = [0u8; 512 * 4];
            for y in 0..h {
                if !copy_from_user(process,
                                   a[6] + (y as usize * stride) as u64,
                                   &mut row[..w as usize * bpp]) {
                    return E_POINTER;
                }
                for x in 0..w {
                    let px = wic_pixel_in(kind,
                                          &row[x as usize * bpp..]);
                    wic_set_pixel(slot, x, y, px);
                }
            }
            S_OK
        }
        _ => E_NOTIMPL,
    }
}

fn wic_make_bitmap<F: Fn(i32, i32, usize) -> [u8; 4]>(
    process: usize, w: i32, h: i32, kind: u32, out: u64, fill: F,
) -> u64 {
    if w <= 0 || h <= 0 || w > 512 || h > 512 {
        serial::write(b"wic: bitmap refused, at most 512x512\n");
        return E_OUTOFMEMORY;
    }
    let Some(free) = gfx_free_slot(WIC_BITMAPS..WIC_LOCKS) else {
        serial::write(b"wic: bitmap refused, two bitmaps at a time\n");
        return E_OUTOFMEMORY;
    };
    let index = wic_source_index(free).unwrap();
    unsafe {
        (*ptr::addr_of_mut!(WIC_SOURCES_STATE))[index] = WicSource {
            source: DX_NONE, w, h, format: kind, interp: 0,
            ready: true, dpi_x: 0, dpi_y: 0,
        };
    }
    for y in 0..h {
        for x in 0..w {
            wic_set_pixel(free, x, y, fill(x, y, free));
        }
    }
    let address = gfx_make(process, free, WIC_FACTORY);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}
