// ---- COM and a narrow DirectX subset ----------------------------------------
//
// Original, from the public shapes of COM, DXGI and Direct3D 11 and
// nothing else: no Microsoft code, DLL, SDK or header is anywhere in
// Flow.  The interface GUIDs, structure layouts and vtable orders
// below are the published ABI facts a program compiles against; the
// implementation is ours, in the kernel, over the VirtIO-GPU contexts
// and 2D resources of gpu.rs (the same system call 9 doors the native
// ABI uses, so every pointer, rectangle, lock-screen and cleanup rule
// is the one already proved there).
//
// COM, really but bounded: objects live in the process's own tables
// (a read-only vtable page built at load, a read/write NX header
// page), every vtable is its interface's full published length, and
// QueryInterface / AddRef / Release are the real contract -- GUIDs
// checked whole, an unsupported interface is E_NOINTERFACE with the
// output nulled, counts are the kernel's, children keep their device
// alive, and the last release destroys the GPU resource or context
// under the object.  A header the program scribbled on, a stale
// pointer and a pointer that was never an object all answer no call.
// COM apartment/registry bookkeeping lives in win32.rs, and the
// DXGI / Direct2D / DirectWrite / DWM / class-factory layer in
// win_graphics.rs shares this object table and contract.
//
// DirectX, exactly this much: d3d11.dll exports one function,
// D3D11CreateDeviceAndSwapChain, and it makes one device, its
// immediate context and one fullscreen, display-sized,
// B8G8R8X8_UNORM, single-buffer swap chain on the program's real
// window.  ID3D11Device creates bounded Texture2D resources (one mip, or a
// shader-resource mip chain at most 256x256,
// one slice, no multisampling) and answers its
// feature level, creation flags, removed reason and immediate
// context; the context uploads checked boxes with UpdateSubresource
// and flushes (transfers here are synchronous, so nothing is ever
// pending).  A render-target texture can be given real
// RenderTargetViews (the view keeps its texture and device alive),
// the context binds up to eight of them as MRT targets (null gaps
// allowed, one shared size, no texture twice) and one depth-stencil view
// and stores one checked viewport -- both readable back exactly,
// both dropped whole by ClearState, and the binding itself holds a
// reference, as Direct3D's does -- and ClearRenderTargetView,
// CopyResource and CopySubresourceRegion move real pixels between
// the resources.  VirtIO 2D has no fill or blit command, so the
// kernel CPU fills or copies the guest backing it owns and the
// device then gets a real transfer for exactly that rectangle:
// bounded clear/copy semantics over host resources, never called
// GPU acceleration.  A texture may instead be STAGING (no bind
// flags, CPU read and/or write, at most the 1 MiB Map arena):
// copies move pixels between it and default textures, Map fills
// the process's private arena from the backing every upload, clear
// and copy here already went through, and a writable Unmap takes
// the arena back with a real transfer while a read-only one
// discards scribbles.  One mapping at a time, subresource 0, READ /
// WRITE / READ_WRITE only; VirtIO 2D has no readback command, so
// this is the backing's pixels, not a device readback of GPU
// rendering -- none exists here.  A texture answers its type, description and
// eviction
// priority; the swap chain hands out its back buffer, presents it
// exclusively on scanout 0, and answers its description, fullscreen
// state and present count.  Eight ID3D11Buffers (at most 64 KiB
// each, kernel-held bytes: vertex, index or constant bind, DEFAULT
// / IMMUTABLE / DYNAMIC / STAGING usage) take initial data,
// UpdateSubresource byte ranges (DEFAULT only), buffer copies and
// Map/Unmap (staging by its CPU access, dynamic by WRITE_DISCARD /
// WRITE_NO_OVERWRITE), and the input assembler holds vertex
// slots 0 and 1, one index buffer and a primitive topology, all readable
// back and dropped by ClearState.  On top of them sit checked
// input-layout objects (POSITION float2/float3 and an optional
// COLOR and TEXCOORD, slot 0, per-vertex), vertex/pixel shader
// objects, rasterizer/blend/depth state, a kernel-held D32 depth
// buffer, one texture view and sampler, and a
// real software rasterizer: Draw and DrawIndexed fetch vertices
// through the layout from the kernel-held buffers, apply the VS
// constant buffer (scale/offset for a version-1 descriptor, or
// one row-major 4x4 matrix for version 2), clip triangles in
// homogeneous clip space against all six planes, divide by w,
// transform through the bound viewport in fixed point (the
// kernel touches no FPU), and fill points, lines and triangles
// with perspective-correct colour and UV (NDC depth affine, as
// in hardware) into the bound render target's backing, followed
// by a real VirtIO transfer of exactly the rectangle written.
// The shader stage takes Flow's own 32-byte descriptors and, since
// phases 33-35, a bounded real DXBC subset decoded and executed
// in dxbc.rs (Shader Model 4.0, ISGN/OSGN/SHDR, declarations,
// mov/nop/ret and add/mul/mad/min/max/dp3/dp4 with saturate and
// cb0..cb3 per stage, t0..t3/s0..s3 sampling and SV_Target0..7
// MRT outputs, fixed point, the checksum unverified); HLSL, SM5
// and shader shapes past the named subset are refused whole, so
// a large Windows program's shaders still do not run.  Culling,
// wireframe, scissor, blending, CPU depth with an 8-bit stencil
// (D24_UNORM_S8_UINT: all ops, masks and front/back faces),
// instancing (a version-3 signature: slot 1 per-instance OFFSET
// and COLOR with a step rate, DrawInstanced and
// DrawIndexedInstanced) and mipmaps (supplied or updated levels,
// per-primitive derivative LOD, bias and MinLOD/MaxLOD, point
// and trilinear) are real in that rasterizer; points and lines
// are not clipped (a w at or behind the eye refuses), LOD is
// per primitive rather than per pixel, GenerateMips is real for a
// shader-resource + render-target chain created with
// D3D11_RESOURCE_MISC_GENERATE_MIPS (box-filtered on the CPU
// from the level above, the view's range); there is no
// anisotropy or GPU rendering.
// The compute stage is real within named bounds: SM5.0 DXBC
// integer programs (dxbc.rs) over structured, raw and typed
// buffer SRV/UAVs u0..u3/t0..t3 with cb0..cb3, atomics and a
// bounded Dispatch whose UAV writes roll back whole if the
// executed-step budget is exceeded; execution is sequential on
// the CPU, never GPU compute.  Every other vtable entry is an
// E_NOTIMPL stub, by name in the README: no geometry, hull or
// domain shaders, no pixel-shader UAVs, indirect draws or 3D --
// VirtIO-GPU here has capsets=0 and no VirGL, the pixels are filled
// by the program's CPU, and this is not a conformant Direct3D 11.
// The feature level returned, 9_1, is the lowest API token the entry
// point can name, not a capability claim: a shader past the named
// DXBC subset is refused, and Blender, Android Studio, Adobe and
// Unity remain far beyond this.  Without a VirtIO-GPU the entry point
// is DXGI_ERROR_UNSUPPORTED and the GOP desktop is untouched.

const S_OK: u64 = 0;
const E_NOTIMPL: u64 = 0x8000_4001;
const E_NOINTERFACE: u64 = 0x8000_4002;
const E_POINTER: u64 = 0x8000_4003;
const E_FAIL: u64 = 0x8000_4005;
const E_OUTOFMEMORY: u64 = 0x8007_000e;
const E_INVALIDARG: u64 = 0x8007_0057;
const DXGI_ERROR_INVALID_CALL: u64 = 0x887a_0001;
const DXGI_ERROR_UNSUPPORTED: u64 = 0x887a_0004;
/// A success code, as DXGI states it: the frame was not shown
/// because the screen is not the program's -- here, the lock screen.
const DXGI_STATUS_OCCLUDED: u64 = 0x087a_0001;

const DXGI_FORMAT_B8G8R8A8_UNORM: u32 = 87;
const DXGI_FORMAT_B8G8R8X8_UNORM: u32 = 88;
const DXGI_USAGE_RENDER_TARGET_OUTPUT: u32 = 0x20;
const D3D11_BIND_RENDER_TARGET: u32 = 0x20;
const D3D_FEATURE_LEVEL_9_1: u32 = 0x9100;
const D3D11_USAGE_STAGING: u32 = 3;
const D3D11_CPU_ACCESS_WRITE: u32 = 0x1_0000;
const D3D11_CPU_ACCESS_READ: u32 = 0x2_0000;
const D3D11_MAP_FLAG_DO_NOT_WAIT: u32 = 0x10_0000;
const D3D11_BIND_VERTEX_BUFFER: u32 = 0x1;
const D3D11_BIND_INDEX_BUFFER: u32 = 0x2;
const D3D11_BIND_CONSTANT_BUFFER: u32 = 0x4;
const D3D11_USAGE_IMMUTABLE: u32 = 1;
const D3D11_USAGE_DYNAMIC: u32 = 2;
const DXGI_FORMAT_R32_UINT: u32 = 42;
const DXGI_FORMAT_R32_FLOAT: u32 = 41;
const DXGI_FORMAT_R32_SINT: u32 = 43;
const DXGI_FORMAT_R32_TYPELESS: u32 = 39;
const D3D11_BIND_SHADER_RESOURCE: u32 = 0x8;
const D3D11_BIND_UNORDERED_ACCESS: u32 = 0x80;
const D3D11_RESOURCE_MISC_BUFFER_RAW: u32 = 0x20;
const D3D11_RESOURCE_MISC_BUFFER_STRUCTURED: u32 = 0x40;
/// Compute bounds, named and enforced whole: a thread group of
/// at most 256 threads, at most 16384 threads in one Dispatch,
/// and at most this many executed instructions across the whole
/// Dispatch before its UAV writes roll back atomically.  These
/// are Flow's stability bounds, far below Direct3D's maxima,
/// and a Dispatch past them is refused before a byte changes.
const DX_CS_MAX_GROUP_THREADS: u32 = 256;
const DX_CS_MAX_THREADS: u32 = 16384;
const DX_CS_MAX_STEPS: u32 = 4_000_000;
const DXGI_FORMAT_R16_UINT: u32 = 57;
/// One buffer's whole promise: at most this many bytes, held in
/// the kernel (a VirtIO 2D resource is a picture, not a buffer,
/// and pretending otherwise would be the fake this file avoids).
/// Two mebibytes since the geometry/texture-UAV round, measured
/// against the one-mebibyte bound it replaced.
const DX_BUFFER_BYTES: usize = 2 * 1024 * 1024;
const DXGI_FORMAT_R32G32B32A32_FLOAT: u32 = 2;
const DXGI_FORMAT_R32G32B32_FLOAT: u32 = 6;
const DXGI_FORMAT_R32G32_FLOAT: u32 = 16;
const DXGI_FORMAT_R8G8B8A8_UNORM: u32 = 28;
/// Vertices one Draw/DrawIndexed may fetch, and the most a
/// geometry stage may emit in one draw; every one is proved
/// whole before a single pixel changes.
const DX_DRAW_VERTICES: usize = 16384;

/// One GUID in memory order: the first three fields little-endian,
/// the last eight bytes as written, exactly as a program passes it.
const fn dx_guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5],
        d4[6], d4[7],
    ]
}

const IID_IUNKNOWN: [u8; 16] = dx_guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_DEVICE: [u8; 16] = dx_guid(
    0xdb6f_6ddb,
    0xac77,
    0x4e88,
    [0x82, 0x53, 0x81, 0x9d, 0xf9, 0xbb, 0xf1, 0x40],
);
const IID_DEVICE_CHILD: [u8; 16] = dx_guid(
    0x1841_e5c8,
    0x16b0,
    0x489b,
    [0xbc, 0xc8, 0x44, 0xcf, 0xb0, 0xd5, 0xde, 0xae],
);
const IID_CONTEXT: [u8; 16] = dx_guid(
    0xc0bf_a96c,
    0xe089,
    0x44fb,
    [0x8e, 0xaf, 0x26, 0xf8, 0x79, 0x61, 0x90, 0xda],
);
const IID_RESOURCE: [u8; 16] = dx_guid(
    0xdc8e_63f3,
    0xd12b,
    0x4952,
    [0xb4, 0x7b, 0x5e, 0x45, 0x02, 0x6a, 0x86, 0x2d],
);
const IID_TEXTURE2D: [u8; 16] = dx_guid(
    0x6f15_aaf2,
    0xd208,
    0x4e89,
    [0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c],
);
const IID_DXGI_OBJECT: [u8; 16] = dx_guid(
    0xaec2_2fb8,
    0x76f3,
    0x4639,
    [0x9b, 0xe0, 0x28, 0xeb, 0x43, 0xa6, 0x7a, 0x2e],
);
const IID_DXGI_SUBOBJECT: [u8; 16] = dx_guid(
    0x3d3e_0379,
    0xf9de,
    0x4d58,
    [0xbb, 0x6c, 0x18, 0xd6, 0x29, 0x92, 0xf1, 0xa6],
);
const IID_VIEW: [u8; 16] = dx_guid(
    0x839d_1216,
    0xbb2e,
    0x412b,
    [0xb7, 0xf4, 0xa9, 0xdb, 0xeb, 0xe0, 0x8e, 0xd1],
);
const IID_RENDER_TARGET_VIEW: [u8; 16] = dx_guid(
    0xdfd7_44e3,
    0x0d8d,
    0x4865,
    [0x87, 0x6b, 0xd7, 0xb4, 0x90, 0x2c, 0x6a, 0x1d],
);
const IID_BUFFER: [u8; 16] = dx_guid(
    0x4857_0b85,
    0xd1ee,
    0x4fcd,
    [0xa2, 0x50, 0xeb, 0x35, 0x07, 0x22, 0xb0, 0x37],
);
const IID_SWAP_CHAIN: [u8; 16] = dx_guid(
    0x310d_36a0,
    0xd2e7,
    0x4c0a,
    [0xaa, 0x04, 0x6a, 0x9d, 0x23, 0xb8, 0x88, 0x6a],
);
const IID_UNORDERED_ACCESS_VIEW: [u8; 16] = dx_guid(
    0x28ac_f509,
    0x7f5c,
    0x48f6,
    [0x86, 0x11, 0xf3, 0x16, 0x01, 0x0a, 0x63, 0x80],
);

// Slots: one device, its immediate context, one swap chain, the
// four textures the GPU pool can back (the back buffer one of
// them), four render-target views over those textures, and four
// buffers whose bytes the kernel holds (eight since phase 50:
 // a vertex buffer plus cb0/cb1 in both stages already needs
 // five, and real programs keep several more alive).
const DX_DEVICE: usize = 0;
const DX_CONTEXT: usize = 1;
const DX_SWAP: usize = 2;
const DX_TEXTURES: usize = 3;
const DX_VIEWS: usize = 15;
const DX_BUFFERS: usize = 23;
const DX_LAYOUTS: usize = 39;
const DX_VERTEX_SHADERS: usize = 47;
const DX_PIXEL_SHADERS: usize = 51;
const DX_RASTERIZERS: usize = 55;
const DX_BLENDS: usize = 63;
const DX_DEPTHS: usize = 71;
const DX_DSVS: usize = 75;
const DX_DEPTH_STATES: usize = 79;
const DX_SRVS: usize = 83;
const DX_SAMPLERS: usize = 91;
// The graphics-interface layer (win_graphics.rs): one DXGI
// factory/adapter/output, one Direct2D factory and HWND target,
// eight solid brushes, one DirectWrite factory, two text formats,
// two text layouts and the two class factories CoCreateInstance
// can really make, then the font/bitmap/surface/WIC/OLE objects
// below.  The four object pages hold 256 headers; the rest stay
// spare rather than promised.
const DXGI_FACTORY: usize = 99;
const DXGI_ADAPTER: usize = 100;
const DXGI_OUTPUT: usize = 101;
const D2D_FACTORY: usize = 102;
const D2D_TARGET: usize = 103;
const D2D_BRUSHES: usize = 104;
const DWRITE_FACTORY: usize = 112;
const DWRITE_FORMATS: usize = 113;
const DWRITE_LAYOUTS: usize = 115;
const CLASS_FACTORIES: usize = 117;
// The font/bitmap/surface/WIC/OLE layer: one font collection,
// two families, one matching-font list, four fonts and four
// faces, four localized-string views, four Direct2D bitmaps and
// two bitmap brushes, one DXGI surface with its Direct2D target
// and one compatible (bitmap) target, the WIC factory with two
// each of decoder/frame/converter/scaler/bitmap/lock/stream,
// and OLE's clipboard data object, its format enumerator and
// four streams.  Bounded and named, like everything above.
const DW_COLLECTION: usize = 119;
const DW_FAMILIES: usize = 120;
const DW_FONT_LIST: usize = 122;
const DW_FONTS: usize = 123;
const DW_FACES: usize = 127;
const DW_LOCALIZED: usize = 131;
const D2D_BITMAPS: usize = 135;
const D2D_BITMAP_BRUSHES: usize = 139;
const DXGI_SURFACE: usize = 141;
const D2D_SURFACE_TARGET: usize = 142;
const D2D_BITMAP_TARGET: usize = 143;
const WIC_FACTORY: usize = 144;
const WIC_DECODERS: usize = 145;
const WIC_FRAMES: usize = 147;
const WIC_CONVERTERS: usize = 149;
const WIC_SCALERS: usize = 151;
const WIC_BITMAPS: usize = 153;
const WIC_LOCKS: usize = 155;
const WIC_STREAMS: usize = 157;
const OLE_DATA: usize = 159;
const OLE_ENUM_FORMATS: usize = 160;
const OLE_STREAMS: usize = 161;
const CLASS_FACTORY_WIC: usize = 165;
// Direct2D geometry/gradient/layer objects: four geometries, two
// gradient-stop collections, two gradient brushes, two layers, two
// geometry sinks and two stroke styles.
const D2D_GEOMETRIES: usize = 166;
const D2D_GRADIENT_STOPS: usize = 170;
const D2D_GRADIENT_BRUSHES: usize = 172;
const D2D_LAYERS: usize = 174;
const D2D_GEOMETRY_SINKS: usize = 176;
const D2D_STROKE_STYLES: usize = 178;
// OLE storage tree objects and element enumerators (win_ole.rs):
// eight IStorage objects (the root and open substorages) and four
// IEnumSTATSTG objects, then two Flow-created drag data objects
// and their format enumerators (win_drag.rs).  The four object
// pages hold 256 headers; slots past 142 stay spare.
const OLE_STORAGES: usize = 180;
const OLE_ENUM_STATS: usize = 188;
const OLE_DRAG_DATA: usize = 192;
const OLE_DRAG_ENUMS: usize = 194;
// The compute stage, appended past the graphics/OLE slots so no
// older slot moves: four compute shaders and eight unordered
// access views over buffers and textures, then four geometry
// shaders.  The object pages hold 256 headers.
const DX_COMPUTE_SHADERS: usize = 196;
const DX_UAVS: usize = 200;
const DX_GEOMETRY_SHADERS: usize = 208;
const DX_SLOTS: usize = 212;
const DX_NONE: usize = DX_SLOTS;

// Vtable page layout, each table its interface's full length:
// ID3D11Device 43, ID3D11DeviceContext 115, IDXGISwapChain 18,
// ID3D11Texture2D 11, ID3D11RenderTargetView 9 and ID3D11Buffer
// 11 entries.
// Packed at sixteen-byte alignment so every table, old and new,
// fits the two read-only vtable pages: the offsets are built
// into each process at load and are not a persistent ABI.
const VT_DEVICE: u64 = 0; // 43 entries
const VT_CONTEXT: u64 = 352; // 115
const VT_SWAP: u64 = 1280; // 18
const VT_TEXTURE: u64 = 1440; // 11
const VT_VIEW: u64 = 1536; // 9
const VT_BUFFER: u64 = 1616; // 11
const VT_LAYOUT: u64 = 1712; // 7
const VT_SHADER: u64 = 1776; // 7
const VT_STATE: u64 = 1840; // 8
const VT_DXGI_FACTORY: u64 = 1904; // IDXGIFactory1, 14
const VT_DXGI_ADAPTER: u64 = 2016; // IDXGIAdapter1, 11
const VT_DXGI_OUTPUT: u64 = 2112; // IDXGIOutput, 19
const VT_D2D_FACTORY: u64 = 2272; // ID2D1Factory, 17
const VT_D2D_TARGET: u64 = 2416; // ID2D1HwndRenderTarget, 60
const VT_D2D_BRUSH: u64 = 2896; // ID2D1SolidColorBrush, 10
const VT_DWRITE_FACTORY: u64 = 2976; // IDWriteFactory, 24
const VT_DWRITE_FORMAT: u64 = 3168; // IDWriteTextFormat, 28
const VT_DWRITE_LAYOUT: u64 = 3392; // IDWriteTextLayout, 68
const VT_CLASS_FACTORY: u64 = 3936; // IClassFactory, 5
const VT_DW_COLLECTION: u64 = 3984; // IDWriteFontCollection, 7
const VT_DW_FAMILY: u64 = 4048; // IDWriteFontFamily, 9
const VT_DW_FONT_LIST: u64 = 4128; // IDWriteFontList, 6
const VT_DW_FONT: u64 = 4176; // IDWriteFont, 14
const VT_DW_FACE: u64 = 4288; // IDWriteFontFace, 18
const VT_DW_LOCALIZED: u64 = 4432; // IDWriteLocalizedStrings, 9
const VT_D2D_BITMAP: u64 = 4512; // ID2D1Bitmap, 11
const VT_D2D_BITMAP_BRUSH: u64 = 4608; // ID2D1BitmapBrush, 16
const VT_D2D_SURFACE_TARGET: u64 = 4736; // ID2D1RenderTarget, 57
const VT_D2D_BITMAP_TARGET: u64 = 5200; // ID2D1BitmapRenderTarget, 58
const VT_DXGI_SURFACE: u64 = 5664; // IDXGISurface, 11
const VT_WIC_FACTORY: u64 = 5760; // IWICImagingFactory, 28
const VT_WIC_DECODER: u64 = 5984; // IWICBitmapDecoder, 14
const VT_WIC_FRAME: u64 = 6096; // IWICBitmapFrameDecode, 11
const VT_WIC_CONVERTER: u64 = 6192; // IWICFormatConverter, 10
const VT_WIC_SCALER: u64 = 6272; // IWICBitmapScaler, 9
const VT_WIC_BITMAP: u64 = 6352; // IWICBitmap, 11
const VT_WIC_LOCK: u64 = 6448; // IWICBitmapLock, 7
const VT_WIC_STREAM: u64 = 6512; // IWICStream, 18
const VT_OLE_DATA: u64 = 6656; // IDataObject, 12
const VT_OLE_ENUM_FORMATS: u64 = 6752; // IEnumFORMATETC, 7
const VT_OLE_STREAM: u64 = 6816; // IStream, 14; ends 6928
// Geometry kinds share one 21-entry table (the longest, path);
// indexes 17-20 dispatch by the object's real kind and refuse a
// getter its interface does not have.  Linear/radial gradient
// brushes keep their own tables (their layouts diverge at 10).
const VT_D2D_GEOMETRY: u64 = 6928; // 21 entries
const VT_D2D_GEOMETRY_SINK: u64 = 7104; // ID2D1GeometrySink, 15
const VT_D2D_GRADIENT_STOPS: u64 = 7232; // 8 entries
const VT_D2D_LINEAR_BRUSH: u64 = 7296; // 13 entries
const VT_D2D_RADIAL_BRUSH: u64 = 7408; // 17 entries
const VT_D2D_LAYER: u64 = 7552; // ID2D1Layer, 5
const VT_D2D_STROKE_STYLE: u64 = 7600; // ID2D1StrokeStyle, 13; ends 7704
const VT_OLE_STORAGE: u64 = 7704; // IStorage, 18
const VT_OLE_ENUM_STAT: u64 = 7856; // IEnumSTATSTG, 7; ends 7912

// COM_METHODS indexes (pe.rs), named once.
const M_QI: usize = 0;
const M_ADDREF: usize = 1;
const M_RELEASE: usize = 2;
const M_NOTIMPL: usize = 3;
const M_CREATE_TEXTURE: usize = 4;
const M_FEATURE: usize = 5;
const M_CREATION: usize = 6;
const M_REMOVED: usize = 7;
const M_IMMEDIATE: usize = 8;
const M_CHILD_DEVICE: usize = 9;
const M_UPDATE: usize = 10;
const M_FLUSH: usize = 11;
const M_CONTEXT_TYPE: usize = 12;
const M_CONTEXT_FLAGS: usize = 13;
const M_RESOURCE_TYPE: usize = 14;
const M_SET_EVICTION: usize = 15;
const M_GET_EVICTION: usize = 16;
const M_TEXTURE_DESC: usize = 17;
const M_SWAP_DEVICE: usize = 18;
const M_PRESENT: usize = 19;
const M_GET_BUFFER: usize = 20;
const M_FULLSCREEN: usize = 21;
const M_SWAP_DESC: usize = 22;
const M_LAST_PRESENT: usize = 23;
const M_CREATE_RTV: usize = 24;
const M_VIEW_RESOURCE: usize = 25;
const M_VIEW_DESC: usize = 26;
const M_OM_SET: usize = 27;
const M_OM_GET: usize = 28;
const M_RS_SET: usize = 29;
const M_RS_GET: usize = 30;
const M_COPY_REGION: usize = 31;
const M_COPY_RESOURCE: usize = 32;
const M_CLEAR_RTV: usize = 33;
const M_CLEAR_STATE: usize = 34;
const M_MAP: usize = 35;
const M_UNMAP: usize = 36;
const M_CREATE_BUFFER: usize = 37;
const M_BUFFER_DESC: usize = 38;
const M_IA_SET_VB: usize = 39;
const M_IA_GET_VB: usize = 40;
const M_IA_SET_IB: usize = 41;
const M_IA_GET_IB: usize = 42;
const M_IA_SET_TOPOLOGY: usize = 43;
const M_IA_GET_TOPOLOGY: usize = 44;
const M_IA_SET_LAYOUT: usize = 45;
const M_IA_GET_LAYOUT: usize = 46;
const M_CREATE_LAYOUT: usize = 47;
const M_CREATE_VS: usize = 48;
const M_CREATE_PS: usize = 49;
const M_VS_SET_CB: usize = 50;
const M_PS_SET: usize = 51;
const M_VS_SET: usize = 52;
const M_DRAW_INDEXED: usize = 53;
const M_DRAW: usize = 54;
const M_VS_GET_CB: usize = 55;
const M_PS_GET: usize = 56;
const M_VS_GET: usize = 57;
const M_CREATE_BLEND: usize = 58;
const M_CREATE_RASTER: usize = 59;
const M_OM_SET_BLEND: usize = 60;
const M_RS_SET_STATE: usize = 61;
const M_RS_SET_SCISSOR: usize = 62;
const M_OM_GET_BLEND: usize = 63;
const M_RS_GET_STATE: usize = 64;
const M_RS_GET_SCISSOR: usize = 65;
const M_STATE_DESC: usize = 66;
const M_CREATE_DSV: usize = 67;
const M_CREATE_DEPTH_STATE: usize = 68;
const M_CLEAR_DSV: usize = 69;
const M_OM_SET_DEPTH: usize = 70;
const M_OM_GET_DEPTH: usize = 71;
const DXGI_FORMAT_D32_FLOAT: u32 = 40;
const DXGI_FORMAT_D24_UNORM_S8_UINT: u32 = 45;
const D3D11_BIND_DEPTH_STENCIL: u32 = 0x40;
const M_CREATE_SRV: usize = 72;
const M_CREATE_SAMPLER: usize = 73;
const M_PS_SET_SRV: usize = 74;
const M_PS_SET_SAMPLER: usize = 75;
const M_PS_GET_SRV: usize = 76;
const M_PS_GET_SAMPLER: usize = 77;
const M_DRAW_INDEXED_INSTANCED: usize = 78;
const M_DRAW_INSTANCED: usize = 79;
const M_PS_SET_CB: usize = 80;
const M_PS_GET_CB: usize = 81;

// The graphics-interface methods, appended to COM_METHODS.
const M_DXGI_ENUM_ADAPTERS: usize = 82;
const M_DXGI_ENUM_ADAPTERS1: usize = 83;
const M_DXGI_IS_CURRENT: usize = 84;
const M_DXGI_MAKE_ASSOC: usize = 85;
const M_DXGI_GET_ASSOC: usize = 86;
const M_DXGI_ENUM_OUTPUTS: usize = 87;
const M_DXGI_ADAPTER_DESC: usize = 88;
const M_DXGI_ADAPTER_DESC1: usize = 89;
const M_DXGI_CHECK_SUPPORT: usize = 90;
const M_DXGI_OUTPUT_DESC: usize = 91;
const M_DXGI_MODE_LIST: usize = 92;
const M_DXGI_CLOSEST_MODE: usize = 93;
const M_DXGI_WAIT_VBLANK: usize = 94;
const M_DXGI_FRAME_STATS: usize = 95;
const M_DXGI_GET_PARENT: usize = 96;
const M_DXGI_SET_PRIVATE: usize = 97;
const M_DXGI_GET_PRIVATE: usize = 98;
const M_DXGI_SET_PRIVATE_IFACE: usize = 99;
const M_D2D_RELOAD_METRICS: usize = 100;
const M_D2D_DESKTOP_DPI: usize = 101;
const M_D2D_CREATE_HWND_TARGET: usize = 102;
const M_D2D_GET_FACTORY: usize = 103;
const M_D2D_CREATE_BRUSH: usize = 104;
const M_D2D_BRUSH_SET_OPACITY: usize = 105;
const M_D2D_BRUSH_GET_OPACITY: usize = 106;
const M_D2D_BRUSH_SET_TRANSFORM: usize = 107;
const M_D2D_BRUSH_GET_TRANSFORM: usize = 108;
const M_D2D_BRUSH_SET_COLOR: usize = 109;
const M_D2D_BRUSH_GET_COLOR: usize = 110;
const M_D2D_BEGIN_DRAW: usize = 111;
const M_D2D_END_DRAW: usize = 112;
const M_D2D_CLEAR: usize = 113;
const M_D2D_DRAW_LINE: usize = 114;
const M_D2D_DRAW_RECT: usize = 115;
const M_D2D_FILL_RECT: usize = 116;
const M_D2D_DRAW_ROUNDED: usize = 117;
const M_D2D_FILL_ROUNDED: usize = 118;
const M_D2D_DRAW_ELLIPSE: usize = 119;
const M_D2D_FILL_ELLIPSE: usize = 120;
const M_D2D_DRAW_TEXT: usize = 121;
const M_D2D_DRAW_LAYOUT: usize = 122;
const M_D2D_SET_TRANSFORM: usize = 123;
const M_D2D_GET_TRANSFORM: usize = 124;
const M_D2D_SET_AA: usize = 125;
const M_D2D_GET_AA: usize = 126;
const M_D2D_SET_TEXT_AA: usize = 127;
const M_D2D_GET_TEXT_AA: usize = 128;
const M_D2D_SET_TAGS: usize = 129;
const M_D2D_GET_TAGS: usize = 130;
const M_D2D_FLUSH: usize = 131;
const M_D2D_PUSH_CLIP: usize = 132;
const M_D2D_POP_CLIP: usize = 133;
const M_D2D_PIXEL_FORMAT: usize = 134;
const M_D2D_SET_DPI: usize = 135;
const M_D2D_GET_DPI: usize = 136;
const M_D2D_GET_SIZE: usize = 137;
const M_D2D_GET_PIXEL_SIZE: usize = 138;
const M_D2D_MAX_BITMAP: usize = 139;
const M_D2D_IS_SUPPORTED: usize = 140;
const M_D2D_CHECK_WINDOW: usize = 141;
const M_D2D_RESIZE: usize = 142;
const M_D2D_GET_HWND: usize = 143;
const M_D2D_SET_TEXT_PARAMS: usize = 144;
const M_D2D_GET_TEXT_PARAMS: usize = 145;
const M_DW_CREATE_FORMAT: usize = 146;
const M_DW_CREATE_LAYOUT: usize = 147;
const M_DW_SET_ALIGN: usize = 148;
const M_DW_SET_PARA_ALIGN: usize = 149;
const M_DW_SET_WRAP: usize = 150;
const M_DW_SET_READING: usize = 151;
const M_DW_SET_FLOW: usize = 152;
const M_DW_SET_TAB: usize = 153;
const M_DW_SET_TRIMMING: usize = 154;
const M_DW_SET_LINE_SPACING: usize = 155;
const M_DW_GET_ALIGN: usize = 156;
const M_DW_GET_PARA_ALIGN: usize = 157;
const M_DW_GET_WRAP: usize = 158;
const M_DW_GET_READING: usize = 159;
const M_DW_GET_FLOW: usize = 160;
const M_DW_GET_TAB: usize = 161;
const M_DW_GET_TRIMMING: usize = 162;
const M_DW_GET_LINE_SPACING: usize = 163;
const M_DW_GET_COLLECTION: usize = 164;
const M_DW_FAMILY_LEN: usize = 165;
const M_DW_FAMILY_NAME: usize = 166;
const M_DW_WEIGHT: usize = 167;
const M_DW_STYLE: usize = 168;
const M_DW_STRETCH: usize = 169;
const M_DW_SIZE: usize = 170;
const M_DW_LOCALE_LEN: usize = 171;
const M_DW_LOCALE_NAME: usize = 172;
const M_DW_SET_MAX_W: usize = 173;
const M_DW_SET_MAX_H: usize = 174;
const M_DW_GET_MAX_W: usize = 175;
const M_DW_GET_MAX_H: usize = 176;
const M_DW_METRICS: usize = 177;
const M_DW_MIN_WIDTH: usize = 178;
const M_DW_HIT_POINT: usize = 179;
const M_DW_HIT_POS: usize = 180;
const M_DW_LINE_METRICS: usize = 181;
const M_DW_LAYOUT_SET_SIZE: usize = 182;
const M_DW_LAYOUT_SET_UNDERLINE: usize = 183;
const M_DW_LAYOUT_SET_STRIKE: usize = 184;
const M_DW_LAYOUT_SET_WEIGHT: usize = 185;
const M_DW_LAYOUT_SET_STYLE: usize = 186;
const M_DW_LAYOUT_SET_STRETCH: usize = 187;
const M_DW_LAYOUT_SET_FAMILY: usize = 188;
const M_DW_LAYOUT_SET_LOCALE: usize = 189;
const M_DW_LAYOUT_GET_SIZE: usize = 190;
const M_DW_LAYOUT_GET_UNDERLINE: usize = 191;
const M_DW_LAYOUT_GET_STRIKE: usize = 192;
const M_DW_LAYOUT_GET_WEIGHT: usize = 193;
const M_DW_LAYOUT_GET_STYLE: usize = 194;
const M_DW_LAYOUT_GET_STRETCH: usize = 195;
const M_DW_LAYOUT_FAMILY_LEN: usize = 196;
const M_DW_LAYOUT_FAMILY_NAME: usize = 197;
const M_DW_LAYOUT_LOCALE_LEN: usize = 198;
const M_DW_LAYOUT_LOCALE_NAME: usize = 199;
const M_DW_OVERHANG: usize = 200;
const M_DW_SET_EFFECT: usize = 201;
const M_DW_SET_TYPOGRAPHY: usize = 202;
const M_DW_SET_INLINE: usize = 203;
const M_DW_SET_COLLECTION: usize = 204;
const M_CLASS_CREATE: usize = 205;
const M_CLASS_LOCK: usize = 206;
const M_DW_SYSTEM_COLLECTION: usize = 207;
const M_DW_FAMILY_COUNT: usize = 208;
const M_DW_GET_FAMILY: usize = 209;
const M_DW_FIND_FAMILY: usize = 210;
const M_DW_FONT_FROM_FACE: usize = 211;
const M_DW_LIST_COLLECTION: usize = 212;
const M_DW_FONT_COUNT: usize = 213;
const M_DW_GET_FONT: usize = 214;
const M_DW_FAMILY_NAMES: usize = 215;
const M_DW_FIRST_MATCHING: usize = 216;
const M_DW_MATCHING_FONTS: usize = 217;
const M_DW_FONT_FAMILY: usize = 218;
const M_DW_FONT_WEIGHT: usize = 219;
const M_DW_FONT_STRETCH: usize = 220;
const M_DW_FONT_STYLE: usize = 221;
const M_DW_IS_SYMBOL: usize = 222;
const M_DW_FACE_NAMES: usize = 223;
const M_DW_INFO_STRINGS: usize = 224;
const M_DW_SIMULATIONS: usize = 225;
const M_DW_FONT_METRICS: usize = 226;
const M_DW_HAS_CHARACTER: usize = 227;
const M_DW_CREATE_FACE: usize = 228;
const M_DW_FACE_TYPE: usize = 229;
const M_DW_FACE_FILES: usize = 230;
const M_DW_FACE_INDEX: usize = 231;
const M_DW_GLYPH_COUNT: usize = 232;
const M_DW_DESIGN_GLYPH_METRICS: usize = 233;
const M_DW_GLYPH_INDICES: usize = 234;
const M_DW_FONT_TABLE: usize = 235;
const M_DW_RELEASE_TABLE: usize = 236;
const M_DW_GLYPH_OUTLINE: usize = 237;
const M_DW_RENDERING_MODE: usize = 238;
const M_DW_GDI_METRICS: usize = 239;
const M_DW_GDI_GLYPH_METRICS: usize = 240;
const M_DW_LOC_COUNT: usize = 241;
const M_DW_LOC_FIND: usize = 242;
const M_DW_LOC_NAME_LEN: usize = 243;
const M_DW_LOC_NAME: usize = 244;
const M_DW_LOC_STRING_LEN: usize = 245;
const M_DW_LOC_STRING: usize = 246;
const M_D2D_CREATE_BITMAP: usize = 247;
const M_D2D_CREATE_BITMAP_WIC: usize = 248;
const M_D2D_CREATE_SHARED_BITMAP: usize = 249;
const M_D2D_CREATE_BITMAP_BRUSH: usize = 250;
const M_D2D_DRAW_BITMAP: usize = 251;
const M_D2D_DRAW_GLYPH_RUN: usize = 252;
const M_D2D_CREATE_COMPATIBLE: usize = 253;
const M_D2D_BITMAP_SIZE: usize = 254;
const M_D2D_BITMAP_PIXEL_SIZE: usize = 255;
const M_D2D_COPY_FROM_BITMAP: usize = 256;
const M_D2D_COPY_FROM_TARGET: usize = 257;
const M_D2D_COPY_FROM_MEMORY: usize = 258;
const M_D2D_BB_SET_EXT_X: usize = 259;
const M_D2D_BB_SET_EXT_Y: usize = 260;
const M_D2D_BB_SET_INTERP: usize = 261;
const M_D2D_BB_SET_BITMAP: usize = 262;
const M_D2D_BB_GET_EXT_X: usize = 263;
const M_D2D_BB_GET_EXT_Y: usize = 264;
const M_D2D_BB_GET_INTERP: usize = 265;
const M_D2D_GET_BITMAP: usize = 266;
const M_D2D_CREATE_SURFACE_TARGET: usize = 267;
const M_D2D_CREATE_WIC_TARGET: usize = 268;
const M_DXGI_SURFACE_DESC: usize = 269;
const M_DXGI_SURFACE_MAP: usize = 270;
const M_DXGI_SURFACE_UNMAP: usize = 271;
const M_DXGI_SURFACE_DEVICE: usize = 272;
const M_WIC_DECODER_FILE: usize = 273;
const M_WIC_DECODER_STREAM: usize = 274;
const M_WIC_CREATE_CONVERTER: usize = 275;
const M_WIC_CREATE_SCALER: usize = 276;
const M_WIC_CREATE_STREAM: usize = 277;
const M_WIC_CREATE_BITMAP: usize = 278;
const M_WIC_BITMAP_FROM_SOURCE: usize = 279;
const M_WIC_BITMAP_FROM_RECT: usize = 280;
const M_WIC_BITMAP_FROM_MEMORY: usize = 281;
const M_WIC_QUERY_CAPABILITY: usize = 282;
const M_WIC_DECODER_INIT: usize = 283;
const M_WIC_CONTAINER_FORMAT: usize = 284;
const M_WIC_FRAME_COUNT: usize = 285;
const M_WIC_GET_FRAME: usize = 286;
const M_WIC_SOURCE_SIZE: usize = 287;
const M_WIC_SOURCE_FORMAT: usize = 288;
const M_WIC_SOURCE_RESOLUTION: usize = 289;
const M_WIC_COPY_PALETTE: usize = 290;
const M_WIC_COPY_PIXELS: usize = 291;
const M_WIC_CONVERTER_INIT: usize = 292;
const M_WIC_CAN_CONVERT: usize = 293;
const M_WIC_SCALER_INIT: usize = 294;
const M_WIC_BITMAP_LOCK: usize = 295;
const M_WIC_SET_PALETTE: usize = 296;
const M_WIC_SET_RESOLUTION: usize = 297;
const M_WIC_LOCK_STRIDE: usize = 298;
const M_WIC_LOCK_DATA: usize = 299;
const M_OLE_STREAM_READ: usize = 300;
const M_OLE_STREAM_WRITE: usize = 301;
const M_OLE_STREAM_SEEK: usize = 302;
const M_OLE_STREAM_SET_SIZE: usize = 303;
const M_OLE_STREAM_COPY_TO: usize = 304;
const M_OLE_STREAM_COMMIT: usize = 305;
const M_OLE_STREAM_REVERT: usize = 306;
const M_OLE_STREAM_LOCK_REGION: usize = 307;
const M_OLE_STREAM_UNLOCK_REGION: usize = 308;
const M_OLE_STREAM_STAT: usize = 309;
const M_OLE_STREAM_CLONE: usize = 310;
const M_WIC_STREAM_FROM_STREAM: usize = 311;
const M_WIC_STREAM_FROM_FILE: usize = 312;
const M_WIC_STREAM_FROM_MEMORY: usize = 313;
const M_WIC_STREAM_FROM_REGION: usize = 314;
const M_OLE_GET_DATA: usize = 315;
const M_OLE_GET_DATA_HERE: usize = 316;
const M_OLE_QUERY_DATA: usize = 317;
const M_OLE_CANONICAL: usize = 318;
const M_OLE_SET_DATA: usize = 319;
const M_OLE_ENUM_FORMATS: usize = 320;
const M_OLE_DADVISE: usize = 321;
const M_OLE_DUNADVISE: usize = 322;
const M_OLE_ENUM_DADVISE: usize = 323;
const M_OLE_ENUM_NEXT: usize = 324;
const M_OLE_ENUM_SKIP: usize = 325;
const M_OLE_ENUM_RESET: usize = 326;
const M_OLE_ENUM_CLONE: usize = 327;
// Direct2D geometry/gradients/layers, appended in pe.rs order.
const M_D2D_CREATE_RECT_GEOMETRY: usize = 328;
const M_D2D_CREATE_ROUNDED_GEOMETRY: usize = 329;
const M_D2D_CREATE_ELLIPSE_GEOMETRY: usize = 330;
const M_D2D_CREATE_GEOMETRY_GROUP: usize = 331;
const M_D2D_CREATE_TRANSFORMED_GEOMETRY: usize = 332;
const M_D2D_CREATE_PATH_GEOMETRY: usize = 333;
const M_D2D_CREATE_STROKE_STYLE: usize = 334;
const M_D2D_CREATE_GRADIENT_STOPS: usize = 335;
const M_D2D_CREATE_LINEAR_BRUSH: usize = 336;
const M_D2D_CREATE_RADIAL_BRUSH: usize = 337;
const M_D2D_CREATE_LAYER: usize = 338;
const M_D2D_DRAW_GEOMETRY: usize = 339;
const M_D2D_FILL_GEOMETRY: usize = 340;
const M_D2D_FILL_OPACITY_MASK: usize = 341;
const M_D2D_PUSH_LAYER: usize = 342;
const M_D2D_POP_LAYER: usize = 343;
const M_D2D_GRADIENT_STOP_COUNT: usize = 344;
const M_D2D_GRADIENT_STOPS_GET: usize = 345;
const M_D2D_GRADIENT_GAMMA: usize = 346;
const M_D2D_GRADIENT_EXTEND: usize = 347;
const M_D2D_GRADIENT_SET_A: usize = 348;
const M_D2D_GRADIENT_SET_B: usize = 349;
const M_D2D_GRADIENT_GET_A: usize = 350;
const M_D2D_GRADIENT_GET_B: usize = 351;
const M_D2D_GRADIENT_COLLECTION: usize = 352;
const M_D2D_RADIAL_SET_RADIUS_X: usize = 353;
const M_D2D_RADIAL_SET_RADIUS_Y: usize = 354;
const M_D2D_RADIAL_GET_RADIUS_X: usize = 355;
const M_D2D_RADIAL_GET_RADIUS_Y: usize = 356;
const M_D2D_LAYER_SIZE: usize = 357;
const M_D2D_STROKE_START_CAP: usize = 358;
const M_D2D_STROKE_END_CAP: usize = 359;
const M_D2D_STROKE_DASH_CAP: usize = 360;
const M_D2D_STROKE_MITER_LIMIT: usize = 361;
const M_D2D_STROKE_LINE_JOIN: usize = 362;
const M_D2D_STROKE_DASH_OFFSET: usize = 363;
const M_D2D_STROKE_DASH_STYLE: usize = 364;
const M_D2D_STROKE_DASHES_COUNT: usize = 365;
const M_D2D_STROKE_DASHES: usize = 366;
const M_D2D_GEOMETRY_BOUNDS: usize = 367;
const M_D2D_GEOMETRY_WIDENED_BOUNDS: usize = 368;
const M_D2D_GEOMETRY_STROKE_CONTAINS: usize = 369;
const M_D2D_GEOMETRY_FILL_CONTAINS: usize = 370;
const M_D2D_GEOMETRY_COMPARE: usize = 371;
const M_D2D_GEOMETRY_SIMPLIFY: usize = 372;
const M_D2D_GEOMETRY_TESSELLATE: usize = 373;
const M_D2D_GEOMETRY_COMBINE: usize = 374;
const M_D2D_GEOMETRY_OUTLINE: usize = 375;
const M_D2D_GEOMETRY_AREA: usize = 376;
const M_D2D_GEOMETRY_LENGTH: usize = 377;
const M_D2D_GEOMETRY_POINT_AT_LENGTH: usize = 378;
const M_D2D_GEOMETRY_WIDEN: usize = 379;
const M_D2D_GEOMETRY_SPECIFIC_17: usize = 380;
const M_D2D_GEOMETRY_SPECIFIC_18: usize = 381;
const M_D2D_GEOMETRY_SPECIFIC_19: usize = 382;
const M_D2D_GEOMETRY_SPECIFIC_20: usize = 383;
const M_D2D_SINK_SET_FILL_MODE: usize = 384;
const M_D2D_SINK_SET_SEGMENT_FLAGS: usize = 385;
const M_D2D_SINK_BEGIN_FIGURE: usize = 386;
const M_D2D_SINK_ADD_LINES: usize = 387;
const M_D2D_SINK_ADD_BEZIERS: usize = 388;
const M_D2D_SINK_END_FIGURE: usize = 389;
const M_D2D_SINK_CLOSE: usize = 390;
const M_D2D_SINK_ADD_LINE: usize = 391;
const M_D2D_SINK_ADD_BEZIER: usize = 392;
const M_D2D_SINK_ADD_QUADRATIC: usize = 393;
const M_D2D_SINK_ADD_QUADRATICS: usize = 394;
const M_D2D_SINK_ADD_ARC: usize = 395;
// OLE storage, appended in pe.rs order.
const M_OLE_STORAGE_CREATE_STREAM: usize = 396;
const M_OLE_STORAGE_OPEN_STREAM: usize = 397;
const M_OLE_STORAGE_CREATE_STORAGE: usize = 398;
const M_OLE_STORAGE_OPEN_STORAGE: usize = 399;
const M_OLE_STORAGE_COPY_TO: usize = 400;
const M_OLE_STORAGE_MOVE_ELEMENT: usize = 401;
const M_OLE_STORAGE_COMMIT: usize = 402;
const M_OLE_STORAGE_REVERT: usize = 403;
const M_OLE_STORAGE_ENUM: usize = 404;
const M_OLE_STORAGE_DESTROY: usize = 405;
const M_OLE_STORAGE_RENAME: usize = 406;
const M_OLE_STORAGE_SET_TIMES: usize = 407;
const M_OLE_STORAGE_SET_CLASS: usize = 408;
const M_OLE_STORAGE_SET_STATE_BITS: usize = 409;
const M_OLE_STORAGE_STAT: usize = 410;
const M_OLE_ENUM_STAT_NEXT: usize = 411;
const M_OLE_ENUM_STAT_SKIP: usize = 412;
const M_OLE_ENUM_STAT_RESET: usize = 413;
const M_OLE_ENUM_STAT_CLONE: usize = 414;
const M_DXGI_CREATE_SWAP: usize = 415;
const M_SWAP_RESIZE: usize = 416;
const M_SWAP_SET_FULLSCREEN: usize = 417;
const M_DW_CLUSTER_METRICS: usize = 418;
const M_DW_HIT_RANGE: usize = 419;
const M_GENERATE_MIPS: usize = 420;
const M_CREATE_CS: usize = 421;
const M_CREATE_UAV: usize = 422;
const M_CS_SET: usize = 423;
const M_CS_SET_UAV: usize = 424;
const M_CS_SET_CB: usize = 425;
const M_CS_SET_SRV: usize = 426;
const M_DISPATCH: usize = 427;
const M_CLEAR_UAV_UINT: usize = 428;
const M_CLEAR_UAV_FLOAT: usize = 429;
const M_CS_GET: usize = 430;
const M_CS_GET_UAV: usize = 431;
const M_CS_GET_CB: usize = 432;
const M_CS_GET_SRV: usize = 433;
const M_CS_SET_SAMPLER: usize = 434;
const M_CS_GET_SAMPLER: usize = 435;
// The geometry stage and output-merger UAV binding, appended.
const M_CREATE_GS: usize = 436;
const M_GS_SET: usize = 437;
const M_GS_GET: usize = 438;
const M_GS_SET_CB: usize = 439;
const M_GS_GET_CB: usize = 440;
const M_GS_SET_SRV: usize = 441;
const M_GS_GET_SRV: usize = 442;
const M_GS_SET_SAMPLER: usize = 443;
const M_GS_GET_SAMPLER: usize = 444;
const M_OM_SET_UAV: usize = 445;
const M_OM_GET_UAV: usize = 446;

/// Fill the process's read-only vtable page (its physical frame,
/// before mapping).  Every entry starts as the E_NOTIMPL stub and
/// the implemented methods are placed at their published indexes, so
/// an unsupported call is a named refusal, never a jump to zero.
pub fn build_com_vtables(frame: u64) {
    let put = |table: u64, index: u64, method: usize| unsafe {
        *((frame + table + index * 8) as *mut u64) = pe::com_method_address(method)
    };
    let table = |at: u64, entries: u64, implemented: &[(u64, usize)]| {
        for index in 0..entries {
            put(at, index, M_NOTIMPL);
        }
        put(at, 0, M_QI);
        put(at, 1, M_ADDREF);
        put(at, 2, M_RELEASE);
        for &(index, method) in implemented {
            put(at, index, method);
        }
    };
    // ID3D11Device: CreateBuffer 3, CreateTexture2D 5,
    // CreateRenderTargetView 9, GetFeatureLevel 37,
    // GetCreationFlags 38, GetDeviceRemovedReason 39,
    // GetImmediateContext 40.  Hull/domain shaders, geometry
    // with stream output, other views, state and queries stay
    // E_NOTIMPL.
    table(
        VT_DEVICE,
        43,
        &[
            (3, M_CREATE_BUFFER),
            (5, M_CREATE_TEXTURE),
            (7, M_CREATE_SRV),
            (8, M_CREATE_UAV),
            (9, M_CREATE_RTV),
            (10, M_CREATE_DSV),
            (11, M_CREATE_LAYOUT),
            (12, M_CREATE_VS),
            (13, M_CREATE_GS),
            (15, M_CREATE_PS),
            (18, M_CREATE_CS),
            (20, M_CREATE_BLEND),
            (21, M_CREATE_DEPTH_STATE),
            (22, M_CREATE_RASTER),
            (23, M_CREATE_SAMPLER),
            (37, M_FEATURE),
            (38, M_CREATION),
            (39, M_REMOVED),
            (40, M_IMMEDIATE),
        ],
    );
    // ID3D11DeviceContext: GetDevice 3, Map 14, Unmap 15,
    // IASetInputLayout 17, IASetVertexBuffers 18,
    // IASetIndexBuffer 19, IASetPrimitiveTopology 24,
    // OMSetRenderTargets 33, RSSetViewports 44,
    // CopySubresourceRegion 46, CopyResource 47,
    // UpdateSubresource 48, ClearRenderTargetView 50,
    // IAGetInputLayout 78, IAGetVertexBuffers 79,
    // IAGetIndexBuffer 80, IAGetPrimitiveTopology 83,
    // OMGetRenderTargets 89, RSGetViewports 95, ClearState 110,
    // Flush 111, GetType 112, GetContextFlags 113, plus VS
    // constants 7, PS/VS set 9/11, DrawIndexed/Draw 12/13 and
    // their getters 72/74/76.  Instanced, indirect and dispatch
    // stay E_NOTIMPL.
    table(
        VT_CONTEXT,
        115,
        &[
            (3, M_CHILD_DEVICE),
            (7, M_VS_SET_CB),
            (8, M_PS_SET_SRV),
            (9, M_PS_SET),
            (10, M_PS_SET_SAMPLER),
            (11, M_VS_SET),
            (12, M_DRAW_INDEXED),
            (13, M_DRAW),
            (14, M_MAP),
            (16, M_PS_SET_CB),
            (15, M_UNMAP),
            (17, M_IA_SET_LAYOUT),
            (18, M_IA_SET_VB),
            (19, M_IA_SET_IB),
            (20, M_DRAW_INDEXED_INSTANCED),
            (21, M_DRAW_INSTANCED),
            (22, M_GS_SET_CB),
            (23, M_GS_SET),
            (24, M_IA_SET_TOPOLOGY),
            (31, M_GS_SET_SRV),
            (32, M_GS_SET_SAMPLER),
            (33, M_OM_SET),
            (34, M_OM_SET_UAV),
            (41, M_DISPATCH),
            (51, M_CLEAR_UAV_UINT),
            (52, M_CLEAR_UAV_FLOAT),
            (67, M_CS_SET_SRV),
            (68, M_CS_SET_UAV),
            (69, M_CS_SET),
            (70, M_CS_SET_SAMPLER),
            (71, M_CS_SET_CB),
            (35, M_OM_SET_BLEND),
            (36, M_OM_SET_DEPTH),
            (43, M_RS_SET_STATE),
            (44, M_RS_SET),
            (45, M_RS_SET_SCISSOR),
            (46, M_COPY_REGION),
            (47, M_COPY_RESOURCE),
            (48, M_UPDATE),
            (50, M_CLEAR_RTV),
            (53, M_CLEAR_DSV),
            (54, M_GENERATE_MIPS),
            (72, M_VS_GET_CB),
            (73, M_PS_GET_SRV),
            (74, M_PS_GET),
            (75, M_PS_GET_SAMPLER),
            (76, M_VS_GET),
            (77, M_PS_GET_CB),
            (78, M_IA_GET_LAYOUT),
            (79, M_IA_GET_VB),
            (80, M_IA_GET_IB),
            (81, M_GS_GET_CB),
            (82, M_GS_GET),
            (83, M_IA_GET_TOPOLOGY),
            (87, M_GS_GET_SRV),
            (88, M_GS_GET_SAMPLER),
            (89, M_OM_GET),
            (90, M_OM_GET_UAV),
            (91, M_OM_GET_BLEND),
            (92, M_OM_GET_DEPTH),
            (94, M_RS_GET_STATE),
            (95, M_RS_GET),
            (96, M_RS_GET_SCISSOR),
            (105, M_CS_GET_SRV),
            (106, M_CS_GET_UAV),
            (107, M_CS_GET),
            (108, M_CS_GET_SAMPLER),
            (109, M_CS_GET_CB),
            (110, M_CLEAR_STATE),
            (111, M_FLUSH),
            (112, M_CONTEXT_TYPE),
            (113, M_CONTEXT_FLAGS),
        ],
    );
    // IDXGISwapChain: GetDevice 7, Present 8, GetBuffer 9,
    // SetFullscreenState 10 (refused by name: no mode switch),
    // GetFullscreenState 11, GetDesc 12, ResizeBuffers 13,
    // GetLastPresentCount 17.  ResizeTarget, containing output
    // and frame statistics stay E_NOTIMPL.
    table(
        VT_SWAP,
        18,
        &[
            (7, M_SWAP_DEVICE),
            (8, M_PRESENT),
            (9, M_GET_BUFFER),
            (10, M_SWAP_SET_FULLSCREEN),
            (11, M_FULLSCREEN),
            (12, M_SWAP_DESC),
            (13, M_SWAP_RESIZE),
            (17, M_LAST_PRESENT),
        ],
    );
    // ID3D11Texture2D: GetDevice 3, GetType 7, eviction 8/9,
    // GetDesc 10.  Private data stays E_NOTIMPL, here and above.
    table(
        VT_TEXTURE,
        11,
        &[
            (3, M_CHILD_DEVICE),
            (7, M_RESOURCE_TYPE),
            (8, M_SET_EVICTION),
            (9, M_GET_EVICTION),
            (10, M_TEXTURE_DESC),
        ],
    );
    // ID3D11RenderTargetView: GetDevice 3, GetResource 7,
    // GetDesc 8.  Private data stays E_NOTIMPL.
    table(
        VT_VIEW,
        9,
        &[(3, M_CHILD_DEVICE), (7, M_VIEW_RESOURCE), (8, M_VIEW_DESC)],
    );
    // ID3D11Buffer: GetDevice 3, GetType 7, eviction 8/9,
    // GetDesc 10.  Private data stays E_NOTIMPL.
    table(
        VT_BUFFER,
        11,
        &[
            (3, M_CHILD_DEVICE),
            (7, M_RESOURCE_TYPE),
            (8, M_SET_EVICTION),
            (9, M_GET_EVICTION),
            (10, M_BUFFER_DESC),
        ],
    );
    // ID3D11InputLayout and the vertex/pixel shaders are plain
    // device children: GetDevice 3, private data E_NOTIMPL.
    table(VT_LAYOUT, 7, &[(3, M_CHILD_DEVICE)]);
    table(VT_SHADER, 7, &[(3, M_CHILD_DEVICE)]);
    table(VT_STATE, 8, &[(3, M_CHILD_DEVICE), (7, M_STATE_DESC)]);
    build_gfx_vtables(&table);
}

#[derive(Clone, Copy)]
struct DxObject {
    used: bool,
    refs: u32,
    generation: u32,
    /// A texture's VirtIO-GPU resource handle; zero for the rest.
    gpu: i64,
    width: u32,
    height: u32,
    eviction: u32,
    bind: u32,
    usage: u32,
    cpu: u32,
    /// A view's texture slot; DX_NONE for everything else.
    resource: usize,
    /// A depth texture's format (D32 or D24S8); zero elsewhere.
    format: u32,
    /// A texture's mip levels, or a shader-resource view's level
    /// count; and a view's most detailed mip.
    mips: u32,
    mip_base: u32,
    /// A texture's MiscFlags (only GENERATE_MIPS is accepted);
    /// a buffer view's flags (raw / append / counter).
    misc: u32,
    /// An append/consume UAV view's hidden counter; zero for
    /// everything else.  Set by the initial counts at binding,
    /// moved only by imm_atomic_alloc/consume, and rolled back
    /// with the view's bytes when a Dispatch is refused whole.
    counter: u32,
}

const NO_DX_OBJECT: DxObject = DxObject {
    used: false,
    refs: 0,
    generation: 0,
    gpu: 0,
    width: 0,
    height: 0,
    eviction: 0,
    bind: 0,
    usage: 0,
    cpu: 0,
    resource: DX_NONE,
    format: 0,
    mips: 1,
    mip_base: 0,
    misc: 0,
    counter: 0,
};

#[derive(Clone, Copy)]
struct DxLayout {
    pos_offset: u32,
    pos_components: u32,
    /// u32::MAX while the layout has no COLOR element.
    color_offset: u32,
    color_format: u32,
    tex_offset: u32,
    needed: u32,
    /// A version-3 instanced layout: OFFSET float2 and COLOR in
    /// slot 1, per-instance.  u32::MAX / 0 for every older layout.
    offset_offset: u32,
    inst_needed: u32,
    step_rate: u32,
}
const NO_DX_LAYOUT: DxLayout = DxLayout {
    pos_offset: 0,
    pos_components: 0,
    color_offset: u32::MAX,
    color_format: 0,
    tex_offset: u32::MAX,
    needed: 0,
    offset_offset: u32::MAX,
    inst_needed: 0,
    step_rate: 0,
};

#[derive(Clone, Copy)]
struct DxRaster { fill: u32, cull: u32, ccw: u32, depth_clip: u32, scissor: u32 }
const NO_DX_RASTER: DxRaster = DxRaster { fill: 3, cull: 1, ccw: 0, depth_clip: 1, scissor: 0 };
#[derive(Clone, Copy)]
struct DxBlend { enable: u32, src: u32, dst: u32, op: u32, src_a: u32, dst_a: u32, op_a: u32, mask: u32 }
const NO_DX_BLEND: DxBlend = DxBlend { enable: 0, src: 2, dst: 1, op: 1, src_a: 2, dst_a: 1, op_a: 1, mask: 15 };
/// One blend state object: whether its eight render-target
/// descriptions are independent, and the descriptions themselves.
/// Without independence target 0's description governs every MRT
/// target, as Direct3D states; with it each target blends by its
/// own.  Alpha-to-coverage stays refused at creation.
#[derive(Clone, Copy)]
struct DxBlendState { independent: u32, targets: [DxBlend; 8] }
const NO_DX_BLEND_STATE: DxBlendState =
    DxBlendState { independent: 0, targets: [NO_DX_BLEND; 8] };

struct Dx {
    /// The one program holding the DirectX device, while it
    /// holds it.  The other program's DirectX calls are refused
    /// whole until this one releases the device or ends; its
    /// window, files and native GPU contexts are unaffected.
    owner: Option<usize>,
    objects: [DxObject; DX_SLOTS],
    layouts: [DxLayout; 8],
    /// A shader descriptor's signature by slot minus
    /// DX_VERTEX_SHADERS: (position components, colour flag).
    /// A vertex shader passes POSITION and COLOR through; a pixel
    /// shader writes the interpolated colour, or white when its
    /// colour flag is 0.  That fixed pass-through is the whole
    /// shader promise -- no DXBC is decoded or pretended.
    shaders: [(u32, u32, u32, u32); 8],
    rasters: [DxRaster; 8],
    blends: [DxBlendState; 8],
    depth_states: [[u32; 13]; 4],
    samplers: [[u32; 13]; 8],
    /// The device's VirtIO-GPU context handle, while a device lives.
    context: i64,
    back_buffer: usize,
    hwnd: u64,
    presents: u32,
    /// The swap chain's shape: windowed (present copies into
    /// the program window) or the fullscreen scanout chain,
    /// its format, buffer count, swap effect and flags exactly
    /// as created, so GetDesc answers what was asked.
    swap_windowed: bool,
    swap_format: u32,
    swap_buffers: u32,
    swap_effect: u32,
    swap_flags: u32,
    /// The bound render-target views, up to eight with null gaps,
    /// each holding a reference of its own: the MRT binding.
    /// `bound_count` is how many slots the last
    /// OMSetRenderTargets named; slots past it are unbound.
    bound_views: [usize; 8],
    bound_count: u32,
    /// Up to four viewports/scissors are stored and read back;
    /// drawing uses the first, as extra viewports only matter
    /// with a geometry shader's viewport index (not present).
    viewports: [Option<[u32; 6]>; 4],
    viewport_count: u32,
    /// The one mapped staging texture or buffer and whether its
    /// mapping may be written back; DX_NONE while nothing is mapped.
    mapped: usize,
    mapped_writable: bool,
    /// Input-assembler state: one vertex buffer with its stride
    /// and offset, one index buffer with its format and offset,
    /// and the primitive topology.  Bindings hold references, as
    /// Direct3D's do; DX_NONE / 0 while unbound.
    /// Vertex-buffer slots 0..3; slot 0 is per-vertex and slot 1
    /// per-instance in layouts, slots 2/3 are bound/read back.
    ia_vertices: [usize; 4],
    ia_strides: [u32; 4],
    ia_offsets: [u32; 4],
    ia_index: usize,
    ia_index_format: u32,
    ia_index_offset: u32,
    topology: u32,
    ia_layout: usize,
    vertex_shader: usize,
    pixel_shader: usize,
    vs_constant: [usize; 4],
    ps_constant: [usize; 4],
    raster: usize,
    blend: usize,
    blend_factor: [u32; 4],
    blend_factor_bits: [u32; 4],
    scissors: [Option<[i32; 4]>; 4],
    scissor_count: u32,
    bound_dsv: usize,
    depth_state: usize,
    stencil_ref: u32,
    ps_srv: [usize; 4],
    ps_sampler: [usize; 4],
    /// Compute-stage state: one shader, u0..u3, t0..t3, cb0..cb3
    /// and s0..s3, every binding holding its own reference and
    /// dropped whole by ClearState or the context's release.
    compute_shader: usize,
    cs_uav: [usize; 4],
    cs_srv: [usize; 4],
    cs_constant: [usize; 4],
    cs_sampler: [usize; 4],
    /// Geometry-stage state: one shader, cb0..cb3, t0..t3 and
    /// s0..s3, bound and read back whole.  A geometry program
    /// here declares no resources, so a draw with a resource
    /// bound to the stage still runs the program it declared;
    /// the bindings are real state, never invented execution.
    geometry_shader: usize,
    gs_constant: [usize; 4],
    gs_srv: [usize; 4],
    gs_sampler: [usize; 4],
    /// Output-merger UAV slots 0..3, bound through
    /// OMSetRenderTargetsAndUnorderedAccessViews.  Pixel-shader
    /// UAV execution does not exist here (a pixel program
    /// declaring one is refused at creation), so these are real
    /// bindings a draw hazard-checks against its targets, never
    /// a pretended write.
    om_uav: [usize; 4],
    dispatches: u32,
    dispatch_threads: u64,
    /// UAV/SRV accesses a shader aimed outside its view and the
    /// kernel discarded, as Direct3D discards them: counted so a
    /// hostile program's misses are visible, never written.
    cs_discarded: u64,
    draws: u32,
    drawn_pixels: u64,
    refusals_logged: u32,
    next_generation: u32,
    /// DXGI/Direct2D/DirectWrite/class-factory state
    /// (win_graphics.rs), sharing this owner and object table.
    gfx: GfxState,
}

const NO_DX: Dx = Dx {
    owner: None,
    objects: [NO_DX_OBJECT; DX_SLOTS],
    layouts: [NO_DX_LAYOUT; 8],
    shaders: [(0, 0, 0, 0); 8],
    rasters: [NO_DX_RASTER; 8],
    blends: [NO_DX_BLEND_STATE; 8],
    depth_states: [[0; 13]; 4],
    samplers: [[0; 13]; 8],
    context: 0,
    back_buffer: DX_NONE,
    hwnd: 0,
    presents: 0,
    swap_windowed: false,
    swap_format: DXGI_FORMAT_B8G8R8X8_UNORM,
    swap_buffers: 1,
    swap_effect: 1,
    swap_flags: 0,
    bound_views: [DX_NONE; 8],
    bound_count: 0,
    viewports: [None; 4],
    viewport_count: 0,
    mapped: DX_NONE,
    mapped_writable: false,
    ia_vertices: [DX_NONE; 4],
    ia_strides: [0; 4],
    ia_offsets: [0; 4],
    ia_index: DX_NONE,
    ia_index_format: 0,
    ia_index_offset: 0,
    topology: 0,
    ia_layout: DX_NONE,
    vertex_shader: DX_NONE,
    pixel_shader: DX_NONE,
    vs_constant: [DX_NONE; 4],
    ps_constant: [DX_NONE; 4],
    raster: DX_NONE,
    blend: DX_NONE,
    blend_factor: [255; 4],
    blend_factor_bits: [0x3f80_0000; 4],
    scissors: [None; 4],
    scissor_count: 0,
    bound_dsv: DX_NONE,
    depth_state: DX_NONE,
    stencil_ref: 0,
    ps_srv: [DX_NONE; 4],
    ps_sampler: [DX_NONE; 4],
    compute_shader: DX_NONE,
    cs_uav: [DX_NONE; 4],
    cs_srv: [DX_NONE; 4],
    cs_constant: [DX_NONE; 4],
    cs_sampler: [DX_NONE; 4],
    geometry_shader: DX_NONE,
    gs_constant: [DX_NONE; 4],
    gs_srv: [DX_NONE; 4],
    gs_sampler: [DX_NONE; 4],
    om_uav: [DX_NONE; 4],
    dispatches: 0,
    dispatch_threads: 0,
    cs_discarded: 0,
    draws: 0,
    drawn_pixels: 0,
    refusals_logged: 0,
    next_generation: 1,
    gfx: NO_GFX,
};

static mut DX: Dx = NO_DX;

/// The eight buffers' bytes, kernel-held and zeroed at creation.
/// A buffer's slot minus DX_BUFFERS is its row; only the first
/// ByteWidth bytes of a row mean anything.
/// Two kernel-held D32 depth surfaces as 16.16 fixed point,
/// at most 1024*1024 pixels each.  VirtIO-GPU 2D has no depth
/// resource here, so this is honestly CPU depth.
static mut DX_DEPTH_DATA: [[i32; 1024 * 1024]; 4] = [[0; 1024 * 1024]; 4];
fn dx_depth_data(slot: usize) -> &'static mut [i32; 1024 * 1024] {
    unsafe { &mut (*ptr::addr_of_mut!(DX_DEPTH_DATA))[slot - DX_DEPTHS] }
}
/// The two depth surfaces' 8-bit stencil planes, meaningful only
/// for a D24_UNORM_S8_UINT texture; a D32 texture has no stencil
/// and every stencil request against it is refused.
static mut DX_STENCIL_DATA: [[u8; 1024 * 1024]; 4] = [[0; 1024 * 1024]; 4];
fn dx_stencil_data(slot: usize) -> &'static mut [u8; 1024 * 1024] {
    unsafe { &mut (*ptr::addr_of_mut!(DX_STENCIL_DATA))[slot - DX_DEPTHS] }
}
/// D3D11_COMPARISON_FUNC whole: never, less, equal, less-equal,
/// greater, not-equal, greater-equal, always.
fn dx_compare(func: u32, a: i64, b: i64) -> bool {
    match func { 1 => false, 2 => a < b, 3 => a == b, 4 => a <= b,
        5 => a > b, 6 => a != b, 7 => a >= b, _ => true }
}
/// One D3D11_STENCIL_OP on the stored byte, then the write mask:
/// keep, zero, replace, increment/decrement saturating, invert,
/// increment/decrement wrapping.
fn dx_stencil_op(op: u32, old: u8, reference: u8, mask: u8) -> u8 {
    let next = match op {
        2 => 0, 3 => reference, 4 => old.saturating_add(1),
        5 => old.saturating_sub(1), 6 => !old,
        7 => old.wrapping_add(1), 8 => old.wrapping_sub(1), _ => old,
    };
    (old & !mask) | (next & mask)
}
/// Level-0 snapshots of the sampled sources t0..t3, taken before
/// a draw so the rasterizer never reads a target it is writing
/// (sampling a bound target is refused whole before this).
static mut DX_TEXTURE_SNAPSHOTS: [[u8; 512 * 512 * 4]; 4] =
    [[0; 512 * 512 * 4]; 4];
/// Mip levels past 0, kernel-held: VirtIO-GPU 2D resources have
/// no mip chain, so level 0 is the real host resource and the
/// smaller levels (a 256x256 chain needs under 96 KiB) live here,
/// sampled by the CPU rasterizer like everything else.
static mut DX_MIP_DATA: [[u8; 96 * 1024]; 12] = [[0; 96 * 1024]; 12];
fn dx_mip_data(slot: usize) -> &'static mut [u8; 96 * 1024] {
    unsafe { &mut (*ptr::addr_of_mut!(DX_MIP_DATA))[slot - DX_TEXTURES] }
}
fn dx_mip_dims(width: u32, height: u32, level: u32) -> (u32, u32) {
    ((width >> level).max(1), (height >> level).max(1))
}
fn dx_mip_offset(width: u32, height: u32, level: u32) -> usize {
    (1..level).map(|l| { let (w, h) = dx_mip_dims(width, height, l); (w * h * 4) as usize }).sum()
}
fn dx_full_mips(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}
static mut DX_BUFFER_DATA: [[u8; DX_BUFFER_BYTES]; 16] = [[0; DX_BUFFER_BYTES]; 16];
/// A Dispatch's rollback snapshot: the bound UAV views' own
/// ranges whole (at most four buffers at the 2 MiB bound and
/// four 512x512 textures), taken before the first thread runs
/// so a step-budget refusal restores every byte atomically.
/// Kernel-held, never mapped.
static mut DX_CS_SNAPSHOT: [u8; 4 * DX_BUFFER_BYTES + 4 * 512 * 512 * 4] =
    [0; 4 * DX_BUFFER_BYTES + 4 * 512 * 512 * 4];
/// cb0..cb3's raw words for one Dispatch, flattened.
static mut DX_CS_CONSTANTS: [[u32; 4]; 256] = [[0; 4]; 256];

fn dx_buffer_data(slot: usize) -> &'static mut [u8; DX_BUFFER_BYTES] {
    unsafe { &mut (*ptr::addr_of_mut!(DX_BUFFER_DATA))[slot - DX_BUFFERS] }
}

fn dx() -> &'static mut Dx {
    unsafe { &mut *ptr::addr_of_mut!(DX) }
}

fn dx_reset(process: usize) {
    // Only the owner's reset clears the device: ending or
    // reloading the other program must not pull DirectX from
    // under the one still using it.
    if dx().owner.is_none() || dx().owner == Some(process) {
        unsafe { *ptr::addr_of_mut!(DX) = NO_DX };
    }
}

fn dx_address(slot: usize) -> u64 {
    pe::COM_OBJECTS + slot as u64 * 64
}

fn dx_vtable(slot: usize) -> u64 {
    pe::COM_VTABLES
        + match slot {
            DX_DEVICE => VT_DEVICE,
            DX_CONTEXT => VT_CONTEXT,
            DX_SWAP => VT_SWAP,
            DXGI_FACTORY => VT_DXGI_FACTORY,
            DXGI_ADAPTER => VT_DXGI_ADAPTER,
            DXGI_OUTPUT => VT_DXGI_OUTPUT,
            D2D_FACTORY => VT_D2D_FACTORY,
            D2D_TARGET => VT_D2D_TARGET,
            s if (D2D_BRUSHES..DWRITE_FACTORY).contains(&s) => VT_D2D_BRUSH,
            DWRITE_FACTORY => VT_DWRITE_FACTORY,
            s if (DWRITE_FORMATS..DWRITE_LAYOUTS).contains(&s) => VT_DWRITE_FORMAT,
            s if (DWRITE_LAYOUTS..CLASS_FACTORIES).contains(&s) => VT_DWRITE_LAYOUT,
            s if (CLASS_FACTORIES..DW_COLLECTION).contains(&s) => VT_CLASS_FACTORY,
            DW_COLLECTION => VT_DW_COLLECTION,
            s if (DW_FAMILIES..DW_FONT_LIST).contains(&s) => VT_DW_FAMILY,
            DW_FONT_LIST => VT_DW_FONT_LIST,
            s if (DW_FONTS..DW_FACES).contains(&s) => VT_DW_FONT,
            s if (DW_FACES..DW_LOCALIZED).contains(&s) => VT_DW_FACE,
            s if (DW_LOCALIZED..D2D_BITMAPS).contains(&s) => VT_DW_LOCALIZED,
            s if (D2D_BITMAPS..D2D_BITMAP_BRUSHES).contains(&s) => VT_D2D_BITMAP,
            s if (D2D_BITMAP_BRUSHES..DXGI_SURFACE).contains(&s) => {
                VT_D2D_BITMAP_BRUSH
            }
            DXGI_SURFACE => VT_DXGI_SURFACE,
            D2D_SURFACE_TARGET => VT_D2D_SURFACE_TARGET,
            D2D_BITMAP_TARGET => VT_D2D_BITMAP_TARGET,
            WIC_FACTORY => VT_WIC_FACTORY,
            s if (WIC_DECODERS..WIC_FRAMES).contains(&s) => VT_WIC_DECODER,
            s if (WIC_FRAMES..WIC_CONVERTERS).contains(&s) => VT_WIC_FRAME,
            s if (WIC_CONVERTERS..WIC_SCALERS).contains(&s) => VT_WIC_CONVERTER,
            s if (WIC_SCALERS..WIC_BITMAPS).contains(&s) => VT_WIC_SCALER,
            s if (WIC_BITMAPS..WIC_LOCKS).contains(&s) => VT_WIC_BITMAP,
            s if (WIC_LOCKS..WIC_STREAMS).contains(&s) => VT_WIC_LOCK,
            s if (WIC_STREAMS..OLE_DATA).contains(&s) => VT_WIC_STREAM,
            OLE_DATA => VT_OLE_DATA,
            OLE_ENUM_FORMATS => VT_OLE_ENUM_FORMATS,
            s if (OLE_STREAMS..CLASS_FACTORY_WIC).contains(&s) => {
                VT_OLE_STREAM
            }
            CLASS_FACTORY_WIC => VT_CLASS_FACTORY,
            s if (D2D_GEOMETRIES..D2D_GRADIENT_STOPS).contains(&s) => {
                VT_D2D_GEOMETRY
            }
            s if (D2D_GRADIENT_STOPS..D2D_GRADIENT_BRUSHES).contains(&s) => {
                VT_D2D_GRADIENT_STOPS
            }
            s if (D2D_GRADIENT_BRUSHES..D2D_LAYERS).contains(&s) => {
                if dx().gfx.gradient_brushes[s - D2D_GRADIENT_BRUSHES]
                    .radial
                {
                    VT_D2D_RADIAL_BRUSH
                } else {
                    VT_D2D_LINEAR_BRUSH
                }
            }
            s if (D2D_LAYERS..D2D_GEOMETRY_SINKS).contains(&s) => {
                VT_D2D_LAYER
            }
            s if (D2D_GEOMETRY_SINKS..D2D_STROKE_STYLES).contains(&s) => {
                VT_D2D_GEOMETRY_SINK
            }
            s if (D2D_STROKE_STYLES..OLE_STORAGES).contains(&s) => {
                VT_D2D_STROKE_STYLE
            }
            s if (OLE_STORAGES..OLE_ENUM_STATS).contains(&s) => {
                VT_OLE_STORAGE
            }
            s if (OLE_ENUM_STATS..OLE_DRAG_DATA).contains(&s) => {
                VT_OLE_ENUM_STAT
            }
            s if (OLE_DRAG_DATA..OLE_DRAG_ENUMS).contains(&s) => {
                VT_OLE_DATA
            }
            s if (OLE_DRAG_ENUMS..DX_COMPUTE_SHADERS).contains(&s) => {
                VT_OLE_ENUM_FORMATS
            }
            s if (DX_COMPUTE_SHADERS..DX_UAVS).contains(&s) => VT_SHADER,
            s if (DX_UAVS..DX_GEOMETRY_SHADERS).contains(&s) => VT_VIEW,
            s if s >= DX_GEOMETRY_SHADERS => VT_SHADER,
            s if s >= DX_SAMPLERS => VT_STATE,
            s if s >= DX_SRVS => VT_VIEW,
            s if s >= DX_DEPTH_STATES => VT_STATE,
            s if s >= DX_DSVS => VT_VIEW,
            s if s >= DX_DEPTHS => VT_TEXTURE,
            s if s >= DX_RASTERIZERS => VT_STATE,
            s if s >= DX_VERTEX_SHADERS => VT_SHADER,
            s if s >= DX_LAYOUTS => VT_LAYOUT,
            s if s >= DX_BUFFERS => VT_BUFFER,
            s if s >= DX_VIEWS => VT_VIEW,
            _ => VT_TEXTURE,
        }
}

/// The object a `this` pointer really names, or none: an exact slot,
/// live in the kernel's state, and a header still carrying the
/// vtable and generation the kernel wrote into it.
fn dx_object(process: usize, at: u64) -> Option<usize> {
    let offset = at.checked_sub(pe::COM_OBJECTS)?;
    if offset % 64 != 0 {
        return None;
    }
    let slot = (offset / 64) as usize;
    let object = *dx().objects.get(slot)?;
    if !object.used {
        return None;
    }
    let mut header = [0u8; 16];
    if !copy_from_user(process, at, &mut header)
        || word(&header, 0) != dx_vtable(slot)
        || word(&header, 8) != object.generation as u64
    {
        return None;
    }
    Some(slot)
}

fn dx_texture(process: usize, at: u64) -> Option<usize> {
    dx_object(process, at).filter(|s| (DX_TEXTURES..DX_VIEWS).contains(s))
}

fn dx_view(process: usize, at: u64) -> Option<usize> {
    dx_object(process, at).filter(|s| (DX_VIEWS..DX_BUFFERS).contains(s))
}

fn dx_buffer(process: usize, at: u64) -> Option<usize> {
    dx_object(process, at).filter(|s| (DX_BUFFERS..DX_LAYOUTS).contains(s))
}

fn dx_make(process: usize, slot: usize, gpu: i64, width: u32, height: u32) -> u64 {
    let state = dx();
    let generation = state.next_generation;
    state.next_generation = state.next_generation.wrapping_add(1).max(1);
    state.objects[slot] = DxObject {
        used: true,
        refs: 1,
        generation,
        gpu,
        width,
        height,
        eviction: 0,
        bind: 0,
        usage: 0,
        cpu: 0,
        resource: DX_NONE,
        format: 0,
        mips: 1,
        mip_base: 0,
        misc: 0,
        counter: 0,
    };
    let mut header = [0u8; 64];
    header[..8].copy_from_slice(&dx_vtable(slot).to_le_bytes());
    header[8..16].copy_from_slice(&(generation as u64).to_le_bytes());
    copy_to_user(process, dx_address(slot), &header);
    dx_address(slot)
}

fn dx_addref(slot: usize) -> u32 {
    let object = &mut dx().objects[slot];
    object.refs = object.refs.saturating_add(1);
    object.refs
}

/// The GPU doors, exactly as system call 9 lends them: the same
/// checked contexts, resources, uploads, scanout and lock rules.
fn dx_gpu(process: usize, operation: u64, a: [u64; 12]) -> i64 {
    gpu::user_call(
        process,
        operation,
        &a,
        &|at, out| copy_from_user(process, at, out),
        &|at, bytes| copy_to_user(process, at, bytes),
        &|at, len| user_range(process, at, len),
    )
}

fn dx_args(values: &[u64]) -> [u64; 12] {
    let mut a = [0u64; 12];
    a[..values.len()].copy_from_slice(values);
    a
}

/// One release, with the destruction the last one means: a texture's
/// GPU resource unreferenced, a swap chain's scanout handed back
/// before its back buffer goes, a device's GPU context closed, and
/// every internal reference a child held released in turn.
/// Drop the context's render-target binding and the reference it
/// held, if there is one.
fn dx_unbind(process: usize) {
    let held = dx().bound_views;
    let dsv = dx().bound_dsv;
    dx().bound_views = [DX_NONE; 8];
    dx().bound_count = 0;
    dx().bound_dsv = DX_NONE;
    for bound in held.into_iter().chain([dsv]) {
        if bound != DX_NONE && dx().objects[bound].used { dx_release(process, bound); }
    }
}

/// Drop the input-assembler bindings and the references they held.
fn dx_unbind_ia(process: usize) {
    let held = [dx().ia_vertices[0], dx().ia_vertices[1], dx().ia_vertices[2], dx().ia_vertices[3], dx().ia_index, dx().ia_layout];
    dx().ia_layout = DX_NONE;
    dx().ia_vertices = [DX_NONE; 4];
    dx().ia_strides = [0; 4];
    dx().ia_offsets = [0; 4];
    dx().ia_index = DX_NONE;
    dx().ia_index_format = 0;
    dx().ia_index_offset = 0;
    dx().topology = 0;
    for slot in held {
        if slot != DX_NONE && dx().objects[slot].used {
            dx_release(process, slot);
        }
    }
}

/// Drop the shader bindings and both stages' constant buffers.
fn dx_unbind_shaders(process: usize) {
    let held = [dx().vertex_shader, dx().pixel_shader, dx().compute_shader,
        dx().geometry_shader,
        dx().cs_uav[0], dx().cs_uav[1], dx().cs_uav[2], dx().cs_uav[3],
        dx().cs_srv[0], dx().cs_srv[1], dx().cs_srv[2], dx().cs_srv[3],
        dx().cs_constant[0], dx().cs_constant[1], dx().cs_constant[2], dx().cs_constant[3],
        dx().cs_sampler[0], dx().cs_sampler[1], dx().cs_sampler[2], dx().cs_sampler[3],
        dx().gs_constant[0], dx().gs_constant[1], dx().gs_constant[2], dx().gs_constant[3],
        dx().gs_srv[0], dx().gs_srv[1], dx().gs_srv[2], dx().gs_srv[3],
        dx().gs_sampler[0], dx().gs_sampler[1], dx().gs_sampler[2], dx().gs_sampler[3],
        dx().om_uav[0], dx().om_uav[1], dx().om_uav[2], dx().om_uav[3],
        dx().vs_constant[0], dx().vs_constant[1], dx().vs_constant[2], dx().vs_constant[3],
        dx().ps_constant[0], dx().ps_constant[1], dx().ps_constant[2], dx().ps_constant[3],
        dx().ps_srv[0], dx().ps_srv[1], dx().ps_srv[2], dx().ps_srv[3],
        dx().ps_sampler[0], dx().ps_sampler[1], dx().ps_sampler[2], dx().ps_sampler[3]];
    dx().vertex_shader = DX_NONE;
    dx().pixel_shader = DX_NONE;
    dx().compute_shader = DX_NONE;
    dx().geometry_shader = DX_NONE;
    dx().cs_uav = [DX_NONE; 4];
    dx().cs_srv = [DX_NONE; 4];
    dx().cs_constant = [DX_NONE; 4];
    dx().cs_sampler = [DX_NONE; 4];
    dx().gs_constant = [DX_NONE; 4];
    dx().gs_srv = [DX_NONE; 4];
    dx().gs_sampler = [DX_NONE; 4];
    dx().om_uav = [DX_NONE; 4];
    dx().vs_constant = [DX_NONE; 4];
    dx().ps_constant = [DX_NONE; 4];
    dx().ps_srv = [DX_NONE; 4]; dx().ps_sampler = [DX_NONE; 4];
    for slot in held {
        if slot != DX_NONE && dx().objects[slot].used {
            dx_release(process, slot);
        }
    }
}

fn dx_unbind_states(process: usize) {
    let held = [dx().raster, dx().blend, dx().depth_state];
    dx().raster = DX_NONE; dx().blend = DX_NONE; dx().depth_state = DX_NONE; dx().stencil_ref = 0; dx().scissors = [None; 4]; dx().scissor_count = 0; dx().blend_factor = [255; 4]; dx().blend_factor_bits = [0x3f80_0000; 4];
    for slot in held { if slot != DX_NONE && dx().objects[slot].used { dx_release(process, slot); } }
}

fn dx_release(process: usize, slot: usize) -> u32 {
    if dx().objects[slot].refs > 1 {
        dx().objects[slot].refs -= 1;
        return dx().objects[slot].refs;
    }
    let object = dx().objects[slot];
    dx().objects[slot] = NO_DX_OBJECT;
    copy_to_user(process, dx_address(slot), &[0u8; 64]);
    match slot {
        s if (DX_COMPUTE_SHADERS..DX_UAVS).contains(&s) => {
            if dx().compute_shader == slot {
                dx().compute_shader = DX_NONE;
            }
            dx_release_device(process);
        }
        s if s >= DX_GEOMETRY_SHADERS => {
            if dx().geometry_shader == slot {
                dx().geometry_shader = DX_NONE;
            }
            dx_release_device(process);
        }
        s if s >= DX_UAVS => {
            for bound in dx().cs_uav.iter_mut().chain(dx().om_uav.iter_mut()) {
                if *bound == slot { *bound = DX_NONE; }
            }
            if object.resource != DX_NONE && dx().objects[object.resource].used {
                dx_release(process, object.resource);
            }
            dx_release_device(process);
        }
        s if s >= DXGI_FACTORY => {
            gfx_release(process, s, object);
        }
        DX_DEVICE => {
            let context = dx().context;
            dx().context = 0;
            dx().back_buffer = DX_NONE;
            if context > 0 {
                dx_gpu(process, gpu::OP_CLOSE, dx_args(&[context as u64]));
            }
            serial::write(b"dx: device released, GPU context closed\n");
        }
        DX_CONTEXT => {
            // The immediate context state dies with it: the
            // bindings' references first, then the viewport.
            dx_unbind(process);
            dx_unbind_ia(process);
            dx_unbind_shaders(process);
            dx_unbind_states(process);
            dx().viewports = [None; 4]; dx().viewport_count = 0;
            dx_release_device(process);
        }
        DX_SWAP => {
            // The desktop first, whatever was showing; a scanout
            // some native context holds answers a refusal we ignore.
            if dx().context > 0 {
                dx_gpu(process, gpu::OP_RELEASE, dx_args(&[dx().context as u64]));
            }
            let back = dx().back_buffer;
            dx().back_buffer = DX_NONE;
            if back != DX_NONE && dx().objects[back].used {
                dx_release(process, back);
            }
            dx_release_device(process);
        }
        s if (DX_DSVS..DX_DEPTH_STATES).contains(&s) || (DX_SRVS..DX_SAMPLERS).contains(&s) => {
            for bound in dx().ps_srv.iter_mut().chain(dx().cs_srv.iter_mut()).chain(dx().gs_srv.iter_mut()) { if *bound == slot { *bound = DX_NONE; } }
            if dx().bound_dsv == slot { dx().bound_dsv = DX_NONE; }
            if object.resource != DX_NONE && dx().objects[object.resource].used { dx_release(process, object.resource); }
            dx_release_device(process);
        }
        s if s >= DX_LAYOUTS => {
            // A layout or shader holds its device; state naming it
            // is cleared regardless, as with views and buffers.
            if dx().ia_layout == slot {
                dx().ia_layout = DX_NONE;
            }
            if dx().vertex_shader == slot {
                dx().vertex_shader = DX_NONE;
            }
            if dx().pixel_shader == slot {
                dx().pixel_shader = DX_NONE;
            }
            if dx().raster == slot { dx().raster = DX_NONE; }
            if dx().blend == slot { dx().blend = DX_NONE; }
            if dx().depth_state == slot { dx().depth_state = DX_NONE; }
            for bound in dx().ps_sampler.iter_mut().chain(dx().cs_sampler.iter_mut()).chain(dx().gs_sampler.iter_mut()) { if *bound == slot { *bound = DX_NONE; } }
            let _ = s;
            dx_release_device(process);
        }
        s if s >= DX_BUFFERS => {
            // A buffer holds its device.  It cannot still be bound
            // or mapped at its last release -- the binding holds a
            // reference of its own -- but both are cleared
            // regardless, so a dead buffer is never named by state.
            for i in 0..4 {
                if dx().ia_vertices[i] == slot {
                    dx().ia_vertices[i] = DX_NONE;
                    dx().ia_strides[i] = 0;
                    dx().ia_offsets[i] = 0;
                }
            }
            if dx().ia_index == slot {
                dx().ia_index = DX_NONE;
                dx().ia_index_format = 0;
                dx().ia_index_offset = 0;
            }
            if dx().mapped == slot {
                dx().mapped = DX_NONE;
                dx().mapped_writable = false;
            }
            for bound in dx().vs_constant.iter_mut().chain(dx().ps_constant.iter_mut()).chain(dx().cs_constant.iter_mut()).chain(dx().gs_constant.iter_mut()) {
                if *bound == slot {
                    *bound = DX_NONE;
                }
            }
            dx_release_device(process);
        }
        s if s >= DX_VIEWS => {
            // A view holds its texture and its device.  It cannot
            // still be bound -- the binding holds a reference of
            // its own -- but the slot is cleared regardless, so a
            // dead view can never be named by the state.
            for bound in dx().bound_views.iter_mut() {
                if *bound == slot { *bound = DX_NONE; }
            }
            if object.resource != DX_NONE && dx().objects[object.resource].used {
                dx_release(process, object.resource);
            }
            dx_release_device(process);
        }
        _ => {
            if dx().mapped == slot {
                dx().mapped = DX_NONE;
                dx().mapped_writable = false;
            }
            if dx().context > 0 && object.gpu > 0 {
                dx_gpu(
                    process,
                    gpu::OP_DESTROY,
                    dx_args(&[dx().context as u64, object.gpu as u64]),
                );
            }
            dx_release_device(process);
        }
    }
    // The shared COM surface is free for the other program only
    // when its last object, of any layer, is gone.
    if dx().objects.iter().all(|o| !o.used) {
        dx().owner = None;
        dx().context = 0;
        dx().hwnd = 0;
        dx().back_buffer = DX_NONE;
    }
    0
}

fn dx_release_device(process: usize) {
    if dx().objects[DX_DEVICE].used {
        dx_release(process, DX_DEVICE);
    }
}

fn dx_out(process: usize, at: u64, value: u64) -> bool {
    at != 0 && copy_to_user(process, at, &value.to_le_bytes())
}

fn dx_iid(process: usize, at: u64) -> Option<[u8; 16]> {
    let mut iid = [0u8; 16];
    (at != 0 && copy_from_user(process, at, &mut iid)).then_some(iid)
}

fn dx_supports(slot: usize, iid: &[u8; 16]) -> bool {
    if (DX_COMPUTE_SHADERS..DX_UAVS).contains(&slot)
        || slot >= DX_GEOMETRY_SHADERS
    {
        return [IID_IUNKNOWN, IID_DEVICE_CHILD].contains(iid);
    }
    if slot >= DX_UAVS {
        return [IID_IUNKNOWN, IID_DEVICE_CHILD, IID_VIEW, IID_UNORDERED_ACCESS_VIEW]
            .contains(iid);
    }
    if slot >= DXGI_FACTORY {
        return gfx_supports(slot, iid);
    }
    let known: &[[u8; 16]] = match slot {
        DX_DEVICE => &[IID_IUNKNOWN, IID_DEVICE],
        DX_CONTEXT => &[IID_IUNKNOWN, IID_DEVICE_CHILD, IID_CONTEXT],
        DX_SWAP => &[
            IID_IUNKNOWN,
            IID_DXGI_OBJECT,
            IID_DXGI_SUBOBJECT,
            IID_SWAP_CHAIN,
        ],
        s if (DX_DEPTHS..DX_DSVS).contains(&s) => &[IID_IUNKNOWN, IID_DEVICE_CHILD, IID_RESOURCE, IID_TEXTURE2D],
        s if (DX_DSVS..DX_DEPTH_STATES).contains(&s) || (DX_SRVS..DX_SAMPLERS).contains(&s) => &[IID_IUNKNOWN, IID_DEVICE_CHILD, IID_VIEW],
        s if s >= DX_LAYOUTS => &[IID_IUNKNOWN, IID_DEVICE_CHILD],
        s if s >= DX_BUFFERS => &[
            IID_IUNKNOWN,
            IID_DEVICE_CHILD,
            IID_RESOURCE,
            IID_BUFFER,
        ],
        s if s >= DX_VIEWS => &[
            IID_IUNKNOWN,
            IID_DEVICE_CHILD,
            IID_VIEW,
            IID_RENDER_TARGET_VIEW,
        ],
        _ => &[IID_IUNKNOWN, IID_DEVICE_CHILD, IID_RESOURCE, IID_TEXTURE2D],
    };
    known.contains(iid)
}

/// D3D11CreateDeviceAndSwapChain, the one entry point.  Outputs are
/// nulled on every failure they can be written through, as COM asks.
fn dx_create(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    let (swap_out, device_out, context_out) = (a[8], a[9], a[11]);
    let fail = |hr: u64| {
        for at in [swap_out, device_out, context_out] {
            dx_out(process, at, 0);
        }
        hr
    };
    if [swap_out, device_out, context_out]
        .iter()
        .any(|&at| at == 0 || !range_ok(process, at, 8, true))
        || (a[10] != 0 && !range_ok(process, a[10], 4, true))
    {
        // This subset requires all three objects it makes; the real
        // entry point's optional outputs are named in the README.
        return fail(E_POINTER);
    }
    if dx().owner.is_some_and(|owner| owner != process) {
        // The other running program holds the one DirectX
        // device; refused whole, its device untouched.
        return fail(DXGI_ERROR_INVALID_CALL);
    }
    if dx().objects[DX_DEVICE].used {
        return fail(DXGI_ERROR_INVALID_CALL); // one device, honestly
    }
    if a[0] != 0 || a[2] != 0 || a[3] as u32 != 0 || a[6] as u32 != 7 {
        return fail(E_INVALIDARG); // adapter, software, flags, SDK 7
    }
    if a[1] as u32 != 1 {
        return fail(DXGI_ERROR_UNSUPPORTED); // HARDWARE only, no WARP
    }
    let levels = a[5] as u32;
    if levels > 8 || (levels == 0 && a[4] != 0) {
        return fail(E_INVALIDARG);
    }
    if levels > 0 {
        let mut bytes = [0u8; 32];
        if !copy_from_user(process, a[4], &mut bytes[..levels as usize * 4]) {
            return fail(E_POINTER);
        }
        if !(0..levels as usize).any(|i| dword(&bytes, i * 4) == D3D_FEATURE_LEVEL_9_1) {
            return fail(E_INVALIDARG); // 9_1 is the only token here
        }
    }
    // DXGI_SWAP_CHAIN_DESC, x64, 72 bytes.
    let mut desc = [0u8; 72];
    if a[7] == 0 || !copy_from_user(process, a[7], &mut desc) {
        return fail(E_POINTER);
    }
    if word(&desc, 48) != HWND || !state.gui.exists {
        return fail(E_INVALIDARG); // the program's real window
    }
    let (screen_width, screen_height) = gpu::screen_size();
    let (width, height) = (dword(&desc, 0), dword(&desc, 4));
    if width != screen_width
        || height != screen_height
        || dword(&desc, 8) != 0 // refresh rate: unspecified, unread
        || dword(&desc, 12) != 0
        || dword(&desc, 16) != DXGI_FORMAT_B8G8R8X8_UNORM
        || dword(&desc, 20) != 0 // scanline ordering
        || dword(&desc, 24) != 0 // scaling
        || dword(&desc, 28) != 1 // samples
        || dword(&desc, 32) != 0 // quality
        || dword(&desc, 36) != DXGI_USAGE_RENDER_TARGET_OUTPUT
        || dword(&desc, 40) != 1 // one buffer
        || dword(&desc, 56) != 0 // fullscreen: VirtIO 2D cannot window
        || dword(&desc, 60) != 1 // SEQUENTIAL: contents are kept
        || dword(&desc, 64) != 0
    // flags
    {
        return fail(E_INVALIDARG);
    }
    if !gpu::status().present {
        return fail(DXGI_ERROR_UNSUPPORTED); // GOP: no GPU, no claim
    }
    let context = dx_gpu(process, gpu::OP_OPEN, dx_args(&[]));
    if context <= 0 {
        return fail(if context == -2 {
            DXGI_ERROR_UNSUPPORTED
        } else if context == -4 {
            E_OUTOFMEMORY
        } else {
            E_FAIL
        });
    }
    let back = dx_gpu(
        process,
        gpu::OP_CREATE,
        dx_args(&[context as u64, width as u64, height as u64, 2]),
    );
    if back <= 0 {
        dx_gpu(process, gpu::OP_CLOSE, dx_args(&[context as u64]));
        return fail(if back == -4 { E_OUTOFMEMORY } else { E_FAIL });
    }
    dx().owner = Some(process);
    dx().context = context;
    dx().hwnd = HWND;
    dx().presents = 0;
    dx().swap_windowed = false;
    dx().swap_format = DXGI_FORMAT_B8G8R8X8_UNORM;
    dx().swap_buffers = 1;
    dx().swap_effect = 1;
    dx().swap_flags = 0;
    dx().back_buffer = DX_TEXTURES;
    let device = dx_make(process, DX_DEVICE, 0, width, height);
    let immediate = dx_make(process, DX_CONTEXT, 0, 0, 0);
    dx_make(process, DX_TEXTURES, back, width, height);
    dx().objects[DX_TEXTURES].bind = D3D11_BIND_RENDER_TARGET;
    let swap = dx_make(process, DX_SWAP, 0, width, height);
    // The references children hold: context, texture and swap chain
    // each keep the device alive; the swap chain holds its buffer.
    dx().objects[DX_DEVICE].refs = 4;
    dx_out(process, swap_out, swap);
    dx_out(process, device_out, device);
    dx_out(process, context_out, immediate);
    if a[10] != 0 {
        copy_to_user(process, a[10], &D3D_FEATURE_LEVEL_9_1.to_le_bytes());
    }
    serial::write(b"dx: D3D11 device+context+fullscreen swap chain ");
    serial::num(width as u64);
    serial::write(b"x");
    serial::num(height as u64);
    serial::write(b" B8G8R8X8 on a VirtIO-GPU context, feature token 9_1\n");
    S_OK
}


/// D3D11CreateDevice, the device without a swap chain: the
/// shape GPUI-style programs start from, then ask the DXGI
/// factory for a windowed swap chain on their own window.
/// Same device rules as the combined entry point: HARDWARE
/// only (the VirtIO-GPU context, CPU rasterizer -- no real GPU
/// rendering is claimed), feature token 9_1, SDK 7, one device
/// held by one program.  Outputs may be NULL where Direct3D
/// allows it; the ones given are nulled on failure.
fn dx_create_device(process: usize, a: &[u64; 12]) -> u64 {
    // (adapter, driver, software, flags, levels, count, sdk,
    //  device out, level out, context out)
    let (device_out, level_out, context_out) = (a[7], a[8], a[9]);
    let fail = |hr: u64| {
        for at in [device_out, context_out] {
            dx_out(process, at, 0);
        }
        hr
    };
    if [device_out, context_out].iter()
        .any(|&at| at != 0 && !range_ok(process, at, 8, true))
        || (level_out != 0 && !range_ok(process, level_out, 4, true))
    {
        return fail(E_POINTER);
    }
    if dx().owner.is_some_and(|owner| owner != process) {
        return fail(DXGI_ERROR_INVALID_CALL);
    }
    if dx().objects[DX_DEVICE].used {
        return fail(DXGI_ERROR_INVALID_CALL); // one device, honestly
    }
    if a[0] != 0 || a[2] != 0 || a[3] as u32 != 0 || a[6] as u32 != 7 {
        return fail(E_INVALIDARG);
    }
    if a[1] as u32 != 1 {
        return fail(DXGI_ERROR_UNSUPPORTED); // HARDWARE only, no WARP
    }
    let levels = a[5] as u32;
    if levels > 8 || (levels == 0 && a[4] != 0) {
        return fail(E_INVALIDARG);
    }
    if levels > 0 {
        let mut bytes = [0u8; 32];
        if !copy_from_user(process, a[4], &mut bytes[..levels as usize * 4]) {
            return fail(E_POINTER);
        }
        if !(0..levels as usize)
            .any(|i| dword(&bytes, i * 4) == D3D_FEATURE_LEVEL_9_1)
        {
            return fail(E_INVALIDARG);
        }
    }
    if !gpu::status().present {
        return fail(DXGI_ERROR_UNSUPPORTED);
    }
    let context = dx_gpu(process, gpu::OP_OPEN, dx_args(&[]));
    if context <= 0 {
        return fail(if context == -2 {
            DXGI_ERROR_UNSUPPORTED
        } else if context == -4 {
            E_OUTOFMEMORY
        } else {
            E_FAIL
        });
    }
    dx().owner = Some(process);
    dx().context = context;
    dx().hwnd = HWND;
    dx().presents = 0;
    let device = dx_make(process, DX_DEVICE, 0, 0, 0);
    let immediate = dx_make(process, DX_CONTEXT, 0, 0, 0);
    // The context holds the device; the caller holds both.
    dx().objects[DX_DEVICE].refs = 2;
    if device_out != 0 {
        dx_out(process, device_out, device);
    } else {
        dx_release(process, DX_DEVICE);
    }
    if context_out != 0 {
        dx_out(process, context_out, immediate);
    } else {
        dx_release(process, DX_CONTEXT);
    }
    if level_out != 0 {
        copy_to_user(process, level_out,
                     &D3D_FEATURE_LEVEL_9_1.to_le_bytes());
    }
    serial::write(b"dx: D3D11 device+context without swap chain, feature token 9_1\n");
    S_OK
}

fn dx_texture_desc(object: &DxObject) -> [u8; 44] {
    let mut desc = [0u8; 44];
    let mut put = |at: usize, value: u32| desc[at..at + 4].copy_from_slice(&value.to_le_bytes());
    put(0, object.width);
    put(4, object.height);
    put(8, object.mips); // mip levels
    put(12, 1); // array size
    put(16, if object.format != 0 { object.format } else { DXGI_FORMAT_B8G8R8X8_UNORM });
    put(20, 1); // samples
    put(28, object.usage);
    put(32, object.bind);
    put(36, object.cpu);
    put(40, object.misc);
    desc
}

fn dx_create_texture(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) {
        return E_POINTER;
    }
    if a[3] == 0 || !range_ok(process, a[3], 8, true) {
        return E_POINTER;
    }
    dx_out(process, a[3], 0);
    let mut desc = [0u8; 44];
    if a[1] == 0 || !copy_from_user(process, a[1], &mut desc) {
        return E_POINTER;
    }
    let (width, height) = (dword(&desc, 0), dword(&desc, 4));
    let (usage, bind, cpu) = (dword(&desc, 28), dword(&desc, 32), dword(&desc, 36));
    // DEFAULT as before, or STAGING exactly as Direct3D shapes it:
    // no bind flags, CPU read and/or write and nothing else, no
    // initial data, small enough for the one Map arena whole.
    // IMMUTABLE and DYNAMIC stay refused.
    if matches!(dword(&desc, 16), DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_D24_UNORM_S8_UINT) {
        if dword(&desc,8)!=1||dword(&desc,12)!=1||dword(&desc,20)!=1||dword(&desc,24)!=0||dword(&desc,40)!=0
            || usage!=0||bind!=D3D11_BIND_DEPTH_STENCIL||cpu!=0||a[2]!=0
            || width==0||height==0||width>2048||height>2048
            || width as u64*height as u64>1024*1024 { return E_INVALIDARG; }
        let Some(slot)=(DX_DEPTHS..DX_DSVS).find(|&s|!dx().objects[s].used) else { return E_OUTOFMEMORY; };
        dx_depth_data(slot)[..width as usize*height as usize].fill(65536);
        dx_stencil_data(slot)[..width as usize*height as usize].fill(0);
        let at=dx_make(process,slot,0,width,height); dx().objects[slot].bind=bind;
        dx().objects[slot].format=dword(&desc,16); dx_addref(DX_DEVICE); dx_out(process,a[3],at);
        serial::write(if dword(&desc,16)==DXGI_FORMAT_D24_UNORM_S8_UINT { b"dx: D24_UNORM_S8_UINT depth-stencil texture " } else { b"dx: D32_FLOAT depth texture " });
        serial::num(width as u64); serial::write(b"x"); serial::num(height as u64);
        serial::write(b" kernel-held CPU depth\n"); return S_OK;
    }
    let format = dword(&desc, 16);
    let shape = match usage {
        // DEFAULT: any combination of shader-resource, render
        // target and unordered access.  A UAV texture is at
        // most 512x512, the bound its rollback snapshot and
        // texel access are proved against.  The typed formats
        // (R8G8B8A8_UNORM, R32_FLOAT, R32_UINT) exist for typed
        // UAV load/store alone; sampling or rendering them
        // would need byte orders this file does not claim, so
        // any other bind on them is refused whole.
        0 => bind & !0xa8 == 0
            && cpu == 0
            && (bind & D3D11_BIND_UNORDERED_ACCESS == 0
                || (width > 0 && height > 0 && width <= 512 && height <= 512))
            && (matches!(format, 87 | DXGI_FORMAT_B8G8R8X8_UNORM)
                || (matches!(format, 28 | 41 | 42)
                    && bind == D3D11_BIND_UNORDERED_ACCESS)),
        D3D11_USAGE_STAGING => {
            bind == 0
                && cpu != 0
                && cpu & !(D3D11_CPU_ACCESS_READ | D3D11_CPU_ACCESS_WRITE) == 0
                && a[2] == 0
                && (width as u64)
                    .checked_mul(height as u64)
                    .and_then(|pixels| pixels.checked_mul(4))
                    .is_some_and(|bytes| bytes > 0 && bytes <= pe::COM_MAP_PAGES * 4096)
        }
        _ => false,
    };
    // A mip chain (MipLevels 0 means the full chain, as Direct3D
    // shapes it) is a shader-resource texture at most 256x256:
    // level 0 on the VirtIO resource, the rest kernel-held.
    // Render-target, staging and unbound chains stay refused.
    let mips = if dword(&desc, 8) == 0 { dx_full_mips(width, height) } else { dword(&desc, 8) };
    // D3D11_RESOURCE_MISC_GENERATE_MIPS (1) is the one misc flag
    // meant here, and only in Direct3D's own shape: a default
    // shader-resource + render-target chain the context can
    // generate levels for.  Any other misc flag stays refused.
    let misc = dword(&desc, 40);
    let generate = misc == 1 && usage == 0 && bind == 0x28 && mips > 1;
    let chain = mips == 1 && dword(&desc, 8) == 1 && misc == 0
        || (usage == 0 && (bind == 0x8 && misc == 0 || generate)
            && width > 0 && height > 0
            && width <= 256 && height <= 256 && mips <= dx_full_mips(width, height));
    if !chain
        || dword(&desc, 12) != 1
        || !matches!(format, 28 | 41 | 42 | 87 | DXGI_FORMAT_B8G8R8X8_UNORM)
        || dword(&desc, 20) != 1
        || dword(&desc, 24) != 0
        || !shape
    {
        return E_INVALIDARG;
    }
    let Some(slot) = (DX_TEXTURES..DX_VIEWS).find(|&s| !dx().objects[s].used) else {
        return E_OUTOFMEMORY;
    };
    let mut initial = [0u8; 16];
    // One D3D11_SUBRESOURCE_DATA per mip level, every level proved
    // whole (pitch and bytes in the process) before anything is made.
    let mut levels = [(0u64, 0u32); 9];
    if a[2] != 0 {
        // A generate-mips texture takes level 0 alone; the rest
        // of the chain is the context's to generate.
        for level in 0..if generate { 1 } else { mips } {
            let mut one = [0u8; 16];
            if !copy_from_user(process, a[2] + level as u64 * 16, &mut one) {
                return E_POINTER;
            }
            if level == 0 { initial = one; }
            let (w, h) = dx_mip_dims(width, height, level);
            let pitch = dword(&one, 8);
            if level > 0 && (pitch < w * 4 || word(&one, 0) == 0
                || !range_ok(process, word(&one, 0),
                    (h as u64 - 1) * pitch as u64 + w as u64 * 4, false)) {
                return E_INVALIDARG;
            }
            levels[level as usize] = (word(&one, 0), pitch);
        }
    }
    let resource = dx_gpu(
        process,
        gpu::OP_CREATE,
        dx_args(&[dx().context as u64, width as u64, height as u64, 2]),
    );
    if resource <= 0 {
        return match resource {
            -1 => E_INVALIDARG,
            -4 => E_OUTOFMEMORY,
            _ => E_FAIL,
        };
    }
    if a[2] != 0 {
        // One whole checked upload, within the GPU ABI's own bound;
        // a texture too large to initialise at once is refused and
        // its resource destroyed, never half-made.
        let pitch = dword(&initial, 8) as u64;
        let length = (height.saturating_sub(1) as u64)
            .saturating_mul(pitch)
            .saturating_add(width as u64 * 4);
        let sent = dx_gpu(
            process,
            gpu::OP_UPLOAD,
            dx_args(&[
                dx().context as u64,
                resource as u64,
                word(&initial, 0),
                length,
                0,
                0,
                width as u64,
                height as u64,
                pitch,
            ]),
        );
        if sent != 0 {
            dx_gpu(
                process,
                gpu::OP_DESTROY,
                dx_args(&[dx().context as u64, resource as u64]),
            );
            return if sent == -6 { E_POINTER } else { E_INVALIDARG };
        }
    }
    let at = dx_make(process, slot, resource, width, height);
    dx().objects[slot].bind = bind;
    dx().objects[slot].format = dword(&desc, 16);
    dx().objects[slot].usage = usage;
    dx().objects[slot].cpu = cpu;
    dx().objects[slot].mips = mips;
    dx().objects[slot].misc = misc;
    if mips > 1 {
        dx_mip_data(slot).fill(0);
        if a[2] != 0 && !generate {
            for level in 1..mips {
                let (w, h) = dx_mip_dims(width, height, level);
                let (from, pitch) = levels[level as usize];
                let at = dx_mip_offset(width, height, level);
                for y in 0..h as usize {
                    let mut row = [0u8; 1024];
                    copy_from_user(process, from + y as u64 * pitch as u64,
                                   &mut row[..w as usize * 4]);
                    dx_mip_data(slot)[at + y * w as usize * 4..at + (y + 1) * w as usize * 4]
                        .copy_from_slice(&row[..w as usize * 4]);
                }
            }
        }
    }
    dx_addref(DX_DEVICE);
    dx_out(process, a[3], at);
    serial::write(b"dx: Texture2D ");
    serial::num(width as u64);
    serial::write(b"x");
    serial::num(height as u64);
    serial::write(b" mips=");
    serial::num(mips as u64);
    serial::write(if usage == D3D11_USAGE_STAGING {
        b" B8G8R8X8 STAGING, a real VirtIO-GPU resource\n"
    } else {
        b" B8G8R8X8, a real VirtIO-GPU resource\n"
    });
    S_OK
}

/// UpdateSubresource is void in Direct3D, so a refusal is a whole
/// no-op and a bounded serial line -- never a partial upload, which
/// the GPU door already guarantees, and never a fake HRESULT.
fn dx_update(process: usize, a: &[u64; 12]) -> u64 {
    let refused = |why: &[u8]| {
        if dx().refusals_logged < 32 {
            dx().refusals_logged += 1;
            serial::write(b"dx: UpdateSubresource refused: ");
            serial::write(why);
            serial::write(b"\n");
        }
        0
    };
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return refused(b"not the immediate context");
    }
    if let Some(slot) = dx_buffer(process, a[1]) {
        return dx_update_buffer(process, a, slot);
    }
    let Some(slot) = dx_object(process, a[1]).filter(|s| (DX_TEXTURES..DX_VIEWS).contains(s)) else {
        return refused(b"not a live texture or buffer");
    };
    if dx().objects[slot].usage == D3D11_USAGE_STAGING || dx().mapped == slot {
        return refused(b"a staging or mapped texture");
    }
    let object = dx().objects[slot];
    if a[2] as u32 >= object.mips {
        return refused(b"a subresource past the mip chain");
    }
    if a[2] as u32 > 0 {
        // A kernel-held mip level, whole or boxed, checked whole
        // before a byte changes.
        let level = a[2] as u32;
        let (lw, lh) = dx_mip_dims(object.width, object.height, level);
        let (x, y, width, height) = if a[3] == 0 { (0, 0, lw, lh) } else {
            let mut b = [0u8; 24];
            if !copy_from_user(process, a[3], &mut b) { return refused(b"box outside the process"); }
            let (l, t, f, r, bo, ba) = (dword(&b,0), dword(&b,4), dword(&b,8),
                                        dword(&b,12), dword(&b,16), dword(&b,20));
            if f != 0 || ba != 1 || r <= l || bo <= t { return refused(b"empty or three-dimensional box"); }
            (l, t, r - l, bo - t)
        };
        let pitch = a[5] as u32;
        if x + width > lw || y + height > lh || pitch < width * 4 || a[4] == 0
            || !range_ok(process, a[4], (height as u64 - 1) * pitch as u64 + width as u64 * 4, false) {
            return refused(b"mip box, pitch or source outside the bounds");
        }
        let at = dx_mip_offset(object.width, object.height, level);
        for row in 0..height as usize {
            let mut bytes = [0u8; 1024];
            copy_from_user(process, a[4] + row as u64 * pitch as u64, &mut bytes[..width as usize * 4]);
            let to = at + ((y as usize + row) * lw as usize + x as usize) * 4;
            dx_mip_data(slot)[to..to + width as usize * 4].copy_from_slice(&bytes[..width as usize * 4]);
        }
        serial::write(b"dx: mip level "); serial::num(level as u64);
        serial::write(b" updated, kernel-held\n");
        return 0;
    }
    let (x, y, width, height) = if a[3] == 0 {
        (0, 0, object.width, object.height)
    } else {
        let mut b = [0u8; 24]; // D3D11_BOX
        if !copy_from_user(process, a[3], &mut b) {
            return refused(b"box outside the process");
        }
        let (left, top, front, right, bottom, back) = (
            dword(&b, 0),
            dword(&b, 4),
            dword(&b, 8),
            dword(&b, 12),
            dword(&b, 16),
            dword(&b, 20),
        );
        if front != 0 || back != 1 || right <= left || bottom <= top {
            return refused(b"empty or three-dimensional box");
        }
        (left, top, right - left, bottom - top)
    };
    let pitch = a[5] as u32 as u64;
    let length = (height.saturating_sub(1) as u64)
        .saturating_mul(pitch)
        .saturating_add(width as u64 * 4);
    let sent = dx_gpu(
        process,
        gpu::OP_UPLOAD,
        dx_args(&[
            dx().context as u64,
            object.gpu as u64,
            a[4],
            length,
            x as u64,
            y as u64,
            width as u64,
            height as u64,
            pitch,
        ]),
    );
    if sent == 0 {
        0
    } else {
        refused(match sent {
            -6 => b"source outside the process",
            -1 => b"box, pitch or size outside the bounds",
            _ => b"the GPU refused it",
        })
    }
}


/// IDXGISwapChain::ResizeBuffers(buffer count, width, height,
/// format, flags): the back buffer is remade at the new size
/// (zero means the window client size, zero count/format keep
/// theirs), the old GPU resource destroyed after the new one
/// exists.  Views over the buffer keep naming it and draw at
/// its new size.  Fullscreen chains keep the display size.
fn dx_swap_resize(process: usize, state: &mut State, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_SWAP) {
        return E_POINTER;
    }
    let back = dx().back_buffer;
    if back == DX_NONE || !dx().swap_windowed {
        serial::write(b"dx: ResizeBuffers refused, only the windowed chain resizes\n");
        return E_INVALIDARG;
    }
    if dx().objects[DXGI_SURFACE].used
        && dx().gfx.surface.texture == back
        && (dx().gfx.surface.mapped
            || (dx().objects[D2D_SURFACE_TARGET].used
                && dx().gfx.surface_target.kind == GFX_TARGET_SURFACE
                && dx().gfx.surface_target.drawing))
    {
        serial::write(b"dx: ResizeBuffers refused, the back-buffer surface is mapped or drawing; Unmap/EndDraw first\n");
        return E_INVALIDARG;
    }
    let buffers = a[1] as u32;
    let format = a[4] as u32;
    if buffers > 2 || a[5] as u32 != 0
        || !matches!(format, 0 | 87 | DXGI_FORMAT_B8G8R8X8_UNORM)
    {
        return E_INVALIDARG;
    }
    let (mut width, mut height) = (a[2] as u32, a[3] as u32);
    if width == 0 {
        width = client_w_of(&state.gui).clamp(1, GUI_BITMAP_STRIDE as i32) as u32;
    }
    if height == 0 {
        height = client_h_of(&state.gui).clamp(1, GUI_BITMAP_H as i32) as u32;
    }
    if width > GUI_BITMAP_STRIDE as u32 || height > GUI_BITMAP_H as u32 {
        return E_INVALIDARG;
    }
    let resource = dx_gpu(
        process,
        gpu::OP_CREATE,
        dx_args(&[dx().context as u64, width as u64, height as u64, 2]),
    );
    if resource <= 0 {
        return if resource == -4 { E_OUTOFMEMORY } else { E_FAIL };
    }
    let old = dx().objects[back].gpu;
    dx().objects[back].gpu = resource;
    dx().objects[back].width = width;
    dx().objects[back].height = height;
    if format != 0 {
        dx().objects[back].format = format;
        dx().swap_format = format;
    }
    if buffers != 0 {
        dx().swap_buffers = buffers;
    }
    dx().objects[DX_SWAP].width = width;
    dx().objects[DX_SWAP].height = height;
    if dx().objects[DXGI_SURFACE].used
        && dx().gfx.surface.texture == back
    {
        // The surface follows its texture: new size/format, pool
        // cleared (the remade backing is not the old picture).
        dx().gfx.surface.w = width as i32;
        dx().gfx.surface.h = height as i32;
        dx().gfx.surface.format = dx().objects[back].format;
        dx().gfx.surface.dirty = false;
        let pool = unsafe { &mut *ptr::addr_of_mut!(GFX_SURFACE_PIXELS) };
        for y in 0..height as usize {
            let at = y * GFX_SURFACE_MAX_W as usize * 4;
            pool[at..at + width as usize * 4].fill(0);
        }
        if dx().objects[D2D_SURFACE_TARGET].used
            && dx().gfx.surface_target.kind == GFX_TARGET_SURFACE
        {
            dx().gfx.surface_target.pixel_w = width as i32;
            dx().gfx.surface_target.pixel_h = height as i32;
            dx().gfx.surface_target.pixel_format = dx().objects[back].format;
        }
    }
    if old > 0 {
        dx_gpu(process, gpu::OP_DESTROY,
               dx_args(&[dx().context as u64, old as u64]));
    }
    serial::write(b"dx: windowed swap chain resized ");
    serial::num(width as u64);
    serial::write(b"x");
    serial::num(height as u64);
    serial::write(b"\n");
    S_OK
}

fn dx_call(process: usize, state: &mut State, operation: u64, a: &[u64; 12]) -> u64 {
    if operation == 70 {
        return dx_create(process, state, a);
    }
    if operation == 99 {
        return dx_create_device(process, a);
    }
    if operation == 848 {
        return dx_swap_resize(process, state, a);
    }
    if operation == 849 {
        if dx_object(process, a[0]) != Some(DX_SWAP) {
            return E_POINTER;
        }
        serial::write(b"dx: SetFullscreenState refused, no display mode switch in Flow\n");
        return E_NOTIMPL;
    }
    if (400..=428).contains(&operation) || (operation >= 500 && !(852..=878).contains(&operation)) {
        return gfx_call(process, state, operation, a);
    }
    if dx().owner != Some(process) {
        // COM objects live at the same addresses in both
        // programs; without this gate a forged header in the
        // other program could name this one's device.  It
        // cannot: only the owner ever reaches the objects.
        return E_POINTER;
    }
    match operation {
        100 => {
            // QueryInterface(riid, out), the COM contract whole.
            let Some(slot) = dx_object(process, a[0]) else {
                return E_POINTER;
            };
            if a[2] == 0 || !range_ok(process, a[2], 8, true) {
                return E_POINTER;
            }
            dx_out(process, a[2], 0);
            let Some(iid) = dx_iid(process, a[1]) else {
                return E_POINTER;
            };
            // A D3D11 texture also answers as its DXGI surface:
            // the one bounded surface, sized from the texture.
            if iid == IID_DXGI_SURFACE
                && (DX_TEXTURES..DX_VIEWS).contains(&slot)
            {
                return gfx_surface_from_texture(process, slot, a[2]);
            }
            if !dx_supports(slot, &iid) {
                return E_NOINTERFACE;
            }
            dx_addref(slot);
            dx_out(process, a[2], dx_address(slot));
            S_OK
        }
        101 => dx_object(process, a[0]).map_or(0, |s| dx_addref(s) as u64),
        102 => dx_object(process, a[0]).map_or(0, |s| dx_release(process, s) as u64),
        103 => {
            if dx_object(process, a[0]).is_some() {
                E_NOTIMPL
            } else {
                E_POINTER
            }
        }
        104 => dx_create_texture(process, a),
        105..=107 => {
            if dx_object(process, a[0]) != Some(DX_DEVICE) {
                return 0;
            }
            match operation {
                105 => D3D_FEATURE_LEVEL_9_1 as u64,
                106 => 0,  // creation flags: none were accepted
                _ => S_OK, // not removed while it answers
            }
        }
        108 => {
            // GetImmediateContext: void, one new reference.  A
            // context released whole is made again, as Direct3D's
            // immediate context can always be asked for.
            if dx_object(process, a[0]) != Some(DX_DEVICE) || a[1] == 0 {
                return 0;
            }
            if !dx().objects[DX_CONTEXT].used {
                dx_make(process, DX_CONTEXT, 0, 0, 0);
                dx_addref(DX_DEVICE);
            } else {
                dx_addref(DX_CONTEXT);
            }
            dx_out(process, a[1], dx_address(DX_CONTEXT));
            0
        }
        109 => {
            // ID3D11DeviceChild::GetDevice: void, one new reference.
            let Some(slot) = dx_object(process, a[0]) else {
                return 0;
            };
            if slot == DX_DEVICE || slot == DX_SWAP || a[1] == 0 {
                return 0;
            }
            dx_addref(DX_DEVICE);
            dx_out(process, a[1], dx_address(DX_DEVICE));
            0
        }
        110 => dx_update(process, a),
        111 => 0,       // Flush: transfers are synchronous, none pending
        112 | 113 => 0, // immediate context, no flags
        114 => {
            let Some(slot) = dx_object(process, a[0])
                .filter(|s| (DX_TEXTURES..DX_VIEWS).contains(s) || (DX_BUFFERS..DX_LAYOUTS).contains(s) || (DX_DEPTHS..DX_DSVS).contains(s))
            else {
                return 0;
            };
            // D3D11_RESOURCE_DIMENSION: BUFFER 1, TEXTURE2D 3.
            let dimension: u32 = if (DX_BUFFERS..DX_LAYOUTS).contains(&slot) { 1 } else { 3 };
            copy_to_user(process, a[1], &dimension.to_le_bytes());
            0
        }
        115 => {
            if let Some(slot) = dx_object(process, a[0])
                .filter(|s| (DX_TEXTURES..DX_VIEWS).contains(s) || (DX_BUFFERS..DX_LAYOUTS).contains(s) || (DX_DEPTHS..DX_DSVS).contains(s))
            {
                dx().objects[slot].eviction = a[1] as u32;
            }
            0
        }
        116 => dx_object(process, a[0])
            .filter(|s| (DX_TEXTURES..DX_VIEWS).contains(s) || (DX_BUFFERS..DX_LAYOUTS).contains(s) || (DX_DEPTHS..DX_DSVS).contains(s))
            .map_or(0, |s| dx().objects[s].eviction as u64),
        117 => {
            let Some(slot) = dx_object(process, a[0]).filter(|s| (DX_TEXTURES..DX_VIEWS).contains(s)||(DX_DEPTHS..DX_DSVS).contains(s)) else {
                return 0;
            };
            let desc = dx_texture_desc(&dx().objects[slot]);
            copy_to_user(process, a[1], &desc);
            0
        }
        118 => {
            // IDXGIDeviceSubObject::GetDevice(riid, out)
            if dx_object(process, a[0]) != Some(DX_SWAP)
                || a[2] == 0
                || !range_ok(process, a[2], 8, true)
            {
                return E_POINTER;
            }
            dx_out(process, a[2], 0);
            let Some(iid) = dx_iid(process, a[1]) else {
                return E_POINTER;
            };
            if iid != IID_DEVICE && iid != IID_IUNKNOWN {
                return E_NOINTERFACE;
            }
            dx_addref(DX_DEVICE);
            dx_out(process, a[2], dx_address(DX_DEVICE));
            S_OK
        }
        119 => {
            // Present(sync interval, flags): no vsync in this driver
            // and no flags honoured, so both must say so.
            if dx_object(process, a[0]) != Some(DX_SWAP) {
                return E_POINTER;
            }
            if a[1] as u32 > 4 || a[2] as u32 != 0 {
                // Sync interval is accepted and not waited out:
                // this driver has no vsync to wait for, and no
                // present flags are honoured.
                return E_INVALIDARG;
            }
            let back = dx().back_buffer;
            if back == DX_NONE {
                return E_FAIL;
            }
            if dx().objects[DXGI_SURFACE].used
                && dx().gfx.surface.texture == back
                && dx().gfx.surface.dirty
                && !gfx_surface_flush(process)
            {
                return E_FAIL;
            }
            if dx().swap_windowed {
                // Present into the program's own window: the
                // back buffer's pixels (the VirtIO-GPU guest
                // backing every clear/draw went through) copy
                // into the window client bitmap the compositor
                // shows, cropped or glass-padded to the client
                // size.  CPU copy, honestly: no GPU scanout of
                // a window exists here.
                let object = dx().objects[back];
                let (bw, bh) = (object.width as usize,
                                object.height as usize);
                let cw = client_w_of(&state.gui)
                    .clamp(0, GUI_BITMAP_STRIDE as i32) as usize;
                let ch = client_h_of(&state.gui)
                    .clamp(0, GUI_BITMAP_H as i32) as usize;
                let copied = gpu::visit_program_resource(
                    process, dx().context as u64,
                    object.gpu as u64, false, &|bytes| {
                        let pixels = gfx_surface();
                        for y in 0..ch {
                            for x in 0..cw {
                                let at = y * GUI_BITMAP_STRIDE + x;
                                if x < bw && y < bh {
                                    let i = (y * bw + x) * 4;
                                    pixels[at] = 0xff00_0000
                                        | (bytes[i + 2] as u32) << 16
                                        | (bytes[i + 1] as u32) << 8
                                        | bytes[i] as u32;
                                } else {
                                    pixels[at] = 0;
                                }
                            }
                        }
                        true
                    });
                if copied != 0 {
                    return E_FAIL;
                }
                state.gui.bitmap_w = cw as i32;
                state.gui.bitmap_h = ch as i32;
                state.gui.generation += 1;
                dx().presents += 1;
                serial::write(b"dx: windowed swap chain presented into program window, count=");
                serial::num(dx().presents as u64);
                serial::write(b"\n");
                return S_OK;
            }
            match dx_gpu(
                process,
                gpu::OP_PRESENT,
                dx_args(&[dx().context as u64, dx().objects[back].gpu as u64]),
            ) {
                0 => {
                    dx().presents += 1;
                    serial::write(b"dx: swap chain presented, count=");
                    serial::num(dx().presents as u64);
                    serial::write(b"\n");
                    S_OK
                }
                -7 => DXGI_STATUS_OCCLUDED, // the lock screen's screen
                _ => E_FAIL,
            }
        }
        120 => {
            // GetBuffer(0, riid, out): the one back buffer, AddRefed.
            if dx_object(process, a[0]) != Some(DX_SWAP)
                || a[3] == 0
                || !range_ok(process, a[3], 8, true)
            {
                return E_POINTER;
            }
            dx_out(process, a[3], 0);
            if a[1] as u32 != 0 {
                return E_INVALIDARG;
            }
            let Some(iid) = dx_iid(process, a[2]) else {
                return E_POINTER;
            };
            let back = dx().back_buffer;
            if back == DX_NONE {
                return E_NOINTERFACE;
            }
            if iid == IID_DXGI_SURFACE {
                return gfx_surface_from_texture(process, back, a[3]);
            }
            if !dx_supports(back, &iid) {
                return E_NOINTERFACE;
            }
            dx_addref(back);
            dx_out(process, a[3], dx_address(back));
            S_OK
        }
        121 => {
            if dx_object(process, a[0]) != Some(DX_SWAP) {
                return E_POINTER;
            }
            if (a[1] != 0 && !range_ok(process, a[1], 4, true))
                || (a[2] != 0 && !range_ok(process, a[2], 8, true))
            {
                return E_POINTER;
            }
            if a[1] != 0 {
                let fullscreen = (!dx().swap_windowed) as u32;
                copy_to_user(process, a[1], &fullscreen.to_le_bytes());
            }
            if a[2] != 0 {
                if dx().objects[DXGI_OUTPUT].used {
                    dx_addref(DXGI_OUTPUT);
                    dx_out(process, a[2], dx_address(DXGI_OUTPUT));
                } else {
                    dx_out(process, a[2], 0);
                }
            }
            S_OK
        }
        122 => {
            if dx_object(process, a[0]) != Some(DX_SWAP) || a[1] == 0 {
                return E_POINTER;
            }
            let object = dx().objects[DX_SWAP];
            let mut desc = [0u8; 72];
            let mut put =
                |at: usize, value: u32| desc[at..at + 4].copy_from_slice(&value.to_le_bytes());
            put(0, object.width);
            put(4, object.height);
            put(16, dx().swap_format);
            put(28, 1);
            put(36, DXGI_USAGE_RENDER_TARGET_OUTPUT);
            put(40, dx().swap_buffers);
            put(56, dx().swap_windowed as u32);
            put(60, dx().swap_effect);
            put(64, dx().swap_flags);
            desc[48..56].copy_from_slice(&dx().hwnd.to_le_bytes());
            if copy_to_user(process, a[1], &desc) {
                S_OK
            } else {
                E_POINTER
            }
        }
        123 => {
            if dx_object(process, a[0]) != Some(DX_SWAP) || a[1] == 0 {
                return E_POINTER;
            }
            if copy_to_user(process, a[1], &dx().presents.to_le_bytes()) {
                S_OK
            } else {
                E_POINTER
            }
        }
        124 => dx_create_rtv(process, a),
        125 => {
            // ID3D11View::GetResource: void, one new reference.
            let Some(view) = dx_view(process, a[0]).or_else(|| dx_object(process,a[0]).filter(|s|(DX_DSVS..DX_DEPTH_STATES).contains(s)||(DX_SRVS..DX_SAMPLERS).contains(s)||(DX_UAVS..DX_GEOMETRY_SHADERS).contains(s))) else {
                return 0;
            };
            if a[1] == 0 || !range_ok(process, a[1], 8, true) {
                return 0;
            }
            let texture = dx().objects[view].resource;
            dx_addref(texture);
            dx_out(process, a[1], dx_address(texture));
            0
        }
        126 => {
            let Some(view)=dx_view(process,a[0]).or_else(||dx_object(process,a[0]).filter(|s|(DX_DSVS..DX_DEPTH_STATES).contains(s)||(DX_SRVS..DX_SAMPLERS).contains(s)||(DX_UAVS..DX_GEOMETRY_SHADERS).contains(s))) else { return 0; };
            if a[1]==0 { return 0; }
            let mut desc=[0u8;24];
            let depth=(DX_DSVS..DX_DEPTH_STATES).contains(&view);
            let vobj=dx().objects[view];
            let buffer_view=(DX_BUFFERS..DX_LAYOUTS).contains(&vobj.resource);
            if buffer_view {
                // Buffer SRV/UAV desc: format, BUFFER (or BUFFEREX
                // for a raw SRV, kept in the view's usage field),
                // first element, element count, flags.
                desc[..4].copy_from_slice(&vobj.format.to_le_bytes());
                desc[4..8].copy_from_slice(&vobj.usage.to_le_bytes());
                desc[8..12].copy_from_slice(&vobj.mip_base.to_le_bytes());
                desc[12..16].copy_from_slice(&vobj.mips.to_le_bytes());
                desc[16..20].copy_from_slice(&vobj.misc.to_le_bytes());
            } else {
                // Texture view desc: the resource's own format,
                // TEXTURE2D (DSV keeps its 3), mip slice/base
                // and count where the view carries them.
                let format=if vobj.format!=0 {vobj.format} else {dx().objects[vobj.resource].format};
                desc[..4].copy_from_slice(&format.to_le_bytes());
                desc[4..8].copy_from_slice(&(if depth {3u32} else {4}).to_le_bytes());
                if view>=DX_SRVS && view<DX_UAVS { desc[8..12].copy_from_slice(&vobj.mip_base.to_le_bytes()); desc[12..16].copy_from_slice(&vobj.mips.to_le_bytes()); }
            }
            copy_to_user(process,a[1],&desc[..if depth||view>=DX_SRVS {24} else {20}]);
            0
        }
        127 => dx_om_set(process, a),
        128 => dx_om_get(process, a),
        129 => dx_rs_set(process, a),
        130 => dx_rs_get(process, a),
        131 => dx_copy_region(process, a),
        132 => dx_copy_resource(process, a),
        133 => dx_clear_rtv(process, a),
        134 => {
            // ClearState: the whole state this context can hold.
            if dx_object(process, a[0]) == Some(DX_CONTEXT) {
                dx_unbind(process);
                dx_unbind_ia(process);
                dx_unbind_shaders(process);
                dx_unbind_states(process);
                dx().viewports = [None; 4]; dx().viewport_count = 0;
            }
            0
        }
        135 => dx_map(process, a),
        136 => dx_unmap(process, a),
        137 => dx_create_buffer(process, a),
        138 => {
            let Some(slot) = dx_buffer(process, a[0]) else {
                return 0;
            };
            let object = dx().objects[slot];
            let mut desc = [0u8; 24]; // D3D11_BUFFER_DESC
            let mut put =
                |at: usize, value: u32| desc[at..at + 4].copy_from_slice(&value.to_le_bytes());
            put(0, object.width); // ByteWidth rides in width
            put(4, object.usage);
            put(8, object.bind);
            put(12, object.cpu);
            put(16, object.misc);
            put(20, object.height); // StructureByteStride rides in height
            copy_to_user(process, a[1], &desc);
            0
        }
        139 => dx_ia_set_vertex(process, a),
        140 => dx_ia_get_vertex(process, a),
        141 => dx_ia_set_index(process, a),
        142 => dx_ia_get_index(process, a),
        143 => dx_ia_set_topology(process, a),
        144 => dx_ia_get_topology(process, a),
        145 => dx_ia_set_layout(process, a),
        146 => dx_ia_get_layout(process, a),
        147 => dx_create_layout(process, a),
        148 => dx_create_shader(process, a, true),
        149 => dx_create_shader(process, a, false),
        150 => dx_set_constant(process, a, 0),
        151 => dx_set_shader(process, a, 1),
        152 => dx_set_shader(process, a, 0),
        153 => dx_draw(process, a, true, false),
        154 => dx_draw(process, a, false, false),
        155 => dx_get_constant(process, a, 0),
        156 => dx_get_shader(process, a, 1),
        157 => dx_get_shader(process, a, 0),
        158 => dx_create_blend(process, a),
        159 => dx_create_raster(process, a),
        160 => dx_om_set_blend(process, a),
        161 => dx_rs_set_state(process, a),
        162 => dx_rs_set_scissor(process, a),
        163 => dx_om_get_blend(process, a),
        164 => dx_rs_get_state(process, a),
        165 => dx_rs_get_scissor(process, a),
        166 => dx_state_desc(process, a),
        167 => dx_create_dsv(process, a),
        168 => dx_create_depth_state(process, a),
        169 => dx_clear_dsv(process, a),
        170 => dx_om_set_depth(process, a),
        171 => dx_om_get_depth(process, a),
        172 => dx_create_srv(process, a),
        173 => dx_create_sampler(process, a),
        174 => dx_ps_set_texture(process, a, true, false),
        175 => dx_ps_set_texture(process, a, false, false),
        176 => dx_ps_get_texture(process, a, true, false),
        177 => dx_ps_get_texture(process, a, false, false),
        178 => dx_draw(process, a, true, true),
        179 => dx_draw(process, a, false, true),
        180 => dx_set_constant(process, a, 1),
        181 => dx_get_constant(process, a, 1),
        852 => dx_generate_mips(process, a),
        853 => dx_create_compute_shader(process, a),
        854 => dx_create_uav(process, a),
        855 => dx_cs_set_shader(process, a),
        856 => dx_cs_set_uav(process, a),
        857 => dx_cs_set_array(process, a, 0),
        858 => dx_cs_set_array(process, a, 1),
        859 => dx_dispatch(process, a),
        860 => dx_clear_uav(process, a, false),
        861 => dx_clear_uav(process, a, true),
        862 => dx_cs_get_shader(process, a),
        863 => dx_cs_get_array(process, a, 2),
        864 => dx_cs_get_array(process, a, 0),
        865 => dx_cs_get_array(process, a, 1),
        866 => dx_cs_set_array(process, a, 3),
        867 => dx_cs_get_array(process, a, 3),
        868 => dx_create_geometry_shader(process, a),
        869 => dx_set_shader(process, a, 2),
        870 => dx_get_shader(process, a, 2),
        871 => dx_set_constant(process, a, 2),
        872 => dx_get_constant(process, a, 2),
        873 => dx_ps_set_texture(process, a, true, true),
        874 => dx_ps_get_texture(process, a, true, true),
        875 => dx_ps_set_texture(process, a, false, true),
        876 => dx_ps_get_texture(process, a, false, true),
        877 => dx_om_set_uav(process, a),
        878 => dx_om_get_uav(process, a),
        _ => E_NOTIMPL,
    }
}

// ---- render-target views, context state, clear and copy ---------------------
//
// The next thing a real Direct3D program does after the swap chain
// exists, and exactly that much: a view of a render-target texture,
// one bound target with no depth-stencil view, one viewport, a
// clear, and copies between textures.  The void context methods
// keep Direct3D's shape: a refusal is a whole no-op and a bounded
// serial line, never a half-changed state and never an invented
// HRESULT.  Nothing here draws: the viewport is checked state a
// program can set and read back, a clear ignores it as Direct3D's
// clear does, and every shader and draw entry stays E_NOTIMPL.

fn dx_refused(what: &[u8], why: &[u8]) -> u64 {
    if dx().refusals_logged < 32 {
        dx().refusals_logged += 1;
        serial::write(b"dx: ");
        serial::write(what);
        serial::write(b" refused: ");
        serial::write(why);
        serial::write(b"\n");
    }
    0
}

fn dx_create_rtv(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) {
        return E_POINTER;
    }
    if a[3] == 0 || !range_ok(process, a[3], 8, true) {
        return E_POINTER;
    }
    dx_out(process, a[3], 0);
    let Some(texture) = dx_texture(process, a[1]) else {
        return E_POINTER;
    };
    let object = dx().objects[texture];
    if object.bind & D3D11_BIND_RENDER_TARGET == 0 {
        return E_INVALIDARG; // not made as a render target
    }
    if a[2] != 0 {
        // D3D11_RENDER_TARGET_VIEW_DESC, 20 bytes: the texture's
        // own format (or UNKNOWN), TEXTURE2D, mip slice 0, and
        // nothing in the rest of the union this subset cannot mean.
        let mut desc = [0u8; 20];
        if !copy_from_user(process, a[2], &mut desc) {
            return E_POINTER;
        }
        if !matches!(dword(&desc, 0), 0) && dword(&desc, 0) != object.format
            || dword(&desc, 4) != 4 // RTV_DIMENSION_TEXTURE2D
            || dword(&desc, 8) != 0 // the one mip slice there is
            || dword(&desc, 12) != 0
            || dword(&desc, 16) != 0
        {
            return E_INVALIDARG;
        }
    }
    let Some(slot) = (DX_VIEWS..DX_BUFFERS).find(|&s| !dx().objects[s].used) else {
        return E_OUTOFMEMORY;
    };
    let at = dx_make(process, slot, 0, object.width, object.height);
    dx().objects[slot].resource = texture;
    dx_addref(texture);
    dx_addref(DX_DEVICE);
    dx_out(process, a[3], at);
    serial::write(b"dx: RenderTargetView ");
    serial::num(object.width as u64);
    serial::write(b"x");
    serial::num(object.height as u64);
    serial::write(b" B8G8R8X8 over a live texture\n");
    S_OK
}

/// A float's bit pattern as a sortable integer, or none for NaN and
/// the infinities.  The kernel keeps no FPU state of its own, so
/// viewport and colour floats are read as the IEEE 754 bits they
/// are, exactly.
fn dx_float_order(bits: u32) -> Option<i64> {
    if bits >> 23 & 0xff == 0xff {
        return None;
    }
    Some(if bits >> 31 != 0 {
        -((bits & 0x7fff_ffff) as i64)
    } else {
        bits as i64
    })
}

/// One float channel to UNORM8, Direct3D's way: clamped to 0..1
/// and rounded to nearest.  NaN is none -- a colour the program
/// cannot have meant refuses the whole clear instead of landing as
/// a guess; the infinities clamp like any other out-of-range value.
fn dx_unorm8(bits: u32) -> Option<u32> {
    let (sign, exponent, fraction) = (bits >> 31, (bits >> 23 & 0xff) as i32, bits & 0x7f_ffff);
    if exponent == 0xff {
        return (fraction == 0).then_some(if sign != 0 { 0 } else { 255 });
    }
    if sign != 0 || exponent == 0 {
        return Some(0); // negative, zero, or a subnormal under 1/510
    }
    let e = exponent - 127;
    if e >= 0 {
        return Some(255);
    }
    let shift = (23 - e) as u32;
    if shift > 32 {
        return Some(0);
    }
    let scaled = (0x80_0000 | fraction) as u64 * 255;
    Some(((scaled + (1u64 << (shift - 1))) >> shift) as u32)
}

fn dx_om_set(process: usize, a: &[u64; 12]) -> u64 {
    let what=b"OMSetRenderTargets";
    if dx_object(process,a[0])!=Some(DX_CONTEXT) { return dx_refused(what,b"not the immediate context"); }
    let count=a[1] as u32; if count>8 { return dx_refused(what,b"more than eight targets"); }
    let dsv=if a[3]==0 {DX_NONE} else { let Some(s)=dx_object(process,a[3]).filter(|s|(DX_DSVS..DX_DEPTH_STATES).contains(s)) else { return dx_refused(what,b"not a live depth-stencil view"); }; s };
    // Every named view is proved before anything changes: live,
    // one underlying texture per slot (the same texture twice is
    // refused whole), and one shared size across the targets and
    // the depth view, as Direct3D requires of an MRT binding.
    // Null gaps stay null.
    let mut views=[DX_NONE;8];
    if count>0 {
        let mut bytes=[0u8;64];
        if a[2]==0||!copy_from_user(process,a[2],&mut bytes[..count as usize*8]) { return dx_refused(what,b"target array outside the process"); }
        for i in 0..count as usize {
            let at=word(&bytes,i*8);
            if at==0 { continue; }
            let Some(v)=dx_view(process,at) else { return dx_refused(what,b"not a live render-target view"); };
            views[i]=v;
        }
    }
    let mut size: Option<(u32,u32)>=None;
    for (i,&view) in views.iter().enumerate() {
        if view==DX_NONE { continue; }
        let object=dx().objects[view];
        if views[..i].iter().any(|&other| other!=DX_NONE && dx().objects[other].resource==object.resource) {
            return dx_refused(what,b"the same texture bound as two targets");
        }
        match size {
            None=>size=Some((object.width,object.height)),
            Some(want) if want!=(object.width,object.height)=>
                return dx_refused(what,b"render target sizes differ"),
            _=>{}
        }
    }
    if let (Some((w,h)),true)=(size,dsv!=DX_NONE) {
        let d=dx().objects[dsv];
        if d.width!=w||d.height!=h { return dx_refused(what,b"depth and target sizes differ"); }
    }
    for slot in views.into_iter().chain([dsv]) { if slot!=DX_NONE { dx_addref(slot); } }
    dx_unbind(process);
    dx().bound_views=views; dx().bound_count=count; dx().bound_dsv=dsv; 0
}

fn dx_om_get(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"OMGetRenderTargets";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let count = a[1] as u32;
    if count > 8
        || (count > 0 && a[2] != 0 && !range_ok(process, a[2], count as u64 * 8, true))
        || (a[3] != 0 && !range_ok(process, a[3], 8, true))
    {
        return dx_refused(what, b"count or output outside the process");
    }
    if count > 0 && a[2] != 0 {
        let mut bytes = [0u8; 64];
        for i in 0..count as usize {
            let view=dx().bound_views[i];
            if view != DX_NONE {
                dx_addref(view); // the caller's new reference
                bytes[i*8..i*8+8].copy_from_slice(&dx_address(view).to_le_bytes());
            }
        }
        copy_to_user(process, a[2], &bytes[..count as usize * 8]);
    }
    if a[3] != 0 {
        let v=if dx().bound_dsv==DX_NONE {0} else {dx_addref(dx().bound_dsv);dx_address(dx().bound_dsv)}; dx_out(process,a[3],v);
    }
    0
}

/// OMSetRenderTargetsAndUnorderedAccessViews: the render
/// targets exactly as OMSetRenderTargets proves them, plus
/// UAV slots 0..3 (the bound this context means; a start past
/// them is refused whole).  Append/consume initial counts
/// other than -1 are refused by name, and one resource may
/// not be a target and a UAV in the same binding.  Pixel
/// UAV execution does not exist here, so the binding is real
/// state a draw hazard-checks, never a pretended write.
fn dx_om_set_uav(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"OMSetRenderTargetsAndUnorderedAccessViews";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let count = a[1] as u32;
    let (uav_start, uav_count) = (a[4] as u32 as usize, a[5] as u32 as usize);
    if count > 8 || uav_start > 4 || uav_count > 4 || uav_start + uav_count > 4 {
        return dx_refused(what, b"targets up to eight, UAV slots 0 to 3 here");
    }
    let dsv = if a[3] == 0 {
        DX_NONE
    } else {
        let Some(s) = dx_object(process, a[3])
            .filter(|s| (DX_DSVS..DX_DEPTH_STATES).contains(s))
        else {
            return dx_refused(what, b"not a live depth-stencil view");
        };
        s
    };
    let mut views = [DX_NONE; 8];
    if count > 0 {
        let mut bytes = [0u8; 64];
        if a[2] == 0
            || !copy_from_user(process, a[2], &mut bytes[..count as usize * 8])
        {
            return dx_refused(what, b"target array outside the process");
        }
        for i in 0..count as usize {
            let at = word(&bytes, i * 8);
            if at == 0 {
                continue;
            }
            let Some(v) = dx_view(process, at) else {
                return dx_refused(what, b"not a live render-target view");
            };
            views[i] = v;
        }
    }
    let mut size: Option<(u32, u32)> = None;
    for (i, &view) in views.iter().enumerate() {
        if view == DX_NONE {
            continue;
        }
        let object = dx().objects[view];
        if views[..i]
            .iter()
            .any(|&o| o != DX_NONE && dx().objects[o].resource == object.resource)
        {
            return dx_refused(what, b"the same texture bound as two targets");
        }
        match size {
            None => size = Some((object.width, object.height)),
            Some(want) if want != (object.width, object.height) => {
                return dx_refused(what, b"render target sizes differ");
            }
            _ => {}
        }
    }
    if let (Some((w, h)), true) = (size, dsv != DX_NONE) {
        let d = dx().objects[dsv];
        if d.width != w || d.height != h {
            return dx_refused(what, b"depth and target sizes differ");
        }
    }
    let mut uavs = [DX_NONE; 4];
    let mut initial = [u32::MAX; 4];
    if uav_count > 0 {
        let mut bytes = [0u8; 32];
        if a[6] == 0 || !copy_from_user(process, a[6], &mut bytes[..uav_count * 8]) {
            return dx_refused(what, b"UAV array outside the process");
        }
        // Initial counts set an append/consume view's hidden
        // counter; -1 keeps it, other views ignore the entry.
        if a[7] != 0 {
            let mut counts = [0u8; 16];
            if !copy_from_user(process, a[7], &mut counts[..uav_count * 4]) {
                return dx_refused(what, b"initial counts outside the process");
            }
            for i in 0..uav_count {
                initial[i] = dword(&counts, i * 4);
            }
        }
        for i in 0..uav_count {
            let at = word(&bytes, i * 8);
            if at == 0 {
                continue;
            }
            let Some(v) = dx_object(process, at)
                .filter(|s| (DX_UAVS..DX_GEOMETRY_SHADERS).contains(s))
            else {
                return dx_refused(what, b"not a live unordered access view");
            };
            let resource = dx().objects[v].resource;
            if views.iter().any(|&rtv| {
                rtv != DX_NONE && dx().objects[rtv].resource == resource
            }) || uavs[..i].iter().any(|&o| {
                o != DX_NONE && dx().objects[o].resource == resource
            }) {
                return dx_refused(what, b"one resource bound as target and UAV");
            }
            uavs[i] = v;
        }
    }
    for slot in views.into_iter().chain([dsv]) {
        if slot != DX_NONE {
            dx_addref(slot);
        }
    }
    dx_unbind(process);
    dx().bound_views = views;
    dx().bound_count = count;
    dx().bound_dsv = dsv;
    for i in 0..uav_count {
        let mut held = dx().om_uav[uav_start + i];
        dx_bind(process, &mut held, uavs[i]);
        dx().om_uav[uav_start + i] = held;
        if uavs[i] != DX_NONE
            && initial[i] != u32::MAX
            && dx().objects[uavs[i]].misc & 6 != 0
        {
            dx().objects[uavs[i]].counter = initial[i];
        }
    }
    0
}

/// OMGetRenderTargetsAndUnorderedAccessViews: the same binding
/// read back whole, each named view with a new reference.
fn dx_om_get_uav(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"OMGetRenderTargetsAndUnorderedAccessViews";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let count = a[1] as u32;
    let (uav_start, uav_count) = (a[4] as u32 as usize, a[5] as u32 as usize);
    if count > 8
        || uav_start > 4
        || uav_count > 4
        || uav_start + uav_count > 4
        || (count > 0 && a[2] != 0 && !range_ok(process, a[2], count as u64 * 8, true))
        || (a[3] != 0 && !range_ok(process, a[3], 8, true))
        || (uav_count > 0 && a[6] != 0 && !range_ok(process, a[6], uav_count as u64 * 8, true))
    {
        return dx_refused(what, b"count or output outside the process");
    }
    if count > 0 && a[2] != 0 {
        let mut bytes = [0u8; 64];
        for i in 0..count as usize {
            let view = dx().bound_views[i];
            if view != DX_NONE {
                dx_addref(view);
                bytes[i * 8..i * 8 + 8].copy_from_slice(&dx_address(view).to_le_bytes());
            }
        }
        copy_to_user(process, a[2], &bytes[..count as usize * 8]);
    }
    if a[3] != 0 {
        let v = if dx().bound_dsv == DX_NONE {
            0
        } else {
            dx_addref(dx().bound_dsv);
            dx_address(dx().bound_dsv)
        };
        dx_out(process, a[3], v);
    }
    if uav_count > 0 && a[6] != 0 {
        let mut bytes = [0u8; 32];
        for i in 0..uav_count {
            let view = dx().om_uav[uav_start + i];
            if view != DX_NONE {
                dx_addref(view);
                bytes[i * 8..i * 8 + 8].copy_from_slice(&dx_address(view).to_le_bytes());
            }
        }
        copy_to_user(process, a[6], &bytes[..uav_count * 8]);
    }
    0
}

fn dx_rs_set(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"RSSetViewports";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let count = a[1] as u32 as usize;
    if count > 4 {
        return dx_refused(what, b"more than four viewports");
    }
    let mut wanted = [None; 4];
    if count > 0 {
        let mut bytes = [0u8; 96];
        if a[2] == 0 || !copy_from_user(process, a[2], &mut bytes[..count * 24]) {
            return dx_refused(what, b"viewports outside the process");
        }
        for slot in 0..count {
            let bits: [u32; 6] = core::array::from_fn(|i| dword(&bytes, slot * 24 + i * 4));
            let mut order = [0i64; 6];
            for (at, &value) in order.iter_mut().zip(bits.iter()) {
                let Some(value) = dx_float_order(value) else {
                    return dx_refused(what, b"a NaN or infinite field");
                };
                *at = value;
            }
            let (one, bound) = (0x3f80_0000i64, 0x4700_0000i64);
            if order[..2].iter().any(|&v| !(-bound..=bound).contains(&v))
                || order[2..4].iter().any(|&v| v <= 0 || v > bound)
                || !(0..=one).contains(&order[4])
                || !(0..=one).contains(&order[5])
                || order[4] > order[5]
            {
                return dx_refused(what, b"origin, size or depth outside the bounds");
            }
            wanted[slot] = Some(bits);
        }
    }
    dx().viewports = wanted;
    dx().viewport_count = count as u32;
    0
}

fn dx_rs_get(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"RSGetViewports";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let mut count = [0u8; 4];
    if a[1] == 0 || !range_ok(process, a[1], 4, true) || !copy_from_user(process, a[1], &mut count) {
        return dx_refused(what, b"count outside the process");
    }
    let capacity = dword(&count, 0);
    if capacity > 16 || (capacity > 0 && a[2] != 0 && !range_ok(process, a[2], capacity as u64 * 24, true)) {
        return dx_refused(what, b"capacity or output outside the bounds");
    }
    copy_to_user(process, a[1], &dx().viewport_count.to_le_bytes());
    if a[2] != 0 {
        for slot in 0..(capacity.min(dx().viewport_count) as usize) {
            if let Some(bits) = dx().viewports[slot] {
                let mut bytes = [0u8; 24];
                for (i, value) in bits.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
                }
                copy_to_user(process, a[2] + slot as u64 * 24, &bytes);
            }
        }
    }
    0
}

fn dx_clear_rtv(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"ClearRenderTargetView";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let Some(view) = dx_view(process, a[1]) else {
        return dx_refused(what, b"not a live render-target view");
    };
    let mut bytes = [0u8; 16];
    if a[2] == 0 || !copy_from_user(process, a[2], &mut bytes) {
        return dx_refused(what, b"colour outside the process");
    }
    let mut channels = [0u32; 4];
    for (i, channel) in channels.iter_mut().enumerate() {
        let Some(value) = dx_unorm8(dword(&bytes, i * 4)) else {
            return dx_refused(what, b"a NaN colour channel");
        };
        *channel = value;
    }
    // B8G8R8X8: the X byte is not alpha, and is written opaque.
    let pixel = 0xff00_0000 | channels[0] << 16 | channels[1] << 8 | channels[2];
    let texture = dx().objects[dx().objects[view].resource];
    if gpu::clear_program_resource(process, dx().context as u64, texture.gpu as u64, pixel) == 0 {
        0
    } else {
        dx_refused(what, b"the GPU refused it")
    }
}

fn dx_copy(
    process: usize,
    what: &[u8],
    destination: usize,
    source: usize,
    dst_x: u32,
    dst_y: u32,
    src_x: u32,
    src_y: u32,
    width: u32,
    height: u32,
) -> u64 {
    let _ = process;
    if dx().mapped == destination || dx().mapped == source {
        return dx_refused(what, b"a mapped texture");
    }
    let (to, from) = (dx().objects[destination], dx().objects[source]);
    if gpu::copy_program_resource(
        process,
        dx().context as u64,
        to.gpu as u64,
        from.gpu as u64,
        dst_x,
        dst_y,
        src_x,
        src_y,
        width,
        height,
    ) == 0
    {
        0
    } else {
        dx_refused(what, b"rectangle outside the resources, or one resource twice")
    }
}

fn dx_copy_resource(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"CopyResource";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    if let (Some(destination), Some(source)) =
        (dx_buffer(process, a[1]), dx_buffer(process, a[2]))
    {
        let (to, from) = (dx().objects[destination], dx().objects[source]);
        if destination == source || to.width != from.width {
            return dx_refused(what, b"different sizes, or one buffer twice");
        }
        return dx_copy_buffer(what, destination, source, 0, 0, from.width);
    }
    let (Some(destination), Some(source)) =
        (dx_texture(process, a[1]), dx_texture(process, a[2]))
    else {
        return dx_refused(what, b"not two live textures or two live buffers");
    };
    let (to, from) = (dx().objects[destination], dx().objects[source]);
    if destination == source || to.width != from.width || to.height != from.height || to.mips != from.mips {
        return dx_refused(what, b"different sizes or mip chains, or one resource twice");
    }
    if from.mips > 1 {
        unsafe {
            let all = &mut *ptr::addr_of_mut!(DX_MIP_DATA);
            all.copy_within(source - DX_TEXTURES..source - DX_TEXTURES + 1, destination - DX_TEXTURES);
        }
    }
    dx_copy(
        process,
        what,
        destination,
        source,
        0,
        0,
        0,
        0,
        from.width,
        from.height,
    )
}

fn dx_copy_region(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"CopySubresourceRegion";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    if let (Some(destination), Some(source)) =
        (dx_buffer(process, a[1]), dx_buffer(process, a[6]))
    {
        if a[2] as u32 != 0 || a[7] as u32 != 0 || a[4] as u32 != 0 || a[5] as u32 != 0 {
            return dx_refused(what, b"a subresource or y/z other than 0");
        }
        if destination == source {
            return dx_refused(what, b"one buffer twice");
        }
        let from = dx().objects[source];
        let (left, width) = if a[8] == 0 {
            (0, from.width)
        } else {
            let mut b = [0u8; 24]; // D3D11_BOX, a byte range here
            if !copy_from_user(process, a[8], &mut b) {
                return dx_refused(what, b"box outside the process");
            }
            let (left, top, front, right, bottom, back) = (
                dword(&b, 0),
                dword(&b, 4),
                dword(&b, 8),
                dword(&b, 12),
                dword(&b, 16),
                dword(&b, 20),
            );
            if top != 0 || bottom != 1 || front != 0 || back != 1 || right <= left {
                return dx_refused(what, b"not a one-row byte range");
            }
            (left, right - left)
        };
        return dx_copy_buffer(what, destination, source, a[3] as u32, left, width);
    }
    let (Some(destination), Some(source)) =
        (dx_texture(process, a[1]), dx_texture(process, a[6]))
    else {
        return dx_refused(what, b"not two live textures or two live buffers");
    };
    if a[2] as u32 != 0 || a[7] as u32 != 0 || a[5] as u32 != 0 {
        return dx_refused(what, b"a subresource or depth other than 0");
    }
    if destination == source {
        return dx_refused(what, b"one resource twice");
    }
    let from = dx().objects[source];
    let (x, y, width, height) = if a[8] == 0 {
        (0, 0, from.width, from.height)
    } else {
        let mut b = [0u8; 24]; // D3D11_BOX
        if !copy_from_user(process, a[8], &mut b) {
            return dx_refused(what, b"box outside the process");
        }
        let (left, top, front, right, bottom, back) = (
            dword(&b, 0),
            dword(&b, 4),
            dword(&b, 8),
            dword(&b, 12),
            dword(&b, 16),
            dword(&b, 20),
        );
        if front != 0 || back != 1 || right <= left || bottom <= top {
            return dx_refused(what, b"empty or three-dimensional box");
        }
        (left, top, right - left, bottom - top)
    };
    dx_copy(
        process,
        what,
        destination,
        source,
        a[3] as u32,
        a[4] as u32,
        x,
        y,
        width,
        height,
    )
}

// ---- staging textures, Map and Unmap -----------------------------------------
//
// The readback and CPU-fill path a real program uses next, bounded
// whole: one staging texture mapped at a time into the process's
// private 1 MiB arena, subresource 0, and the access the texture
// was made with.  Map answers HRESULTs; Unmap is void in Direct3D,
// so its refusals are whole no-ops with a bounded serial line.

fn dx_map(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return E_POINTER;
    }
    if a[5] == 0 || !range_ok(process, a[5], 16, true) {
        return E_POINTER;
    }
    copy_to_user(process, a[5], &[0u8; 16]); // nulled on every failure
    if a[2] as u32 != 0 || !matches!(a[4] as u32, 0 | D3D11_MAP_FLAG_DO_NOT_WAIT) {
        return E_INVALIDARG;
    }
    if let Some(slot) = dx_buffer(process, a[1]) {
        return dx_map_buffer(process, a, slot);
    }
    let Some(slot) = dx_texture(process, a[1]) else {
        return E_POINTER;
    };
    let object = dx().objects[slot];
    // READ 1, WRITE 2, READ_WRITE 3, each against the CPU access
    // the texture was made with.  WRITE_DISCARD and
    // WRITE_NO_OVERWRITE are buffer modes and stay refused for a
    // texture, as does every default texture: staging is the only
    // mappable texture shape.
    let wanted = match a[3] as u32 {
        1 => D3D11_CPU_ACCESS_READ,
        2 => D3D11_CPU_ACCESS_WRITE,
        3 => D3D11_CPU_ACCESS_READ | D3D11_CPU_ACCESS_WRITE,
        _ => return E_INVALIDARG,
    };
    if object.usage != D3D11_USAGE_STAGING || object.cpu & wanted != wanted {
        return E_INVALIDARG;
    }
    if dx().mapped != DX_NONE {
        return DXGI_ERROR_INVALID_CALL; // one mapping, honestly
    }
    let filled = gpu::visit_program_resource(process, dx().context as u64, object.gpu as u64, false, &|bytes| {
        copy_to_user(process, pe::COM_MAP, bytes)
    });
    if filled != 0 {
        return E_FAIL;
    }
    dx().mapped = slot;
    dx().mapped_writable = wanted & D3D11_CPU_ACCESS_WRITE != 0;
    let mut out = [0u8; 16]; // D3D11_MAPPED_SUBRESOURCE
    out[..8].copy_from_slice(&pe::COM_MAP.to_le_bytes());
    out[8..12].copy_from_slice(&(object.width * 4).to_le_bytes());
    out[12..16].copy_from_slice(&(object.width * object.height * 4).to_le_bytes());
    copy_to_user(process, a[5], &out);
    serial::write(b"dx: staging texture mapped ");
    serial::num(object.width as u64);
    serial::write(b"x");
    serial::num(object.height as u64);
    serial::write(if dx().mapped_writable { b", writable\n" } else { b", read-only\n" });
    S_OK
}

fn dx_unmap(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"Unmap";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let Some(slot) = dx_object(process, a[1])
        .filter(|s| (DX_TEXTURES..DX_VIEWS).contains(s) || (DX_BUFFERS..DX_LAYOUTS).contains(s) || (DX_DEPTHS..DX_DSVS).contains(s))
    else {
        return dx_refused(what, b"not a live texture or buffer");
    };
    if a[2] as u32 != 0 {
        return dx_refused(what, b"subresource other than 0");
    }
    if dx().mapped != slot {
        return dx_refused(what, b"not the mapped resource");
    }
    let object = dx().objects[slot];
    let writable = dx().mapped_writable;
    dx().mapped = DX_NONE;
    dx().mapped_writable = false;
    if !writable {
        return 0; // read-only: scribbles in the arena are discarded
    }
    if slot >= DX_BUFFERS {
        let bytes = object.width as usize;
        let mut at = 0;
        while at < bytes {
            let step = (bytes - at).min(4096);
            let mut chunk = [0u8; 4096];
            if !copy_from_user(process, pe::COM_MAP + at as u64, &mut chunk[..step]) {
                return dx_refused(what, b"the Map arena refused the writeback");
            }
            dx_buffer_data(slot)[at..at + step].copy_from_slice(&chunk[..step]);
            at += step;
        }
        return 0;
    }
    let taken = gpu::visit_program_resource(process, dx().context as u64, object.gpu as u64, true, &|bytes| {
        copy_from_user(process, pe::COM_MAP, bytes)
    });
    if taken == 0 { 0 } else { dx_refused(what, b"the GPU refused the writeback") }
}

// ---- buffers and the input assembler ----------------------------------------
//
// The geometry path a real Direct3D program builds next, bounded
// whole: eight buffers of at most 64 KiB whose bytes the kernel
// holds (VirtIO 2D has no buffer object to lend, and none is
// pretended), vertex / index / constant bind, and the four usages
// with their real rules -- IMMUTABLE needs its initial data and
// never changes, DYNAMIC is written only through a discard or
// no-overwrite Map, STAGING is the CPU readback shape, DEFAULT
// takes UpdateSubresource byte ranges.  The input assembler holds
// one vertex buffer, one index buffer and a topology, readable
// back exactly and dropped by ClearState, bindings holding
// references as Direct3D's do.  No input-layout object exists
// yet, so IASetInputLayout accepts only null and answers null;
// shaders and Draw stay E_NOTIMPL, so nothing here draws.

fn dx_create_buffer(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) {
        return E_POINTER;
    }
    if a[3] == 0 || !range_ok(process, a[3], 8, true) {
        return E_POINTER;
    }
    dx_out(process, a[3], 0);
    let mut desc = [0u8; 24]; // D3D11_BUFFER_DESC
    if a[1] == 0 || !copy_from_user(process, a[1], &mut desc) {
        return E_POINTER;
    }
    let (bytes, usage, bind, cpu) = (
        dword(&desc, 0),
        dword(&desc, 4),
        dword(&desc, 8),
        dword(&desc, 12),
    );
    // MiscFlags and StructureByteStride: structured and raw
    // buffers are real (the compute stage's ground); tiled,
    // indirect-args, shared and every other misc flag is refused
    // by name rather than half-meant.
    let (misc, stride) = (dword(&desc, 16), dword(&desc, 20));
    if bytes == 0 || bytes as usize > DX_BUFFER_BYTES {
        return E_INVALIDARG;
    }
    let binds = D3D11_BIND_VERTEX_BUFFER | D3D11_BIND_INDEX_BUFFER
        | D3D11_BIND_CONSTANT_BUFFER | D3D11_BIND_SHADER_RESOURCE
        | D3D11_BIND_UNORDERED_ACCESS;
    // A constant buffer stands alone and is a whole number of
    // 16-byte constants, as Direct3D requires.
    if bind & !binds != 0
        || (bind & D3D11_BIND_CONSTANT_BUFFER != 0 && (bind != D3D11_BIND_CONSTANT_BUFFER || bytes % 16 != 0))
    {
        return E_INVALIDARG;
    }
    let structured = misc == D3D11_RESOURCE_MISC_BUFFER_STRUCTURED;
    let raw = misc == D3D11_RESOURCE_MISC_BUFFER_RAW;
    if misc != 0 && !structured && !raw {
        return E_INVALIDARG;
    }
    if structured {
        // One element shape whole: stride a multiple of four
        // within bounds, the buffer a whole number of elements,
        // shader-resource and/or unordered-access bind only, and
        // a UAV buffer is never immutable or CPU-mapped.
        if !(4..=64).contains(&stride) || stride % 4 != 0 || bytes % stride != 0
            || bind & !(D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_UNORDERED_ACCESS) != 0
            || bind == 0
            || !matches!(usage, 0 | D3D11_USAGE_IMMUTABLE)
            || (bind & D3D11_BIND_UNORDERED_ACCESS != 0 && usage != 0)
        {
            return E_INVALIDARG;
        }
    } else if raw {
        if stride != 0 || bytes % 4 != 0
            || bind & !(D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_UNORDERED_ACCESS) != 0
            || bind == 0
            || !matches!(usage, 0 | D3D11_USAGE_IMMUTABLE)
            || (bind & D3D11_BIND_UNORDERED_ACCESS != 0 && usage != 0)
        {
            return E_INVALIDARG;
        }
    } else if stride != 0 {
        return E_INVALIDARG;
    }
    if bind & D3D11_BIND_UNORDERED_ACCESS != 0 && usage != 0 {
        return E_INVALIDARG; // a UAV buffer is DEFAULT, never mapped
    }
    let shape = match usage {
        0 => bind != 0 && cpu == 0, // DEFAULT
        D3D11_USAGE_IMMUTABLE => bind != 0 && cpu == 0 && a[2] != 0,
        D3D11_USAGE_DYNAMIC => bind != 0 && cpu == D3D11_CPU_ACCESS_WRITE,
        D3D11_USAGE_STAGING => {
            bind == 0
                && cpu != 0
                && cpu & !(D3D11_CPU_ACCESS_READ | D3D11_CPU_ACCESS_WRITE) == 0
                && a[2] == 0
        }
        _ => false,
    };
    if !shape {
        return E_INVALIDARG;
    }
    let Some(slot) = (DX_BUFFERS..DX_LAYOUTS).find(|&s| !dx().objects[s].used) else {
        return E_OUTOFMEMORY;
    };
    // Initial data is proved whole before the object exists: the
    // source range first, then the copy into a zeroed row.
    let mut initial_at = 0u64;
    if a[2] != 0 {
        let mut initial = [0u8; 16]; // D3D11_SUBRESOURCE_DATA
        if !copy_from_user(process, a[2], &mut initial) {
            return E_POINTER;
        }
        initial_at = word(&initial, 0);
        if initial_at == 0 || !range_ok(process, initial_at, bytes as u64, false) {
            return E_POINTER;
        }
    }
    *dx_buffer_data(slot) = [0; DX_BUFFER_BYTES];
    let mut at = 0usize;
    while initial_at != 0 && at < bytes as usize {
        let step = (bytes as usize - at).min(4096);
        let mut chunk = [0u8; 4096];
        if !copy_from_user(process, initial_at + at as u64, &mut chunk[..step]) {
            return E_POINTER;
        }
        dx_buffer_data(slot)[at..at + step].copy_from_slice(&chunk[..step]);
        at += step;
    }
    let made = dx_make(process, slot, 0, bytes, stride);
    dx().objects[slot].bind = bind;
    dx().objects[slot].usage = usage;
    dx().objects[slot].cpu = cpu;
    dx().objects[slot].misc = misc;
    dx_addref(DX_DEVICE);
    dx_out(process, a[3], made);
    serial::write(b"dx: Buffer ");
    serial::num(bytes as u64);
    serial::write(b" bytes, bind=");
    serial::num(bind as u64);
    serial::write(b" usage=");
    serial::num(usage as u64);
    serial::write(b", kernel-held bytes\n");
    S_OK
}

fn dx_update_buffer(process: usize, a: &[u64; 12], slot: usize) -> u64 {
    let refused = |why: &[u8]| dx_refused(b"UpdateSubresource", why);
    if a[2] as u32 != 0 {
        return refused(b"subresource other than 0");
    }
    let object = dx().objects[slot];
    if object.usage != 0 || dx().mapped == slot {
        // Only DEFAULT buffers take updates; immutable never
        // changes, dynamic and staging are written through Map.
        return refused(b"not a default, unmapped buffer");
    }
    let (left, width) = if a[3] == 0 {
        (0, object.width)
    } else {
        let mut b = [0u8; 24]; // D3D11_BOX, a byte range here
        if !copy_from_user(process, a[3], &mut b) {
            return refused(b"box outside the process");
        }
        let (left, top, front, right, bottom, back) = (
            dword(&b, 0),
            dword(&b, 4),
            dword(&b, 8),
            dword(&b, 12),
            dword(&b, 16),
            dword(&b, 20),
        );
        if top != 0 || bottom != 1 || front != 0 || back != 1 || right <= left {
            return refused(b"not a one-row byte range");
        }
        (left, right - left)
    };
    if left.checked_add(width).is_none_or(|end| end > object.width) {
        return refused(b"byte range outside the buffer");
    }
    if a[4] == 0 || !range_ok(process, a[4], width as u64, false) {
        return refused(b"source outside the process");
    }
    let mut at = 0usize;
    while at < width as usize {
        let step = (width as usize - at).min(4096);
        let mut chunk = [0u8; 4096];
        if !copy_from_user(process, a[4] + at as u64, &mut chunk[..step]) {
            return refused(b"source outside the process");
        }
        dx_buffer_data(slot)[left as usize + at..left as usize + at + step]
            .copy_from_slice(&chunk[..step]);
        at += step;
    }
    0
}

fn dx_copy_buffer(
    what: &[u8],
    destination: usize,
    source: usize,
    dst_at: u32,
    src_at: u32,
    width: u32,
) -> u64 {
    if dx().mapped == destination || dx().mapped == source {
        return dx_refused(what, b"a mapped buffer");
    }
    let (to, from) = (dx().objects[destination], dx().objects[source]);
    if dst_at.checked_add(width).is_none_or(|end| end > to.width)
        || src_at.checked_add(width).is_none_or(|end| end > from.width)
    {
        return dx_refused(what, b"byte range outside the buffers");
    }
    let mut chunk = [0u8; 4096];
    let mut at = 0usize;
    while at < width as usize {
        let step = (width as usize - at).min(4096);
        chunk[..step]
            .copy_from_slice(&dx_buffer_data(source)[src_at as usize + at..src_at as usize + at + step]);
        dx_buffer_data(destination)[dst_at as usize + at..dst_at as usize + at + step]
            .copy_from_slice(&chunk[..step]);
        at += step;
    }
    0
}

fn dx_map_buffer(process: usize, a: &[u64; 12], slot: usize) -> u64 {
    let object = dx().objects[slot];
    // Staging maps by the CPU access it was made with; dynamic
    // maps WRITE_DISCARD 4 or WRITE_NO_OVERWRITE 5 and nothing
    // else; default and immutable buffers never map.
    let (writable, discard) = match (object.usage, a[3] as u32) {
        (D3D11_USAGE_STAGING, 1) if object.cpu & D3D11_CPU_ACCESS_READ != 0 => (false, false),
        (D3D11_USAGE_STAGING, 2) if object.cpu & D3D11_CPU_ACCESS_WRITE != 0 => (true, false),
        (D3D11_USAGE_STAGING, 3)
            if object.cpu & (D3D11_CPU_ACCESS_READ | D3D11_CPU_ACCESS_WRITE)
                == D3D11_CPU_ACCESS_READ | D3D11_CPU_ACCESS_WRITE =>
        {
            (true, false)
        }
        (D3D11_USAGE_DYNAMIC, 4) => (true, true),
        (D3D11_USAGE_DYNAMIC, 5) => (true, false),
        _ => return E_INVALIDARG,
    };
    if dx().mapped != DX_NONE {
        return DXGI_ERROR_INVALID_CALL; // one mapping, honestly
    }
    // The arena is filled whole: the buffer's bytes, or zeroes
    // for a discard, whose old contents Direct3D calls undefined.
    let bytes = object.width as usize;
    let mut at = 0usize;
    while at < bytes {
        let step = (bytes - at).min(4096);
        let chunk = if discard {
            [0u8; 4096]
        } else {
            let mut chunk = [0u8; 4096];
            chunk[..step].copy_from_slice(&dx_buffer_data(slot)[at..at + step]);
            chunk
        };
        if !copy_to_user(process, pe::COM_MAP + at as u64, &chunk[..step]) {
            return E_FAIL;
        }
        at += step;
    }
    dx().mapped = slot;
    dx().mapped_writable = writable;
    let mut out = [0u8; 16]; // D3D11_MAPPED_SUBRESOURCE
    out[..8].copy_from_slice(&pe::COM_MAP.to_le_bytes());
    out[8..12].copy_from_slice(&object.width.to_le_bytes());
    out[12..16].copy_from_slice(&object.width.to_le_bytes());
    copy_to_user(process, a[5], &out);
    serial::write(b"dx: buffer mapped ");
    serial::num(object.width as u64);
    serial::write(if discard {
        b" bytes, discard\n"
    } else if writable {
        b" bytes, writable\n"
    } else {
        b" bytes, read-only\n"
    });
    S_OK
}

fn dx_ia_set_vertex(process: usize, a: &[u64; 12]) -> u64 {
    // Slots 0..3: slot 0 per-vertex, slot 1 per-instance in a
    // layout, slots 2/3 bound and read back.  Every named buffer
    // is proved before any binding changes.
    let what = b"IASetVertexBuffers";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let (first, count) = (a[1] as u32, a[2] as u32);
    if count == 0 || count > 4 || first + count > 4 {
        return dx_refused(what, b"vertex buffer slots 0 to 3 are the whole promise");
    }
    let mut at = [0u8; 32];
    if a[3] == 0 || !copy_from_user(process, a[3], &mut at[..count as usize * 8]) {
        return dx_refused(what, b"buffer array outside the process");
    }
    let mut wanted = [(DX_NONE, 0u32, 0u32); 4];
    for i in 0..count as usize {
        let named = word(&at, i * 8);
        if named == 0 { continue; }
        let Some(slot) = dx_buffer(process, named) else {
            return dx_refused(what, b"not a live buffer");
        };
        let object = dx().objects[slot];
        if object.bind & D3D11_BIND_VERTEX_BUFFER == 0 {
            return dx_refused(what, b"not made as a vertex buffer");
        }
        if dx().mapped == slot {
            return dx_refused(what, b"a mapped buffer");
        }
        let (mut stride, mut offset) = ([0u8; 4], [0u8; 4]);
        if a[4] == 0 || a[5] == 0
            || !copy_from_user(process, a[4] + i as u64 * 4, &mut stride)
            || !copy_from_user(process, a[5] + i as u64 * 4, &mut offset)
        {
            return dx_refused(what, b"stride or offset outside the process");
        }
        let (stride, offset) = (dword(&stride, 0), dword(&offset, 0));
        if stride == 0 || offset >= object.width {
            return dx_refused(what, b"stride or offset outside the buffer");
        }
        wanted[i] = (slot, stride, offset);
    }
    for i in 0..count as usize {
        let (slot, stride, offset) = wanted[i];
        let at = first as usize + i;
        let old = dx().ia_vertices[at];
        if slot == old && stride == dx().ia_strides[at] && offset == dx().ia_offsets[at] { continue; }
        if slot != DX_NONE { dx_addref(slot); }
        dx().ia_vertices[at] = slot; dx().ia_strides[at] = stride; dx().ia_offsets[at] = offset;
        if old != DX_NONE && dx().objects[old].used { dx_release(process, old); }
    }
    0
}

fn dx_ia_get_vertex(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"IAGetVertexBuffers";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let (first, count) = (a[1] as u32, a[2] as u32);
    if count == 0 || count > 4 || first + count > 4 {
        return dx_refused(what, b"vertex buffer slots 0 to 3 are the whole promise");
    }
    if (a[3] != 0 && !range_ok(process, a[3], count as u64 * 8, true))
        || (a[4] != 0 && !range_ok(process, a[4], count as u64 * 4, true))
        || (a[5] != 0 && !range_ok(process, a[5], count as u64 * 4, true))
    {
        return dx_refused(what, b"output outside the process");
    }
    for i in 0..count as usize {
        let at = first as usize + i;
        let (slot, stride, offset) = (dx().ia_vertices[at], dx().ia_strides[at], dx().ia_offsets[at]);
        if a[3] != 0 {
            let value = if slot == DX_NONE { 0 } else { dx_addref(slot); dx_address(slot) };
            dx_out(process, a[3] + i as u64 * 8, value);
        }
        if a[4] != 0 { copy_to_user(process, a[4] + i as u64 * 4, &stride.to_le_bytes()); }
        if a[5] != 0 { copy_to_user(process, a[5] + i as u64 * 4, &offset.to_le_bytes()); }
    }
    0
}

fn dx_ia_set_index(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"IASetIndexBuffer";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let (slot, format, offset) = if a[1] == 0 {
        (DX_NONE, 0, 0)
    } else {
        let Some(slot) = dx_buffer(process, a[1]) else {
            return dx_refused(what, b"not a live buffer");
        };
        let object = dx().objects[slot];
        if object.bind & D3D11_BIND_INDEX_BUFFER == 0 {
            return dx_refused(what, b"not made as an index buffer");
        }
        if dx().mapped == slot {
            return dx_refused(what, b"a mapped buffer");
        }
        let (format, offset) = (a[2] as u32, a[3] as u32);
        let size = match format {
            DXGI_FORMAT_R16_UINT => 2,
            DXGI_FORMAT_R32_UINT => 4,
            _ => return dx_refused(what, b"not a 16- or 32-bit index format"),
        };
        if offset % size != 0 || offset >= object.width {
            return dx_refused(what, b"offset outside the buffer");
        }
        (slot, format, offset)
    };
    if slot == dx().ia_index && format == dx().ia_index_format && offset == dx().ia_index_offset {
        return 0;
    }
    if slot != DX_NONE {
        dx_addref(slot); // the binding's own reference
    }
    let old = dx().ia_index;
    dx().ia_index = slot;
    dx().ia_index_format = format;
    dx().ia_index_offset = offset;
    if old != DX_NONE && dx().objects[old].used {
        dx_release(process, old);
    }
    0
}

fn dx_ia_get_index(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"IAGetIndexBuffer";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    if (a[1] != 0 && !range_ok(process, a[1], 8, true))
        || (a[2] != 0 && !range_ok(process, a[2], 4, true))
        || (a[3] != 0 && !range_ok(process, a[3], 4, true))
    {
        return dx_refused(what, b"output outside the process");
    }
    if a[1] != 0 {
        let value = if dx().ia_index == DX_NONE {
            0
        } else {
            dx_addref(dx().ia_index); // the caller's new reference
            dx_address(dx().ia_index)
        };
        dx_out(process, a[1], value);
    }
    if a[2] != 0 {
        copy_to_user(process, a[2], &dx().ia_index_format.to_le_bytes());
    }
    if a[3] != 0 {
        copy_to_user(process, a[3], &dx().ia_index_offset.to_le_bytes());
    }
    0
}

fn dx_ia_set_topology(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(b"IASetPrimitiveTopology", b"not the immediate context");
    }
    // Undefined, point, line and triangle lists and strips, and
    // their adjacency forms; patch lists need tessellation
    // shaders, which do not exist here.
    if !matches!(a[1] as u32, 0..=5 | 10..=13) {
        return dx_refused(b"IASetPrimitiveTopology", b"a patch or unknown topology");
    }
    dx().topology = a[1] as u32;
    0
}

fn dx_ia_get_topology(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_CONTEXT)
        || a[1] == 0
        || !range_ok(process, a[1], 4, true)
    {
        return dx_refused(b"IAGetPrimitiveTopology", b"context or output outside the process");
    }
    copy_to_user(process, a[1], &dx().topology.to_le_bytes());
    0
}

fn dx_ia_set_layout(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(b"IASetInputLayout", b"not the immediate context");
    }
    let slot = if a[1] == 0 {
        DX_NONE
    } else {
        let Some(slot) =
            dx_object(process, a[1]).filter(|s| (DX_LAYOUTS..DX_VERTEX_SHADERS).contains(s))
        else {
            return dx_refused(b"IASetInputLayout", b"not a live input layout");
        };
        slot
    };
    let mut held = dx().ia_layout;
    dx_bind(process, &mut held, slot);
    dx().ia_layout = held;
    0
}

fn dx_ia_get_layout(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_CONTEXT)
        || a[1] == 0
        || !range_ok(process, a[1], 8, true)
    {
        return dx_refused(b"IAGetInputLayout", b"context or output outside the process");
    }
    let value = if dx().ia_layout == DX_NONE {
        0
    } else {
        dx_addref(dx().ia_layout);
        dx_address(dx().ia_layout)
    };
    dx_out(process, a[1], value);
    0
}

// ---- input layouts, pass-through shaders and the software rasterizer -------
//
// The drawing path, exactly this much and named plainly.  An input
// layout is a checked D3D11_INPUT_ELEMENT_DESC array: POSITION 0 as
// float2 or float3 and an optional COLOR 0 (float4 or
// R8G8B8A8_UNORM), slot 0, per-vertex, explicit or appended
// offsets that never overlap.  The shader stage is Flow's own
// 32-byte pass-through descriptor, not DXBC: "FLOWSHD1", stage,
// version 1, position components, colour flag, zero reserved.
// CreateInputLayout checks the layout against that signature whole,
// as Direct3D checks a layout against a vertex shader; a compiled
// Windows shader (DXBC or anything else) is E_INVALIDARG, never
// decoded or pretended, so no real Windows program draws yet.
// The vertex shader passes POSITION/COLOR through, applying the
// one optional VS constant buffer at slot 0 as four floats
// (scale x, scale y, offset x, offset y in NDC); the pixel shader
// writes the interpolated colour, or white when its flag says so.
// A version-2 vertex descriptor (last word exactly 1) instead
// takes a row-major 4x4 matrix from a 64-byte constant buffer.
// Draw/DrawIndexed then really rasterize on the kernel CPU in
// fixed point -- points, lines and triangles, lists and strips,
// homogeneous triangle clipping, the w divide, perspective-
// correct colour and UV, viewport transform -- into the bound
// render target's backing, with a real VirtIO transfer of the
// written rectangle after.  No top-left rule; points and lines
// are unclipped and require a positive w.  Every vertex is
// proved whole before a pixel changes, and a refusal is a
// whole no-op.

/// Flow's pass-through shader descriptor, checked whole.
/// Answers (position components, colour flag).
fn dx_shader_descriptor(process: usize, at: u64, len: u64, vertex: bool) -> Option<(u32, u32, u32, u32)> {
    let mut b = [0u8; 32];
    if len != 32 || at == 0 || !copy_from_user(process, at, &mut b) {
        return None;
    }
    // Version 1 is the original pass-through (reserved word zero).
    // Version 2 exists for a vertex shader only and its last word
    // must be exactly 1: the one VS constant buffer then holds a
    // row-major 4x4 matrix applied to the column vector
    // (x, y, z, 1), so POSITION must be float3.  A version-2 word
    // without that flag, a matrix pixel shader and every other
    // version stay refused, which keeps the old tests' refusals.
    // Version 3 (last word exactly 2) is the instanced vertex
    // signature: float3 POSITION per-vertex, and OFFSET float2
    // plus COLOR per-instance in slot 1.  Version 3 with any
    // other flag or signature stays refused.
    let matrix = match (dword(&b, 12), dword(&b, 28)) {
        (1, 0) => 0,
        (2, 1) if vertex && dword(&b, 16) == 3 => 1,
        (3, 2) if vertex && dword(&b, 16) == 3 && dword(&b, 20) == 1 && dword(&b, 24) == 0 => 2,
        _ => return None,
    };
    if &b[..8] != b"FLOWSHD1"
        || dword(&b, 8) != if vertex { 1 } else { 2 }
        || !matches!(dword(&b, 16), 2 | 3)
        || dword(&b, 20) > 1
        || dword(&b, 24) > 1
    {
        return None;
    }
    Some((dword(&b, 16), dword(&b, 20), dword(&b, 24), matrix))
}

fn dx_create_shader(process: usize, a: &[u64; 12], vertex: bool) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) {
        return E_POINTER;
    }
    if a[4] == 0 || !range_ok(process, a[4], 8, true) {
        return E_POINTER;
    }
    dx_out(process, a[4], 0);
    if a[3] != 0 {
        return E_INVALIDARG; // no class linkage here
    }
    // Flow's own descriptor, or a real DXBC container of the
    // bounded subset dxbc.rs decodes whole; anything else, a
    // malformed container and an unsupported program included, is
    // E_INVALIDARG with nothing half-made.
    let scratch = unsafe { &mut *ptr::addr_of_mut!(DXBC_SCRATCH) };
    let signature = match dx_shader_descriptor(process, a[1], a[2], vertex) {
        Some(signature) => { *scratch = NO_BC_PROGRAM; signature }
        None => match dxbc_decode(process, a[1], a[2], if vertex { 1 } else { 0 }, scratch) {
            Some(signature) => signature,
            None => return E_INVALIDARG,
        },
    };
    let mut range = if vertex {
        DX_VERTEX_SHADERS..DX_PIXEL_SHADERS
    } else {
        DX_PIXEL_SHADERS..DX_RASTERIZERS
    };
    let Some(slot) = range.find(|&s| !dx().objects[s].used) else {
        return E_OUTOFMEMORY;
    };
    let made = dx_make(process, slot, 0, 0, 0);
    dx().shaders[slot - DX_VERTEX_SHADERS] = signature;
    *dxbc_program(slot) = *scratch;
    dx_addref(DX_DEVICE);
    dx_out(process, a[4], made);
    if signature.3 == 3 {
        serial::write(if vertex {
            b"dx: vertex shader DXBC SM4.0 declarations="
        } else {
            b"dx: pixel shader DXBC SM4.0 declarations="
        });
        serial::num(scratch.declarations as u64);
        serial::write(b" instructions=");
        serial::num(scratch.count as u64);
        serial::write(b" checksum unverified\n");
    } else {
        serial::write(if vertex {
            b"dx: vertex shader (Flow pass-through descriptor, not DXBC)\n"
        } else {
            b"dx: pixel shader (Flow pass-through descriptor, not DXBC)\n"
        });
    }
    S_OK
}

/// One semantic name from the process, bounded and ASCII: up to 16
/// bytes, NUL ended, answered upper-case as Direct3D compares it.
fn dx_semantic(process: usize, at: u64) -> Option<[u8; 16]> {
    if at == 0 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        let mut one = [0u8; 1];
        if !copy_from_user(process, at + i as u64, &mut one) {
            return None;
        }
        if one[0] == 0 {
            return (i > 0).then_some(out);
        }
        if !one[0].is_ascii_graphic() {
            return None;
        }
        out[i] = one[0].to_ascii_uppercase();
    }
    None
}

fn dx_create_layout(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) {
        return E_POINTER;
    }
    if a[5] == 0 || !range_ok(process, a[5], 8, true) {
        return E_POINTER;
    }
    dx_out(process, a[5], 0);
    let count = a[2] as u32;
    if !(1..=3).contains(&count) {
        return E_INVALIDARG;
    }
    let scratch = unsafe { &mut *ptr::addr_of_mut!(DXBC_SCRATCH) };
    let Some((pos_components, colour, tex, mode)) =
        dx_shader_descriptor(process, a[3], a[4], true)
            .or_else(|| dxbc_decode(process, a[3], a[4], 1, scratch))
    else {
        return E_INVALIDARG;
    };
    let mut bytes = [0u8; 96]; // three D3D11_INPUT_ELEMENT_DESC, 32 each
    if a[1] == 0 || !copy_from_user(process, a[1], &mut bytes[..count as usize * 32]) {
        return E_POINTER;
    }
    let mut layout = NO_DX_LAYOUT;
    let mut spans = [(0u32, 0u32, 0u32); 3];
    let mut append = [0u32; 2];
    for i in 0..count as usize {
        let d = &bytes[i * 32..i * 32 + 32];
        let Some(name) = dx_semantic(process, word(d, 0)) else {
            return E_INVALIDARG;
        };
        let (index, format, slot_in, offset, class, step) = (
            dword(d, 8),
            dword(d, 12),
            dword(d, 16),
            dword(d, 20),
            dword(d, 24),
            dword(d, 28),
        );
        if index != 0 {
            return E_INVALIDARG;
        }
        // Older signatures are slot 0 per-vertex whole, exactly as
        // before.  A version-3 signature adds slot 1 per-instance
        // elements with one shared step rate.
        if mode != 2 && (slot_in != 0 || class != 0 || step != 0) {
            return E_INVALIDARG;
        }
        if mode == 2 && !matches!((slot_in, class), (0, 0) | (1, 1)) {
            return E_INVALIDARG;
        }
        if slot_in == 0 && step != 0 { return E_INVALIDARG; }
        if slot_in == 1 {
            if step == 0 || step > 256 || (layout.step_rate != 0 && layout.step_rate != step) {
                return E_INVALIDARG;
            }
            layout.step_rate = step;
        }
        let (kind, size) = if name.starts_with(b"POSITION") && name[8] == 0 {
            if layout.pos_components != 0 || slot_in != 0 {
                return E_INVALIDARG;
            }
            match format {
                DXGI_FORMAT_R32G32_FLOAT => layout.pos_components = 2,
                DXGI_FORMAT_R32G32B32_FLOAT => layout.pos_components = 3,
                _ => return E_INVALIDARG,
            }
            (0, layout.pos_components * 4)
        } else if name.starts_with(b"COLOR") && name[5] == 0 {
            if layout.color_offset != u32::MAX || layout.color_format != 0
                || (mode == 2 && (slot_in != 1 || format != DXGI_FORMAT_R8G8B8A8_UNORM)) {
                return E_INVALIDARG;
            }
            let size = match format {
                DXGI_FORMAT_R32G32B32A32_FLOAT => 16,
                DXGI_FORMAT_R8G8B8A8_UNORM => 4,
                _ => return E_INVALIDARG,
            };
            layout.color_format = format;
            (1, size)
        } else if name.starts_with(b"TEXCOORD") && name[8] == 0 {
            if layout.tex_offset != u32::MAX || format != DXGI_FORMAT_R32G32_FLOAT { return E_INVALIDARG; }
            if slot_in != 0 { return E_INVALIDARG; }
            layout.tex_offset = 0; // claimed; the real offset lands below
            (2, 8)
        } else if mode == 2 && name.starts_with(b"OFFSET") && name[6] == 0 {
            if layout.offset_offset != u32::MAX || slot_in != 1
                || format != DXGI_FORMAT_R32G32_FLOAT { return E_INVALIDARG; }
            layout.offset_offset = 0;
            (3, 8)
        } else {
            return E_INVALIDARG;
        };
        let at = if offset == u32::MAX { append[slot_in as usize] } else { offset };
        if at % 4 != 0 || at.checked_add(size).is_none_or(|e| e > 256) {
            return E_INVALIDARG;
        }
        if spans[..i]
            .iter()
            .any(|&(s, e, sl)| sl == slot_in && at < e && s < at + size)
        {
            return E_INVALIDARG; // elements never overlap
        }
        spans[i] = (at, at + size, slot_in);
        append[slot_in as usize] = append[slot_in as usize].max(at + size);
        match kind { 0 => layout.pos_offset = at, 1 => layout.color_offset = at,
            2 => layout.tex_offset = at, _ => layout.offset_offset = at }
    }
    layout.needed = append[0];
    layout.inst_needed = append[1];
    // The layout must be the vertex signature it was made against.
    if layout.pos_components != pos_components
        || (layout.color_format != 0) != (colour != 0)
        || (layout.tex_offset != u32::MAX) != (tex != 0)
        || (mode == 2 && layout.offset_offset == u32::MAX)
    {
        return E_INVALIDARG;
    }
    let Some(slot) = (DX_LAYOUTS..DX_VERTEX_SHADERS).find(|&s| !dx().objects[s].used) else {
        return E_OUTOFMEMORY;
    };
    let made = dx_make(process, slot, 0, 0, 0);
    dx().layouts[slot - DX_LAYOUTS] = layout;
    dx_addref(DX_DEVICE);
    dx_out(process, a[5], made);
    serial::write(b"dx: input layout POSITION");
    serial::num(layout.pos_components as u64);
    serial::write(if layout.color_format != 0 {
        b" + COLOR, slot 0\n"
    } else {
        b", slot 0\n"
    });
    S_OK
}

fn dx_bind(process: usize, held: &mut usize, slot: usize) {
    if *held == slot {
        return;
    }
    if slot != DX_NONE {
        dx_addref(slot);
    }
    let old = *held;
    *held = slot;
    if old != DX_NONE && dx().objects[old].used {
        dx_release(process, old);
    }
}

fn dx_set_shader(process: usize, a: &[u64; 12], stage: u32) -> u64 {
    let what: &[u8] = match stage {
        0 => b"VSSetShader",
        2 => b"GSSetShader",
        _ => b"PSSetShader",
    };
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    if a[2] != 0 || a[3] as u32 != 0 {
        return dx_refused(what, b"class instances do not exist here");
    }
    let range = match stage {
        0 => DX_VERTEX_SHADERS..DX_PIXEL_SHADERS,
        2 => DX_GEOMETRY_SHADERS..DX_SLOTS,
        _ => DX_PIXEL_SHADERS..DX_RASTERIZERS,
    };
    let slot = if a[1] == 0 {
        DX_NONE
    } else {
        let Some(slot) = dx_object(process, a[1]).filter(|s| range.contains(s)) else {
            return dx_refused(what, b"not a live shader of this stage");
        };
        slot
    };
    match stage {
        0 => {
            let mut held = dx().vertex_shader;
            dx_bind(process, &mut held, slot);
            dx().vertex_shader = held;
        }
        2 => {
            let mut held = dx().geometry_shader;
            dx_bind(process, &mut held, slot);
            dx().geometry_shader = held;
        }
        _ => {
            let mut held = dx().pixel_shader;
            dx_bind(process, &mut held, slot);
            dx().pixel_shader = held;
        }
    }
    0
}

fn dx_get_shader(process: usize, a: &[u64; 12], stage: u32) -> u64 {
    let what: &[u8] = match stage {
        0 => b"VSGetShader",
        2 => b"GSGetShader",
        _ => b"PSGetShader",
    };
    if dx_object(process, a[0]) != Some(DX_CONTEXT)
        || (a[1] != 0 && !range_ok(process, a[1], 8, true))
        || (a[3] != 0 && !range_ok(process, a[3], 4, true))
    {
        return dx_refused(what, b"context or output outside the process");
    }
    let slot = match stage {
        0 => dx().vertex_shader,
        2 => dx().geometry_shader,
        _ => dx().pixel_shader,
    };
    if a[1] != 0 {
        let value = if slot == DX_NONE {
            0
        } else {
            dx_addref(slot);
            dx_address(slot)
        };
        dx_out(process, a[1], value);
    }
    if a[3] != 0 {
        copy_to_user(process, a[3], &0u32.to_le_bytes()); // no instances
    }
    0
}

/// VS/PSSetConstantBuffers: slots 0 to 3, one call binding a
/// run of up to four; shader execution reads cb0..cb3.  Every named buffer is proved before any
/// binding changes, so a refused call binds nothing; a null entry
/// unbinds its slot, as Direct3D's does.
fn dx_set_constant(process: usize, a: &[u64; 12], stage: u32) -> u64 {
    let what: &[u8] = match stage {
        0 => b"VSSetConstantBuffers",
        2 => b"GSSetConstantBuffers",
        _ => b"PSSetConstantBuffers",
    };
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let (start, count) = (a[1] as u32 as usize, a[2] as u32 as usize);
    if start > 3 || count == 0 || start + count > 4 {
        return dx_refused(what, b"constant buffer slots 0 to 3 are the whole promise");
    }
    let mut at = [0u8; 32];
    if a[3] == 0 || !copy_from_user(process, a[3], &mut at[..count * 8]) {
        return dx_refused(what, b"buffer array outside the process");
    }
    let mut slots = [DX_NONE; 4];
    for i in 0..count {
        let named = word(&at, i * 8);
        if named == 0 {
            continue;
        }
        let Some(slot) = dx_buffer(process, named) else {
            return dx_refused(what, b"not a live buffer");
        };
        if dx().objects[slot].bind & D3D11_BIND_CONSTANT_BUFFER == 0
            || dx().objects[slot].width < 16
            || dx().mapped == slot
        {
            return dx_refused(what, b"not an unmapped constant buffer of 16 bytes or more");
        }
        slots[i] = slot;
    }
    for i in 0..count {
        let mut held = match stage {
            0 => dx().vs_constant[start + i],
            2 => dx().gs_constant[start + i],
            _ => dx().ps_constant[start + i],
        };
        dx_bind(process, &mut held, slots[i]);
        match stage {
            0 => dx().vs_constant[start + i] = held,
            2 => dx().gs_constant[start + i] = held,
            _ => dx().ps_constant[start + i] = held,
        }
    }
    0
}

/// VS/PSGetConstantBuffers over the same four slots, each returned
/// buffer AddRef'd as Direct3D's getter does.
fn dx_get_constant(process: usize, a: &[u64; 12], stage: u32) -> u64 {
    let what: &[u8] = match stage {
        0 => b"VSGetConstantBuffers",
        2 => b"GSGetConstantBuffers",
        _ => b"PSGetConstantBuffers",
    };
    let (start, count) = (a[1] as u32 as usize, a[2] as u32 as usize);
    if dx_object(process, a[0]) != Some(DX_CONTEXT)
        || start > 3
        || count == 0
        || start + count > 4
        || (a[3] != 0 && !range_ok(process, a[3], (count * 8) as u64, true))
    {
        return dx_refused(what, b"slots 0 to 3, output in the process");
    }
    if a[3] != 0 {
        for i in 0..count {
            let bound = match stage {
                0 => dx().vs_constant[start + i],
                2 => dx().gs_constant[start + i],
                _ => dx().ps_constant[start + i],
            };
            let value = if bound == DX_NONE {
                0
            } else {
                dx_addref(bound);
                dx_address(bound)
            };
            dx_out(process, a[3] + (i * 8) as u64, value);
        }
    }
    0
}

/// One IEEE 754 float as 16.16 fixed point, or none for NaN, the
/// infinities and anything past 32768.  Integer work only.
fn dx_fixed(bits: u32) -> Option<i64> {
    let (sign, exponent, fraction) = (bits >> 31, (bits >> 23 & 0xff) as i32, bits & 0x7f_ffff);
    if exponent == 0xff {
        return None;
    }
    if exponent == 0 {
        return Some(0); // zero or a subnormal far under 1/65536
    }
    let e = exponent - 127;
    if e > 15 {
        return None;
    }
    let mantissa = (0x80_0000 | fraction) as i64;
    // value = mantissa * 2^(e-23); fixed wants value * 2^16.
    let shift = e - 7;
    let value = if shift >= 0 {
        mantissa << shift
    } else {
        (mantissa + (1i64 << (-shift - 1))) >> -shift
    };
    Some(if sign != 0 { -value } else { value })
}

#[derive(Clone, Copy)]
struct DxVertex {
    x: i64,
    y: i64,
    z: i64,
    r: u32,
    g: u32,
    b: u32,
    a: u32,
    u: i64,
    v: i64,
    /// Clip-space (x, y, z, w) in 16.16, and 1/w in 16.16 for
    /// perspective-correct colour and texture interpolation.
    /// The legacy pass-through stores w = 1, so its arithmetic
    /// is exactly the affine arithmetic it always had.
    clip: [i64; 4],
    q: i64,
}
const NO_DX_VERTEX: DxVertex = DxVertex { x: 0, y: 0, z: 0, r: 255, g: 255, b: 255, a: 255, u: 0, v: 0, clip: [0, 0, 0, 65536], q: 65536 };
static mut DX_VERTICES: [DxVertex; DX_DRAW_VERTICES] = [NO_DX_VERTEX; DX_DRAW_VERTICES];
/// A geometry stage's emitted vertices for one draw, and
/// whether the strip cuts after each: kernel-held, proved
/// whole before the rasterizer sees a pixel.
static mut DX_GS_VERTICES: [DxVertex; DX_DRAW_VERTICES] = [NO_DX_VERTEX; DX_DRAW_VERTICES];
static mut DX_GS_CUTS: [bool; DX_DRAW_VERTICES] = [false; DX_DRAW_VERTICES];

/// One clip-space vertex projected to the viewport, or none when
/// its w is at or under 1/256 (the documented fixed-point floor;
/// a clipped primitive that still touches the eye itself is
/// dropped whole rather than divided by almost nothing).
fn dx_project(mut v: DxVertex, vp: [i64; 4], depth_clip: bool) -> Option<DxVertex> {
    if v.clip[3] <= 256 {
        return None;
    }
    let ndc = [
        v.clip[0] * 65536 / v.clip[3],
        v.clip[1] * 65536 / v.clip[3],
        v.clip[2] * 65536 / v.clip[3],
    ];
    v.q = (1i64 << 32) / v.clip[3];
    v.x = vp[0] + (ndc[0] + 65536) * vp[2] / 131072;
    v.y = vp[1] + (65536 - ndc[1]) * vp[3] / 131072;
    // Clipping already proved 0 <= z <= w; this only absorbs the
    // last fixed-point unit of the intersection arithmetic.
    v.z = if depth_clip { ndc[2].clamp(0, 65536) } else { ndc[2] };
    Some(v)
}

/// Real homogeneous clipping of one triangle, Sutherland-Hodgman
/// in clip space against x = -w, x = w, y = -w, y = w and, while
/// depth clipping is on, the near plane z = 0 and far plane
/// z = w.  Intersection vertices interpolate clip coordinates,
/// colour and UV in clip space, which is what makes a triangle
/// with a vertex behind the eye come out right instead of
/// mirrored.  Answers the clipped, projected polygon (at most
/// nine vertices); points and lines do not go through here and
/// still require a positive w, by refusal.
fn dx_clip_triangle(
    triangle: [DxVertex; 3],
    vp: [i64; 4],
    depth_clip: bool,
) -> ([DxVertex; 9], usize) {
    let distance = |plane: usize, v: &DxVertex| -> i64 {
        let c = v.clip;
        match plane {
            0 => c[0] + c[3],
            1 => c[3] - c[0],
            2 => c[1] + c[3],
            3 => c[3] - c[1],
            4 => c[2],
            _ => c[3] - c[2],
        }
    };
    let mix = |a: DxVertex, b: DxVertex, da: i64, db: i64| -> DxVertex {
        let at = |x: i64, y: i64| -> i64 {
            (x as i128 + (y - x) as i128 * da as i128 / (da - db) as i128) as i64
        };
        let mut v = a;
        for i in 0..4 {
            v.clip[i] = at(a.clip[i], b.clip[i]);
        }
        v.r = at(a.r as i64, b.r as i64).clamp(0, 255) as u32;
        v.g = at(a.g as i64, b.g as i64).clamp(0, 255) as u32;
        v.b = at(a.b as i64, b.b as i64).clamp(0, 255) as u32;
        v.a = at(a.a as i64, b.a as i64).clamp(0, 255) as u32;
        v.u = at(a.u, b.u);
        v.v = at(a.v, b.v);
        v
    };
    let mut polygon = [NO_DX_VERTEX; 9];
    polygon[..3].copy_from_slice(&triangle);
    let mut count = 3usize;
    for plane in 0..if depth_clip { 6 } else { 4 } {
        if count == 0 {
            break;
        }
        let mut out = [NO_DX_VERTEX; 9];
        let mut kept = 0usize;
        for i in 0..count {
            let (a, b) = (polygon[i], polygon[(i + 1) % count]);
            let (da, db) = (distance(plane, &a), distance(plane, &b));
            if da >= 0 {
                out[kept] = a;
                kept += 1;
            }
            if (da >= 0) != (db >= 0) {
                out[kept] = mix(a, b, da, db);
                kept += 1;
            }
        }
        polygon = out;
        count = kept;
    }
    if count < 3 {
        return (polygon, 0);
    }
    for v in polygon[..count].iter_mut() {
        let Some(projected) = dx_project(*v, vp, depth_clip) else {
            return (polygon, 0);
        };
        *v = projected;
    }
    (polygon, count)
}

/// log2 of a positive integer in 16.16, by the leading bit and
/// sixteen squarings; the kernel touches no FPU.
fn dx_log2(mut x: i128) -> i64 {
    if x <= 0 { return 0; }
    let n = 127 - x.leading_zeros() as i64;
    // Mantissa in [1, 2) at 32 fraction bits.
    x = if n > 32 { x >> (n - 32) } else { x << (32 - n) };
    let mut frac = 0i64;
    for i in 1..=16 {
        x = x * x >> 32;
        if x >= 2i128 << 32 { x >>= 1; frac |= 1 << (16 - i); }
    }
    (n << 16) | frac
}
/// One triangle's mip LOD in 16.16 from its screen-space UV
/// derivatives (the larger axis, in texels per pixel), the way
/// hardware shapes it, computed per primitive in fixed point:
/// perspective is in the projected vertices, not re-derived per
/// pixel, and that bound is named in the README.
fn dx_lod(v: [DxVertex; 3], width: u32, height: u32) -> i64 {
    let d = |a: i64, b: i64| (a - b) as i128;
    let area = d(v[1].x, v[0].x) * d(v[2].y, v[0].y) - d(v[2].x, v[0].x) * d(v[1].y, v[0].y);
    if area == 0 { return 0; }
    let du_dx = (d(v[1].u, v[0].u) * d(v[2].y, v[0].y) - d(v[2].u, v[0].u) * d(v[1].y, v[0].y)) * 65536 / area * width as i128;
    let dv_dx = (d(v[1].v, v[0].v) * d(v[2].y, v[0].y) - d(v[2].v, v[0].v) * d(v[1].y, v[0].y)) * 65536 / area * height as i128;
    let du_dy = (d(v[2].u, v[0].u) * d(v[1].x, v[0].x) - d(v[1].u, v[0].u) * d(v[2].x, v[0].x)) * 65536 / area * width as i128;
    let dv_dy = (d(v[2].v, v[0].v) * d(v[1].x, v[0].x) - d(v[1].v, v[0].v) * d(v[2].x, v[0].x)) * 65536 / area * height as i128;
    let rho2 = (du_dx * du_dx + dv_dx * dv_dx).max(du_dy * du_dy + dv_dy * dv_dy);
    if rho2 == 0 { return 0; }
    (dx_log2(rho2) - (32 << 16)) / 2
}

/// One CPU texture sample over the bound view's snapshot (and the
/// kernel-held mip levels past 0): the point/linear min/mag/mip
/// combinations, wrap/mirror/clamp/border/mirror-once, bias and
/// MinLOD/MaxLOD, LOD per primitive.
/// Shared by the Flow descriptor path and DXBC sample; never GPU
/// sampling or anisotropy.
fn dx_sample_texture(snapshot: usize, source_slot: usize, source: (u32, u32), view_mips: (u32, u32),
    sampler: [u32; 13], u: i64, v: i64, lod: i64) -> [u32; 4] {
    let border:[u32;4]=core::array::from_fn(|i|dx_unorm8(sampler[7+i]).unwrap_or(0));
    // Bias, then MinLOD/MaxLOD, then the view's own
    // level range; MaxLOD past fixed point is no cap.
    let bias=dx_fixed(sampler[4]).unwrap_or(0);
    let lo=dx_fixed(sampler[11]).unwrap_or(0);
    let hi=dx_fixed(sampler[12]).unwrap_or(15<<16);
    let lod=(lod+bias).clamp(lo.min(hi),hi)
        .clamp(0,((view_mips.1-1) as i64)<<16);
    let level_sample=|level: u32| -> [u32;4] {
        let (lw,lh)=dx_mip_dims(source.0,source.1,level);
        let texel=|mut i:i64,mut j:i64| -> [u32;4] {
            for (n,size,mode) in [(&mut i,lw as i64,sampler[1]),(&mut j,lh as i64,sampler[2])] {
                match mode {
                    1=>*n=n.rem_euclid(size),
                    2=>{ let m=n.rem_euclid(size*2); *n=if m<size {m} else {size*2-1-m}; }
                    3=>*n=(*n).clamp(0,size-1),
                    5=>*n=if *n<0 {(-*n-1).min(size-1)} else {(*n).min(size-1)},
                    _=>if *n<0||*n>=size { return border; } } }
            let at=(j as usize*lw as usize+i as usize)*4;
            let w=if level==0 {
                dword(&unsafe{&*ptr::addr_of!(DX_TEXTURE_SNAPSHOTS)}[snapshot],at)
            } else {
                dword(dx_mip_data(source_slot),dx_mip_offset(source.0,source.1,level)+at)
            };
            [w>>16&255,w>>8&255,w&255,w>>24&255] };
        let linear = if lod > 0 {
            matches!(sampler[0],16|17|20|21)
        } else {
            matches!(sampler[0],4|5|20|21)
        };
        if !linear {
            texel((u*lw as i64).div_euclid(65536),(v*lh as i64).div_euclid(65536))
        } else {
            let (px,py)=(u*lw as i64-32768,v*lh as i64-32768);
            let (i,j)=(px.div_euclid(65536),py.div_euclid(65536));
            let (fx,fy)=(px.rem_euclid(65536),py.rem_euclid(65536));
            let c=[texel(i,j),texel(i+1,j),texel(i,j+1),texel(i+1,j+1)];
            core::array::from_fn(|k|{
                let top=c[0][k] as i64*(65536-fx)+c[1][k] as i64*fx;
                let bot=c[2][k] as i64*(65536-fx)+c[3][k] as i64*fx;
                ((top*(65536-fy)+bot*fy)/65536/65536) as u32 }) }
    };
    let sampled=if !matches!(sampler[0],1|5|17|21) {
        // Mip point: the nearest level.
        let level=(((lod+32768)>>16) as u32).min(view_mips.1-1);
        level_sample(view_mips.0+level)
    } else {
        // Trilinear: bilinear in both levels the LOD
        // sits between, mixed by its fraction.
        let level=(lod>>16) as u32;
        let frac=lod&65535;
        let a=level_sample(view_mips.0+level);
        if frac==0||level+1>=view_mips.1 { a } else {
            let b=level_sample(view_mips.0+level+1);
            core::array::from_fn(|k|((a[k] as i64*(65536-frac)+b[k] as i64*frac)/65536) as u32)
        }
    };
    sampled
}

fn dx_draw(process: usize, a: &[u64; 12], indexed: bool, instanced: bool) -> u64 {
    let what: &[u8] = match (indexed, instanced) {
        (true, true) => b"DrawIndexedInstanced",
        (false, true) => b"DrawInstanced",
        (true, false) => b"DrawIndexed",
        (false, false) => b"Draw",
    };
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    // Draw(count, start), DrawIndexed(count, start, base),
    // DrawInstanced(count, instances, start, start instance) and
    // DrawIndexedInstanced(count, instances, start, base, start
    // instance), the published argument orders.
    let (count, instances, start, base, start_instance) = match (indexed, instanced) {
        (true, true) => (a[1] as u32, a[2] as u32, a[3] as u32, a[4] as u32 as i32 as i64, a[5] as u32),
        (false, true) => (a[1] as u32, a[2] as u32, a[3] as u32, 0, a[4] as u32),
        (true, false) => (a[1] as u32, 1, a[2] as u32, a[3] as u32 as i32 as i64, 0),
        (false, false) => (a[1] as u32, 1, a[2] as u32, 0, 0),
    };
    if count == 0 || instances == 0 {
        return 0; // Direct3D draws nothing, and so does this
    }
    if instances > 256 || count as u64 * instances as u64 > DX_DRAW_VERTICES as u64 {
        return dx_refused(what, b"more than 256 instances or 16384 vertices in one draw");
    }
    let (layout_slot, vs, ps, vb) = (
        dx().ia_layout,
        dx().vertex_shader,
        dx().pixel_shader,
        dx().ia_vertices[0],
    );
    // The MRT binding: up to eight targets with null gaps, one
    // shared size proved when they were bound.  The first live
    // target is the geometry reference; a draw with no live
    // target at all is refused, as before.
    let bound_views = dx().bound_views;
    let view = bound_views.iter().copied().find(|&v| v != DX_NONE).unwrap_or(DX_NONE);
    if view == DX_NONE || layout_slot == DX_NONE || vs == DX_NONE || ps == DX_NONE || vb == DX_NONE {
        return dx_refused(what, b"target, layout, shaders and vertex buffer must all be bound");
    }
    let Some(viewport) = dx().viewports[0] else {
        return dx_refused(what, b"no viewport bound");
    };
    if !matches!(dx().topology, 1..=5) {
        return dx_refused(what, b"points, lines and triangles only, no adjacency");
    }
    if indexed && dx().ia_index == DX_NONE {
        return dx_refused(what, b"no index buffer bound");
    }
    if dx().mapped != DX_NONE
        && [vb, dx().ia_vertices[1], dx().ia_vertices[2], dx().ia_vertices[3], dx().ia_index,
            dx().vs_constant[0], dx().vs_constant[1], dx().vs_constant[2], dx().vs_constant[3],
            dx().ps_constant[0], dx().ps_constant[1], dx().ps_constant[2], dx().ps_constant[3],
            dx().gs_constant[0], dx().gs_constant[1], dx().gs_constant[2], dx().gs_constant[3]].contains(&dx().mapped) {
        return dx_refused(what, b"a mapped buffer");
    }
    let layout = dx().layouts[layout_slot - DX_LAYOUTS];
    let (vs_pos, vs_colour, vs_tex, vs_matrix) = dx().shaders[vs - DX_VERTEX_SHADERS];
    let (_ps_pos, ps_colour, ps_tex, _ps_matrix) = dx().shaders[ps - DX_VERTEX_SHADERS];
    // A mode-3 shader is a decoded DXBC program, executed below
    // in fixed point; a Flow descriptor keeps its pass-through.
    let vs_program: Option<&BcProgram> =
        (vs_matrix == 3).then(|| &*dxbc_program(vs));
    let ps_program: Option<&BcProgram> =
        (_ps_matrix == 3).then(|| &*dxbc_program(ps));
    let gs = dx().geometry_shader;
    let gs_program: Option<&BcProgram> = if gs == DX_NONE {
        None
    } else {
        let program = &*dxbc_gs_program(gs);
        if !program.used || !program.geometry {
            return dx_refused(what, b"the bound geometry shader is not a geometry program");
        }
        Some(program)
    };
    // The geometry stage's input primitive must be the class
    // the input assembler is feeding it.
    if let Some(program) = gs_program {
        let class_ok = match program.gs_input_primitive {
            1 => dx().topology == 1,
            2 => matches!(dx().topology, 2 | 3),
            _ => matches!(dx().topology, 4 | 5),
        };
        if !class_ok {
            return dx_refused(what, b"the geometry input primitive is not the bound topology class");
        }
    }
    // An output-merger UAV may not name a bound target's
    // resource: the same hazard OMSet proved, re-proved here
    // because the two bindings were made in separate calls.
    if dx().om_uav.iter().any(|&uav| {
        uav != DX_NONE
            && bound_views.iter().any(|&v| {
                v != DX_NONE
                    && dx().objects[uav].resource == dx().objects[v].resource
            })
    }) {
        return dx_refused(what, b"an output-merger UAV names a bound render target");
    }
    // cb0..cb3, flattened to 256 float4 rows per stage.
    // Kernel-held, not stack: a process's kernel stack is
    // 16 KiB and two stages of constants alone are 16 KiB.
    static mut DX_VS_CONSTANTS: [[i64; 4]; 256] = [[0; 4]; 256];
    static mut DX_PS_CONSTANTS: [[i64; 4]; 256] = [[0; 4]; 256];
    static mut DX_GS_CONSTANTS: [[i64; 4]; 256] = [[0; 4]; 256];
    let vs_constants = unsafe { &mut *ptr::addr_of_mut!(DX_VS_CONSTANTS) };
    let ps_constants = unsafe { &mut *ptr::addr_of_mut!(DX_PS_CONSTANTS) };
    let gs_constants = unsafe { &mut *ptr::addr_of_mut!(DX_GS_CONSTANTS) };
    *vs_constants = [[0; 4]; 256];
    *ps_constants = [[0; 4]; 256];
    *gs_constants = [[0; 4]; 256];
    for (program, bound, constants) in [
        (vs_program, dx().vs_constant, &mut *vs_constants),
        (ps_program, dx().ps_constant, &mut *ps_constants),
        (gs_program, dx().gs_constant, &mut *gs_constants),
    ] {
        if let Some(program) = program {
            for slot in 0..4 {
                let size = program.cb_sizes[slot];
                if size == 0 {
                    continue;
                }
                if bound[slot] == DX_NONE
                    || dx().objects[bound[slot]].width < size * 16
                {
                    return dx_refused(what, b"a declared cb0..cb3 needs its constant buffer bound whole");
                }
                let data = dx_buffer_data(bound[slot]);
                for i in 0..size as usize {
                    for c in 0..4 {
                        let Some(v) = dx_fixed(dword(data, i * 16 + c * 4)) else {
                            return dx_refused(what, b"a constant outside fixed point");
                        };
                        constants[slot * 64 + i][c] = v;
                    }
                }
            }
        }
    }
    if layout.pos_components != vs_pos || (layout.color_format != 0) != (vs_colour != 0) || (layout.tex_offset != u32::MAX) != (vs_tex != 0) {
        return dx_refused(what, b"the layout is not the bound vertex signature");
    }
    if (vs_matrix == 2) != (layout.offset_offset != u32::MAX) {
        return dx_refused(what, b"the layout is not the bound vertex signature");
    }
    if layout.offset_offset != u32::MAX && !instanced {
        return dx_refused(what, b"per-instance data needs an instanced draw");
    }
    if layout.offset_offset != u32::MAX && dx().ia_vertices[1] == DX_NONE {
        return dx_refused(what, b"no instance buffer at slot 1");
    }
    // With a geometry stage bound, the pixel shader's varyings
    // come from the geometry program's outputs, and the
    // geometry program's inputs from the vertex stage: each
    // link proved before a vertex is fetched.
    if let Some(program) = gs_program {
        let vs_colour_out = vs_program
            .map_or(layout.color_format != 0, |p| p.out_color != u32::MAX);
        let vs_tex_out = vs_program
            .map_or(layout.tex_offset != u32::MAX, |p| p.out_tex != u32::MAX);
        if program.in_color != u32::MAX && !vs_colour_out {
            return dx_refused(what, b"the geometry shader wants a colour the vertex stage has not");
        }
        if program.in_tex != u32::MAX && !vs_tex_out {
            return dx_refused(what, b"the geometry shader wants a TEXCOORD the vertex stage has not");
        }
        if ps_colour != 0 && program.out_color == u32::MAX {
            return dx_refused(what, b"the pixel shader wants a colour the geometry shader has not");
        }
        if ps_tex == 2 && program.out_tex == u32::MAX {
            return dx_refused(what, b"a DXBC TEXCOORD pixel shader needs TEXCOORD from the geometry shader");
        }
    } else {
        if ps_colour != 0 && layout.color_format == 0 {
            return dx_refused(what, b"the pixel shader wants a colour the layout has not");
        }
        if ps_tex == 2 && layout.tex_offset == u32::MAX {
            return dx_refused(what, b"a DXBC TEXCOORD pixel shader needs TEXCOORD in the layout");
        }
    }
    if ps_tex == 1 && (layout.tex_offset == u32::MAX || dx().ps_srv[0] == DX_NONE || dx().ps_sampler[0] == DX_NONE) {
        return dx_refused(what, b"a textured pixel shader needs TEXCOORD, a view and a sampler");
    }
    // Sampling any bound MRT target's own texture is refused
    // whole, whichever slot names it: the rasterizer writes the
    // targets in the same pass it would be reading.
    let samples_target = |srv: usize| {
        srv != DX_NONE && bound_views.iter().any(|&v| {
            v != DX_NONE && dx().objects[srv].resource == dx().objects[v].resource
        })
    };
    if ps_tex == 1 && samples_target(dx().ps_srv[0]) {
        return dx_refused(what, b"sampling a bound render target");
    }
    if ps_tex == 1 && dx().ps_srv[0] != DX_NONE
        && !(DX_TEXTURES..DX_VIEWS).contains(&dx().objects[dx().ps_srv[0]].resource)
    {
        return dx_refused(what, b"a buffer view is not a sampled texture");
    }
    // A DXBC pixel program's used t0..t3/s0..s3 slots each need
    // their view and sampler bound before a pixel changes.
    if let Some(program) = ps_program {
        for slot in 0..4 {
            if program.used_resource_mask & 1 << slot != 0 && dx().ps_srv[slot] == DX_NONE {
                return dx_refused(what, b"a DXBC sample shader needs every used t slot bound");
            }
            if program.used_sampler_mask & 1 << slot != 0 && dx().ps_sampler[slot] == DX_NONE {
                return dx_refused(what, b"a DXBC sample shader needs every used s slot bound");
            }
            if program.used_resource_mask & 1 << slot != 0 && samples_target(dx().ps_srv[slot]) {
                return dx_refused(what, b"sampling a bound render target");
            }
            if program.used_resource_mask & 1 << slot != 0
                && !(DX_TEXTURES..DX_VIEWS).contains(&dx().objects[dx().ps_srv[slot]].resource)
            {
                return dx_refused(what, b"a buffer view is not a sampled texture");
            }
        }
    }
    // A geometry program's used t0..t3/s0..s3 slots likewise:
    // bound, textured, and never a bound target, proved
    // before a vertex is fetched.
    if let Some(program) = gs_program {
        for slot in 0..4 {
            if program.used_resource_mask & 1 << slot != 0
                && (dx().gs_srv[slot] == DX_NONE
                    || dx().gs_sampler[slot] == DX_NONE
                    || samples_target(dx().gs_srv[slot])
                    || !(DX_TEXTURES..DX_VIEWS)
                        .contains(&dx().objects[dx().gs_srv[slot]].resource))
            {
                return dx_refused(
                    what,
                    b"a geometry sample shader needs every used t/s slot bound to a texture",
                );
            }
        }
    }
    let mut vp = [0i64; 4];
    for (i, out) in vp.iter_mut().enumerate() {
        let Some(v) = dx_fixed(viewport[i]) else {
            return dx_refused(what, b"a viewport field outside fixed point");
        };
        *out = v;
    }
    if vp[..2].iter().any(|&v| v.abs() > 8192 << 16)
        || vp[2..].iter().any(|&v| v <= 0 || v > 8192 << 16)
    {
        return dx_refused(what, b"a viewport past 8192 pixels");
    }
    // The VS constants.  A version-1 shader takes the optional
    // scale x/y, offset x/y in NDC it always took.  A version-2
    // matrix shader requires a bound constant buffer of at least
    // 64 bytes: sixteen row-major floats, each finite and at
    // most 16, applied to (x, y, z, 1) as a column vector.
    let mut transform = [65536i64, 65536, 0, 0];
    let mut matrix = [0i64; 16];
    if vs_matrix == 1 {
        if dx().vs_constant[0] == DX_NONE || dx().objects[dx().vs_constant[0]].width < 64 {
            return dx_refused(what, b"a matrix shader needs a 64-byte constant buffer");
        }
        let data = dx_buffer_data(dx().vs_constant[0]);
        for i in 0..16 {
            let Some(v) = dx_fixed(dword(data, i * 4)) else {
                return dx_refused(what, b"a matrix entry outside fixed point");
            };
            if v.abs() > 16 << 16 {
                return dx_refused(what, b"a matrix entry past 16");
            }
            matrix[i] = v;
        }
    } else if vs_matrix != 3 && dx().vs_constant[0] != DX_NONE {
        let data = dx_buffer_data(dx().vs_constant[0]);
        for i in 0..4 {
            let Some(v) = dx_fixed(dword(data, i * 4)) else {
                return dx_refused(what, b"a constant outside fixed point");
            };
            if v.abs() > 16 << 16 {
                return dx_refused(what, b"a constant past 16");
            }
            transform[i] = v;
        }
    }
    let stride = dx().ia_strides[0];
    if stride < layout.needed
        || (layout.offset_offset != u32::MAX && dx().ia_strides[1] < layout.inst_needed) {
        return dx_refused(what, b"the stride is smaller than the layout");
    }
    // Fetch and prove every vertex before a pixel changes.
    let vertices = unsafe { &mut *ptr::addr_of_mut!(DX_VERTICES) };
    for instance in 0..instances as usize {
    // This instance's slot-1 element: the step rate says how many
    // instances share one element before it advances.
    let (mut inst_off, mut inst_colour) = ([0i64; 2], [255u32; 4]);
    if layout.offset_offset != u32::MAX {
        let element = start_instance as u64 + instance as u64 / layout.step_rate as u64;
        let at = dx().ia_offsets[1] as u64 + element * dx().ia_strides[1] as u64;
        if at + layout.inst_needed as u64 > dx().objects[dx().ia_vertices[1]].width as u64 {
            return dx_refused(what, b"an instance outside the buffer");
        }
        let data = dx_buffer_data(dx().ia_vertices[1]);
        for i in 0..2 {
            let Some(v) = dx_fixed(dword(data, at as usize + layout.offset_offset as usize + i * 4))
            else { return dx_refused(what, b"an instance offset outside fixed point"); };
            if v.abs() > 16 << 16 { return dx_refused(what, b"an instance offset past 16"); }
            inst_off[i] = v;
        }
        let at = at as usize + layout.color_offset as usize;
        inst_colour = [data[at] as u32, data[at + 1] as u32, data[at + 2] as u32, data[at + 3] as u32];
    }
    for n in 0..count as usize {
        let index = if indexed {
            let ib = dx().ia_index;
            let size = if dx().ia_index_format == DXGI_FORMAT_R16_UINT { 2u32 } else { 4 };
            let Some(at) = (start as u64 + n as u64)
                .checked_mul(size as u64)
                .and_then(|v| v.checked_add(dx().ia_index_offset as u64))
            else {
                return dx_refused(what, b"an index outside the buffer");
            };
            if at + size as u64 > dx().objects[ib].width as u64 {
                return dx_refused(what, b"an index outside the buffer");
            }
            let data = dx_buffer_data(ib);
            let raw = if size == 2 {
                u16::from_le_bytes([data[at as usize], data[at as usize + 1]]) as i64
            } else {
                dword(data, at as usize) as i64
            };
            raw + base // BaseVertexLocation
        } else {
            start as i64 + n as i64
        };
        if index < 0 {
            return dx_refused(what, b"a negative vertex");
        }
        let at = dx().ia_offsets[0] as u64 + index as u64 * stride as u64;
        if at + layout.needed as u64 > dx().objects[vb].width as u64 {
            return dx_refused(what, b"a vertex outside the buffer");
        }
        let data = dx_buffer_data(vb);
        let mut pos = [0i64; 3];
        for i in 0..layout.pos_components as usize {
            let Some(v) = dx_fixed(dword(data, at as usize + layout.pos_offset as usize + i * 4))
            else {
                return dx_refused(what, b"a position outside fixed point");
            };
            if v.abs() > 16 << 16 {
                return dx_refused(what, b"a position past 16");
            }
            pos[i] = v;
        }
        let mut vertex = NO_DX_VERTEX;
        let mut color_fixed = [65536i64; 4];
        if layout.offset_offset != u32::MAX {
            (vertex.r, vertex.g, vertex.b, vertex.a) =
                (inst_colour[0], inst_colour[1], inst_colour[2], inst_colour[3]);
            pos[0] += inst_off[0];
            pos[1] += inst_off[1];
        } else if layout.color_format == DXGI_FORMAT_R32G32B32A32_FLOAT {
            let mut channels = [0u32; 4];
            for (i, out) in channels.iter_mut().enumerate() {
                let Some(v) =
                    dx_unorm8(dword(data, at as usize + layout.color_offset as usize + i * 4))
                else {
                    return dx_refused(what, b"a NaN colour channel");
                };
                *out = v;
            }
            (vertex.r, vertex.g, vertex.b, vertex.a) = (channels[0], channels[1], channels[2], channels[3]);
            for i in 0..4 {
                color_fixed[i] = dx_fixed(dword(data, at as usize + layout.color_offset as usize + i * 4)).unwrap_or(0);
            }
        } else if layout.color_format == DXGI_FORMAT_R8G8B8A8_UNORM {
            let at = at as usize + layout.color_offset as usize;
            (vertex.r, vertex.g, vertex.b, vertex.a) =
                (data[at] as u32, data[at + 1] as u32, data[at + 2] as u32, data[at + 3] as u32);
            for i in 0..4 { color_fixed[i] = data[at + i] as i64 * 65536 / 255; }
        }
        if layout.tex_offset != u32::MAX {
            let mut uv=[0i64;2];
            for i in 0..2 { let Some(x)=dx_fixed(dword(data, at as usize + layout.tex_offset as usize + i*4)) else { return dx_refused(what,b"a texture coordinate outside fixed point"); };
                if x.abs()>64<<16 { return dx_refused(what,b"a texture coordinate past 64"); } uv[i]=x; }
            (vertex.u,vertex.v)=(uv[0],uv[1]);
        }
        if ps_colour == 0 && vs_matrix != 3 {
            (vertex.r, vertex.g, vertex.b) = (255, 255, 255);
        }
        let (ndc_x, ndc_y, ndc_z) = if vs_matrix == 1 || vs_matrix == 3 {
            let mut clip = [0i64; 4];
            if let Some(program) = vs_program {
                // The real program, per vertex: POSITION and COLOR
                // in their declared registers, SV_Position and the
                // optional COLOR out.  No COLOR out is white.
                let mut inputs = [[0i64; 4]; 8];
                inputs[program.in_pos as usize] = [pos[0], pos[1], pos[2], 0];
                if program.in_color != u32::MAX {
                    inputs[program.in_color as usize] = color_fixed;
                }
                if program.in_tex != u32::MAX {
                    inputs[program.in_tex as usize] = [vertex.u, vertex.v, 0, 0];
                }
                let (outputs, _) = bc_execute(program, &[inputs], vs_constants, &|_, _, _, _, _| [0; 4], &mut |_, _, _| true, &mut |_, _, _| [0; 4]);
                clip = outputs[program.out_pos as usize];
                let colour = if program.out_color != u32::MAX {
                    outputs[program.out_color as usize]
                } else {
                    [65536; 4]
                };
                (vertex.r, vertex.g, vertex.b, vertex.a) =
                    (bc_unorm(colour[0]), bc_unorm(colour[1]), bc_unorm(colour[2]), bc_unorm(colour[3]));
                if program.out_tex != u32::MAX {
                    let uv = outputs[program.out_tex as usize];
                    (vertex.u, vertex.v) = (uv[0], uv[1]);
                }
            } else {
                for i in 0..4 {
                    clip[i] = (0..3).map(|j| matrix[i * 4 + j] * pos[j] / 65536).sum::<i64>()
                        + matrix[i * 4 + 3];
                }
            }
            if clip.iter().any(|v| v.abs() > 256 << 16) {
                return dx_refused(what, b"a clip coordinate past 256");
            }
            vertex.clip = clip;
            if matches!(dx().topology, 4 | 5) {
                // Triangles are clipped in clip space below, so a
                // vertex behind the eye is geometry, not an error;
                // projection waits for the clipped polygon.
                (0, 0, 0)
            } else {
                // Points and lines are not clipped here: a vertex
                // at or behind the eye refuses the whole draw
                // rather than dividing by a w that means nothing.
                if clip[3] <= 256 {
                    return dx_refused(what, b"a clip w at or under 1/256");
                }
                vertex.q = (1i64 << 32) / clip[3];
                (
                    clip[0] * 65536 / clip[3],
                    clip[1] * 65536 / clip[3],
                    clip[2] * 65536 / clip[3],
                )
            }
        } else {
            let x = pos[0] * transform[0] / 65536 + transform[2];
            let y = pos[1] * transform[1] / 65536 + transform[3];
            vertex.clip = [x, y, pos[2], 65536];
            (x, y, pos[2])
        };
        if ndc_x.abs() > 64 << 16 || ndc_y.abs() > 64 << 16 || ndc_z.abs() > 64 << 16 {
            return dx_refused(what, b"a transformed position past 64");
        }
        // NDC to the viewport, y flipped, all 16.16.
        vertex.x = vp[0] + (ndc_x + 65536) * vp[2] / 131072;
        vertex.y = vp[1] + (65536 - ndc_y) * vp[3] / 131072;
        vertex.z = ndc_z;
        vertices[instance * count as usize + n] = vertex;
    }
    }
    // The geometry stage, when bound: assemble each instance's
    // primitives, run the program per primitive, and collect
    // its emitted strips whole.  Emitting past the declared
    // ceiling or the draw bound, or a point/line vertex at or
    // behind the eye, refuses the draw before a pixel changes.
    // The fetched vertices' own bounds were already proved
    // above, so a geometry program cannot rescue a vertex the
    // fetch refused: the named bound of this stage.
    // The geometry stage's sampled sources, snapshotted whole
    // before it runs (the pixel stage re-snapshots its own
    // slots afterwards, so the shared snapshot rows are never
    // read stale).
    let mut gs_source_dims = [(0u32, 0u32); 4];
    let mut gs_source_slots = [DX_NONE; 4];
    let mut gs_source_mips = [(0u32, 1u32); 4];
    let mut gs_samplers = [[0u32; 13]; 4];
    if let Some(program) = gs_program {
        for slot in 0..4 {
            if dx().gs_sampler[slot] != DX_NONE {
                gs_samplers[slot] =
                    dx().samplers[dx().gs_sampler[slot] - DX_SAMPLERS];
            }
            if program.used_resource_mask & 1 << slot == 0 {
                continue;
            }
            let srv = dx().gs_srv[slot];
            gs_source_slots[slot] = dx().objects[srv].resource;
            gs_source_mips[slot] =
                (dx().objects[srv].mip_base, dx().objects[srv].mips);
            let o = dx().objects[gs_source_slots[slot]];
            gs_source_dims[slot] = (o.width, o.height);
            let copied = gpu::visit_program_resource(
                process,
                dx().context as u64,
                o.gpu as u64,
                false,
                &|bytes| {
                    let snap = &mut unsafe {
                        &mut *ptr::addr_of_mut!(DX_TEXTURE_SNAPSHOTS)
                    }[slot];
                    snap[..bytes.len()].copy_from_slice(bytes);
                    true
                },
            );
            if copied != 0 {
                return dx_refused(what, b"the GPU refused the texture snapshot");
            }
        }
    }
    let mut gs_emitted = 0usize;
    let gs_topology = gs_program.map_or(0, |p| p.gs_output_topology);
    if let Some(program) = gs_program {
        let emitted = unsafe { &mut *ptr::addr_of_mut!(DX_GS_VERTICES) };
        let cuts = unsafe { &mut *ptr::addr_of_mut!(DX_GS_CUTS) };
        *cuts = [false; DX_DRAW_VERTICES];
        let per = program.gs_input_primitive as usize;
        for instance in 0..instances as usize {
            let base = instance * count as usize;
            // Primitive start offsets inside this instance.
            let mut start = 0usize;
            loop {
                let complete = match dx().topology {
                    1 => start < count as usize,
                    2 => start + 2 <= count as usize,
                    3 => start + 2 <= count as usize,
                    4 => start + 3 <= count as usize,
                    _ => start + 3 <= count as usize,
                };
                if !complete {
                    break;
                }
                let mut inputs = [[[0i64; 4]; 8]; 3];
                for v in 0..per {
                    let vertex = vertices[base + start + v];
                    inputs[v][program.in_pos as usize] = vertex.clip;
                    if program.in_color != u32::MAX {
                        inputs[v][program.in_color as usize] = [
                            vertex.r as i64 * 65536 / 255,
                            vertex.g as i64 * 65536 / 255,
                            vertex.b as i64 * 65536 / 255,
                            vertex.a as i64 * 65536 / 255,
                        ];
                    }
                    if program.in_tex != u32::MAX {
                        inputs[v][program.in_tex as usize] =
                            [vertex.u, vertex.v, 0, 0];
                    }
                }
                let mut invocation_emitted = 0u32;
                let mut refused = false;
                let mut emit = |outputs: &[[i64; 4]; 8],
                                has_vertex: bool,
                                cut: bool|
                 -> bool {
                    if has_vertex {
                        invocation_emitted += 1;
                        if invocation_emitted > program.gs_max_vertices
                            || gs_emitted >= DX_DRAW_VERTICES
                        {
                            refused = true;
                            return false;
                        }
                        let clip = outputs[program.out_pos as usize];
                        if clip.iter().any(|v| v.abs() > 256 << 16) {
                            refused = true;
                            return false;
                        }
                        let mut vertex = NO_DX_VERTEX;
                        vertex.clip = clip;
                        if program.out_color != u32::MAX {
                            let colour = outputs[program.out_color as usize];
                            (vertex.r, vertex.g, vertex.b, vertex.a) = (
                                bc_unorm(colour[0]),
                                bc_unorm(colour[1]),
                                bc_unorm(colour[2]),
                                bc_unorm(colour[3]),
                            );
                        } else {
                            (vertex.r, vertex.g, vertex.b, vertex.a) =
                                (255, 255, 255, 255);
                        }
                        if program.out_tex != u32::MAX {
                            let uv = outputs[program.out_tex as usize];
                            (vertex.u, vertex.v) = (uv[0], uv[1]);
                        }
                        if gs_topology != 5 {
                            // Points and lines are not clipped
                            // here, exactly as fetched ones.
                            if clip[3] <= 256 {
                                refused = true;
                                return false;
                            }
                            vertex.q = (1i64 << 32) / clip[3];
                            let ndc = [
                                clip[0] * 65536 / clip[3],
                                clip[1] * 65536 / clip[3],
                                clip[2] * 65536 / clip[3],
                            ];
                            if ndc.iter().any(|v| v.abs() > 64 << 16) {
                                refused = true;
                                return false;
                            }
                            vertex.x = vp[0] + (ndc[0] + 65536) * vp[2] / 131072;
                            vertex.y = vp[1] + (65536 - ndc[1]) * vp[3] / 131072;
                            vertex.z = ndc[2];
                        }
                        emitted[gs_emitted] = vertex;
                        gs_emitted += 1;
                    }
                    if cut && gs_emitted > 0 {
                        cuts[gs_emitted - 1] = true;
                    }
                    true
                };
                bc_execute(
                    program,
                    &inputs[..per],
                    gs_constants,
                    &|resource, sampler, cu, cv, explicit| {
                        let (t, smp) = (resource as usize, sampler as usize);
                        let got = dx_sample_texture(
                            t,
                            gs_source_slots[t],
                            gs_source_dims[t],
                            gs_source_mips[t],
                            gs_samplers[smp],
                            cu,
                            cv,
                            explicit.unwrap_or(0),
                        );
                        core::array::from_fn(|i| got[i] as i64 * 65536 / 255)
                    },
                    &mut emit,
                    &mut |_, _, _| [0; 4],
                );
                if refused {
                    return dx_refused(
                        what,
                        b"a geometry emission past its declared bound",
                    );
                }
                // An invocation ends its strip: the next
                // primitive never stitches to this one.
                if gs_emitted > 0 {
                    cuts[gs_emitted - 1] = true;
                }
                start += match dx().topology {
                    1 => 1,
                    2 => 2,
                    3 => 1,
                    4 => 3,
                    _ => 1,
                };
            }
        }
    }
    let texture = dx().objects[dx().objects[view].resource];
    let topology = dx().topology;
    let count = count as usize;
    let total = count * instances as usize;
    // Clip rectangle: the viewport inside the target.
    let clip = [
        (vp[0] >> 16).clamp(0, texture.width as i64),
        (vp[1] >> 16).clamp(0, texture.height as i64),
        ((vp[0] + vp[2] + 65535) >> 16).clamp(0, texture.width as i64),
        ((vp[1] + vp[3] + 65535) >> 16).clamp(0, texture.height as i64),
    ];
    let raster = if dx().raster == DX_NONE { NO_DX_RASTER } else { dx().rasters[dx().raster - DX_RASTERIZERS] };
    let blend_state = if dx().blend == DX_NONE { NO_DX_BLEND_STATE } else { dx().blends[dx().blend - DX_BLENDS] };
    let factor = dx().blend_factor;
    // The live MRT targets compacted for the GPU door, with each
    // bound slot's place in that list and whether its format
    // really holds alpha.
    let mut target_gpu = [0u64; 8];
    let mut target_pos = [usize::MAX; 8];
    let mut target_alpha = [false; 8];
    let mut target_count = 0usize;
    for (i, &bound) in bound_views.iter().enumerate() {
        if bound == DX_NONE { continue; }
        let object = dx().objects[dx().objects[bound].resource];
        target_pos[i] = target_count;
        target_gpu[target_count] = object.gpu as u64;
        target_alpha[i] = object.format == DXGI_FORMAT_B8G8R8A8_UNORM;
        target_count += 1;
    }
    let depth_cfg = if dx().depth_state==DX_NONE {let mut v=[0u32;13];v[0]=1;v[1]=1;v[2]=2;v} else {dx().depth_states[dx().depth_state-DX_DEPTH_STATES]};
    let stencil_ref = dx().stencil_ref as u8;
    let depth_slot = if dx().bound_dsv==DX_NONE {DX_NONE} else {dx().objects[dx().bound_dsv].resource};
    if depth_cfg[3]!=0&&(depth_slot==DX_NONE||dx().objects[depth_slot].format!=DXGI_FORMAT_D24_UNORM_S8_UINT) {
        return dx_refused(what,b"stencil enabled without a D24S8 view");
    }
    let (dmin,dmax) = (dx_fixed(viewport[4]).unwrap_or(0), dx_fixed(viewport[5]).unwrap_or(65536));
    let mut clip = clip;
    if raster.scissor != 0 {
        let Some(r) = dx().scissors[0] else { return dx_refused(what, b"scissor enabled with no rectangle"); };
        clip[0] = clip[0].max(r[0] as i64); clip[1] = clip[1].max(r[1] as i64);
        clip[2] = clip[2].min(r[2] as i64); clip[3] = clip[3].min(r[3] as i64);
    }
    // The sampled sources t0..t3 and samplers s0..s3 this draw
    // really uses, snapshotted before a pixel changes.  A legacy
    // textured descriptor uses t0/s0; a DXBC program uses the
    // slots its sample instructions name, each proved bound and
    // none of them a bound target.
    let mut source_dims = [(0u32, 0u32); 4];
    let mut source_slots = [DX_NONE; 4];
    let mut source_mips = [(0u32, 1u32); 4];
    let mut samplers = [[0u32; 13]; 4];
    let needed = (if ps_tex == 1 { 1 } else { 0 })
        | ps_program.map_or(0, |p| p.used_resource_mask);
    for slot in 0..4 {
        if dx().ps_sampler[slot] != DX_NONE {
            samplers[slot] = dx().samplers[dx().ps_sampler[slot] - DX_SAMPLERS];
        }
        if needed & 1 << slot == 0 { continue; }
        let srv = dx().ps_srv[slot];
        source_slots[slot] = dx().objects[srv].resource;
        source_mips[slot] = (dx().objects[srv].mip_base, dx().objects[srv].mips);
        let o = dx().objects[source_slots[slot]];
        source_dims[slot] = (o.width, o.height);
        let copied = gpu::visit_program_resource(process, dx().context as u64, o.gpu as u64, false, &|bytes| {
            let snap = &mut unsafe { &mut *ptr::addr_of_mut!(DX_TEXTURE_SNAPSHOTS) }[slot];
            snap[..bytes.len()].copy_from_slice(bytes); true });
        if copied != 0 { return dx_refused(what, b"the GPU refused the texture snapshot"); }
    }
    // A Shader Model 5.0 pixel program's used u0..u3 slots:
    // bound at the output merger with the declared shape,
    // never a bound target, never a sampled source, never
    // mapped -- all proved before a pixel changes.  Buffer
    // UAVs write their kernel-held bytes directly; a texture
    // UAV is snapshotted whole, written in the snapshot while
    // the targets are visited, and copied back after, so no
    // nested GPU visit ever happens.
    let mut ps_uav_shapes: [Option<(usize, u32, u32, u32, u32)>; 4] = [None; 4];
    let mut ps_uav_tex: [Option<(usize, u32, u32, u32, u32)>; 4] = [None; 4];
    let ps_uav_views = dx().om_uav;
    if let Some(program) = ps_program {
        if program.used_uav_mask != 0 && !program.pixel_sm5 {
            return dx_refused(what, b"a pixel UAV needs a Shader Model 5.0 program");
        }
        for slot in 0..4 {
            if program.used_uav_mask & 1 << slot == 0 {
                continue;
            }
            let view = ps_uav_views[slot];
            if view == DX_NONE {
                return dx_refused(what, b"a used pixel u slot is not bound");
            }
            if program.uav_kind[slot] == 4 {
                let Some(shape) = dx_texture_view_shape(view) else {
                    return dx_refused(what, b"a bound pixel UAV is not a typed texture view");
                };
                if shape.4 != program.uav_return[slot]
                    || dx().mapped == shape.0
                    || source_slots.contains(&shape.0)
                {
                    return dx_refused(what, b"a pixel texture UAV format or hazard differs");
                }
                ps_uav_tex[slot] = Some(shape);
                continue;
            }
            let Some(shape) = dx_view_shape(view) else {
                return dx_refused(what, b"a bound pixel UAV no longer fits its buffer");
            };
            let (buffer, _, _, element, kind) = shape;
            if kind != program.uav_kind[slot]
                || (kind == 2 && element != program.uav_stride[slot])
                || dx().mapped == buffer
                || [vb, dx().ia_vertices[1], dx().ia_index].contains(&buffer)
            {
                return dx_refused(what, b"a bound pixel UAV shape differs from the declaration");
            }
            if kind == 1 {
                let format = dx().objects[view].format;
                let class = match format {
                    DXGI_FORMAT_R32_SINT | 4 => 3,
                    DXGI_FORMAT_R32_UINT | 3 => 4,
                    _ => 5,
                };
                if class != program.uav_return[slot]
                    || element / 4 < program.uav_decl_mask[slot].count_ones()
                {
                    return dx_refused(what, b"a typed pixel UAV format differs from the declaration");
                }
            }
            ps_uav_shapes[slot] = Some(shape);
        }
        for instruction in &program.instructions[..program.count] {
            if matches!(
                instruction.opcode,
                BC_IMM_ATOMIC_ALLOC | BC_IMM_ATOMIC_CONSUME
            ) {
                let view = ps_uav_views[instruction.uav as usize];
                if view == DX_NONE || dx().objects[view].misc & 6 == 0 {
                    return dx_refused(
                        what,
                        b"append/consume needs a view with the append or counter flag",
                    );
                }
            }
        }
    }
    // Snapshot the pixel texture UAVs and publish them for the
    // shared access path; cleared and copied back after the
    // raster visit, whatever it answers.
    static mut DX_PS_UAV_TEX: [[u8; 512 * 512 * 4]; 4] =
        [[0; 512 * 512 * 4]; 4];
    for slot in 0..4 {
        let Some((texture, width, height, _, _)) = ps_uav_tex[slot] else {
            continue;
        };
        let len = width as usize * height as usize * 4;
        let gpu = dx().objects[texture].gpu;
        let copied = gpu::visit_program_resource(
            process,
            dx().context as u64,
            gpu as u64,
            false,
            &|bytes| {
                let snap =
                    &mut unsafe { &mut *ptr::addr_of_mut!(DX_PS_UAV_TEX) }[slot];
                snap[..len].copy_from_slice(&bytes[..len]);
                true
            },
        );
        if copied != 0 {
            return dx_refused(what, b"the GPU refused the texture snapshot");
        }
        unsafe {
            let table = &mut *ptr::addr_of_mut!(DX_CS_TEX);
            table[slot] = (
                texture,
                (*ptr::addr_of_mut!(DX_PS_UAV_TEX))[slot].as_mut_ptr() as usize,
                len,
            );
        }
    }
    let pixels = core::cell::Cell::new(0u64);
    // The rectangle this draw actually writes, inclusive, so the
    // VirtIO transfer after it is that rectangle and not the
    // whole target.  Depth-rejected and clipped-away pixels never
    // enter it; a draw that writes nothing transfers nothing.
    let dirty: core::cell::Cell<Option<[i64; 4]>> = core::cell::Cell::new(None);
    let done = gpu::visit_program_resources_dirty(process, dx().context as u64, &target_gpu[..target_count], &|targets| {
        let mut put = |x: i64, y: i64, r: u32, g: u32, b: u32, a: u32, z: i64, u: i64, v: i64, front: bool, lods: [i64; 4], q: i64| {
            if x >= clip[0] && x < clip[2] && y >= clip[1] && y < clip[3] {
                if depth_slot!=DX_NONE && (depth_cfg[0]!=0||depth_cfg[3]!=0) {
                    let at=y as usize*texture.width as usize+x as usize;
                    let z=(dmin+z.clamp(0,65536)*(dmax-dmin)/65536) as i32;
                    // Front or back face ops, as the rasterizer saw
                    // the primitive; points and lines are front.
                    let face=if front {5} else {9};
                    let stored=dx_stencil_data(depth_slot)[at];
                    if depth_cfg[3]!=0 {
                        let read=depth_cfg[4] as u8;
                        if !dx_compare(depth_cfg[face+3],(stencil_ref&read) as i64,(stored&read) as i64) {
                            dx_stencil_data(depth_slot)[at]=dx_stencil_op(depth_cfg[face],stored,stencil_ref,(depth_cfg[4]>>8) as u8);
                            return;
                        }
                    }
                    let cell=dx_depth_data(depth_slot)[at];
                    if depth_cfg[0]!=0&&!dx_compare(depth_cfg[2],z as i64,cell as i64) {
                        if depth_cfg[3]!=0 { dx_stencil_data(depth_slot)[at]=dx_stencil_op(depth_cfg[face+1],stored,stencil_ref,(depth_cfg[4]>>8) as u8); }
                        return;
                    }
                    if depth_cfg[3]!=0 { dx_stencil_data(depth_slot)[at]=dx_stencil_op(depth_cfg[face+2],stored,stencil_ref,(depth_cfg[4]>>8) as u8); }
                    if depth_cfg[0]!=0&&depth_cfg[1]!=0 { dx_depth_data(depth_slot)[at]=z; }
                }
                let at = (y as usize * texture.width as usize + x as usize) * 4;
                // One source colour per bound target.  A DXBC
                // program runs once and each SV_TargetN feeds
                // target N; a bound target the program declares
                // no output for is left alone.  A legacy or
                // descriptor shader feeds every bound target the
                // same colour, as MRT without a program means.
                let mut srcs = [[0u32; 4]; 8];
                let mut write = [false; 8];
                let base = [r.min(255), g.min(255), b.min(255), a.min(255)];
                if let Some(program) = ps_program {
                    // The real pixel program, per pixel: SV_Position
                    // is the pixel centre, its depth and 1/w, COLOR
                    // the interpolated varying (8-bit, the named
                    // rasterizer bound), SV_TargetN the colours out.
                    let mut inputs = [[0i64; 4]; 8];
                    if program.in_pos != u32::MAX {
                        inputs[program.in_pos as usize] =
                            [x * 65536 + 32768, y * 65536 + 32768, z, q];
                    }
                    if program.in_color != u32::MAX {
                        inputs[program.in_color as usize] = [
                            base[0] as i64 * 65536 / 255, base[1] as i64 * 65536 / 255,
                            base[2] as i64 * 65536 / 255, base[3] as i64 * 65536 / 255];
                    }
                    if program.in_tex != u32::MAX {
                        inputs[program.in_tex as usize] = [u, v, 0, 0];
                    }
                    // Pixel UAV access through the same checked
                    // path compute uses.  Addresses and integer
                    // values cross as integers; a typed float or
                    // unorm value crosses as float bits.  A
                    // structured/raw/atomic value is an integer
                    // here, the named domain of this stage.
                    let mut ps_uav_io = |instruction: &BcInstruction,
                                         address: [i64; 4],
                                         value: [i64; 4]|
                     -> [i64; 4] {
                        let slot = instruction.uav as usize;
                        let typed_float = matches!(program.uav_kind[slot], 1 | 4)
                            && matches!(program.uav_return[slot], 1 | 5);
                        let words = |v: [i64; 4], float: bool| -> [u32; 4] {
                            core::array::from_fn(|i| {
                                if float {
                                    dx_float_bits(v[i])
                                } else {
                                    (v[i] / 65536) as i32 as u32
                                }
                            })
                        };
                        let got = dx_cs_io(
                            program,
                            instruction,
                            words(address, false),
                            words(value, typed_float),
                            &ps_uav_shapes,
                            &[None; 4],
                            &ps_uav_tex,
                            &[None; 4],
                            &ps_uav_views,
                        );
                        core::array::from_fn(|i| {
                            if typed_float
                                && matches!(
                                    instruction.opcode,
                                    BC_LD_UAV_TYPED
                                )
                            {
                                dx_fixed(got[i]).unwrap_or(if got[i] >> 31 != 0 {
                                    -(32768 << 16)
                                } else {
                                    32768 << 16
                                })
                            } else {
                                (got[i] as i32 as i64) << 16
                            }
                        })
                    };
                    let (all, discarded) = bc_execute(program, &[inputs], ps_constants,
                        &|resource, sampler, cu, cv, explicit| {
                            let (t, smp) = (resource as usize, sampler as usize);
                            let got = dx_sample_texture(t, source_slots[t], source_dims[t],
                                source_mips[t], samplers[smp], cu, cv,
                                explicit.unwrap_or(lods[t]));
                            core::array::from_fn(|i| got[i] as i64 * 65536 / 255)
                        }, &mut |_, _, _| true, &mut ps_uav_io);
                    if discarded { return; }
                    for i in 0..8 {
                        let reg = program.out_targets[i];
                        if bound_views[i] == DX_NONE || reg == u32::MAX { continue; }
                        let out = all[reg as usize];
                        srcs[i] = [bc_unorm(out[0]), bc_unorm(out[1]),
                                   bc_unorm(out[2]), bc_unorm(out[3])];
                        write[i] = true;
                    }
                } else {
                    let mut src = base;
                    if ps_tex == 1 {
                        let sampled = dx_sample_texture(0, source_slots[0], source_dims[0],
                            source_mips[0], samplers[0], u, v, lods[0]);
                        for i in 0..3 { src[i] = src[i] * sampled[i] / 255; }
                        src[3] = src[3] * sampled[3] / 255;
                    }
                    for i in 0..8 {
                        if bound_views[i] != DX_NONE { srcs[i] = src; write[i] = true; }
                    }
                }
                if !write.iter().any(|&w| w) { return; }
                // Each written target blends against its own old
                // pixels, by its own description when the state is
                // independent and by target 0's otherwise (the
                // stored rows already say which).
                for i in 0..8 {
                    if !write[i] { continue; }
                    let blend = blend_state.targets[i];
                    let src = srcs[i];
                    let a = src[3];
                    let bytes = &mut targets[target_pos[i]];
                    let old = dword(bytes, at);
                    let dst = [old >> 16 & 255, old >> 8 & 255, old & 255, old >> 24 & 255];
                    let dst_a = if target_alpha[i] { dst[3] } else { 255 };
                    let f = |kind: u32, c: usize| -> u32 { match kind {
                        1 => 0, 2 => 255, 3 => src[c], 4 => 255 - src[c],
                        5 => a, 6 => 255 - a, 7 => dst_a, 8 => 255 - dst_a,
                        9 => dst[c], 10 => 255 - dst[c],
                        11 => a.min(255 - dst_a), 12 => factor[c], 13 => 255 - factor[c],
                        14 => factor[3], 15 => 255 - factor[3],
                        _ => 255 } };
                    let mut out = dst;
                    for c in 0..3 {
                        if blend.mask & (1 << c) == 0 { continue; }
                        out[c] = if blend.enable == 0 { src[c] } else {
                            let (sv, dv) = (src[c] as i32 * f(blend.src, c) as i32 / 255,
                                            dst[c] as i32 * f(blend.dst, c) as i32 / 255);
                            (match blend.op { 2 => sv - dv, 3 => dv - sv, 4 => sv.min(dv), 5 => sv.max(dv), _ => sv + dv })
                                .clamp(0, 255) as u32 };
                    }
                    if blend.mask & 8 != 0 {
                        out[3] = if blend.enable == 0 { a } else {
                            let (sv, dv) = (a as i32 * f(blend.src_a, 3) as i32 / 255,
                                            dst_a as i32 * f(blend.dst_a, 3) as i32 / 255);
                            (match blend.op_a { 2 => sv - dv, 3 => dv - sv, 4 => sv.min(dv), 5 => sv.max(dv), _ => sv + dv })
                                .clamp(0, 255) as u32 };
                    }
                    let out_a = if target_alpha[i] { out[3] } else { 255 };
                    bytes[at..at + 4].copy_from_slice(
                        &(out_a << 24 | out[0] << 16 | out[1] << 8 | out[2]).to_le_bytes());
                }
                pixels.set(pixels.get() + 1);
                dirty.set(Some(match dirty.get() {
                    None => [x, y, x, y],
                    Some([a, b, c, d]) => [a.min(x), b.min(y), c.max(x), d.max(y)],
                }));
            }
        };
        let vertices = unsafe { &*ptr::addr_of!(DX_VERTICES) };
        let live = |v: &DxVertex| raster.depth_clip == 0 || (0..=65536).contains(&v.z);
        let line = |p: DxVertex, q: DxVertex, front: bool, put: &mut dyn FnMut(i64, i64, u32, u32, u32, u32, i64, i64, i64, bool, [i64; 4], i64)| {
            if !live(&p) || !live(&q) {
                return;
            }
            let steps = ((q.x - p.x).abs().max((q.y - p.y).abs()) >> 16).max(1);
            for i in 0..=steps {
                // Perspective-correct: attributes ride 1/w, while
                // NDC depth is affine in screen space, as in real
                // hardware.  With w = 1 at both ends this is the
                // old affine mix exactly.
                let den = (steps - i) as i128 * p.q as i128 + i as i128 * q.q as i128;
                let mix = |a: i64, b: i64| -> i64 {
                    (((steps - i) as i128 * p.q as i128 * a as i128
                        + i as i128 * q.q as i128 * b as i128) / den) as i64
                };
                put(
                    (p.x + (q.x - p.x) * i / steps) >> 16,
                    (p.y + (q.y - p.y) * i / steps) >> 16,
                    mix(p.r as i64, q.r as i64) as u32,
                    mix(p.g as i64, q.g as i64) as u32,
                    mix(p.b as i64, q.b as i64) as u32,
                    mix(p.a as i64, q.a as i64) as u32,
                    p.z + (q.z - p.z) * i / steps,
                    mix(p.u, q.u),
                    mix(p.v, q.v),
                    front,
                    [0; 4],
                    (den / steps as i128) as i64,
                );
            }
        };
        let triangle =
            |input: [DxVertex; 3], put: &mut dyn FnMut(i64, i64, u32, u32, u32, u32, i64, i64, i64, bool, [i64; 4], i64)| {
                let (polygon, kept) =
                    dx_clip_triangle(input, vp, raster.depth_clip != 0);
                if kept < 3 {
                    return;
                }
                // Culling by the clipped polygon's signed area, in
                // the same sign convention the old per-triangle
                // edge test used.
                let signed: i128 = -(0..kept)
                    .map(|i| {
                        let (a, b) = (polygon[i], polygon[(i + 1) % kept]);
                        a.x as i128 * b.y as i128 - b.x as i128 * a.y as i128
                    })
                    .sum::<i128>();
                if signed == 0 {
                    return;
                }
                let front = if raster.ccw != 0 { signed < 0 } else { signed > 0 };
                if (raster.cull == 3 && !front) || (raster.cull == 2 && front) {
                    return;
                }
                if raster.fill == 2 {
                    for i in 0..kept {
                        line(polygon[i], polygon[(i + 1) % kept], front, put);
                    }
                    return;
                }
                for fan in 1..kept - 1 {
                let v = [polygon[0], polygon[fan], polygon[fan + 1]];
                let edge = |p: &DxVertex, q: &DxVertex, x: i64, y: i64| -> i128 {
                    (x - p.x) as i128 * (q.y - p.y) as i128
                        - (y - p.y) as i128 * (q.x - p.x) as i128
                };
                let area = edge(&v[0], &v[1], v[2].x, v[2].y);
                if area == 0 {
                    continue;
                }
                let lods = core::array::from_fn(|slot| {
                    if source_dims[slot].0 > 0 { dx_lod(v, source_dims[slot].0, source_dims[slot].1) } else { 0 }
                });
                let x0 = (v.iter().map(|p| p.x).min().unwrap() >> 16).max(clip[0]);
                let x1 = ((v.iter().map(|p| p.x).max().unwrap() >> 16) + 1).min(clip[2]);
                let y0 = (v.iter().map(|p| p.y).min().unwrap() >> 16).max(clip[1]);
                let y1 = ((v.iter().map(|p| p.y).max().unwrap() >> 16) + 1).min(clip[3]);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let (cx, cy) = (x * 65536 + 32768, y * 65536 + 32768);
                        let w = [
                            edge(&v[1], &v[2], cx, cy),
                            edge(&v[2], &v[0], cx, cy),
                            edge(&v[0], &v[1], cx, cy),
                        ];
                        if w.iter().any(|&e| (e < 0) != (area < 0) && e != 0) {
                            continue;
                        }
                        // Colour and UV are perspective-correct
                        // (barycentric weights times 1/w); NDC
                        // depth stays affine in screen space.
                        // All w = 1 cancels to the old arithmetic.
                        let den: i128 = (0..3).map(|i| w[i] * v[i].q as i128).sum();
                        if den == 0 { continue; }
                        let channel = |f: fn(&DxVertex) -> u32| -> u32 {
                            let sum: i128 = (0..3)
                                .map(|i| w[i] * v[i].q as i128 * f(&v[i]) as i128)
                                .sum();
                            (sum / den).clamp(0, 255) as u32
                        };
                        let coord = |f: fn(&DxVertex) -> i64| {
                            ((0..3).map(|i| w[i] * v[i].q as i128 * f(&v[i]) as i128).sum::<i128>()
                                / den) as i64
                        };
                        let depth = ((0..3).map(|i| w[i] * v[i].z as i128).sum::<i128>() / area) as i64;
                        put(x, y, channel(|p| p.r), channel(|p| p.g), channel(|p| p.b), channel(|p| p.a), depth, coord(|p| p.u), coord(|p| p.v), front, lods, (den / area) as i64);
                    }
                }
                }
            };
        if gs_topology != 0 {
            // The geometry stage's emitted strips: points, line
            // segments or triangles inside each strip only, a
            // cut (or an invocation's end) never stitching.
            let emitted = unsafe { &*ptr::addr_of!(DX_GS_VERTICES) };
            let cuts = unsafe { &*ptr::addr_of!(DX_GS_CUTS) };
            let mut segment_start = 0usize;
            for end in 0..gs_emitted {
                if !cuts[end] && end + 1 != gs_emitted {
                    continue;
                }
                let segment = &emitted[segment_start..=end];
                match gs_topology {
                    1 => {
                        for v in segment {
                            if live(v) {
                                put(v.x >> 16, v.y >> 16, v.r, v.g, v.b, v.a, v.z, v.u, v.v, true, [0; 4], v.q);
                            }
                        }
                    }
                    3 => {
                        for pair in segment.windows(2) {
                            line(pair[0], pair[1], true, &mut put);
                        }
                    }
                    _ => {
                        for t in segment.windows(3) {
                            triangle([t[0], t[1], t[2]], &mut put);
                        }
                    }
                }
                segment_start = end + 1;
            }
        } else {
        // One instance at a time, so a strip never stitches two
        // instances together.
        for vertices in vertices[..total].chunks(count) {
        match topology {
            1 => {
                for v in vertices {
                    if live(v) {
                        put(v.x >> 16, v.y >> 16, v.r, v.g, v.b, v.a, v.z, v.u, v.v, true, [0; 4], v.q);
                    }
                }
            }
            2 => {
                for pair in vertices.chunks_exact(2) {
                    line(pair[0], pair[1], true, &mut put);
                }
            }
            3 => {
                for pair in vertices.windows(2) {
                    line(pair[0], pair[1], true, &mut put);
                }
            }
            4 => {
                for t in vertices.chunks_exact(3) {
                    triangle([t[0], t[1], t[2]], &mut put);
                }
            }
            _ => {
                for t in vertices.windows(3) {
                    triangle([t[0], t[1], t[2]], &mut put);
                }
            }
        }
        }
        }
        dirty.get().map(|[a, b, c, d]| {
            [a as u32, b as u32, (c - a + 1) as u32, (d - b + 1) as u32]
        })
    });
    // The pixel texture UAV snapshots go back whole, and the
    // published table is cleared whatever happened.
    for slot in 0..4 {
        let Some((texture, width, height, _, _)) = ps_uav_tex[slot] else {
            continue;
        };
        let len = width as usize * height as usize * 4;
        let gpu = dx().objects[texture].gpu;
        gpu::visit_program_resource_dirty(
            process,
            dx().context as u64,
            gpu as u64,
            &|backing| {
                let snap =
                    &unsafe { &*ptr::addr_of!(DX_PS_UAV_TEX) }[slot];
                backing[..len].copy_from_slice(&snap[..len]);
                Some([0, 0, width, height])
            },
        );
    }
    unsafe {
        *ptr::addr_of_mut!(DX_CS_TEX) = [(DX_NONE, 0, 0); 8];
    }
    if done != 0 {
        return dx_refused(what, b"the GPU refused the transfer");
    }
    let transfer_bytes = dirty
        .get()
        .map(|[a, b, c, d]| ((c - a + 1) * (d - b + 1) * 4) as u64 * target_count as u64)
        .unwrap_or(0);
    dx().draws += 1;
    dx().drawn_pixels += pixels.get();
    serial::write(b"dx: ");
    serial::write(what);
    serial::write(b" topology=");
    serial::num(topology as u64);
    serial::write(b" vertices=");
    serial::num(count as u64);
    serial::write(b" pixels=");
    serial::num(pixels.get());
    serial::write(b" transferBytes=");
    serial::num(transfer_bytes);
    serial::write(b" instances=");
    serial::num(instances as u64);
    serial::write(b" software rasterizer, CPU\n");
    0
}

// ---- rasterizer, scissor and blend state -----------------------------------
// Real state the software rasterizer obeys: solid/wireframe, cull
// none/front/back with the front winding, depth clipping on or off,
// one scissor rectangle, and blending per render target (factors,
// add/subtract/reverse/min/max, write mask, blend factor), one
// description for all eight MRT targets or an independent one
// each.  No depth bias, multisampling, antialiased lines or
// alpha-to-coverage; those descriptions are refused whole.

fn dx_create_raster(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) || a[2] == 0 || !range_ok(process, a[2], 8, true) { return E_POINTER; }
    dx_out(process, a[2], 0);
    let mut d = [0u8; 40];
    if a[1] == 0 || !copy_from_user(process, a[1], &mut d) { return E_POINTER; }
    let r = DxRaster { fill: dword(&d,0), cull: dword(&d,4), ccw: dword(&d,8), depth_clip: dword(&d,24), scissor: dword(&d,28) };
    if !matches!(r.fill,2|3) || !matches!(r.cull,1..=3) || r.ccw>1 || r.depth_clip>1 || r.scissor>1
        || dword(&d,12)!=0 || dword(&d,16)!=0 || dword(&d,20)!=0 || dword(&d,32)!=0 || dword(&d,36)!=0 { return E_INVALIDARG; }
    let Some(slot)=(DX_RASTERIZERS..DX_BLENDS).find(|&s|!dx().objects[s].used) else { return E_OUTOFMEMORY; };
    let made=dx_make(process,slot,0,0,0); dx().rasters[slot-DX_RASTERIZERS]=r; dx_addref(DX_DEVICE); dx_out(process,a[2],made);
    serial::write(b"dx: rasterizer state fill="); serial::num(r.fill as u64);
    serial::write(b" cull="); serial::num(r.cull as u64); serial::write(b"\n"); S_OK
}

fn dx_create_blend(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) || a[2] == 0 || !range_ok(process, a[2], 8, true) { return E_POINTER; }
    dx_out(process, a[2], 0);
    let mut d = [0u8; 264];
    if a[1] == 0 || !copy_from_user(process, a[1], &mut d) { return E_POINTER; }
    // AlphaToCoverageEnable is refused by name; IndependentBlend-
    // Enable chooses one description for all targets or one each.
    if dword(&d,0)!=0 { return E_INVALIDARG; }
    let independent=dword(&d,4);
    if independent>1 { return E_INVALIDARG; }
    let read=|at:usize| DxBlend { enable:dword(&d,at), src:dword(&d,at+4), dst:dword(&d,at+8), op:dword(&d,at+12),
        src_a:dword(&d,at+16), dst_a:dword(&d,at+20), op_a:dword(&d,at+24), mask:dword(&d,at+28) };
    let factor=|v:u32| matches!(v,1..=15);
    let valid=|b:&DxBlend| b.enable<=1 && factor(b.src) && factor(b.dst) && factor(b.src_a) && factor(b.dst_a)
        && matches!(b.op,1..=5) && matches!(b.op_a,1..=5) && b.mask<=15;
    let mut state=NO_DX_BLEND_STATE;
    state.independent=independent;
    // Without independence only target 0's description is read, as
    // Direct3D states; the rest of the description may hold
    // anything and is not this state object's business.  With it,
    // all eight are proved whole before the object exists.
    let named=if independent!=0 {8} else {1};
    for i in 0..named {
        let b=read(8+i*32);
        if !valid(&b) { return E_INVALIDARG; }
        state.targets[i]=b;
    }
    if independent==0 { state.targets=[state.targets[0];8]; }
    let Some(slot)=(DX_BLENDS..DX_DEPTHS).find(|&s|!dx().objects[s].used) else { return E_OUTOFMEMORY; };
    let made=dx_make(process,slot,0,0,0); dx().blends[slot-DX_BLENDS]=state; dx_addref(DX_DEVICE); dx_out(process,a[2],made);
    serial::write(b"dx: blend state independent="); serial::num(independent as u64);
    serial::write(b" enable="); serial::num(state.targets[0].enable as u64);
    serial::write(b" mask="); serial::num(state.targets[0].mask as u64); serial::write(b"\n"); S_OK
}

fn dx_rs_set_state(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT) { return dx_refused(b"RSSetState",b"not the immediate context"); }
    let slot=if a[1]==0 {DX_NONE} else { let Some(s)=dx_object(process,a[1]).filter(|s|(DX_RASTERIZERS..DX_BLENDS).contains(s)) else { return dx_refused(b"RSSetState",b"not a live rasterizer state"); }; s };
    let mut h=dx().raster; dx_bind(process,&mut h,slot); dx().raster=h; 0
}
fn dx_rs_get_state(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT) || a[1]==0 || !range_ok(process,a[1],8,true) { return dx_refused(b"RSGetState",b"context or output"); }
    let v=if dx().raster==DX_NONE {0} else {dx_addref(dx().raster);dx_address(dx().raster)}; dx_out(process,a[1],v); 0
}
fn dx_rs_set_scissor(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT) { return dx_refused(b"RSSetScissorRects",b"not the immediate context"); }
    let count=a[1] as u32 as usize;
    if count>4 { return dx_refused(b"RSSetScissorRects",b"more than four rectangles"); }
    let mut wanted=[None;4];
    if count>0 {
        let mut d=[0u8;64];
        if a[2]==0||!copy_from_user(process,a[2],&mut d[..count*16]) { return dx_refused(b"RSSetScissorRects",b"rectangles outside the process"); }
        for slot in 0..count {
            let r=core::array::from_fn(|i|dword(&d,slot*16+i*4) as i32);
            if r[2]<r[0]||r[3]<r[1] { return dx_refused(b"RSSetScissorRects",b"an inverted rectangle"); }
            wanted[slot]=Some(r);
        }
    }
    dx().scissors=wanted; dx().scissor_count=count as u32; 0
}
fn dx_rs_get_scissor(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT)||a[1]==0||!range_ok(process,a[1],4,true) { return dx_refused(b"RSGetScissorRects",b"context or count"); }
    let mut c=[0u8;4]; if !copy_from_user(process,a[1],&mut c) { return 0; }
    let cap=dword(&c,0); if cap>16||(cap>0&&a[2]!=0&&!range_ok(process,a[2],cap as u64*16,true)) { return dx_refused(b"RSGetScissorRects",b"capacity or output"); }
    copy_to_user(process,a[1],&dx().scissor_count.to_le_bytes());
    if a[2]!=0 {
        for slot in 0..(cap.min(dx().scissor_count) as usize) {
            if let Some(r)=dx().scissors[slot] {
                let mut d=[0u8;16];
                for i in 0..4 { d[i*4..i*4+4].copy_from_slice(&r[i].to_le_bytes()); }
                copy_to_user(process,a[2]+slot as u64*16,&d);
            }
        }
    }
    0
}
fn dx_om_set_blend(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT) { return dx_refused(b"OMSetBlendState",b"not the immediate context"); }
    if a[3] as u32!=u32::MAX { return dx_refused(b"OMSetBlendState",b"a sample mask other than all"); }
    let slot=if a[1]==0 {DX_NONE} else { let Some(s)=dx_object(process,a[1]).filter(|s|(DX_BLENDS..DX_DEPTHS).contains(s)) else { return dx_refused(b"OMSetBlendState",b"not a live blend state"); }; s };
    let mut factor=[255u32;4]; let mut bits=[0x3f80_0000u32;4];
    if a[2]!=0 { let mut d=[0u8;16]; if !copy_from_user(process,a[2],&mut d) { return dx_refused(b"OMSetBlendState",b"factor outside the process"); }
        for i in 0..4 { bits[i]=dword(&d,i*4); let Some(v)=dx_unorm8(bits[i]) else { return dx_refused(b"OMSetBlendState",b"a NaN blend factor"); }; factor[i]=v; } }
    let mut h=dx().blend; dx_bind(process,&mut h,slot); dx().blend=h; dx().blend_factor=factor; dx().blend_factor_bits=bits; 0
}
fn dx_om_get_blend(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT)||(a[1]!=0&&!range_ok(process,a[1],8,true))||(a[2]!=0&&!range_ok(process,a[2],16,true))||(a[3]!=0&&!range_ok(process,a[3],4,true)) { return dx_refused(b"OMGetBlendState",b"context or output"); }
    if a[1]!=0 { let v=if dx().blend==DX_NONE {0} else {dx_addref(dx().blend);dx_address(dx().blend)}; dx_out(process,a[1],v); }
    if a[2]!=0 { let mut d=[0u8;16]; for i in 0..4 { d[i*4..i*4+4].copy_from_slice(&dx().blend_factor_bits[i].to_le_bytes()); } copy_to_user(process,a[2],&d); }
    if a[3]!=0 { copy_to_user(process,a[3],&u32::MAX.to_le_bytes()); } 0
}
fn dx_state_desc(process: usize, a: &[u64; 12]) -> u64 {
    let Some(slot)=dx_object(process,a[0]).filter(|s|(DX_RASTERIZERS..DX_DEPTHS).contains(s)||(DX_DEPTH_STATES..DX_SRVS).contains(s)||*s>=DX_SAMPLERS) else { return 0; };
    if slot>=DX_DEPTH_STATES { let mut d=[0u8;52]; let stored=if slot>=DX_SAMPLERS {dx().samplers[slot-DX_SAMPLERS]} else {dx().depth_states[slot-DX_DEPTH_STATES]}; for (i,v) in stored.iter().enumerate() {d[i*4..i*4+4].copy_from_slice(&v.to_le_bytes());} copy_to_user(process,a[1],&d);
    } else if slot<DX_BLENDS { let r=dx().rasters[slot-DX_RASTERIZERS]; let mut d=[0u8;40];
        for (at,v) in [(0,r.fill),(4,r.cull),(8,r.ccw),(24,r.depth_clip),(28,r.scissor)] {d[at..at+4].copy_from_slice(&v.to_le_bytes());}
        copy_to_user(process,a[1],&d);
    } else { let state=dx().blends[slot-DX_BLENDS]; let mut d=[0u8;264];
        d[4..8].copy_from_slice(&state.independent.to_le_bytes());
        // Exactly what was created: without independence the eight
        // rows all carry target 0's description, which is what
        // governs every target either way.
        for (i,b) in state.targets.iter().enumerate() {
            for (off,v) in [(0,b.enable),(4,b.src),(8,b.dst),(12,b.op),(16,b.src_a),(20,b.dst_a),(24,b.op_a),(28,b.mask)] {
                let at=8+i*32+off; d[at..at+4].copy_from_slice(&v.to_le_bytes());
            }
        }
        copy_to_user(process,a[1],&d); } 0
}

// ---- depth buffer ------------------------------------------------------------
// Two kernel-held D32_FLOAT surfaces (16.16 fixed point), views,
// clear, and a depth state: enable, write mask and all eight
// comparison functions.  Stencil does not exist and a description
// enabling it is refused.  CPU depth in the software rasterizer.

fn dx_create_dsv(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_DEVICE)||a[3]==0||!range_ok(process,a[3],8,true) { return E_POINTER; }
    dx_out(process,a[3],0);
    let Some(texture)=dx_object(process,a[1]).filter(|s|(DX_DEPTHS..DX_DSVS).contains(s)) else { return E_INVALIDARG; };
    if a[2]!=0 { let mut d=[0u8;24]; if !copy_from_user(process,a[2],&mut d) { return E_POINTER; }
        if !(dword(&d,0)==0||dword(&d,0)==dx().objects[texture].format)||dword(&d,4)!=3||d[8..].iter().any(|&b|b!=0) { return E_INVALIDARG; } }
    let Some(slot)=(DX_DSVS..DX_DEPTH_STATES).find(|&s|!dx().objects[s].used) else { return E_OUTOFMEMORY; };
    let o=dx().objects[texture]; let at=dx_make(process,slot,0,o.width,o.height);
    dx().objects[slot].resource=texture; dx_addref(texture); dx_addref(DX_DEVICE); dx_out(process,a[3],at);
    serial::write(b"dx: DepthStencilView format="); serial::num(o.format as u64); serial::write(b"\n"); S_OK
}
fn dx_create_depth_state(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_DEVICE)||a[2]==0||!range_ok(process,a[2],8,true) { return E_POINTER; }
    dx_out(process,a[2],0); let mut d=[0u8;52];
    if a[1]==0||!copy_from_user(process,a[1],&mut d) { return E_POINTER; }
    let v:[u32;13]=core::array::from_fn(|i|dword(&d,i*4));
    // StencilEnable, the two mask bytes at 16/17 (padding zero),
    // then front and back fail/depth-fail/pass ops and functions.
    // A disabled stencil still may not carry nonsense ops the
    // moment it names any; all-zero (the old tests) stays legal.
    if v[0]>1||v[1]>1||!matches!(v[2],1..=8)||v[3]>1||v[4]>>16!=0
        ||(v[3]!=0&&(v[5..8].iter().chain(&v[9..12]).any(|x|!matches!(x,1..=8))
            ||!matches!(v[8],1..=8)||!matches!(v[12],1..=8)))
        ||(v[3]==0&&v[5..].iter().any(|&x|x!=0&&!matches!(x,1..=8))) { return E_INVALIDARG; }
    let Some(slot)=(DX_DEPTH_STATES..DX_SRVS).find(|&s|!dx().objects[s].used) else { return E_OUTOFMEMORY; };
    let at=dx_make(process,slot,0,0,0); dx().depth_states[slot-DX_DEPTH_STATES]=v; dx_addref(DX_DEVICE); dx_out(process,a[2],at);
    serial::write(b"dx: depth state enable="); serial::num(v[0] as u64); serial::write(b" func="); serial::num(v[2] as u64); serial::write(b"\n"); S_OK
}
fn dx_clear_dsv(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT) { return dx_refused(b"ClearDepthStencilView",b"not the immediate context"); }
    let Some(view)=dx_object(process,a[1]).filter(|s|(DX_DSVS..DX_DEPTH_STATES).contains(s)) else { return dx_refused(b"ClearDepthStencilView",b"not a live depth view"); };
    let flags=a[2] as u32; let o=dx().objects[view];
    let stencil=dx().objects[o.resource].format==DXGI_FORMAT_D24_UNORM_S8_UINT;
    if flags==0||flags&!3!=0||(flags&2!=0&&!stencil) { return dx_refused(b"ClearDepthStencilView",b"no flag, an unknown flag, or stencil on D32"); }
    let cells=o.width as usize*o.height as usize;
    if flags&1!=0 {
        let Some(z)=dx_fixed(a[3] as u32) else { return dx_refused(b"ClearDepthStencilView",b"a NaN or infinite depth"); };
        dx_depth_data(o.resource)[..cells].fill(z.clamp(0,65536) as i32);
    }
    if flags&2!=0 { dx_stencil_data(o.resource)[..cells].fill(a[4] as u8); }
    serial::write(b"dx: depth-stencil cleared flags="); serial::num(flags as u64);
    serial::write(b" stencil="); serial::num((a[4] as u8) as u64); serial::write(b"
"); 0
}
fn dx_om_set_depth(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT) { return dx_refused(b"OMSetDepthStencilState",b"not the immediate context"); }
    let slot=if a[1]==0 {DX_NONE} else { let Some(s)=dx_object(process,a[1]).filter(|s|(DX_DEPTH_STATES..DX_SRVS).contains(s)) else { return dx_refused(b"OMSetDepthStencilState",b"not a live depth state"); }; s };
    let mut h=dx().depth_state; dx_bind(process,&mut h,slot); dx().depth_state=h; dx().stencil_ref=a[2] as u32; 0
}
fn dx_om_get_depth(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_CONTEXT)||(a[1]!=0&&!range_ok(process,a[1],8,true))||(a[2]!=0&&!range_ok(process,a[2],4,true)) { return dx_refused(b"OMGetDepthStencilState",b"context or output"); }
    if a[1]!=0 { let v=if dx().depth_state==DX_NONE {0} else {dx_addref(dx().depth_state);dx_address(dx().depth_state)}; dx_out(process,a[1],v); }
    if a[2]!=0 { copy_to_user(process,a[2],&dx().stencil_ref.to_le_bytes()); } 0
}


// ---- texture sampling ---------------------------------------------------------
// One B8G8R8X8 shader-resource view (at most 512x512, snapshotted
// from its real VirtIO backing before a draw) and one sampler:
// point or trilinear, wrap/clamp/border, a mip chain with
// derivative LOD, bias and MinLOD/MaxLOD.  No anisotropy,
// comparison, GenerateMips or GPU sampling.

/// GenerateMips, void as Direct3D shapes it: every level below
/// the view's most detailed one is box-filtered from the level
/// above (2x2 average, edges clamped, rounded to nearest), on
/// the CPU over the kernel-held chain -- level 0 read from the
/// texture's own backing when the view starts there.  Only a
/// texture created with D3D11_RESOURCE_MISC_GENERATE_MIPS and
/// shader-resource + render-target bind may be generated, as
/// Direct3D requires; anything else is a whole no-op with a
/// bounded serial line, never a half-generated chain.
fn dx_generate_mips(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"GenerateMips";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let Some(view) = dx_object(process, a[1]).filter(|s| (DX_SRVS..DX_SAMPLERS).contains(s))
    else {
        return dx_refused(what, b"not a live shader-resource view");
    };
    let (base, count, slot) = {
        let v = dx().objects[view];
        (v.mip_base, v.mips, v.resource)
    };
    let object = dx().objects[slot];
    if object.misc != 1 || object.bind != 0x28 {
        return dx_refused(what, b"texture was not created for mip generation");
    }
    if count < 2 || base + count > object.mips {
        return dx_refused(what, b"view holds fewer than two levels");
    }
    if dx().mapped == slot {
        return dx_refused(what, b"a mapped texture");
    }
    // Level 0 lives on the VirtIO backing; snapshot it whole
    // before writing any generated level.
    if base == 0 {
        let copied = gpu::visit_program_resource(
            process,
            dx().context as u64,
            object.gpu as u64,
            false,
            &|bytes| {
                let snap = &mut unsafe { &mut *ptr::addr_of_mut!(DX_TEXTURE_SNAPSHOTS) }[0];
                snap[..bytes.len()].copy_from_slice(bytes);
                true
            },
        );
        if copied != 0 {
            return dx_refused(what, b"the GPU refused the texture snapshot");
        }
    }
    for level in base + 1..base + count {
        let (sw, sh) = dx_mip_dims(object.width, object.height, level - 1);
        let (dw, dh) = dx_mip_dims(object.width, object.height, level);
        let src_off = if level - 1 == 0 {
            0
        } else {
            dx_mip_offset(object.width, object.height, level - 1)
        };
        let dst_off = dx_mip_offset(object.width, object.height, level);
        // Source bytes: the snapshot for level 0, the kernel-held
        // chain otherwise.  Read each texel before writing the
        // destination level, which never overlaps the source.
        let texel = |x: u32, y: u32| -> u32 {
            let at = (y as usize * sw as usize + x as usize) * 4;
            if level - 1 == 0 {
                dword(&unsafe { &*ptr::addr_of!(DX_TEXTURE_SNAPSHOTS) }[0], at)
            } else {
                dword(dx_mip_data(slot), src_off + at)
            }
        };
        for y in 0..dh {
            for x in 0..dw {
                let (x0, y0) = ((x * 2).min(sw - 1), (y * 2).min(sh - 1));
                let (x1, y1) = ((x * 2 + 1).min(sw - 1), (y * 2 + 1).min(sh - 1));
                let corners = [texel(x0, y0), texel(x1, y0), texel(x0, y1), texel(x1, y1)];
                let mut out = 0u32;
                for shift in [0u32, 8, 16, 24] {
                    let sum: u32 = corners.iter().map(|c| (c >> shift) & 255).sum();
                    out |= ((sum + 2) / 4) << shift;
                }
                let at = dst_off + (y as usize * dw as usize + x as usize) * 4;
                dx_mip_data(slot)[at..at + 4].copy_from_slice(&out.to_le_bytes());
            }
        }
    }
    serial::write(b"dx: GenerateMips ");
    serial::num(object.width as u64);
    serial::write(b"x");
    serial::num(object.height as u64);
    serial::write(b" levels ");
    serial::num(base as u64);
    serial::write(b"..");
    serial::num((base + count - 1) as u64);
    serial::write(b" box-filtered on the CPU\n");
    0
}

/// The element size of a typed buffer view format, or zero for a
/// format this subset does not view buffers through.  One-word
/// and four-word integer/float elements only; every other format
/// is refused by name at view creation.
fn dx_typed_element(format: u32) -> u32 {
    match format {
        DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_SINT | DXGI_FORMAT_R32_FLOAT => 4,
        2 | 3 | 4 => 16, // R32G32B32A32_FLOAT / _UINT / _SINT
        _ => 0,
    }
}

/// One buffer view's shape proved whole against its buffer:
/// structured (format UNKNOWN, element = the buffer's stride),
/// raw (R32_TYPELESS, element = four bytes, the raw flag) or
/// typed (element = the format's size), a first element and a
/// count that stay inside the buffer with checked arithmetic.
/// Answers (first, count, flags, dimension) or none.
fn dx_buffer_view_shape(
    object: &DxObject,
    format: u32,
    dimension: u32,
    first: u32,
    count: u32,
    flags: u32,
    uav: bool,
) -> Option<(u32, u32, u32, u32)> {
    let structured = object.misc == D3D11_RESOURCE_MISC_BUFFER_STRUCTURED;
    let raw = object.misc == D3D11_RESOURCE_MISC_BUFFER_RAW;
    let element = if structured {
        // A structured UAV may carry the append (2) or counter
        // (4) flag, which gives it the hidden counter
        // imm_atomic_alloc/consume move; a structured SRV
        // carries no flag.  Anything else is refused whole.
        let flags_ok = if uav {
            matches!(flags, 0 | 2 | 4)
        } else {
            flags == 0
        };
        if format != 0 || !flags_ok || dimension != 1 {
            return None;
        }
        object.height
    } else if raw {
        // A raw SRV is BUFFEREX with the raw flag (1); a raw
        // UAV is BUFFER with its raw flag (1).  The legacy
        // spelling 2 this subset once used for a raw UAV is
        // still accepted on a raw buffer, where it cannot be
        // confused with append; nothing else is.
        let ok = if uav {
            dimension == 1 && matches!(flags, 1 | 2)
        } else {
            matches!(dimension, 1 | 11) && flags == 1
        };
        if format != DXGI_FORMAT_R32_TYPELESS || !ok {
            return None;
        }
        4
    } else {
        if flags != 0 || dimension != 1 {
            return None;
        }
        let size = dx_typed_element(format);
        if size == 0 {
            return None;
        }
        size
    };
    if element == 0 || object.width % element != 0 {
        return None;
    }
    let total = object.width / element;
    let count = if count == u32::MAX {
        total.checked_sub(first)?
    } else {
        count
    };
    if count == 0 || first.checked_add(count).is_none_or(|end| end > total) {
        return None;
    }
    Some((first, count, flags, dimension))
}

fn dx_create_srv(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_DEVICE)||a[3]==0||!range_ok(process,a[3],8,true) { return E_POINTER; }
    dx_out(process,a[3],0);
    // A buffer SRV: structured, raw or typed, the compute
    // stage's t0..t3 ground.  The whole desc is proved before
    // the object exists; a null desc means the whole buffer in
    // its natural shape.
    if let Some(buffer)=dx_buffer(process,a[1]) {
        let o=dx().objects[buffer];
        if o.bind&D3D11_BIND_SHADER_RESOURCE==0 { return E_INVALIDARG; }
        let (format,dimension,first,count,flags)=if a[2]==0 {
            if o.misc==D3D11_RESOURCE_MISC_BUFFER_STRUCTURED { (0,1,0,u32::MAX,0) }
            else if o.misc==D3D11_RESOURCE_MISC_BUFFER_RAW { (DXGI_FORMAT_R32_TYPELESS,11,0,u32::MAX,1) }
            else { return E_INVALIDARG; } // a typed view names its format
        } else {
            let mut d=[0u8;24]; if !copy_from_user(process,a[2],&mut d) { return E_POINTER; }
            if d[20..].iter().any(|&b|b!=0) { return E_INVALIDARG; }
            (dword(&d,0),dword(&d,4),dword(&d,8),dword(&d,12),dword(&d,16))
        };
        let Some((first,count,flags,dimension))=
            dx_buffer_view_shape(&o,format,dimension,first,count,flags,false)
        else { return E_INVALIDARG; };
        let Some(slot)=(DX_SRVS..DX_SAMPLERS).find(|&s|!dx().objects[s].used) else { return E_OUTOFMEMORY; };
        let at=dx_make(process,slot,0,o.width,o.height);
        dx().objects[slot].resource=buffer;
        dx().objects[slot].format=format;
        dx().objects[slot].usage=dimension;
        dx().objects[slot].misc=flags;
        dx().objects[slot].mip_base=first;
        dx().objects[slot].mips=count;
        dx_addref(buffer); dx_addref(DX_DEVICE); dx_out(process,a[3],at);
        serial::write(b"dx: buffer ShaderResourceView elements=");
        serial::num(count as u64);
        serial::write(b" first="); serial::num(first as u64);
        serial::write(b"\n"); return S_OK;
    }
    let Some(texture)=dx_texture(process,a[1]) else { return E_INVALIDARG; };
    let o=dx().objects[texture];
    if o.bind&0x8==0||o.width>512||o.height>512 { return E_INVALIDARG; }
    let (mut base, mut count)=(0u32,o.mips);
    if a[2]!=0 { let mut d=[0u8;24]; if !copy_from_user(process,a[2],&mut d) { return E_POINTER; }
        if (dword(&d,0)!=0&&dword(&d,0)!=o.format)||dword(&d,4)!=4
            ||d[16..].iter().any(|&b|b!=0) { return E_INVALIDARG; }
        base=dword(&d,8);
        count=if dword(&d,12)==u32::MAX { o.mips.saturating_sub(base) } else { dword(&d,12) };
        if base>=o.mips||count==0||base+count>o.mips { return E_INVALIDARG; } }
    let Some(slot)=(DX_SRVS..DX_SAMPLERS).find(|&s|!dx().objects[s].used) else { return E_OUTOFMEMORY; };
    let at=dx_make(process,slot,0,o.width,o.height); dx().objects[slot].resource=texture;
    dx().objects[slot].mips=count; dx().objects[slot].mip_base=base;
    dx().objects[slot].format=o.format;
    dx_addref(texture); dx_addref(DX_DEVICE); dx_out(process,a[3],at);
    serial::write(b"dx: ShaderResourceView "); serial::num(o.width as u64); serial::write(b"x"); serial::num(o.height as u64); serial::write(b" B8G8R8X8\n"); S_OK
}
fn dx_create_sampler(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process,a[0])!=Some(DX_DEVICE)||a[2]==0||!range_ok(process,a[2],8,true) { return E_POINTER; }
    dx_out(process,a[2],0); let mut d=[0u8;52];
    if a[1]==0||!copy_from_user(process,a[1],&mut d) { return E_POINTER; }
    let v:[u32;13]=core::array::from_fn(|i|dword(&d,i*4));
    // The eight point/linear min/mag/mip combinations, wrap,
    // mirror, clamp, border and mirror-once; no anisotropy or
    // comparison filtering.
    if !matches!(v[0],0|1|4|5|16|17|20|21)||v[1..4].iter().any(|x|!matches!(x,1..=5))||v[5]>1||v[6]>1
        ||dx_fixed(v[4]).is_none_or(|x|x.abs()>16<<16)||dx_fixed(v[11]).is_none()
        ||v[12]>>23&0xff==0xff
        ||v[7..11].iter().any(|&x|dx_unorm8(x).is_none()) { return E_INVALIDARG; }
    let Some(slot)=(DX_SAMPLERS..DXGI_FACTORY).find(|&s|!dx().objects[s].used) else { return E_OUTOFMEMORY; };
    let at=dx_make(process,slot,0,0,0); dx().samplers[slot-DX_SAMPLERS]=v; dx_addref(DX_DEVICE); dx_out(process,a[2],at);
    serial::write(b"dx: sampler filter="); serial::num(v[0] as u64); serial::write(b" address="); serial::num(v[1] as u64); serial::write(b"\n"); S_OK
}
fn dx_ps_set_texture(process: usize, a: &[u64; 12], srv: bool, geometry: bool) -> u64 {
    let what: &[u8]=match (geometry, srv) {
        (true, true) => b"GSSetShaderResources",
        (true, false) => b"GSSetSamplers",
        (false, true) => b"PSSetShaderResources",
        (false, false) => b"PSSetSamplers",
    };
    let (start,count)=(a[1] as u32 as usize,a[2] as u32 as usize);
    if dx_object(process,a[0])!=Some(DX_CONTEXT)||start>3||count==0||start+count>4 {
        return dx_refused(what,b"context and slots 0 to 3");
    }
    let mut at=[0u8;32];
    if a[3]==0||!copy_from_user(process,a[3],&mut at[..count*8]) { return dx_refused(what,b"array outside the process"); }
    let range=if srv {DX_SRVS..DX_SAMPLERS} else {DX_SAMPLERS..DXGI_FACTORY};
    let mut wanted=[DX_NONE;4];
    for i in 0..count {
        let named=word(&at,i*8);
        if named==0 { continue; }
        let Some(slot)=dx_object(process,named).filter(|s|range.contains(s)) else {
            return dx_refused(what,b"not a live object of this kind");
        };
        wanted[i]=slot;
    }
    for i in 0..count {
        match (geometry, srv) {
            (true, true) => { let mut h=dx().gs_srv[start+i]; dx_bind(process,&mut h,wanted[i]); dx().gs_srv[start+i]=h; }
            (true, false) => { let mut h=dx().gs_sampler[start+i]; dx_bind(process,&mut h,wanted[i]); dx().gs_sampler[start+i]=h; }
            (false, true) => { let mut h=dx().ps_srv[start+i]; dx_bind(process,&mut h,wanted[i]); dx().ps_srv[start+i]=h; }
            (false, false) => { let mut h=dx().ps_sampler[start+i]; dx_bind(process,&mut h,wanted[i]); dx().ps_sampler[start+i]=h; }
        }
    }
    0
}
fn dx_ps_get_texture(process: usize, a: &[u64; 12], srv: bool, geometry: bool) -> u64 {
    let what: &[u8]=match (geometry, srv) {
        (true, true) => b"GSGetShaderResources",
        (true, false) => b"GSGetSamplers",
        (false, true) => b"PSGetShaderResources",
        (false, false) => b"PSGetSamplers",
    };
    let (start,count)=(a[1] as u32 as usize,a[2] as u32 as usize);
    if dx_object(process,a[0])!=Some(DX_CONTEXT)||start>3||count==0||start+count>4||a[3]==0||!range_ok(process,a[3],(count*8) as u64,true) {
        return dx_refused(what,b"context, slots 0 to 3, outputs in the process");
    }
    for i in 0..count {
        let slot=match (geometry, srv) {
            (true, true) => dx().gs_srv[start+i],
            (true, false) => dx().gs_sampler[start+i],
            (false, true) => dx().ps_srv[start+i],
            (false, false) => dx().ps_sampler[start+i],
        };
        let v=if slot==DX_NONE {0} else {dx_addref(slot);dx_address(slot)};
        dx_out(process,a[3]+(i*8) as u64,v);
    }
    0
}


// ---- compute stage and unordered access views -------------------------------
//
// The GPUI/DirectX ground rustyfiles needs next, bounded whole:
// four compute shaders (SM5.0 DXBC integer subset, dxbc.rs),
// eight buffer UAVs, CS bindings for u0..u3/t0..t3/cb0..cb3/
// s0..s3, ClearUnorderedAccessView and a Dispatch that proves
// every binding, shape and bound before the first thread runs,
// snapshots the UAV buffers so a step-budget refusal rolls back
// atomically, and discards (counted, never written) any access
// a shader aims outside its view.  Execution is sequential on
// the CPU in thread order; atomics are exact because of it, and
// no GPU compute is claimed.  Geometry/hull/domain shaders,
// pixel-shader UAVs, texture UAVs, append/consume counters and
// DispatchIndirect stay E_NOTIMPL, by name in the README.

fn dx_create_compute_shader(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) {
        return E_POINTER;
    }
    if a[4] == 0 || !range_ok(process, a[4], 8, true) {
        return E_POINTER;
    }
    dx_out(process, a[4], 0);
    if a[3] != 0 {
        return E_INVALIDARG; // no class linkage here
    }
    let scratch = unsafe { &mut *ptr::addr_of_mut!(DXBC_SCRATCH) };
    if dxbc_decode(process, a[1], a[2], 5, scratch).is_none() {
        return E_INVALIDARG;
    }
    let Some(slot) = (DX_COMPUTE_SHADERS..DX_UAVS).find(|&s| !dx().objects[s].used)
    else {
        return E_OUTOFMEMORY;
    };
    let made = dx_make(process, slot, 0, 0, 0);
    *dxbc_cs_program(slot) = *scratch;
    dx_addref(DX_DEVICE);
    dx_out(process, a[4], made);
    serial::write(b"dx: compute shader DXBC SM5.0 group=");
    serial::num(scratch.thread_group[0] as u64);
    serial::write(b"x");
    serial::num(scratch.thread_group[1] as u64);
    serial::write(b"x");
    serial::num(scratch.thread_group[2] as u64);
    serial::write(b" declarations=");
    serial::num(scratch.declarations as u64);
    serial::write(b" instructions=");
    serial::num(scratch.count as u64);
    serial::write(b" checksum unverified\n");
    S_OK
}

/// CreateGeometryShader: one bounded DXBC geometry program
/// (dxbc.rs stage 2), decoded whole before a slot is taken.
/// Class linkage, stream output (its own creation entry, still
/// E_NOTIMPL), adjacency, multiple streams, GS instancing and
/// hull/domain bytes are refused whole, never half-run.
fn dx_create_geometry_shader(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE) {
        return E_POINTER;
    }
    if a[4] == 0 || !range_ok(process, a[4], 8, true) {
        return E_POINTER;
    }
    dx_out(process, a[4], 0);
    if a[3] != 0 {
        return E_INVALIDARG; // no class linkage here
    }
    let scratch = unsafe { &mut *ptr::addr_of_mut!(DXBC_SCRATCH) };
    if dxbc_decode(process, a[1], a[2], 2, scratch).is_none() {
        serial::write(b"dx: geometry shader refused primitive=");
        serial::num(scratch.gs_input_primitive as u64);
        serial::write(b" topology=");
        serial::num(scratch.gs_output_topology as u64);
        serial::write(b" max=");
        serial::num(scratch.gs_max_vertices as u64);
        serial::write(b" declarations=");
        serial::num(scratch.declarations as u64);
        serial::write(b" instructions=");
        serial::num(scratch.count as u64);
        serial::write(b"\n");
        return E_INVALIDARG;
    }
    let Some(slot) = (DX_GEOMETRY_SHADERS..DX_SLOTS).find(|&s| !dx().objects[s].used)
    else {
        return E_OUTOFMEMORY;
    };
    let made = dx_make(process, slot, 0, 0, 0);
    *dxbc_gs_program(slot) = *scratch;
    dx_addref(DX_DEVICE);
    dx_out(process, a[4], made);
    serial::write(b"dx: geometry shader DXBC primitive=");
    serial::num(scratch.gs_input_primitive as u64);
    serial::write(b" topology=");
    serial::num(scratch.gs_output_topology as u64);
    serial::write(b" max=");
    serial::num(scratch.gs_max_vertices as u64);
    serial::write(b" declarations=");
    serial::num(scratch.declarations as u64);
    serial::write(b" instructions=");
    serial::num(scratch.count as u64);
    serial::write(b" checksum unverified\n");
    S_OK
}

fn dx_create_uav(process: usize, a: &[u64; 12]) -> u64 {
    if dx_object(process, a[0]) != Some(DX_DEVICE)
        || a[3] == 0
        || !range_ok(process, a[3], 8, true)
    {
        return E_POINTER;
    }
    dx_out(process, a[3], 0);
    // A texture UAV: the texture was made with the unordered
    // access bind (at most 512x512, one mip), the view names
    // its own format or UNKNOWN, TEXTURE2D, mip slice 0, and
    // nothing else.  Typed load/store over its backing is the
    // compute stage's, proved whole at Dispatch.
    if let Some(texture) = dx_texture(process, a[1]) {
        let o = dx().objects[texture];
        if o.bind & D3D11_BIND_UNORDERED_ACCESS == 0 {
            return E_INVALIDARG;
        }
        if a[2] != 0 {
            let mut d = [0u8; 24];
            if !copy_from_user(process, a[2], &mut d) {
                return E_POINTER;
            }
            if (dword(&d, 0) != 0 && dword(&d, 0) != o.format)
                || dword(&d, 4) != 4 // UAV_DIMENSION_TEXTURE2D
                || d[8..].iter().any(|&b| b != 0)
            {
                return E_INVALIDARG;
            }
        }
        let Some(slot) = (DX_UAVS..DX_GEOMETRY_SHADERS).find(|&s| !dx().objects[s].used)
        else {
            return E_OUTOFMEMORY;
        };
        let at = dx_make(process, slot, 0, o.width, o.height);
        dx().objects[slot].resource = texture;
        dx().objects[slot].format = o.format;
        dx().objects[slot].usage = 4;
        dx().objects[slot].mips = 1;
        dx_addref(texture);
        dx_addref(DX_DEVICE);
        dx_out(process, a[3], at);
        serial::write(b"dx: texture UnorderedAccessView ");
        serial::num(o.width as u64);
        serial::write(b"x");
        serial::num(o.height as u64);
        serial::write(b" format=");
        serial::num(o.format as u64);
        serial::write(b"\n");
        return S_OK;
    }
    let Some(buffer) = dx_buffer(process, a[1]) else {
        return E_INVALIDARG;
    };
    let o = dx().objects[buffer];
    if o.bind & D3D11_BIND_UNORDERED_ACCESS == 0 {
        return E_INVALIDARG;
    }
    let (format, dimension, first, count, flags) = if a[2] == 0 {
        if o.misc == D3D11_RESOURCE_MISC_BUFFER_STRUCTURED {
            (0, 1, 0, u32::MAX, 0)
        } else if o.misc == D3D11_RESOURCE_MISC_BUFFER_RAW {
            (DXGI_FORMAT_R32_TYPELESS, 1, 0, u32::MAX, 1)
        } else {
            return E_INVALIDARG; // a typed view names its format
        }
    } else {
        let mut d = [0u8; 24];
        if !copy_from_user(process, a[2], &mut d) {
            return E_POINTER;
        }
        if d[20..].iter().any(|&b| b != 0) {
            return E_INVALIDARG;
        }
        (dword(&d, 0), dword(&d, 4), dword(&d, 8), dword(&d, 12), dword(&d, 16))
    };
    let Some((first, count, flags, dimension)) =
        dx_buffer_view_shape(&o, format, dimension, first, count, flags, true)
    else {
        return E_INVALIDARG;
    };
    let Some(slot) = (DX_UAVS..DX_GEOMETRY_SHADERS).find(|&s| !dx().objects[s].used) else {
        return E_OUTOFMEMORY;
    };
    let at = dx_make(process, slot, 0, o.width, o.height);
    dx().objects[slot].resource = buffer;
    dx().objects[slot].format = format;
    dx().objects[slot].usage = dimension;
    dx().objects[slot].misc = flags;
    dx().objects[slot].mip_base = first;
    dx().objects[slot].mips = count;
    dx_addref(buffer);
    dx_addref(DX_DEVICE);
    dx_out(process, a[3], at);
    serial::write(b"dx: UnorderedAccessView elements=");
    serial::num(count as u64);
    serial::write(b" first=");
    serial::num(first as u64);
    serial::write(b"\n");
    S_OK
}

fn dx_cs_set_shader(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"CSSetShader";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    if a[2] != 0 || a[3] as u32 != 0 {
        return dx_refused(what, b"class instances do not exist here");
    }
    let slot = if a[1] == 0 {
        DX_NONE
    } else {
        let Some(slot) = dx_object(process, a[1])
            .filter(|s| (DX_COMPUTE_SHADERS..DX_UAVS).contains(s))
        else {
            return dx_refused(what, b"not a live compute shader");
        };
        slot
    };
    let mut held = dx().compute_shader;
    dx_bind(process, &mut held, slot);
    dx().compute_shader = held;
    0
}

fn dx_cs_get_shader(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"CSGetShader";
    if dx_object(process, a[0]) != Some(DX_CONTEXT)
        || (a[1] != 0 && !range_ok(process, a[1], 8, true))
        || (a[3] != 0 && !range_ok(process, a[3], 4, true))
    {
        return dx_refused(what, b"context or output outside the process");
    }
    if a[1] != 0 {
        let slot = dx().compute_shader;
        let value = if slot == DX_NONE {
            0
        } else {
            dx_addref(slot);
            dx_address(slot)
        };
        dx_out(process, a[1], value);
    }
    if a[3] != 0 {
        copy_to_user(process, a[3], &0u32.to_le_bytes());
    }
    0
}

/// CSSetConstantBuffers / ShaderResources / Samplers over slots
/// 0..3, every named object proved before any binding changes.
fn dx_cs_set_array(process: usize, a: &[u64; 12], kind: u32) -> u64 {
    let what: &[u8] = match kind {
        0 => b"CSSetConstantBuffers",
        1 => b"CSSetShaderResources",
        _ => b"CSSetSamplers",
    };
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let (start, count) = (a[1] as u32 as usize, a[2] as u32 as usize);
    if start > 3 || count == 0 || start + count > 4 {
        return dx_refused(what, b"slots 0 to 3 are the whole promise");
    }
    let mut at = [0u8; 32];
    if a[3] == 0 || !copy_from_user(process, a[3], &mut at[..count * 8]) {
        return dx_refused(what, b"array outside the process");
    }
    let mut wanted = [DX_NONE; 4];
    for i in 0..count {
        let named = word(&at, i * 8);
        if named == 0 {
            continue;
        }
        let slot = match kind {
            0 => dx_buffer(process, named).filter(|s| {
                dx().objects[*s].bind & D3D11_BIND_CONSTANT_BUFFER != 0
                    && dx().objects[*s].width >= 16
                    && dx().mapped != *s
            }),
            1 => dx_object(process, named)
                .filter(|s| (DX_SRVS..DX_SAMPLERS).contains(s)),
            _ => dx_object(process, named)
                .filter(|s| (DX_SAMPLERS..DXGI_FACTORY).contains(s)),
        };
        let Some(slot) = slot else {
            return dx_refused(what, b"not a live object of this kind");
        };
        wanted[i] = slot;
    }
    for i in 0..count {
        let mut held = match kind {
            0 => dx().cs_constant[start + i],
            1 => dx().cs_srv[start + i],
            _ => dx().cs_sampler[start + i],
        };
        dx_bind(process, &mut held, wanted[i]);
        match kind {
            0 => dx().cs_constant[start + i] = held,
            1 => dx().cs_srv[start + i] = held,
            _ => dx().cs_sampler[start + i] = held,
        }
    }
    0
}

fn dx_cs_set_uav(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"CSSetUnorderedAccessViews";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let (start, count) = (a[1] as u32 as usize, a[2] as u32 as usize);
    if start > 3 || count == 0 || start + count > 4 {
        return dx_refused(what, b"UAV slots 0 to 3 are the whole promise");
    }
    let mut at = [0u8; 32];
    if a[3] == 0 || !copy_from_user(process, a[3], &mut at[..count * 8]) {
        return dx_refused(what, b"view array outside the process");
    }
    // Initial counts set an append/consume view's hidden
    // counter; -1 keeps it, and a view without the append or
    // counter flag ignores its entry, as Direct3D shapes it.
    let mut initial = [u32::MAX; 4];
    if a[4] != 0 {
        let mut counts = [0u8; 16];
        if !copy_from_user(process, a[4], &mut counts[..count * 4]) {
            return dx_refused(what, b"initial counts outside the process");
        }
        for i in 0..count {
            initial[i] = dword(&counts, i * 4);
        }
    }
    let mut wanted = [DX_NONE; 4];
    for i in 0..count {
        let named = word(&at, i * 8);
        if named == 0 {
            continue;
        }
        let Some(slot) = dx_object(process, named).filter(|s| (DX_UAVS..DX_GEOMETRY_SHADERS).contains(s)) else {
            return dx_refused(what, b"not a live unordered access view");
        };
        wanted[i] = slot;
    }
    for i in 0..count {
        let mut held = dx().cs_uav[start + i];
        dx_bind(process, &mut held, wanted[i]);
        dx().cs_uav[start + i] = held;
        if wanted[i] != DX_NONE
            && initial[i] != u32::MAX
            && dx().objects[wanted[i]].misc & 6 != 0
        {
            dx().objects[wanted[i]].counter = initial[i];
        }
    }
    0
}

fn dx_cs_get_array(process: usize, a: &[u64; 12], kind: u32) -> u64 {
    let what: &[u8] = match kind {
        0 => b"CSGetConstantBuffers",
        1 => b"CSGetShaderResources",
        2 => b"CSGetUnorderedAccessViews",
        _ => b"CSGetSamplers",
    };
    let (start, count) = (a[1] as u32 as usize, a[2] as u32 as usize);
    if dx_object(process, a[0]) != Some(DX_CONTEXT)
        || start > 3
        || count == 0
        || start + count > 4
        || a[3] == 0
        || !range_ok(process, a[3], (count * 8) as u64, true)
    {
        return dx_refused(what, b"context, slots 0 to 3, outputs in the process");
    }
    for i in 0..count {
        let slot = match kind {
            0 => dx().cs_constant[start + i],
            1 => dx().cs_srv[start + i],
            2 => dx().cs_uav[start + i],
            _ => dx().cs_sampler[start + i],
        };
        let value = if slot == DX_NONE {
            0
        } else {
            dx_addref(slot);
            dx_address(slot)
        };
        dx_out(process, a[3] + (i * 8) as u64, value);
    }
    0
}

/// One buffer view's proved shape: its buffer, first element,
/// element count, element bytes and kind (1 typed, 2
/// structured, 3 raw).  None for a texture view or a view whose
/// arithmetic no longer fits its buffer.
fn dx_view_shape(view: usize) -> Option<(usize, u32, u32, u32, u32)> {
    let v = dx().objects[view];
    if !(DX_BUFFERS..DX_LAYOUTS).contains(&v.resource) {
        return None;
    }
    let buffer = dx().objects[v.resource];
    let (kind, element) = if buffer.misc == D3D11_RESOURCE_MISC_BUFFER_STRUCTURED {
        (2, buffer.height)
    } else if buffer.misc == D3D11_RESOURCE_MISC_BUFFER_RAW {
        (3, 4)
    } else {
        (1, dx_typed_element(v.format))
    };
    if element == 0
        || v.mips == 0
        || v.mip_base
            .checked_add(v.mips)
            .is_none_or(|end| end.checked_mul(element).is_none_or(|b| b > buffer.width))
    {
        return None;
    }
    Some((v.resource, v.mip_base, v.mips, element, kind))
}

/// A texture view's shape, proved from the live objects:
/// (texture slot, width, height, format, return-type class).
/// The class is the DXBC return nibble the format means:
/// unorm 1, uint 4, float 5.  A view over anything else, a
/// texture past the 512 bound, or a format outside the typed
/// set answers None and the caller refuses whole.
fn dx_texture_view_shape(view: usize) -> Option<(usize, u32, u32, u32, u32)> {
    let v = dx().objects[view];
    if !(DX_TEXTURES..DX_VIEWS).contains(&v.resource) {
        return None;
    }
    let texture = dx().objects[v.resource];
    let class = dx_format_return_class(texture.format);
    if class == 0
        || texture.width == 0
        || texture.height == 0
        || texture.width > 512
        || texture.height > 512
        || texture.mips != 1
    {
        return None;
    }
    Some((v.resource, texture.width, texture.height, texture.format, class))
}

/// The DXBC return-type nibble a texture format loads as.
fn dx_format_return_class(format: u32) -> u32 {
    match format {
        28 | 87 | 88 => 1, // unorm
        42 => 4,           // R32_UINT
        41 => 5,           // R32_FLOAT
        _ => 0,
    }
}

/// One texel of a typed texture as the float4 bit patterns a
/// compute load returns, by format.  Unorm channels become the
/// exact float bits of byte/255; the X format's alpha is 1.0.
fn dx_texel_load(format: u32, texel: &[u8]) -> [u32; 4] {
    match format {
        41 | 42 => [
            u32::from_le_bytes([texel[0], texel[1], texel[2], texel[3]]),
            0,
            0,
            0,
        ],
        28 => [
            dx_unorm_bits(texel[0]),
            dx_unorm_bits(texel[1]),
            dx_unorm_bits(texel[2]),
            dx_unorm_bits(texel[3]),
        ],
        // B8G8R8A8 / B8G8R8X8: stored blue first.
        _ => [
            dx_unorm_bits(texel[2]),
            dx_unorm_bits(texel[1]),
            dx_unorm_bits(texel[0]),
            if format == 88 { 0x3f80_0000 } else { dx_unorm_bits(texel[3]) },
        ],
    }
}

/// Store a compute value's masked components into one texel by
/// format: unorm clamps and rounds (a NaN becomes 0), the X
/// format keeps its padding byte at 255, R32 keeps the word.
fn dx_texel_store(format: u32, texel: &mut [u8], value: [u32; 4], mask: u32) {
    match format {
        41 | 42 => {
            if mask & 1 != 0 {
                texel[..4].copy_from_slice(&value[0].to_le_bytes());
            }
        }
        28 => {
            for c in 0..4 {
                if mask & 1 << c != 0 {
                    texel[c] = dx_bits_unorm(value[c]);
                }
            }
        }
        _ => {
            // RGBA value into BGRA/X storage.
            let order = [2usize, 1, 0, 3];
            for c in 0..4 {
                if mask & 1 << c != 0 && !(format == 88 && c == 3) {
                    texel[order[c]] = dx_bits_unorm(value[c]);
                }
            }
            if format == 88 {
                texel[3] = 255;
            }
        }
    }
}

/// The float bits of byte/255, exact: the value is a small
/// rational the kernel computes without an FPU.
fn dx_unorm_bits(byte: u8) -> u32 {
    if byte == 0 {
        return 0;
    }
    // byte/255 = byte * 2^16 / 255 in 16.16, then to float bits
    // through the same fixed-point door the shaders use.
    dx_float_bits((byte as i64 * 65536 + 127) / 255)
}

/// A float's bits clamped and rounded to a unorm byte; NaN is
/// 0, past either end saturates, as Direct3D converts.
fn dx_bits_unorm(bits: u32) -> u8 {
    match dx_fixed(bits) {
        // NaN, or a magnitude past the fixed range: positive
        // infinity and huge positives saturate to 255, the
        // rest to 0, as Direct3D converts.
        None => {
            if bits >> 31 == 0 && bits & 0x7f80_0000 == 0x7f80_0000
                && bits & 0x7f_ffff == 0
            {
                255
            } else if bits >> 31 == 0 && bits & 0x7f80_0000 != 0x7f80_0000 {
                255
            } else {
                0
            }
        }
        Some(fixed) if fixed <= 0 => 0,
        Some(fixed) if fixed >= 65536 => 255,
        Some(fixed) => ((fixed * 255 + 32768) / 65536) as u8,
    }
}

/// 16.16 fixed point to float bits, saturating at the float
/// range the fixed point can name.  The inverse of dx_fixed.
fn dx_float_bits(fixed: i64) -> u32 {
    if fixed == 0 {
        return 0;
    }
    let sign = if fixed < 0 { 0x8000_0000u32 } else { 0 };
    let magnitude = fixed.unsigned_abs();
    // value = magnitude / 65536; find the exponent.
    let top = 63 - magnitude.leading_zeros() as i64; // bit index
    let exponent = top - 16;
    if exponent < -126 {
        return sign;
    }
    if exponent > 127 {
        return sign | 0x7f80_0000;
    }
    // Mantissa: the 23 bits below the top bit, rounded.
    let shift = top - 23;
    let mut mantissa = if shift > 0 {
        let kept = magnitude >> shift;
        let rest = magnitude & ((1u64 << shift) - 1);
        let half = 1u64 << (shift - 1);
        if rest > half || (rest == half && kept & 1 != 0) {
            kept + 1
        } else {
            kept
        }
    } else {
        magnitude << (-shift)
    };
    let mut exponent = exponent;
    if mantissa >= 1 << 24 {
        mantissa >>= 1;
        exponent += 1;
        if exponent > 127 {
            return sign | 0x7f80_0000;
        }
    }
    sign | ((exponent + 127) as u32) << 23 | (mantissa as u32 & 0x7f_ffff)
}

fn dx_clear_uav(process: usize, a: &[u64; 12], float: bool) -> u64 {
    let what: &[u8] = if float {
        b"ClearUnorderedAccessViewFloat"
    } else {
        b"ClearUnorderedAccessViewUint"
    };
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let Some(view) = dx_object(process, a[1]).filter(|s| (DX_UAVS..DX_GEOMETRY_SHADERS).contains(s)) else {
        return dx_refused(what, b"not a live unordered access view");
    };
    let mut values = [0u8; 16];
    if a[2] == 0 || !copy_from_user(process, a[2], &mut values) {
        return dx_refused(what, b"clear values outside the process");
    }
    if float && (0..4).any(|i| dword(&values, i * 4) >> 23 & 0xff == 0xff
        && dword(&values, i * 4) & 0x7f_ffff != 0)
    {
        return dx_refused(what, b"a NaN clear value");
    }
    // A texture view clears its whole texture in the backing,
    // converted by format, and the dirty rectangle transfers.
    if let Some((texture, width, height, format, _)) = dx_texture_view_shape(view) {
        if dx().mapped == texture {
            return dx_refused(what, b"a mapped texture");
        }
        let clear = [
            dword(&values, 0),
            dword(&values, 4),
            dword(&values, 8),
            dword(&values, 12),
        ];
        let gpu = dx().objects[texture].gpu;
        let mut texel = [0u8; 4];
        match format {
            41 | 42 => texel.copy_from_slice(&clear[0].to_le_bytes()),
            _ => {
                // Unorm: float clear converts, uint clear takes
                // each value's low byte, as Direct3D shapes it.
                let rgba = if float {
                    [
                        dx_bits_unorm(clear[0]),
                        dx_bits_unorm(clear[1]),
                        dx_bits_unorm(clear[2]),
                        dx_bits_unorm(clear[3]),
                    ]
                } else {
                    [clear[0] as u8, clear[1] as u8, clear[2] as u8, clear[3] as u8]
                };
                texel = if format == 28 {
                    rgba
                } else {
                    [rgba[2], rgba[1], rgba[0], if format == 88 { 255 } else { rgba[3] }]
                };
            }
        }
        let done = gpu::visit_program_resource_dirty(
            process,
            dx().context as u64,
            gpu as u64,
            &|backing| {
                for chunk in backing.chunks_exact_mut(4) {
                    chunk.copy_from_slice(&texel);
                }
                Some([0, 0, width, height])
            },
        );
        if done != 0 {
            return dx_refused(what, b"the texture backing is gone");
        }
        return 0;
    }
    let Some((buffer, first, count, element, _)) = dx_view_shape(view) else {
        return dx_refused(what, b"the view no longer fits its buffer");
    };
    if dx().mapped == buffer {
        return dx_refused(what, b"a mapped buffer");
    }
    // The whole view, word by word, the four values repeating
    // per element as Direct3D's clear shapes it.
    let words = element / 4;
    for e in 0..count {
        for w in 0..words {
            let at = ((first + e) * element + w * 4) as usize;
            let value = dword(&values, (w % 4) as usize * 4);
            dx_buffer_data(buffer)[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    // No success log per clear/dispatch: serial port writes
    // exit the emulator and tax every call; refusals still log.
    0
}

/// Dispatch, void as Direct3D shapes it: every refusal is a
/// whole no-op with a bounded serial line, proved before the
/// first thread runs, and a step-budget overrun restores the
/// UAV snapshot so no partial result ever lands.
/// The texture backings one Dispatch is visiting, by resource
/// slot: (texture, backing pointer, byte length).  Published
/// only inside the GPU visit and cleared before it returns, so
/// a stale pointer can never be read by a later call.
static mut DX_CS_TEX: [(usize, usize, usize); 8] = [(DX_NONE, 0, 0); 8];

fn dx_cs_tex_slice(texture: usize) -> Option<&'static mut [u8]> {
    let table = unsafe { &*ptr::addr_of!(DX_CS_TEX) };
    table.iter().find(|&&(slot, _, _)| slot == texture).map(|&(_, at, len)| {
        unsafe { core::slice::from_raw_parts_mut(at as *mut u8, len) }
    })
}

/// The group-shared blocks g0..g3, kernel-held, zeroed at
/// every thread group's start and shared by its threads
/// alone.  32KiB each is the declaration bound; the total a
/// program may declare is 32KiB across the four.
static mut DX_TGSM: [[u8; 32768]; 4] = [[0; 32768]; 4];
/// One thread group's resumable thread states (at most 256).
static mut DX_CS_THREADS: [BcCsThread; 256] = [NO_BC_CS_THREAD; 256];

/// Every thread of one Dispatch, group by group.  Inside a
/// group the threads run cooperatively to their sync barriers
/// -- each thread to its next barrier or its end, then the
/// barrier releases -- so group-shared memory and atomics
/// mean what they say in any thread order.  Answers whether
/// the step budget was exceeded (the caller then rolls every
/// UAV write and counter back whole).
#[allow(clippy::too_many_arguments)]
fn dx_cs_run(
    program: &BcProgram,
    groups: [u32; 3],
    constants: &[[u32; 4]; 256],
    uav_shapes: &[Option<(usize, u32, u32, u32, u32)>; 4],
    srv_shapes: &[Option<(usize, u32, u32, u32, u32)>; 4],
    uav_tex: &[Option<(usize, u32, u32, u32, u32)>; 4],
    srv_tex: &[Option<(usize, u32, u32, u32, u32)>; 4],
    uav_views: &[usize; 4],
) -> bool {
    let mut total_steps = 0u32;
    let group_threads =
        (program.thread_group[0] * program.thread_group[1] * program.thread_group[2])
            as usize;
    for gz in 0..groups[2] {
        for gy in 0..groups[1] {
            for gx in 0..groups[0] {
                // The group's shared blocks start zeroed, as
                // Direct3D leaves them uninitialised but never
                // another group's bytes: zero is the honest,
                // deterministic choice here.
                unsafe {
                    let blocks = &mut *ptr::addr_of_mut!(DX_TGSM);
                    for slot in 0..4 {
                        let bytes = program.tgsm_bytes[slot] as usize;
                        blocks[slot][..bytes].fill(0);
                    }
                    let threads = &mut *ptr::addr_of_mut!(DX_CS_THREADS);
                    for thread in threads[..group_threads].iter_mut() {
                        *thread = NO_BC_CS_THREAD;
                    }
                }
                // Rounds of barrier release.  Each round every
                // live thread runs to its next barrier or its
                // end; a round where nobody is left waiting is
                // the last.  The step budget bounds the rounds.
                loop {
                    let mut waiting = false;
                    for flat in 0..group_threads {
                        let threads =
                            unsafe { &mut *ptr::addr_of_mut!(DX_CS_THREADS) };
                        if threads[flat].done {
                            continue;
                        }
                        let tz = flat as u32
                            / (program.thread_group[0] * program.thread_group[1]);
                        let ty = flat as u32 / program.thread_group[0]
                            % program.thread_group[1];
                        let tx = flat as u32 % program.thread_group[0];
                        let in_group = [tx, ty, tz];
                        let dispatch_id = [
                            gx * program.thread_group[0] + tx,
                            gy * program.thread_group[1] + ty,
                            gz * program.thread_group[2] + tz,
                        ];
                        let before = threads[flat].steps;
                        let (done, over) = bc_cs_run_thread(
                            program,
                            &mut threads[flat],
                            dispatch_id,
                            [gx, gy, gz],
                            in_group,
                            flat as u32,
                            constants,
                            &mut |instruction, address, value| {
                                dx_cs_io(
                                    program, instruction, address, value,
                                    uav_shapes, srv_shapes, uav_tex, srv_tex,
                                    uav_views,
                                )
                            },
                        );
                        total_steps += threads[flat].steps - before;
                        if over || total_steps > DX_CS_MAX_STEPS {
                            return true;
                        }
                        if !done {
                            waiting = true;
                        }
                    }
                    if !waiting {
                        break;
                    }
                }
            }
        }
    }
    false
}

fn dx_dispatch(process: usize, a: &[u64; 12]) -> u64 {
    let what = b"Dispatch";
    if dx_object(process, a[0]) != Some(DX_CONTEXT) {
        return dx_refused(what, b"not the immediate context");
    }
    let shader = dx().compute_shader;
    if shader == DX_NONE {
        return dx_refused(what, b"no compute shader bound");
    }
    // Borrowed, not copied: a BcProgram is 256 instructions and
    // copying it per Dispatch was pure overhead on every call.
    let program: &BcProgram = dxbc_cs_program(shader);
    if !program.used || !program.compute {
        return dx_refused(what, b"the bound shader is not a compute program");
    }
    let groups = [a[1] as u32, a[2] as u32, a[3] as u32];
    if groups.iter().any(|&g| g == 0 || g > 256) {
        return dx_refused(what, b"thread groups 1 to 256 per dimension here");
    }
    let group_threads =
        program.thread_group[0] * program.thread_group[1] * program.thread_group[2];
    let total_groups = groups[0] as u64 * groups[1] as u64 * groups[2] as u64;
    let total_threads = total_groups * group_threads as u64;
    if total_threads > DX_CS_MAX_THREADS as u64 {
        return dx_refused(what, b"more than 16384 threads in one Dispatch here");
    }
    // Every used slot bound with the declared shape, every
    // constant buffer whole, no buffer read and written in the
    // same Dispatch, nothing mapped: all proved first.
    let mut uav_buffers = [DX_NONE; 4];
    // Proved view shapes, cached for the whole Dispatch so the
    // per-access path never re-derives them.
    let mut uav_shapes: [Option<(usize, u32, u32, u32, u32)>; 4] = [None; 4];
    let mut srv_shapes: [Option<(usize, u32, u32, u32, u32)>; 4] = [None; 4];
    // Texture views beside them: (texture, width, height,
    // format, return class), kind 4 in the declaration.
    let mut uav_tex: [Option<(usize, u32, u32, u32, u32)>; 4] = [None; 4];
    let mut srv_tex: [Option<(usize, u32, u32, u32, u32)>; 4] = [None; 4];
    for slot in 0..4 {
        if program.used_uav_mask & 1 << slot == 0 {
            continue;
        }
        let view = dx().cs_uav[slot];
        if view == DX_NONE {
            return dx_refused(what, b"a used u slot is not bound");
        }
        if program.uav_kind[slot] == 4 {
            let Some(shape) = dx_texture_view_shape(view) else {
                return dx_refused(what, b"a bound UAV is not a typed texture view");
            };
            let (texture, _, _, _, class) = shape;
            if class != program.uav_return[slot] || dx().mapped == texture {
                return dx_refused(what, b"a texture UAV format differs from the declaration");
            }
            if uav_buffers.contains(&texture) {
                return dx_refused(what, b"one resource bound as two UAVs");
            }
            // A texture written here may not be a bound render
            // target in the same breath.
            if dx().bound_views[..dx().bound_count as usize].iter().any(|&rtv| {
                rtv != DX_NONE && dx().objects[rtv].resource == texture
            }) {
                return dx_refused(what, b"a UAV texture is bound as a render target");
            }
            uav_tex[slot] = Some(shape);
            uav_buffers[slot] = texture;
            continue;
        }
        let Some(shape) = dx_view_shape(view) else {
            return dx_refused(what, b"a bound UAV no longer fits its buffer");
        };
        let (buffer, _, _, element, kind) = shape;
        uav_shapes[slot] = Some(shape);
        if kind != program.uav_kind[slot]
            || (kind == 2 && element != program.uav_stride[slot])
            || dx().mapped == buffer
        {
            return dx_refused(what, b"a bound UAV shape differs from the declaration");
        }
        if kind == 1 {
            let format = dx().objects[view].format;
            let class = match format {
                DXGI_FORMAT_R32_SINT | 4 => 3,
                DXGI_FORMAT_R32_UINT | 3 => 4,
                _ => 5,
            };
            if class != program.uav_return[slot]
                || element / 4 < program.uav_decl_mask[slot].count_ones()
            {
                return dx_refused(what, b"a typed UAV format differs from the declaration");
            }
        }
        if uav_buffers.contains(&buffer) {
            return dx_refused(what, b"one buffer bound as two UAVs");
        }
        uav_buffers[slot] = buffer;
    }
    for slot in 0..4 {
        if program.used_resource_mask & 1 << slot == 0 {
            continue;
        }
        let view = dx().cs_srv[slot];
        if view == DX_NONE {
            return dx_refused(what, b"a used t slot is not bound");
        }
        if program.resource_kind[slot] == 4 {
            let Some(shape) = dx_texture_view_shape(view) else {
                return dx_refused(what, b"a bound SRV is not a typed texture view");
            };
            let (texture, _, _, _, class) = shape;
            if class != program.resource_return[slot] || dx().mapped == texture {
                return dx_refused(what, b"a texture SRV format differs from the declaration");
            }
            if uav_buffers.contains(&texture) {
                return dx_refused(what, b"one resource read and written in one Dispatch");
            }
            srv_tex[slot] = Some(shape);
            continue;
        }
        let Some(shape) = dx_view_shape(view) else {
            return dx_refused(what, b"a bound SRV is not a buffer view");
        };
        let (buffer, _, _, element, kind) = shape;
        srv_shapes[slot] = Some(shape);
        if kind != program.resource_kind[slot]
            || (kind == 2 && element != program.resource_stride[slot])
            || dx().mapped == buffer
        {
            return dx_refused(what, b"a bound SRV shape differs from the declaration");
        }
        if kind == 1 {
            let format = dx().objects[view].format;
            let class = match format {
                DXGI_FORMAT_R32_SINT | 4 => 3,
                DXGI_FORMAT_R32_UINT | 3 => 4,
                _ => 5,
            };
            if class != program.resource_return[slot] {
                return dx_refused(what, b"a typed SRV format differs from the declaration");
            }
        }
        if uav_buffers.contains(&buffer) {
            return dx_refused(what, b"one buffer read and written in one Dispatch");
        }
    }
    for slot in 0..4 {
        if program.cb_sizes[slot] == 0 {
            continue;
        }
        let buffer = dx().cs_constant[slot];
        if buffer == DX_NONE
            || dx().objects[buffer].width < program.cb_sizes[slot] * 16
            || dx().mapped == buffer
        {
            return dx_refused(what, b"a declared constant buffer is not bound whole");
        }
    }
    if dx().ia_vertices.iter().chain([dx().ia_index].iter()).any(|&b| {
        b != DX_NONE && uav_buffers.contains(&b)
    }) {
        return dx_refused(what, b"a UAV buffer is bound to the input assembler");
    }
    // Constants flattened raw, and the UAV snapshot for atomic
    // rollback, both before the first thread.
    let constants = unsafe { &mut *ptr::addr_of_mut!(DX_CS_CONSTANTS) };
    *constants = [[0; 4]; 256];
    for slot in 0..4 {
        let buffer = dx().cs_constant[slot];
        if buffer == DX_NONE {
            continue;
        }
        let elements = (dx().objects[buffer].width / 16).min(64);
        for e in 0..elements as usize {
            for c in 0..4 {
                constants[slot * 64 + e][c] =
                    dword(dx_buffer_data(buffer), e * 16 + c * 4);
            }
        }
    }
    // Only each view's own byte range is snapshotted: a shader
    // cannot touch a byte outside it, so rollback needs no more.
    // Buffer views first, then texture UAVs whole; the snapshot
    // is sized for the worst case of both together.
    let snapshot = unsafe { &mut *ptr::addr_of_mut!(DX_CS_SNAPSHOT) };
    let mut snap_at = [0usize; 4];
    let mut snap_len = [0usize; 4];
    let mut snap_off = [0usize; 4];
    let mut snap_used = 0usize;
    for slot in 0..4 {
        let Some((buffer, first, count, element, _)) = uav_shapes[slot] else {
            continue;
        };
        let off = (first * element) as usize;
        let len = (count * element) as usize;
        snapshot[snap_used..snap_used + len]
            .copy_from_slice(&dx_buffer_data(buffer)[off..off + len]);
        snap_at[slot] = snap_used;
        snap_len[slot] = len;
        snap_off[slot] = off;
        snap_used += len;
    }
    let mut tex_snap_at = [0usize; 4];
    let mut tex_snap_len = [0usize; 4];
    for slot in 0..4 {
        let Some((_, width, height, _, _)) = uav_tex[slot] else {
            continue;
        };
        let len = width as usize * height as usize * 4;
        tex_snap_at[slot] = snap_used;
        tex_snap_len[slot] = len;
        snap_used += len;
    }
    if snap_used > snapshot.len() {
        return dx_refused(what, b"the UAV views exceed the rollback snapshot");
    }
    // A program that allocs or consumes needs its view created
    // with the append or counter flag, proved before a thread
    // runs; the counters snapshot beside the bytes so a
    // refused Dispatch rolls them back whole too.
    let mut counter_before = [0u32; 4];
    for instruction in &program.instructions[..program.count] {
        if matches!(
            instruction.opcode,
            BC_IMM_ATOMIC_ALLOC | BC_IMM_ATOMIC_CONSUME
        ) {
            let view = dx().cs_uav[instruction.uav as usize];
            if view == DX_NONE || dx().objects[view].misc & 6 == 0 {
                return dx_refused(
                    what,
                    b"append/consume needs a view with the append or counter flag",
                );
            }
        }
    }
    for slot in 0..4 {
        let view = dx().cs_uav[slot];
        if view != DX_NONE {
            counter_before[slot] = dx().objects[view].counter;
        }
    }
    let uav_views = dx().cs_uav;
    let discarded_before = dx().cs_discarded;
    // The textures this Dispatch touches, each once: UAVs and
    // SRVs together, proved distinct from each other above
    // except read/read, which the visit dedupes here.
    let mut tex_resources = [DX_NONE; 8];
    let mut tex_gpu = [0u64; 8];
    let mut tex_count = 0usize;
    for shape in uav_tex.iter().chain(srv_tex.iter()).flatten() {
        let texture = shape.0;
        if tex_resources[..tex_count].contains(&texture) {
            continue;
        }
        tex_resources[tex_count] = texture;
        tex_gpu[tex_count] = dx().objects[texture].gpu as u64;
        tex_count += 1;
    }
    let over = core::cell::Cell::new(false);
    if tex_count == 0 {
        over.set(dx_cs_run(
            program, groups, constants, &uav_shapes, &srv_shapes, &uav_tex,
            &srv_tex, &uav_views,
        ));
    } else {
        let result = gpu::visit_program_textures(
            process,
            dx().context as u64,
            &tex_gpu[..tex_count],
            &|backings| {
                // Publish the backings for the per-access path,
                // snapshot the UAV textures, run every thread,
                // and roll the textures back whole on a refusal,
                // all inside the one checked visit.
                unsafe {
                    let table = &mut *ptr::addr_of_mut!(DX_CS_TEX);
                    *table = [(DX_NONE, 0, 0); 8];
                    for i in 0..tex_count {
                        table[i] = (
                            tex_resources[i],
                            backings[i].as_mut_ptr() as usize,
                            backings[i].len(),
                        );
                    }
                    let snap = &mut *ptr::addr_of_mut!(DX_CS_SNAPSHOT);
                    for slot in 0..4 {
                        let Some(shape) = uav_tex[slot] else { continue };
                        let at = tex_resources[..tex_count]
                            .iter()
                            .position(|&t| t == shape.0)
                            .unwrap_or(usize::MAX);
                        if at != usize::MAX {
                            let (off, len) = (tex_snap_at[slot], tex_snap_len[slot]);
                            snap[off..off + len].copy_from_slice(&backings[at][..len]);
                        }
                    }
                }
                over.set(dx_cs_run(
                    program, groups, constants, &uav_shapes, &srv_shapes,
                    &uav_tex, &srv_tex, &uav_views,
                ));
                let mut dirty = [false; 8];
                if over.get() {
                    unsafe {
                        let snap = &*ptr::addr_of!(DX_CS_SNAPSHOT);
                        for slot in 0..4 {
                            let Some(shape) = uav_tex[slot] else { continue };
                            if let Some(at) = tex_resources[..tex_count]
                                .iter()
                                .position(|&t| t == shape.0)
                            {
                                let (off, len) = (tex_snap_at[slot], tex_snap_len[slot]);
                                backings[at][..len]
                                    .copy_from_slice(&snap[off..off + len]);
                            }
                        }
                    }
                } else {
                    for slot in 0..4 {
                        if let Some(shape) = uav_tex[slot] {
                            if let Some(at) = tex_resources[..tex_count]
                                .iter()
                                .position(|&t| t == shape.0)
                            {
                                dirty[at] = true;
                            }
                        }
                    }
                }
                unsafe {
                    *ptr::addr_of_mut!(DX_CS_TEX) = [(DX_NONE, 0, 0); 8];
                }
                dirty
            },
        );
        if result != 0 {
            // The backing was gone before a thread ran: nothing
            // executed, nothing to roll back.
            return dx_refused(what, b"a texture backing is gone");
        }
    }
    if over.get() {
        // Atomic refusal: every UAV byte back as it was, the
        // discarded count too, nothing half-written.  Texture
        // UAVs were already restored inside the visit.
        for slot in 0..4 {
            let buffer = uav_buffers[slot];
            if buffer == DX_NONE || uav_shapes[slot].is_none() {
                continue;
            }
            let (at, len, off) = (snap_at[slot], snap_len[slot], snap_off[slot]);
            let mut chunk = [0u8; 4096];
            let mut done = 0usize;
            while done < len {
                let step = (len - done).min(4096);
                chunk[..step].copy_from_slice(&snapshot[at + done..at + done + step]);
                dx_buffer_data(buffer)[off + done..off + done + step]
                    .copy_from_slice(&chunk[..step]);
                done += step;
            }
        }
        for slot in 0..4 {
            let view = uav_views[slot];
            if view != DX_NONE {
                dx().objects[view].counter = counter_before[slot];
            }
        }
        dx().cs_discarded = discarded_before;
        return dx_refused(what, b"step budget exceeded, UAV writes rolled back whole");
    }
    dx().dispatches += 1;
    dx().dispatch_threads += total_threads;
    0
}

/// One compute load/store/atomic/bufinfo against the bound
/// views.  Every address is proved inside its view with checked
/// arithmetic; an access outside is discarded and counted, as
/// Direct3D discards it, and never touches a byte.
fn dx_cs_io(
    program: &BcProgram,
    instruction: &BcInstruction,
    address: [u32; 4],
    value: [u32; 4],
    uav_shapes: &[Option<(usize, u32, u32, u32, u32)>; 4],
    srv_shapes: &[Option<(usize, u32, u32, u32, u32)>; 4],
    uav_tex: &[Option<(usize, u32, u32, u32, u32)>; 4],
    srv_tex: &[Option<(usize, u32, u32, u32, u32)>; 4],
    uav_views: &[usize; 4],
) -> [u32; 4] {
    // Append/consume: the view's hidden counter, incremented
    // returning the old value (alloc) or decremented returning
    // the new one (consume), wrapping as the 32-bit counter
    // does.  The flag was proved before the first thread; a
    // view without it discards, counted, never a fake index.
    if matches!(
        instruction.opcode,
        BC_IMM_ATOMIC_ALLOC | BC_IMM_ATOMIC_CONSUME
    ) {
        let view = uav_views[instruction.uav as usize];
        if view == DX_NONE || dx().objects[view].misc & 6 == 0 {
            dx().cs_discarded += 1;
            return [0; 4];
        }
        let counter = &mut dx().objects[view].counter;
        let answer = if instruction.opcode == BC_IMM_ATOMIC_ALLOC {
            let old = *counter;
            *counter = counter.wrapping_add(1);
            old
        } else {
            *counter = counter.wrapping_sub(1);
            *counter
        };
        return [answer, 0, 0, 0];
    }
    // Group-shared memory: the group's own zeroed block,
    // addressed exactly as a structured or raw view is, every
    // access proved inside the declared bytes and discarded
    // (counted) outside them.
    if instruction.dst2.kind == BC_TGSM {
        let slot = instruction.uav as usize;
        let bytes = program.tgsm_bytes[slot] as u64;
        let stride = program.tgsm_stride[slot] as u64;
        let atomic = matches!(
            instruction.opcode,
            BC_ATOMIC_AND | BC_ATOMIC_OR | BC_ATOMIC_XOR | BC_ATOMIC_IADD
                | BC_ATOMIC_IMAX | BC_ATOMIC_IMIN | BC_ATOMIC_UMAX
                | BC_ATOMIC_UMIN | BC_IMM_ATOMIC_IADD | BC_IMM_ATOMIC_AND
                | BC_IMM_ATOMIC_OR | BC_IMM_ATOMIC_XOR | BC_IMM_ATOMIC_EXCH
                | BC_IMM_ATOMIC_IMAX | BC_IMM_ATOMIC_IMIN
                | BC_IMM_ATOMIC_UMAX | BC_IMM_ATOMIC_UMIN
        );
        let offset: Option<u64> = if atomic || stride == 0 {
            (address[0] % 4 == 0).then_some(address[0] as u64)
        } else {
            (address[0] as u64)
                .checked_mul(stride)
                .and_then(|v| v.checked_add(instruction.aux as u64))
        };
        let words: u32 = if atomic {
            1
        } else if matches!(
            instruction.opcode,
            BC_STORE_STRUCTURED | BC_STORE_RAW
        ) {
            4
        } else {
            instruction.dst.mask.count_ones()
        };
        let Some(offset) = offset.filter(|o| {
            o.checked_add(words as u64 * 4).is_some_and(|end| end <= bytes)
        }) else {
            dx().cs_discarded += 1;
            return [0; 4];
        };
        let block = unsafe { &mut (*ptr::addr_of_mut!(DX_TGSM))[slot] };
        let at = offset as usize;
        if atomic {
            let old = dword(block, at);
            let new = match instruction.opcode {
                BC_ATOMIC_AND | BC_IMM_ATOMIC_AND => old & value[0],
                BC_ATOMIC_OR | BC_IMM_ATOMIC_OR => old | value[0],
                BC_ATOMIC_XOR | BC_IMM_ATOMIC_XOR => old ^ value[0],
                BC_ATOMIC_IADD | BC_IMM_ATOMIC_IADD => old.wrapping_add(value[0]),
                BC_ATOMIC_IMAX | BC_IMM_ATOMIC_IMAX => {
                    (old as i32).max(value[0] as i32) as u32
                }
                BC_ATOMIC_IMIN | BC_IMM_ATOMIC_IMIN => {
                    (old as i32).min(value[0] as i32) as u32
                }
                BC_ATOMIC_UMAX | BC_IMM_ATOMIC_UMAX => old.max(value[0]),
                BC_ATOMIC_UMIN | BC_IMM_ATOMIC_UMIN => old.min(value[0]),
                _ => value[0],
            };
            block[at..at + 4].copy_from_slice(&new.to_le_bytes());
            return [old, 0, 0, 0];
        }
        if matches!(
            instruction.opcode,
            BC_STORE_STRUCTURED | BC_STORE_RAW
        ) {
            for w in 0..words as usize {
                block[at + w * 4..at + w * 4 + 4]
                    .copy_from_slice(&value[w].to_le_bytes());
            }
            return [0; 4];
        }
        let mut got = [0u32; 4];
        for w in 0..words as usize {
            got[w] = dword(block, at + w * 4);
        }
        return got;
    }
    // A typed Texture2D access: texel coordinate in xy, proved
    // inside the texture; outside is discarded and counted,
    // bufinfo answers the dimensions, atomics never reach here
    // (refused at decode for a texture declaration).
    let tex_shape = if instruction.opcode == BC_STORE_UAV_TYPED
        || instruction.opcode == BC_LD_UAV_TYPED
        || (instruction.opcode == BC_BUFINFO && instruction.dst2.kind == BC_UAV)
    {
        uav_tex[instruction.uav as usize]
    } else if instruction.opcode == BC_LD
        || (instruction.opcode == BC_BUFINFO && instruction.dst2.kind == BC_RESOURCE)
    {
        srv_tex[instruction.resource as usize]
    } else {
        None
    };
    if let Some((texture, width, height, format, _)) = tex_shape {
        if instruction.opcode == BC_BUFINFO {
            return [width, height, 0, 0];
        }
        let (x, y) = (address[0] as i32, address[1] as i32);
        if x < 0 || y < 0 || x as u32 >= width || y as u32 >= height {
            dx().cs_discarded += 1;
            return [0; 4];
        }
        let Some(backing) = dx_cs_tex_slice(texture) else {
            dx().cs_discarded += 1;
            return [0; 4];
        };
        let at = (y as usize * width as usize + x as usize) * 4;
        if instruction.opcode == BC_STORE_UAV_TYPED {
            let mut texel = [0u8; 4];
            texel.copy_from_slice(&backing[at..at + 4]);
            dx_texel_store(format, &mut texel, value, instruction.dst.mask);
            backing[at..at + 4].copy_from_slice(&texel);
            return [0; 4];
        }
        return dx_texel_load(format, &backing[at..at + 4]);
    }
    let shape = if instruction.dst2.kind == BC_UAV
        || matches!(
            instruction.opcode,
            BC_LD_UAV_TYPED | BC_STORE_UAV_TYPED | BC_STORE_STRUCTURED
                | BC_STORE_RAW | BC_ATOMIC_AND | BC_ATOMIC_OR | BC_ATOMIC_XOR
                | BC_ATOMIC_IADD | BC_ATOMIC_IMAX | BC_ATOMIC_IMIN
                | BC_ATOMIC_UMAX | BC_ATOMIC_UMIN | BC_IMM_ATOMIC_IADD
                | BC_IMM_ATOMIC_AND | BC_IMM_ATOMIC_OR | BC_IMM_ATOMIC_XOR
                | BC_IMM_ATOMIC_EXCH | BC_IMM_ATOMIC_IMAX | BC_IMM_ATOMIC_IMIN
                | BC_IMM_ATOMIC_UMAX | BC_IMM_ATOMIC_UMIN
        ) {
        uav_shapes[instruction.uav as usize]
    } else {
        srv_shapes[instruction.resource as usize]
    };
    let Some((buffer, first, count, element, kind)) = shape else {
        dx().cs_discarded += 1;
        return [0; 4];
    };
    if instruction.opcode == BC_BUFINFO {
        return [count, 0, 0, 0];
    }
    // The byte offset of the access inside the buffer, by kind:
    // structured index*stride+offset, raw byte address, typed
    // element index*element.  Atomics address structured/raw
    // views by byte offset directly.
    let atomic = matches!(
        instruction.opcode,
        BC_ATOMIC_AND | BC_ATOMIC_OR | BC_ATOMIC_XOR | BC_ATOMIC_IADD
            | BC_ATOMIC_IMAX | BC_ATOMIC_IMIN | BC_ATOMIC_UMAX | BC_ATOMIC_UMIN
            | BC_IMM_ATOMIC_IADD | BC_IMM_ATOMIC_AND | BC_IMM_ATOMIC_OR
            | BC_IMM_ATOMIC_XOR | BC_IMM_ATOMIC_EXCH | BC_IMM_ATOMIC_IMAX
            | BC_IMM_ATOMIC_IMIN | BC_IMM_ATOMIC_UMAX | BC_IMM_ATOMIC_UMIN
    );
    let view_bytes = count as u64 * element as u64;
    let base = first as u64 * element as u64;
    let offset: Option<u64> = if atomic {
        (address[0] % 4 == 0).then_some(address[0] as u64)
    } else {
        match kind {
            2 => (address[0] as u64)
                .checked_mul(element as u64)
                .and_then(|v| v.checked_add(instruction.aux as u64)),
            3 => (address[0] % 4 == 0).then_some(address[0] as u64),
            _ => (address[0] as u64).checked_mul(element as u64),
        }
    };
    let words: u32 = if atomic {
        1
    } else if matches!(
        instruction.opcode,
        BC_STORE_STRUCTURED | BC_STORE_RAW
    ) {
        4
    } else if instruction.opcode == BC_STORE_UAV_TYPED {
        instruction.dst.mask.count_ones()
    } else {
        instruction.dst.mask.count_ones()
    };
    let Some(offset) = offset else {
        dx().cs_discarded += 1;
        return [0; 4];
    };
    if offset
        .checked_add(words as u64 * 4)
        .is_none_or(|end| end > view_bytes)
    {
        dx().cs_discarded += 1;
        return [0; 4];
    }
    let at = (base + offset) as usize;
    if atomic {
        let old = dword(dx_buffer_data(buffer), at);
        let new = match instruction.opcode {
            BC_ATOMIC_AND | BC_IMM_ATOMIC_AND => old & value[0],
            BC_ATOMIC_OR | BC_IMM_ATOMIC_OR => old | value[0],
            BC_ATOMIC_XOR | BC_IMM_ATOMIC_XOR => old ^ value[0],
            BC_ATOMIC_IADD | BC_IMM_ATOMIC_IADD => old.wrapping_add(value[0]),
            BC_ATOMIC_IMAX | BC_IMM_ATOMIC_IMAX => {
                (old as i32).max(value[0] as i32) as u32
            }
            BC_ATOMIC_IMIN | BC_IMM_ATOMIC_IMIN => {
                (old as i32).min(value[0] as i32) as u32
            }
            BC_ATOMIC_UMAX | BC_IMM_ATOMIC_UMAX => old.max(value[0]),
            BC_ATOMIC_UMIN | BC_IMM_ATOMIC_UMIN => old.min(value[0]),
            _ => value[0], // imm_atomic_exch
        };
        dx_buffer_data(buffer)[at..at + 4].copy_from_slice(&new.to_le_bytes());
        return [old, 0, 0, 0];
    }
    if matches!(
        instruction.opcode,
        BC_STORE_STRUCTURED | BC_STORE_RAW | BC_STORE_UAV_TYPED
    ) {
        for w in 0..words as usize {
            dx_buffer_data(buffer)[at + w * 4..at + w * 4 + 4]
                .copy_from_slice(&value[w].to_le_bytes());
        }
        return [0; 4];
    }
    let mut got = [0u32; 4];
    for w in 0..words as usize {
        got[w] = dword(dx_buffer_data(buffer), at + w * 4);
    }
    got
}

include!("dxbc.rs");
