// ---- a bounded, original DXBC decoder ------------------------------------
//
// Real DXBC, exactly this much and no more.  The container is the
// published shape a compiled Direct3D shader has: the "DXBC"
// fourcc, a 16-byte checksum field, version 1, the total size, a
// chunk count and a table of chunk offsets, then chunks of a
// fourcc, a size and that many bytes.  ISGN and OSGN carry the
// input and output signatures (a count, the first element's
// offset, then 24-byte elements naming a semantic string, its
// index, system value, component type, register and masks, then
// the strings), and SHDR carries a Shader Model 4.0 token stream:
// a version token (program type in bits 16-31, major in 4-7,
// minor in 0-3), a length in 32-bit words, then instructions whose
// first token holds the opcode in bits 0-10, opcode-specific
// controls in 11-23, the instruction length in words in 24-30 and
// an extended-token bit at 31.  Operands are the real tokens too:
// component count, mask or swizzle selection, register type, index
// dimension and index representations, then the immediate indices
// or literal words.  Those encoding facts were checked against
// public format documentation; every line of the decoder and of
// the test assembler is ours, with no Microsoft code, DLL, SDK or
// header and no Wine or Mesa code anywhere.
//
// The bounds, named plainly.  The container checksum is NOT
// verified: its algorithm is private, the field is present (and
// zero in our own assembler's output), and nothing here claims
// otherwise, so byte-identical compiler output is not proven.
// Shader Model 4.0 vertex, geometry and pixel programs (a
// geometry program may also arrive as Shader Model 5.0 SHEX,
// as a real compiler emits it), and Shader Model 5.0 compute
// programs in the bounded integer subset below: hull/domain
// stages, extended opcode or operand tokens,
// relative indexing and every opcode past the named subset are
// refused whole, never half-decoded.  RDEF, STAT and any other
// chunk are bounds-checked and skipped, not read: there is no
// shader reflection here.  The signatures this rasterizer can
// feed are POSITION float2/float3 and optional COLOR/TEXCOORD
// in, SV_Position and optional COLOR/TEXCOORD out of a vertex
// shader, and SV_Position/COLOR/TEXCOORD in and SV_Target0..7
// out of a pixel shader (the MRT outputs), all float32, semantic
// index 0 except SV_Target, registers under 8, at most 32 temps
// and 256 instructions in a container of at most 64 KiB.
// Constant buffers cb0..cb3 per stage (64 float4 each) and
// Texture2D resources t0..t3 with samplers s0..s3 execute in the
// pixel and geometry stages (a geometry sample without an
// explicit LOD reads the base level, the named bound); cb4, t4,
// s4 and SV_Target8 past are refused whole.  A geometry program
// declares its input primitive (point, line or triangle;
// adjacency is refused), its output topology (point list, line
// strip or triangle strip) and a maximum output vertex count of
// at most 128, reads its primitive's vertices as v[vertex][reg]
// and emits with emit/cut/emit_then_cut; stream output, multiple
// streams, GS instancing and primitive ID are refused whole.  A
// Shader Model 5.0 pixel program also declares u0..u3 unordered
// access views of the compute shapes and executes their loads,
// stores, atomics and append/consume against the output-merger
// slots, integer values crossing as integers and typed float or
// unorm values as float bits.  A compute program declares one
// thread group (at most 256 threads), structured/raw/typed
// buffer and typed Texture2D resources t0..t3 and unordered
// access views u0..u3 of the same shapes (a typed Texture2D UAV
// loads and stores by texel coordinate) with the same cb0..cb3,
// group-shared blocks g0..g3 (raw or structured, at most 32 KiB
// declared in total, zeroed per group), and executes integer
// and float arithmetic (the float half in 16.16 fixed point
// saturating at its range, comparisons and min/max ordering the
// bit patterns exactly, itof/utof/ftoi/ftou converting exactly;
// double and compute sincos refused), structured/raw/typed and
// group-shared loads and stores, atomics, append/consume hidden
// counters (alloc and consume never mixed on one slot in one
// shader) and structured control over u32 registers.  Threads
// of a group run cooperatively on the CPU to their sync
// barriers, so group-shared writes are visible after a barrier
// in any thread order; a whole-Dispatch step budget rolls every
// UAV write and counter back whole when exceeded.  Texture
// atomics and every other SM5 shape are refused whole.
// This is not an HLSL compiler, not full DXBC and
// not a conformant Direct3D: a large Windows program's shaders
// will be refused, and Blender, Android Studio, Adobe and Unity
// do not run.
//
// Phase 33 was the decoder itself, phase 34 executed mov/nop/ret
// in the rasterizer, and phase 35 adds the float arithmetic
// add/mul/mad/min/max/dp3/dp4 with saturate and one cb0 constant
// buffer per stage, all in 16.16 fixed point: results saturate at
// the fixed-point range, which is the named bound, not IEEE
// float, and the interpolated COLOR varying is 8-bit.  Phase 38 adds
// div/dp2/frc/sqrt/rsq and the four round modes: division by zero
// saturates at the fixed-point range end (0/0 = 0), sqrt/rsq of a
// non-positive value are 0, and none of it is IEEE float.  Phase 39 adds eq/ge/lt/ne and
// movc, true as -1.0 fixed (not the all-bits pattern); if/loop
// Phase 40 adds one float2
// TEXCOORD varying (index 0) through VS and PS.  Phase 41
// adds structured if/else/endif (nesting at most 8, matched at
// decode, select-1 scalar test).  Phase 42 adds loop/endloop
// with break/breakc/continue/continuec, at most 4096 executed
// steps per invocation (then it stops, the named bound).
// Phase 43 adds pixel discard: the colour is not written;
// this rasterizer applied depth/stencil before the pixel
// program, the named bound.  Phase 44 adds exp (2^x) and log
// (log2) as fixed-point series with named saturation.  Phase 50
// adds a second constant buffer.  The MRT round widens the
// executed surface to cb0..cb3, t0..t3/s0..s3 sample slots and
// SV_Target0..7 outputs, each slot proved declared and bound
// before a pixel changes.

const DXBC_MAX_BYTES: usize = 64 * 1024;
const DXBC_MAX_INSTRUCTIONS: usize = 256;
const DXBC_MAX_TEMPS: u32 = 32;

// The tokenised program's opcode numbers for the subset here.
const BC_ADD: u32 = 0;
const BC_DIV: u32 = 14;
const BC_DP2: u32 = 15;
const BC_DP3: u32 = 16;
const BC_BREAK: u32 = 2;
const BC_BREAKC: u32 = 3;
const BC_CONTINUE: u32 = 7;
const BC_CONTINUEC: u32 = 8;
const BC_DISCARD: u32 = 13;
const BC_ELSE: u32 = 18;
const BC_ENDLOOP: u32 = 22;
const BC_LOOP: u32 = 48;
const BC_ENDIF: u32 = 21;
const BC_EQ: u32 = 24;
const BC_IF: u32 = 31;
const BC_EXP: u32 = 25;
const BC_FRC: u32 = 26;
const BC_LOG: u32 = 47;
const BC_GE: u32 = 29;
const BC_LT: u32 = 49;
const BC_MOVC: u32 = 55;
const BC_NE: u32 = 57;
const BC_ROUND_NE: u32 = 64;
const BC_ROUND_NI: u32 = 65;
const BC_ROUND_PI: u32 = 66;
const BC_ROUND_Z: u32 = 67;
const BC_RSQ: u32 = 68;
const BC_SQRT: u32 = 75;
const BC_DP4: u32 = 17;
const BC_MAD: u32 = 50;
const BC_MIN: u32 = 51;
const BC_MAX: u32 = 52;
const BC_MOV: u32 = 54;
const BC_MUL: u32 = 56;
const BC_NOP: u32 = 58;
const BC_RET: u32 = 62;
const BC_DCL_CONSTANT_BUFFER: u32 = 89;
const BC_DCL_INPUT: u32 = 95;
const BC_DCL_INPUT_PS: u32 = 98;
const BC_DCL_INPUT_PS_SIV: u32 = 100;
const BC_DCL_OUTPUT: u32 = 101;
const BC_DCL_OUTPUT_SIV: u32 = 103;
const BC_DCL_TEMPS: u32 = 104;
const BC_DCL_GLOBAL_FLAGS: u32 = 106;
const BC_SAMPLE: u32 = 69;
const BC_SINCOS: u32 = 77;
const BC_SWITCH: u32 = 76;
const BC_CASE: u32 = 6;
const BC_DEFAULT: u32 = 10;
const BC_ENDSWITCH: u32 = 23;
const BC_RETC: u32 = 63;
const BC_SAMPLE_L: u32 = 72;
const BC_AND: u32 = 1;
const BC_IADD: u32 = 30;
const BC_IEQ: u32 = 32;
const BC_IGE: u32 = 33;
const BC_ILT: u32 = 34;
const BC_IMAD: u32 = 35;
const BC_IMAX: u32 = 36;
const BC_IMIN: u32 = 37;
const BC_IMUL: u32 = 38;
const BC_INE: u32 = 39;
const BC_INEG: u32 = 40;
const BC_ISHL: u32 = 41;
const BC_ISHR: u32 = 42;
const BC_NOT: u32 = 59;
const BC_OR: u32 = 60;
const BC_BUFINFO: u32 = 121;
const BC_LD: u32 = 45;
const BC_UDIV: u32 = 78;
const BC_ULT: u32 = 79;
const BC_UGE: u32 = 80;
const BC_UMUL: u32 = 81;
const BC_UMAD: u32 = 82;
const BC_UMAX: u32 = 83;
const BC_UMIN: u32 = 84;
const BC_USHR: u32 = 85;
const BC_XOR: u32 = 87;
const BC_DCL_THREAD_GROUP: u32 = 155;
const BC_DCL_UAV_TYPED: u32 = 156;
const BC_DCL_UAV_RAW: u32 = 157;
const BC_DCL_UAV_STRUCTURED: u32 = 158;
const BC_DCL_RESOURCE_RAW: u32 = 161;
const BC_DCL_RESOURCE_STRUCTURED: u32 = 162;
const BC_LD_UAV_TYPED: u32 = 163;
const BC_STORE_UAV_TYPED: u32 = 164;
const BC_LD_RAW: u32 = 165;
const BC_STORE_RAW: u32 = 166;
const BC_LD_STRUCTURED: u32 = 167;
const BC_STORE_STRUCTURED: u32 = 168;
const BC_ATOMIC_AND: u32 = 169;
const BC_ATOMIC_OR: u32 = 170;
const BC_ATOMIC_XOR: u32 = 171;
const BC_ATOMIC_IADD: u32 = 173;
const BC_ATOMIC_IMAX: u32 = 174;
const BC_ATOMIC_IMIN: u32 = 175;
const BC_ATOMIC_UMAX: u32 = 176;
const BC_ATOMIC_UMIN: u32 = 177;
const BC_IMM_ATOMIC_IADD: u32 = 180;
const BC_IMM_ATOMIC_AND: u32 = 181;
const BC_IMM_ATOMIC_OR: u32 = 182;
const BC_IMM_ATOMIC_XOR: u32 = 183;
const BC_IMM_ATOMIC_EXCH: u32 = 184;
const BC_IMM_ATOMIC_IMAX: u32 = 186;
const BC_IMM_ATOMIC_IMIN: u32 = 187;
const BC_IMM_ATOMIC_UMAX: u32 = 188;
const BC_IMM_ATOMIC_UMIN: u32 = 189;
const BC_SYNC: u32 = 190;
const BC_FTOI: u32 = 27;
const BC_FTOU: u32 = 28;
const BC_ITOF: u32 = 43;
const BC_UTOF: u32 = 86;
const BC_DCL_TGSM_RAW: u32 = 159;
const BC_DCL_TGSM_STRUCTURED: u32 = 160;
const BC_IMM_ATOMIC_ALLOC: u32 = 178;
const BC_IMM_ATOMIC_CONSUME: u32 = 179;
const BC_DCL_RESOURCE: u32 = 88;
const BC_DCL_SAMPLER: u32 = 90;
const BC_CUT: u32 = 9;
const BC_EMIT: u32 = 19;
const BC_EMIT_THEN_CUT: u32 = 20;
const BC_DCL_GS_OUTPUT_TOPOLOGY: u32 = 92;
const BC_DCL_GS_INPUT_PRIMITIVE: u32 = 93;
const BC_DCL_MAX_OUTPUT_VERTEX_COUNT: u32 = 94;
const BC_DCL_INPUT_SIV: u32 = 97;
/// A geometry program's emitted-vertex ceiling per invocation:
/// Direct3D allows 1024 values of output; 128 vertices is this
/// subset's named bound, proved at declaration.
const DXBC_GS_MAX_VERTICES: u32 = 128;

// Operand register types.
const BC_TEMP: u32 = 0;
const BC_INPUT: u32 = 1;
const BC_OUTPUT: u32 = 2;
const BC_IMMEDIATE: u32 = 4;
const BC_CONSTANT_BUFFER: u32 = 8;
const BC_SAMPLER: u32 = 6;
const BC_RESOURCE: u32 = 7;
const BC_NULL: u32 = 13;
const BC_UAV: u32 = 30;
const BC_TGSM: u32 = 31;
const BC_THREAD_ID: u32 = 32;
const BC_GROUP_ID: u32 = 33;
const BC_THREAD_ID_IN_GROUP: u32 = 34;
const BC_THREAD_ID_FLAT: u32 = 36;

#[derive(Clone, Copy)]
struct BcOperand {
    kind: u32,
    reg: u32,
    /// A geometry input's vertex index (v[vertex][reg]), or
    /// u32::MAX for every one-dimensional operand.  A geometry
    /// input declaration carries the primitive's vertex count
    /// here instead, exactly as the token format writes it.
    vertex: u32,
    /// A constant buffer element; zero for everything else.
    element: u32,
    mask: u32,
    swizzle: [u32; 4],
    immediate: [u32; 4],
    scalar: bool,
}
const NO_BC_OPERAND: BcOperand = BcOperand {
    kind: BC_TEMP,
    reg: 0,
    vertex: u32::MAX,
    element: 0,
    mask: 0,
    swizzle: [0, 1, 2, 3],
    immediate: [0; 4],
    scalar: false,
};

#[derive(Clone, Copy)]
struct BcInstruction {
    opcode: u32,
    saturate: bool,
    dst: BcOperand,
    /// sincos's cosine destination; null kind otherwise.
    dst2: BcOperand,
    src: [BcOperand; 3],
    sources: usize,
    nonzero: bool,
    jump: usize,
    /// A case label's integer value; zero otherwise.
    value: i64,
    /// A sample instruction's t and s slots; zero otherwise.
    resource: u32,
    sampler: u32,
    /// A compute instruction's u slot and its structured byte
    /// offset; zero otherwise.  `resource` above carries the t
    /// slot of a structured/raw load and the u slot is here, so
    /// one instruction never confuses the two register files.
    uav: u32,
    aux: u32,
}
const NO_BC_INSTRUCTION: BcInstruction = BcInstruction {
    opcode: BC_NOP,
    saturate: false,
    dst: NO_BC_OPERAND,
    dst2: NO_BC_OPERAND,
    src: [NO_BC_OPERAND; 3],
    sources: 0,
    nonzero: false,
    jump: 0,
    value: 0,
    resource: 0,
    sampler: 0,
    uav: 0,
    aux: 0,
};

#[derive(Clone, Copy)]
struct BcProgram {
    used: bool,
    vertex: bool,
    compute: bool,
    /// A geometry program, with its declared input primitive
    /// (1 point, 2 line, 3 triangle), output topology (1 point
    /// list, 3 line strip, 5 triangle strip) and maximum output
    /// vertex count; zero elsewhere.
    geometry: bool,
    gs_input_primitive: u32,
    gs_output_topology: u32,
    gs_max_vertices: u32,
    /// A compute program's declared thread group; zero elsewhere.
    thread_group: [u32; 3],
    /// Declared u0..u3: kind 1 typed buffer, 2 structured, 3 raw,
    /// 4 typed Texture2D (zero undeclared), the structured stride,
    /// the typed return type (1 unorm, 3 sint, 4 uint, 5 float)
    /// and the declared component mask.
    uav_kind: [u32; 4],
    uav_stride: [u32; 4],
    uav_return: [u32; 4],
    uav_decl_mask: [u32; 4],
    /// Declared t0..t3 kinds for compute (1 typed buffer,
    /// 2 structured, 3 raw, 4 typed Texture2D; a pixel texture
    /// leaves these zero), structured strides, and the typed
    /// return type of a Texture2D resource (1 unorm, 3 sint,
    /// 4 uint, 5 float).
    resource_kind: [u32; 4],
    resource_stride: [u32; 4],
    resource_return: [u32; 4],
    used_uav_mask: u32,
    /// A pixel program in Shader Model 5.0 form (SHEX): the
    /// only pixel shape that may declare and execute UAVs.
    pixel_sm5: bool,
    /// Declared group-shared g0..g3 (compute only): total bytes
    /// and structured stride (zero stride = raw byte-addressed,
    /// zero bytes = undeclared).  The whole group shares one
    /// zeroed block per slot, at most 32KiB in total.
    tgsm_bytes: [u32; 4],
    tgsm_stride: [u32; 4],
    /// POSITION components of a vertex input; 3 for a pixel
    /// program, whose position is the rasterizer's own.
    pos_components: u32,
    /// Register numbers, or u32::MAX while the signature has no
    /// such element.  A pixel shader may declare no SV_Position
    /// and no COLOR at all, as a real compiler emits.
    in_pos: u32,
    in_color: u32,
    in_tex: u32,
    out_pos: u32,
    out_color: u32,
    out_tex: u32,
    in_masks: [u32; 8],
    out_masks: [u32; 8],
    /// Pixel SV_Target0..7 output registers, u32::MAX where the
    /// signature declares no such target.  MRT writes each bound
    /// target from its own entry here; a target with no entry is
    /// left alone, exactly as an undeclared output should be.
    out_targets: [u32; 8],
    temps: u32,
    /// cb0..cb3 declared sizes in float4 elements; zero while
    /// that slot declares no constant buffer.
    cb_sizes: [u32; 4],
    declarations: u32,
    /// Declared t0..t3 (Texture2D, float) and s0..s3 (default
    /// mode) as bit masks, and the subsets sample instructions
    /// really use; the draw proves every used slot bound.
    resource_mask: u32,
    sampler_mask: u32,
    used_resource_mask: u32,
    used_sampler_mask: u32,
    count: usize,
    instructions: [BcInstruction; DXBC_MAX_INSTRUCTIONS],
}
const NO_BC_PROGRAM: BcProgram = BcProgram {
    used: false,
    vertex: false,
    compute: false,
    geometry: false,
    gs_input_primitive: 0,
    gs_output_topology: 0,
    gs_max_vertices: 0,
    thread_group: [0; 3],
    uav_kind: [0; 4],
    uav_stride: [0; 4],
    uav_return: [0; 4],
    uav_decl_mask: [0; 4],
    resource_kind: [0; 4],
    resource_stride: [0; 4],
    resource_return: [0; 4],
    used_uav_mask: 0,
    pixel_sm5: false,
    tgsm_bytes: [0; 4],
    tgsm_stride: [0; 4],
    pos_components: 3,
    in_pos: u32::MAX,
    in_color: u32::MAX,
    in_tex: u32::MAX,
    out_pos: u32::MAX,
    out_color: u32::MAX,
    out_tex: u32::MAX,
    in_masks: [0; 8],
    out_masks: [0; 8],
    out_targets: [u32::MAX; 8],
    temps: 0,
    cb_sizes: [0; 4],
    declarations: 0,
    resource_mask: 0,
    sampler_mask: 0,
    used_resource_mask: 0,
    used_sampler_mask: 0,
    count: 0,
    instructions: [NO_BC_INSTRUCTION; DXBC_MAX_INSTRUCTIONS],
};

/// One decoded program per shader slot, and one scratch program a
/// layout's signature check decodes into.  Kernel-held and bounded;
/// a Flow descriptor shader's row simply stays unused.
static mut DXBC_PROGRAMS: [BcProgram; 8] = [NO_BC_PROGRAM; 8];
/// One decoded program per compute-shader slot.
static mut DXBC_CS_PROGRAMS: [BcProgram; 4] = [NO_BC_PROGRAM; 4];
/// One decoded program per geometry-shader slot.
static mut DXBC_GS_PROGRAMS: [BcProgram; 4] = [NO_BC_PROGRAM; 4];
static mut DXBC_SCRATCH: BcProgram = NO_BC_PROGRAM;
static mut DXBC_BYTES: [u8; DXBC_MAX_BYTES] = [0; DXBC_MAX_BYTES];
/// The SHDR words of the container being decoded, kernel-held so
/// a 64 KiB container never puts its token stream on the stack.
static mut DXBC_WORDS: [u32; DXBC_MAX_BYTES / 4] = [0; DXBC_MAX_BYTES / 4];

fn dxbc_program(slot: usize) -> &'static mut BcProgram {
    unsafe { &mut (*ptr::addr_of_mut!(DXBC_PROGRAMS))[slot - DX_VERTEX_SHADERS] }
}

fn dxbc_cs_program(slot: usize) -> &'static mut BcProgram {
    unsafe { &mut (*ptr::addr_of_mut!(DXBC_CS_PROGRAMS))[slot - DX_COMPUTE_SHADERS] }
}

fn dxbc_gs_program(slot: usize) -> &'static mut BcProgram {
    unsafe { &mut (*ptr::addr_of_mut!(DXBC_GS_PROGRAMS))[slot - DX_GEOMETRY_SHADERS] }
}

fn bc_word(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at.checked_add(4)?)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// One signature element, as ISGN and OSGN store it.
#[derive(Clone, Copy)]
struct BcElement {
    name: [u8; 16],
    index: u32,
    system: u32,
    register: u32,
    mask: u32,
}
const NO_BC_ELEMENT: BcElement =
    BcElement { name: [0; 16], index: 0, system: 0, register: 0, mask: 0 };

fn bc_named(element: &BcElement, want: &[u8]) -> bool {
    element.name[..want.len()].eq_ignore_ascii_case(want)
        && element.name.get(want.len()).is_none_or(|&b| b == 0)
}

/// One signature chunk's elements, checked whole: the count and
/// first-element offset, every 24-byte element inside the chunk,
/// semantic index 0, float32 components, a register under 4, a
/// real component mask whose read/write mask stays inside it, zero
/// padding, and a NUL-ended ASCII semantic name inside the chunk.
/// Two elements never share a register here.
fn bc_signature(chunk: &[u8]) -> Option<([BcElement; 8], usize)> {
    let count = bc_word(chunk, 0)? as usize;
    let first = bc_word(chunk, 4)? as usize;
    if count > 8 || first < 8 || first.checked_add(count * 24)? > chunk.len() {
        return None;
    }
    let mut elements = [NO_BC_ELEMENT; 8];
    for i in 0..count {
        let at = first + i * 24;
        let name_at = bc_word(chunk, at)? as usize;
        let (index, system, kind, register) = (
            bc_word(chunk, at + 4)?,
            bc_word(chunk, at + 8)?,
            bc_word(chunk, at + 12)?,
            bc_word(chunk, at + 16)?,
        );
        let (mask, rw, pad) = (
            *chunk.get(at + 20)? as u32,
            *chunk.get(at + 21)? as u32,
            u16::from_le_bytes([*chunk.get(at + 22)?, *chunk.get(at + 23)?]),
        );
        if index > 7
            || kind != 3 // float32
            || register >= 8
            || mask == 0
            || mask & !15 != 0
            || rw & !mask != 0
            || pad != 0
            || elements[..i].iter().any(|e| e.register == register)
        {
            return None;
        }
        let mut name = [0u8; 16];
        let mut length = 0;
        loop {
            let byte = *chunk.get(name_at.checked_add(length)?)?;
            if byte == 0 {
                break;
            }
            if !byte.is_ascii_graphic() || length >= 15 {
                return None;
            }
            name[length] = byte;
            length += 1;
        }
        if length == 0 {
            return None;
        }
        elements[i] = BcElement { name, index, system, register, mask };
    }
    Some((elements, count))
}

/// One operand token and the words after it, answered with how many
/// words it took.  Four-component operands only, a mask for a
/// destination or declaration and a swizzle for a source, immediate
/// indices only (no relative indexing), and no extended token.
fn bc_operand(words: &[u32], destination: bool) -> Option<(BcOperand, usize)> {
    bc_operand_raw(words, destination, false)
}

/// One operand, with `raw_literal` for a compute program whose
/// immediate words are integer bit patterns, not floats: a
/// literal like 0xffffffff is a value there, never a NaN.
fn bc_operand_raw(
    words: &[u32],
    destination: bool,
    raw_literal: bool,
) -> Option<(BcOperand, usize)> {
    let token = *words.first()?;
    if token >> 31 != 0 {
        return None;
    }
    if token >> 12 & 0xff == BC_NULL {
        // The null destination: type only, no components or index.
        if token & !0xff000 != 0 { return None; }
        let mut o = NO_BC_OPERAND; o.kind = BC_NULL;
        return Some((o, 1));
    }
    if token >> 12 & 0xff == BC_SAMPLER {
        // A sampler is a zero-component operand: type, one index
        // dimension and its register, everything else zero.
        if token & 0xfff != 0 || token >> 20 & 3 != 1 || token >> 22 & 0x1ff != 0 {
            return None;
        }
        let mut o = NO_BC_OPERAND; o.kind = BC_SAMPLER; o.reg = *words.get(1)?;
        return Some((o, 2));
    }
    if token & 3 != 2 {
        return None; // not four components
    }
    let mode = token >> 2 & 3;
    let kind = token >> 12 & 0xff;
    let dimension = token >> 20 & 3;
    let representations = token >> 22 & 0x1ff;
    if representations != 0 {
        return None; // every index immediate32, the rest zero
    }
    let mut operand = NO_BC_OPERAND;
    operand.kind = kind;
    if destination {
        if mode != 0 || token >> 8 & 15 != 0 {
            return None;
        }
        operand.mask = token >> 4 & 15;
        if operand.mask == 0 {
            return None;
        }
    } else {
        if mode == 2 {
            // Select-1: one component in bits 4-5, the rest zero.
            if token >> 6 & 63 != 0 { return None; }
            operand.swizzle = [token >> 4 & 3; 4];
            operand.scalar = true;
        } else if mode == 1 {
            for i in 0..4 {
                operand.swizzle[i] = token >> (4 + i * 2) & 3;
            }
        } else { return None; }
    }
    match kind {
        BC_THREAD_ID | BC_GROUP_ID | BC_THREAD_ID_IN_GROUP | BC_THREAD_ID_FLAT
            if !destination =>
        {
            // The compute system values: four components, no
            // index dimension and no index word, exactly as the
            // token format carries them.
            if dimension != 0 {
                return None;
            }
            operand.reg = 0;
            Some((operand, 1))
        }
        BC_INPUT if dimension == 2 => {
            // A geometry input v[vertex][reg]: the vertex index
            // first, then the register, both immediate.  Which
            // vertex counts are real is proved against the
            // declared primitive where the operand is used.
            operand.vertex = *words.get(1)?;
            operand.reg = *words.get(2)?;
            Some((operand, 3))
        }
        BC_TEMP | BC_INPUT | BC_OUTPUT | BC_RESOURCE | BC_UAV | BC_TGSM => {
            if dimension != 1 {
                return None;
            }
            operand.reg = *words.get(1)?;
            Some((operand, 2))
        }
        BC_IMMEDIATE if !destination => {
            if dimension != 0 {
                return None;
            }
            for i in 0..4 {
                operand.immediate[i] = *words.get(1 + i)?;
                if !raw_literal {
                    dx_fixed(operand.immediate[i])?; // finite, in range
                }
            }
            Some((operand, 5))
        }
        BC_CONSTANT_BUFFER => {
            if dimension != 2 {
                return None;
            }
            operand.reg = *words.get(1)?;
            operand.element = *words.get(2)?;
            Some((operand, 3))
        }
        _ => None,
    }
}

/// Decode one whole DXBC container from the process into `program`,
/// or answer none and leave nothing half-decoded behind.  The
/// signature tuple answered is the one the layout and draw checks
/// already speak: position components, colour, no texture, and
/// mode 3 for a real DXBC program.
fn dxbc_decode(
    process: usize,
    at: u64,
    len: u64,
    stage: u32,
    program: &mut BcProgram,
) -> Option<(u32, u32, u32, u32)> {
    // The version token's program type: 0 pixel, 1 vertex,
    // 2 geometry, 5 compute.  Hull (3) and domain (4) are
    // refused whole here, by name in the README.
    let vertex = stage == 1;
    let geometry = stage == 2;
    let compute = stage == 5;
    if !matches!(stage, 0 | 1 | 2 | 5) {
        return None;
    }
    *program = NO_BC_PROGRAM;
    let len = usize::try_from(len).ok()?;
    if at == 0 || !(32..=DXBC_MAX_BYTES).contains(&len) {
        return None;
    }
    let bytes = unsafe { &mut *ptr::addr_of_mut!(DXBC_BYTES) };
    if !copy_from_user(process, at, &mut bytes[..len]) {
        return None;
    }
    let bytes = &bytes[..len];
    if &bytes[..4] != b"DXBC"
        || bc_word(bytes, 20)? != 1
        || bc_word(bytes, 24)? as usize != len
    {
        return None;
    }
    // Bytes 4-19 are the checksum field: present, never verified
    // (its algorithm is private), and named as such everywhere.
    let chunks = bc_word(bytes, 28)? as usize;
    if !(1..=16).contains(&chunks) || 32 + chunks * 4 > len {
        return None;
    }
    let (mut isgn, mut osgn, mut shdr) = (None, None, None);
    let mut spans = [(0usize, 0usize); 16];
    for i in 0..chunks {
        let offset = bc_word(bytes, 32 + i * 4)? as usize;
        if offset < 32 + chunks * 4 || offset % 4 != 0 {
            return None;
        }
        let size = bc_word(bytes, offset.checked_add(4)?)? as usize;
        let end = offset.checked_add(8)?.checked_add(size)?;
        if end > len || spans[..i].iter().any(|&(s, e)| offset < e && s < end) {
            return None;
        }
        spans[i] = (offset, end);
        let data = &bytes[offset + 8..end];
        let slot = match &bytes[offset..offset + 4] {
            b"ISGN" => &mut isgn,
            b"OSGN" => &mut osgn,
            // SHDR is the SM4 token stream, SHEX the SM5 one: a
            // compute program must carry SHEX, a vertex or pixel
            // program SHDR, and a geometry program either, as a
            // real compiler emits gs_4_0 and gs_5_0 alike.  No
            // stage borrows another's chunk past that.
            b"SHDR" if !compute => &mut shdr,
            b"SHEX" if compute || geometry || stage == 0 => &mut shdr,
            b"SHDR" | b"SHEX" => return None,
            _ => continue, // RDEF, STAT and the rest: skipped
        };
        if slot.is_some() {
            return None; // one of each, never two
        }
        *slot = Some(data);
    }
    // A compute program has no pipeline signature: its ISGN and
    // OSGN, when present, are empty, and either may be absent.
    // Every other stage must carry both, as before.
    let (inputs, input_count) = match isgn {
        Some(chunk) => bc_signature(chunk)?,
        None if compute => ([NO_BC_ELEMENT; 8], 0),
        None => return None,
    };
    let (outputs, output_count) = match osgn {
        Some(chunk) => bc_signature(chunk)?,
        None if compute => ([NO_BC_ELEMENT; 8], 0),
        None => return None,
    };
    if compute && (input_count != 0 || output_count != 0) {
        return None;
    }
    let code = shdr?;
    if code.len() % 4 != 0 || code.len() < 8 {
        return None;
    }
    program.vertex = vertex;
    program.compute = compute;
    program.geometry = geometry;
    // The signatures this rasterizer can feed, exactly.
    let mut seen = 0;
    for element in &inputs[..input_count] {
        seen += 1;
        if element.index != 0 {
            return None; // only SV_Target carries an index here
        }
        if vertex && bc_named(element, b"POSITION") && element.system == 0 {
            if program.in_pos != u32::MAX || !matches!(element.mask, 3 | 7) {
                return None;
            }
            program.in_pos = element.register;
            program.pos_components = if element.mask == 3 { 2 } else { 3 };
        } else if !vertex && bc_named(element, b"SV_POSITION") && element.system == 1 {
            if program.in_pos != u32::MAX || element.mask != 15 {
                return None;
            }
            program.in_pos = element.register;
        } else if bc_named(element, b"COLOR") && element.system == 0 {
            if program.in_color != u32::MAX || element.mask != 15 {
                return None;
            }
            program.in_color = element.register;
        } else if bc_named(element, b"TEXCOORD") && element.system == 0 {
            // Phase 40: one float2 TEXCOORD varying, index 0.
            if program.in_tex != u32::MAX || element.mask != 3 {
                return None;
            }
            program.in_tex = element.register;
        } else {
            return None;
        }
        program.in_masks[element.register as usize] = element.mask;
    }
    if seen != input_count
        || ((vertex || geometry) && program.in_pos == u32::MAX)
    {
        return None;
    }
    for element in &outputs[..output_count] {
        if element.index != 0 && !(!vertex && bc_named(element, b"SV_TARGET")) {
            return None;
        }
        if (vertex || geometry) && bc_named(element, b"SV_POSITION") && element.system == 1 {
            if program.out_pos != u32::MAX || element.mask != 15 {
                return None;
            }
            program.out_pos = element.register;
        } else if !vertex && !geometry && bc_named(element, b"SV_TARGET") && element.system == 64 {
            // SV_Target0..7, one register each: the MRT outputs.
            if element.mask != 15
                || program.out_targets[element.index as usize] != u32::MAX
            {
                return None;
            }
            program.out_targets[element.index as usize] = element.register;
            if element.index == 0 {
                program.out_pos = element.register;
            }
        } else if (vertex || geometry) && bc_named(element, b"COLOR") && element.system == 0 {
            if program.out_color != u32::MAX || element.mask != 15 {
                return None;
            }
            program.out_color = element.register;
        } else if (vertex || geometry) && bc_named(element, b"TEXCOORD") && element.system == 0 {
            if program.out_tex != u32::MAX || element.mask != 3 {
                return None;
            }
            program.out_tex = element.register;
        } else {
            return None;
        }
        program.out_masks[element.register as usize] = element.mask;
    }
    if ((vertex || geometry) && program.out_pos == u32::MAX)
        || (!vertex && !geometry && !compute
            && program.out_targets.iter().all(|&r| r == u32::MAX))
    {
        return None;
    }
    // The token stream.  Version first: this stage, Shader Model
    // 4.0, and a length that is the chunk whole.
    let words = unsafe { &mut *ptr::addr_of_mut!(DXBC_WORDS) };
    if code.len() / 4 > words.len() {
        return None;
    }
    for (i, word) in words[..code.len() / 4].iter_mut().enumerate() {
        *word = bc_word(code, i * 4)?;
    }
    let words = &words[..code.len() / 4];
    let version = words[0];
    let major_ok = match stage {
        5 => version >> 4 & 15 == 5,
        2 | 0 => matches!(version >> 4 & 15, 4 | 5),
        _ => version >> 4 & 15 == 4,
    };
    // A Shader Model 5.0 pixel program is the UAV-executing
    // shape; a 4.0 pixel program never declares one.
    program.pixel_sm5 = stage == 0 && version >> 4 & 15 == 5;
    if version >> 16 != stage
        || !major_ok
        || version & 15 != 0
        || version >> 8 & 0xff != 0
        || words[1] as usize != words.len()
    {
        return None;
    }
    let (mut declared_in, mut declared_out) = ([false; 8], [false; 8]);
    // The vertex count a geometry input declaration carried;
    // every one must agree, and with the primitive, proved at
    // the end of the decode.
    let mut gs_declared_vertices = 0u32;
    let (mut globals, mut temps_declared, mut body) = (false, false, false);
    let mut at = 2;
    while at < words.len() {
        let token = words[at];
        let opcode = token & 0x7ff;
        let controls = token >> 11 & 0x1fff;
        let length = (token >> 24 & 0x7f) as usize;
        if token >> 31 != 0 || length == 0 || at + length > words.len() {
            return None; // extended tokens and overruns, refused
        }
        let rest = &words[at + 1..at + length];
        at += length;
        let declaration = matches!(
            opcode,
            BC_DCL_CONSTANT_BUFFER
                | BC_DCL_INPUT
                | BC_DCL_INPUT_PS
                | BC_DCL_INPUT_PS_SIV
                | BC_DCL_OUTPUT
                | BC_DCL_OUTPUT_SIV
                | BC_DCL_TEMPS
                | BC_DCL_GLOBAL_FLAGS
                | BC_DCL_RESOURCE
                | BC_DCL_SAMPLER
                | BC_DCL_THREAD_GROUP
                | BC_DCL_UAV_TYPED
                | BC_DCL_UAV_RAW
                | BC_DCL_UAV_STRUCTURED
                | BC_DCL_RESOURCE_RAW
                | BC_DCL_RESOURCE_STRUCTURED
                | BC_DCL_TGSM_RAW
                | BC_DCL_TGSM_STRUCTURED
                | BC_DCL_GS_OUTPUT_TOPOLOGY
                | BC_DCL_GS_INPUT_PRIMITIVE
                | BC_DCL_MAX_OUTPUT_VERTEX_COUNT
                | BC_DCL_INPUT_SIV
        );
        if declaration {
            if body {
                return None; // declarations come first, as emitted
            }
            program.declarations += 1;
            match opcode {
                BC_DCL_GLOBAL_FLAGS => {
                    // Refactoring-allowed, and for compute the
                    // raw/structured-buffers flag; the
                    // double-precision and later flags are not here.
                    let allowed = if compute || geometry || program.pixel_sm5 { 1 | 8 } else { 1 };
                    if globals || length != 1 || controls & !allowed != 0 {
                        return None;
                    }
                    globals = true;
                }
                BC_DCL_THREAD_GROUP => {
                    // dcl_thread_group x, y, z: compute only, once,
                    // each dimension and the whole group inside
                    // Flow's named bound.
                    if !compute || program.thread_group != [0; 3]
                        || controls != 0 || rest.len() != 3
                        || rest.iter().any(|&d| !(1..=256).contains(&d))
                        || rest[0] * rest[1] * rest[2] > DX_CS_MAX_GROUP_THREADS
                    {
                        return None;
                    }
                    program.thread_group = [rest[0], rest[1], rest[2]];
                }
                BC_DCL_UAV_TYPED | BC_DCL_UAV_RAW | BC_DCL_UAV_STRUCTURED => {
                    // dcl_uav_typed_buffer / _texture2d / _raw /
                    // _structured u0..u3, compute only.  Typed
                    // carries its dimension in the controls and a
                    // return-type token; structured carries its
                    // stride; raw carries neither.  Globally
                    // coherent / rasterizer-ordered flags are
                    // refused whole.
                    let (o, used) = bc_operand(rest, true)?;
                    if !(compute || program.pixel_sm5) || o.kind != BC_UAV || o.reg >= 4
                        || program.uav_kind[o.reg as usize] != 0
                    {
                        return None;
                    }
                    let slot = o.reg as usize;
                    match opcode {
                        BC_DCL_UAV_TYPED => {
                            // Dimension 1 is a typed buffer, 3 a
                            // typed Texture2D; the return token
                            // names unorm/sint/uint/float in every
                            // nibble.  Texture1D/3D/array/MS and
                            // the globally-coherent and
                            // rasterizer-ordered flags (high
                            // control bits) are refused whole.
                            if rest.len() != used + 1
                                || !matches!(
                                    rest[used],
                                    0x1111 | 0x3333 | 0x4444 | 0x5555
                                )
                            {
                                return None;
                            }
                            program.uav_kind[slot] = match controls {
                                1 if rest[used] != 0x1111 => 1,
                                3 => 4,
                                _ => return None,
                            };
                            program.uav_return[slot] = rest[used] & 15;
                        }
                        BC_DCL_UAV_RAW => {
                            if controls != 0 || used != rest.len() || o.mask != 15 {
                                return None;
                            }
                            program.uav_kind[slot] = 3;
                        }
                        _ => {
                            if controls != 0 || rest.len() != used + 1
                                || !(4..=64).contains(&rest[used])
                                || rest[used] % 4 != 0 || o.mask != 15
                            {
                                return None;
                            }
                            program.uav_kind[slot] = 2;
                            program.uav_stride[slot] = rest[used];
                        }
                    }
                    program.uav_decl_mask[slot] = o.mask;
                }
                BC_DCL_TGSM_RAW | BC_DCL_TGSM_STRUCTURED => {
                    // dcl_tgsm_raw g0..g3, byteCount /
                    // dcl_tgsm_structured g0..g3, stride, count:
                    // compute only, one declaration per slot, the
                    // whole group-shared total at most 32KiB as
                    // Direct3D bounds it.
                    let (o, used) = bc_operand(rest, true)?;
                    if !compute || controls != 0 || o.kind != BC_TGSM
                        || o.reg >= 4 || o.mask != 15
                        || program.tgsm_bytes[o.reg as usize] != 0
                    {
                        return None;
                    }
                    let slot = o.reg as usize;
                    if opcode == BC_DCL_TGSM_RAW {
                        if rest.len() != used + 1
                            || !(4..=32768).contains(&rest[used])
                            || rest[used] % 4 != 0
                        {
                            return None;
                        }
                        program.tgsm_bytes[slot] = rest[used];
                    } else {
                        if rest.len() != used + 2
                            || !(4..=32768).contains(&rest[used])
                            || rest[used] % 4 != 0
                            || rest[used + 1] == 0
                            || rest[used].checked_mul(rest[used + 1])
                                .is_none_or(|b| b > 32768)
                        {
                            return None;
                        }
                        program.tgsm_stride[slot] = rest[used];
                        program.tgsm_bytes[slot] = rest[used] * rest[used + 1];
                    }
                    if program.tgsm_bytes.iter().sum::<u32>() > 32768 {
                        return None;
                    }
                }
                BC_DCL_RESOURCE_RAW | BC_DCL_RESOURCE_STRUCTURED => {
                    // dcl_resource_raw / _structured t0..t3,
                    // compute only, one declaration per slot.
                    let (o, used) = bc_operand(rest, true)?;
                    if !compute || controls != 0 || o.kind != BC_RESOURCE
                        || o.reg >= 4 || o.mask != 15
                        || program.resource_mask & 1 << o.reg != 0
                    {
                        return None;
                    }
                    let slot = o.reg as usize;
                    if opcode == BC_DCL_RESOURCE_RAW {
                        if used != rest.len() {
                            return None;
                        }
                        program.resource_kind[slot] = 3;
                    } else {
                        if rest.len() != used + 1
                            || !(4..=64).contains(&rest[used])
                            || rest[used] % 4 != 0
                        {
                            return None;
                        }
                        program.resource_kind[slot] = 2;
                        program.resource_stride[slot] = rest[used];
                    }
                    program.resource_mask |= 1 << o.reg;
                }
                BC_DCL_GS_INPUT_PRIMITIVE => {
                    // dcl_gs_input_primitive point/line/triangle:
                    // the primitive in the controls, geometry only,
                    // once.  Adjacency (6/7) and patches are
                    // refused whole, by name in the README.
                    if !geometry || program.gs_input_primitive != 0
                        || !rest.is_empty()
                        || !matches!(controls, 1 | 2 | 3)
                    {
                        return None;
                    }
                    program.gs_input_primitive = controls;
                }
                BC_DCL_GS_OUTPUT_TOPOLOGY => {
                    // dcl_gs_output_topology pointlist/linestrip/
                    // trianglestrip (1/3/5), geometry only, once.
                    if !geometry || program.gs_output_topology != 0
                        || !rest.is_empty()
                        || !matches!(controls, 1 | 3 | 5)
                    {
                        return None;
                    }
                    program.gs_output_topology = controls;
                }
                BC_DCL_MAX_OUTPUT_VERTEX_COUNT => {
                    // dcl_max_output_vertex_count N: one payload
                    // word, geometry only, once, inside the named
                    // bound.  Emitting past it at run time refuses
                    // the whole draw before a pixel changes.
                    if !geometry || program.gs_max_vertices != 0
                        || controls != 0 || rest.len() != 1
                        || !(1..=DXBC_GS_MAX_VERTICES).contains(&rest[0])
                    {
                        return None;
                    }
                    program.gs_max_vertices = rest[0];
                }
                BC_DCL_TEMPS => {
                    if temps_declared || controls != 0 || rest.len() != 1 {
                        return None;
                    }
                    if rest[0] == 0 || rest[0] > DXBC_MAX_TEMPS {
                        return None;
                    }
                    temps_declared = true;
                    program.temps = rest[0];
                }
                BC_DCL_CONSTANT_BUFFER => {
                    if !bc_declare_constant_buffer(program, controls, rest) {
                        return None;
                    }
                }
                BC_DCL_RESOURCE => {
                    // dcl_resource_texture2d (float,float,float,float)
                    // t0..t3, pixel stage only: dimension 3 in the
                    // controls, then the return-type token (float = 5
                    // in each nibble).  Other dimensions, a duplicate
                    // slot and t4 past are refused whole.
                    let (o, used) = bc_operand(rest, true)?;
                    if o.kind != BC_RESOURCE || o.reg >= 4 || o.mask != 15
                        || program.resource_mask & 1 << o.reg != 0
                        || rest.len() != used + 1
                    {
                        return None;
                    }
                    if compute {
                        // dcl_resource_buffer (dimension 1) or
                        // dcl_resource_texture2d (dimension 3)
                        // t0..t3, typed, with an unorm/sint/uint/
                        // float return type; a buffer never
                        // declares unorm here.  Other dimensions
                        // are refused whole.
                        if !matches!(
                            rest[used],
                            0x1111 | 0x3333 | 0x4444 | 0x5555
                        ) {
                            return None;
                        }
                        program.resource_kind[o.reg as usize] = match controls {
                            1 if rest[used] != 0x1111 => 1,
                            3 => 4,
                            _ => return None,
                        };
                        program.resource_return[o.reg as usize] =
                            rest[used] & 15;
                    } else if vertex || controls != 3 || rest[used] != 0x5555 {
                        return None;
                    }
                    program.resource_mask |= 1 << o.reg;
                }
                BC_DCL_SAMPLER => {
                    // dcl_sampler s0..s3, default mode (controls 0);
                    // comparison and mono samplers are not here, and
                    // a duplicate slot or s4 past is refused whole.
                    let (o, used) = bc_operand(rest, true)?;
                    if vertex || compute || controls != 0
                        || o.kind != BC_SAMPLER || o.reg >= 4
                        || program.sampler_mask & 1 << o.reg != 0
                        || used != rest.len() {
                        return None;
                    }
                    program.sampler_mask |= 1 << o.reg;
                }
                _ => {
                    let (operand, used) = bc_operand(rest, true)?;
                    let siv = matches!(
                        opcode,
                        BC_DCL_INPUT_PS_SIV | BC_DCL_OUTPUT_SIV | BC_DCL_INPUT_SIV
                    );
                    if rest.len() != used + usize::from(siv) {
                        return None;
                    }
                    if siv && rest[used] != 1 {
                        return None; // the position system value only
                    }
                    let input = matches!(
                        opcode,
                        BC_DCL_INPUT | BC_DCL_INPUT_PS | BC_DCL_INPUT_PS_SIV
                            | BC_DCL_INPUT_SIV
                    );
                    if operand.kind != if input { BC_INPUT } else { BC_OUTPUT }
                        || operand.reg >= 8
                    {
                        return None;
                    }
                    let reg = operand.reg as usize;
                    // Interpolation rides in the controls of a pixel
                    // input: linear (2) for COLOR, linear or linear
                    // no-perspective (4) for SV_Position, which is
                    // what the rasterizer hands over.  Constant,
                    // centroid and sample modes are refused.
                    // A geometry input declaration is two-
                    // dimensional, v[vertex-count][reg], the
                    // count matching the declared primitive when
                    // that declaration came first; the final
                    // check below proves it either way.  Every
                    // other stage's inputs are one-dimensional.
                    let gs_input_shape = geometry
                        && (1..=3).contains(&operand.vertex);
                    let ok = match opcode {
                        BC_DCL_INPUT => {
                            controls == 0
                                && program.in_masks[reg] == operand.mask
                                && ((vertex && operand.vertex == u32::MAX)
                                    || (gs_input_shape
                                        && operand.reg != program.in_pos))
                        }
                        BC_DCL_INPUT_SIV => {
                            geometry
                                && controls == 0
                                && gs_input_shape
                                && operand.reg == program.in_pos
                                && operand.mask == 15
                        }
                        BC_DCL_INPUT_PS => {
                            !vertex
                                && !geometry
                                && controls == 2
                                && ((operand.reg == program.in_color && operand.mask == 15)
                                    || (operand.reg == program.in_tex && operand.mask == 3))
                        }
                        BC_DCL_INPUT_PS_SIV => {
                            !vertex
                                && !geometry
                                && matches!(controls, 2 | 4)
                                && operand.reg == program.in_pos
                                && operand.mask == 15
                        }
                        BC_DCL_OUTPUT => {
                            controls == 0
                                && program.out_masks[reg] == operand.mask
                                && !((vertex || geometry)
                                    && operand.reg == program.out_pos)
                        }
                        _ => {
                            (vertex || geometry)
                                && controls == 0
                                && operand.reg == program.out_pos
                                && operand.mask == 15
                        }
                    };
                    let declared = if input { &mut declared_in } else { &mut declared_out };
                    if !ok || declared[reg] {
                        return None;
                    }
                    if geometry && input {
                        if gs_declared_vertices == 0 {
                            gs_declared_vertices = operand.vertex;
                        } else if gs_declared_vertices != operand.vertex {
                            return None;
                        }
                    }
                    declared[reg] = true;
                }
            }
            continue;
        }
        body = true;
        if program.count >= DXBC_MAX_INSTRUCTIONS {
            return None;
        }
        let decoded = if compute {
            bc_cs_instruction(program, opcode, controls, rest)
        } else {
            bc_instruction(program, opcode, controls, rest)
        };
        let Some(instruction) = decoded else {
            // A refused shader names its opcode and place, bounded.
            serial::write(b"dxbc: refused opcode=");
            serial::num(opcode as u64);
            serial::write(b" controls=");
            serial::num(controls as u64);
            serial::write(b" at instruction=");
            serial::num(program.count as u64);
            serial::write(b"\n");
            return None;
        };
        // An early ret inside a block is a real shape (a guard
        // clause); the program still must end in ret, proved
        // below, and execution returns at the first ret it meets.
        program.instructions[program.count] = instruction;
        program.count += 1;
    }
    // Every signature register declared, and the program ends in
    // the one ret the loop above proved is last.
    if (0..8).any(|r| {
        (program.in_masks[r] != 0) != declared_in[r]
            || (program.out_masks[r] != 0) != declared_out[r]
    }) || program.count == 0
        || program.instructions[program.count - 1].opcode != BC_RET
    {
        return None;
    }
    if compute && program.thread_group == [0; 3] {
        return None; // a compute program declares its group
    }
    if geometry
        && (program.gs_input_primitive == 0
            || program.gs_output_topology == 0
            || program.gs_max_vertices == 0
            || gs_declared_vertices != program.gs_input_primitive)
    {
        // A geometry program declares its whole shape: input
        // primitive (whose vertex count its input declarations
        // carried), output topology and vertex ceiling.
        return None;
    }
    for instruction in &program.instructions[..program.count] {
        if matches!(instruction.opcode, BC_SAMPLE | BC_SAMPLE_L) {
            program.used_resource_mask |= 1 << instruction.resource;
            program.used_sampler_mask |= 1 << instruction.sampler;
        }
        if compute || program.pixel_sm5 {
            // Every t/u slot an instruction really touches, so
            // Dispatch (or the draw, for a pixel program) proves
            // each one bound and shaped before a byte changes.
            match instruction.opcode {
                BC_LD_STRUCTURED | BC_LD_RAW | BC_BUFINFO | BC_LD => {
                    if instruction.dst2.kind == BC_UAV {
                        program.used_uav_mask |= 1 << instruction.uav;
                    } else if instruction.dst2.kind != BC_TGSM {
                        program.used_resource_mask |= 1 << instruction.resource;
                    }
                }
                BC_LD_UAV_TYPED | BC_STORE_UAV_TYPED | BC_STORE_RAW
                | BC_STORE_STRUCTURED | BC_ATOMIC_AND | BC_ATOMIC_OR
                | BC_ATOMIC_XOR | BC_ATOMIC_IADD | BC_ATOMIC_IMAX
                | BC_ATOMIC_IMIN | BC_ATOMIC_UMAX | BC_ATOMIC_UMIN
                | BC_IMM_ATOMIC_IADD | BC_IMM_ATOMIC_AND
                | BC_IMM_ATOMIC_OR | BC_IMM_ATOMIC_XOR
                | BC_IMM_ATOMIC_EXCH | BC_IMM_ATOMIC_IMAX
                | BC_IMM_ATOMIC_IMIN | BC_IMM_ATOMIC_UMAX
                | BC_IMM_ATOMIC_UMIN | BC_IMM_ATOMIC_ALLOC
                | BC_IMM_ATOMIC_CONSUME => {
                    if instruction.dst2.kind != BC_TGSM {
                        program.used_uav_mask |= 1 << instruction.uav;
                    }
                }
                _ => {}
            }
        }
    }
    // One shader never mixes alloc and consume on the same UAV:
    // Direct3D forbids it, so the program is refused whole.
    {
        let (mut alloc, mut consume) = (0u32, 0u32);
        for instruction in &program.instructions[..program.count] {
            match instruction.opcode {
                BC_IMM_ATOMIC_ALLOC => alloc |= 1 << instruction.uav,
                BC_IMM_ATOMIC_CONSUME => consume |= 1 << instruction.uav,
                _ => {}
            }
        }
        if alloc & consume != 0 {
            return None;
        }
    }
    if !bc_validate_control(program) { return None; }
    program.used = true;
    if compute {
        return Some((0, 0, 0, 5));
    }
    if geometry {
        return Some((
            3,
            u32::from(program.out_color != u32::MAX),
            if program.out_tex != u32::MAX { 2 } else { 0 },
            4,
        ));
    }
    Some((
        program.pos_components,
        u32::from(program.in_color != u32::MAX),
        // 2 marks a DXBC TEXCOORD varying: it needs the layout's
        // TEXCOORD, not a bound texture view or sampler (sample
        // itself is still refused), unlike a Flow descriptor's 1.
        if program.in_tex != u32::MAX { 2 } else { 0 },
        3,
    ))
}

/// dcl_constantbuffer cbN[size]: slots 0..3, each at most 64
/// float4 elements, immediate- or dynamic-indexed in the controls
/// (this subset's indices are immediate either way).  A duplicate
/// slot or cb4 and past are refused whole.
fn bc_declare_constant_buffer(program: &mut BcProgram, controls: u32, rest: &[u32]) -> bool {
    if controls & !1 != 0 {
        return false;
    }
    let Some((operand, used)) = bc_operand(rest, true) else { return false };
    if used != rest.len()
        || operand.kind != BC_CONSTANT_BUFFER
        || operand.reg >= 4
        || program.cb_sizes[operand.reg as usize] != 0
        || operand.mask != 15
        || !(1..=64).contains(&operand.element)
    {
        return false;
    }
    program.cb_sizes[operand.reg as usize] = operand.element;
    true
}

fn bc_source_ok(program: &BcProgram, src: &BcOperand) -> bool {
    match src.kind {
        BC_TEMP => src.reg < program.temps,
        BC_INPUT => src.reg < 8 && program.in_masks[src.reg as usize] != 0
            && src.swizzle.iter().all(|&c| program.in_masks[src.reg as usize] & 1 << c != 0)
            && if program.geometry {
                // v[vertex][reg], the vertex inside the primitive.
                src.vertex < program.gs_input_primitive.max(1)
                    && program.gs_input_primitive != 0
            } else {
                src.vertex == u32::MAX
            },
        BC_IMMEDIATE => true,
        BC_CONSTANT_BUFFER => src.reg < 4 && src.element < program.cb_sizes[src.reg as usize],
        BC_THREAD_ID | BC_GROUP_ID | BC_THREAD_ID_IN_GROUP | BC_THREAD_ID_FLAT => {
            program.compute
        }
        _ => false,
    }
}

/// Structured control, proved whole at decode: nesting at most 8,
/// every else/endif matched, ret outside all blocks, and each
/// branch's target resolved here so execution never searches.
fn bc_validate_control(program: &mut BcProgram) -> bool {
    // (opcode, index, else index or usize::MAX)
    let mut stack = [(0u32, 0usize, usize::MAX); 8];
    let mut depth = 0usize;
    for i in 0..program.count {
        match program.instructions[i].opcode {
            BC_IF | BC_LOOP | BC_SWITCH => {
                if depth == 8 { return false; }
                stack[depth] = (program.instructions[i].opcode, i, usize::MAX); depth += 1;
            }
            BC_ELSE => {
                if depth == 0 || stack[depth - 1].0 != BC_IF || stack[depth - 1].2 != usize::MAX { return false; }
                stack[depth - 1].2 = i;
                let at = stack[depth - 1].1;
                program.instructions[at].jump = i + 1;
            }
            BC_ENDIF => {
                if depth == 0 || stack[depth - 1].0 != BC_IF { return false; }
                depth -= 1;
                let (_, at, els) = stack[depth];
                if els == usize::MAX { program.instructions[at].jump = i + 1; }
                else { program.instructions[els].jump = i + 1; }
            }
            BC_ENDLOOP => {
                if depth == 0 || stack[depth - 1].0 != BC_LOOP { return false; }
                depth -= 1;
                let at = stack[depth].1;
                program.instructions[at].jump = i + 1;
                program.instructions[i].jump = at + 1;
                // Unresolved break/continue in this span are this
                // loop's: an inner loop resolved its own already.
                for j in at + 1..i {
                    let ins = &mut program.instructions[j];
                    if ins.jump == usize::MAX {
                        ins.jump = if matches!(ins.opcode, BC_BREAK | BC_BREAKC) { i + 1 } else { i };
                    }
                }
            }
            BC_CASE | BC_DEFAULT => {
                if depth == 0 || stack[depth - 1].0 != BC_SWITCH { return false; }
                let at = stack[depth - 1].1;
                if program.instructions[i].opcode == BC_DEFAULT {
                    if stack[depth - 1].2 != usize::MAX { return false; }
                    stack[depth - 1].2 = i;
                } else {
                    // No duplicate case at this switch's own level.
                    let (mut nested, mut dup) = (0i32, false);
                    for j in at + 1..i {
                        match program.instructions[j].opcode {
                            BC_SWITCH => nested += 1,
                            BC_ENDSWITCH => nested -= 1,
                            BC_CASE if nested == 0
                                && program.instructions[j].value == program.instructions[i].value => dup = true,
                            _ => {}
                        }
                    }
                    if dup { return false; }
                }
            }
            BC_ENDSWITCH => {
                if depth == 0 || stack[depth - 1].0 != BC_SWITCH { return false; }
                depth -= 1;
                let at = stack[depth].1;
                program.instructions[at].jump = i;
                // This switch's own breaks leave it; a continue
                // still belongs to an enclosing loop.
                for j in at + 1..i {
                    let ins = &mut program.instructions[j];
                    if ins.jump == usize::MAX && matches!(ins.opcode, BC_BREAK | BC_BREAKC) {
                        ins.jump = i + 1;
                    }
                }
            }
            BC_BREAK | BC_BREAKC | BC_CONTINUE | BC_CONTINUEC => {
                let want_loop = matches!(program.instructions[i].opcode, BC_CONTINUE | BC_CONTINUEC);
                if !stack[..depth].iter().any(|e| e.0 == BC_LOOP || (!want_loop && e.0 == BC_SWITCH)) { return false; }
                program.instructions[i].jump = usize::MAX;
            }
            // ret inside a block is a guard clause; execution
            // returns at the first ret it meets.
            _ => {}
        }
    }
    depth == 0
}
/// One body instruction of the named subset, validated against the
/// declarations: destinations are temps or declared outputs inside
/// their masks, sources are temps, declared inputs whose swizzled
/// components the signature really holds, literals, or (once they
/// land) constant buffer elements.
fn bc_instruction(
    program: &BcProgram,
    opcode: u32,
    controls: u32,
    rest: &[u32],
) -> Option<BcInstruction> {
    if matches!(opcode, BC_IF | BC_BREAKC | BC_CONTINUEC | BC_DISCARD | BC_RETC) {
        // The test boolean is control bit 0 (0 = _z, 1 = _nz);
        // one select-1 scalar source, no destination.
        if controls & !1 != 0
            || (opcode == BC_DISCARD && (program.vertex || program.geometry))
        { return None; }
        let (src, used) = bc_operand(rest, false)?;
        if used != rest.len() || !src.scalar || !bc_source_ok(program, &src) { return None; }
        let mut ins = BcInstruction { opcode, sources: 1, nonzero: controls != 0, ..NO_BC_INSTRUCTION };
        ins.src[0] = src;
        return Some(ins);
    }
    if opcode == BC_SWITCH {
        // switch src.x: one select-1 scalar, no controls.  In this
        // fixed-point domain the selector truncates to an integer,
        // the named stand-in for an integer register.
        if controls != 0 { return None; }
        let (src, used) = bc_operand(rest, false)?;
        if used != rest.len() || !src.scalar || !bc_source_ok(program, &src) { return None; }
        let mut ins = BcInstruction { opcode, sources: 1, ..NO_BC_INSTRUCTION };
        ins.src[0] = src;
        return Some(ins);
    }
    if opcode == BC_CASE {
        // case N: one one-component immediate32 integer.
        if controls != 0 || rest.len() != 2 || rest[0] != 1 | BC_IMMEDIATE << 12 { return None; }
        return Some(BcInstruction { opcode, value: rest[1] as i32 as i64, ..NO_BC_INSTRUCTION });
    }
    if opcode == BC_SINCOS {
        // sincos sin_dst, cos_dst, src: either destination may be
        // null, never both; saturate is the only control.
        if controls & !4 != 0 { return None; }
        let mut used = 0;
        let mut dsts = [NO_BC_OPERAND; 2];
        for d in &mut dsts {
            let (o, took) = bc_operand(rest.get(used..)?, true)?; used += took;
            match o.kind {
                BC_NULL => {}
                BC_TEMP if o.reg < program.temps => {}
                BC_OUTPUT if o.reg < 8 && program.out_masks[o.reg as usize] != 0
                    && o.mask & !program.out_masks[o.reg as usize] == 0 => {}
                _ => return None,
            }
            *d = o;
        }
        if dsts.iter().all(|d| d.kind == BC_NULL) { return None; }
        let (src, took) = bc_operand(rest.get(used..)?, false)?; used += took;
        if used != rest.len() || src.scalar || !bc_source_ok(program, &src) { return None; }
        let mut ins = BcInstruction { opcode, saturate: controls & 4 != 0,
            dst: dsts[0], dst2: dsts[1], sources: 1, ..NO_BC_INSTRUCTION };
        ins.src[0] = src;
        return Some(ins);
    }
    if matches!(opcode, BC_SAMPLE | BC_SAMPLE_L) {
        // sample dst, coord, tN.xyzw, sN: no texel offset and no
        // saturate (controls 0), pixel stage.  The coordinate is
        // any ordinary source; the t and s slots are proved
        // declared here and carried on the instruction, so the
        // rasterizer samples the slot the program named.
        // Pixel and geometry stages sample; a geometry sample
        // without an explicit LOD reads the base level, the
        // named bound (derivatives do not exist there).
        if controls != 0 || program.vertex {
            return None;
        }
        let (dst, mut used) = bc_operand(rest, true)?;
        match dst.kind {
            BC_TEMP if dst.reg < program.temps => {}
            BC_OUTPUT if dst.reg < 8 && program.out_masks[dst.reg as usize] != 0
                && dst.mask & !program.out_masks[dst.reg as usize] == 0 => {}
            _ => return None,
        }
        let (coord, took) = bc_operand(rest.get(used..)?, false)?; used += took;
        if coord.scalar || !bc_source_ok(program, &coord) { return None; }
        let (res, took) = bc_operand(rest.get(used..)?, false)?; used += took;
        let (smp, took) = bc_operand(rest.get(used..)?, false)?; used += took;
        if res.kind != BC_RESOURCE || res.reg >= 4
            || program.resource_mask & 1 << res.reg == 0
            || res.swizzle != [0, 1, 2, 3] || smp.kind != BC_SAMPLER || smp.reg >= 4
            || program.sampler_mask & 1 << smp.reg == 0 {
            return None;
        }
        let mut ins = BcInstruction { opcode, dst, sources: 1,
            resource: res.reg, sampler: smp.reg, ..NO_BC_INSTRUCTION };
        ins.src[0] = coord;
        if opcode == BC_SAMPLE_L {
            // sample_l adds one select-1 LOD source.
            let (lod, took) = bc_operand(rest.get(used..)?, false)?; used += took;
            if !lod.scalar || !bc_source_ok(program, &lod) { return None; }
            ins.src[1] = lod; ins.sources = 2;
        }
        if used != rest.len() { return None; }
        return Some(ins);
    }
    // A Shader Model 5.0 pixel program executes UAV loads,
    // stores, atomics and append/consume against the
    // output-merger UAV slots, decoded by the same validator
    // the compute stage uses; every other stage refuses them.
    if program.pixel_sm5
        && matches!(
            opcode,
            BC_LD_STRUCTURED | BC_LD_RAW | BC_LD_UAV_TYPED | BC_STORE_STRUCTURED
                | BC_STORE_RAW | BC_STORE_UAV_TYPED | BC_BUFINFO
                | BC_ATOMIC_AND | BC_ATOMIC_OR | BC_ATOMIC_XOR | BC_ATOMIC_IADD
                | BC_ATOMIC_IMAX | BC_ATOMIC_IMIN | BC_ATOMIC_UMAX | BC_ATOMIC_UMIN
                | BC_IMM_ATOMIC_IADD | BC_IMM_ATOMIC_AND | BC_IMM_ATOMIC_OR
                | BC_IMM_ATOMIC_XOR | BC_IMM_ATOMIC_EXCH | BC_IMM_ATOMIC_IMAX
                | BC_IMM_ATOMIC_IMIN | BC_IMM_ATOMIC_UMAX | BC_IMM_ATOMIC_UMIN
                | BC_IMM_ATOMIC_ALLOC | BC_IMM_ATOMIC_CONSUME
        )
    {
        return bc_cs_instruction(program, opcode, controls, rest);
    }
    let sources = match opcode {
        BC_NOP | BC_RET | BC_ELSE | BC_ENDIF | BC_LOOP | BC_ENDLOOP | BC_BREAK | BC_CONTINUE | BC_DEFAULT | BC_ENDSWITCH => {
            if controls != 0 || !rest.is_empty() {
                return None;
            }
            return Some(BcInstruction { opcode, ..NO_BC_INSTRUCTION });
        }
        BC_EMIT | BC_CUT | BC_EMIT_THEN_CUT => {
            // emit/cut/emit_then_cut: geometry only, no operands,
            // the one stream this subset means.  emit_stream and
            // its siblings stay refused whole.
            if !program.geometry || controls != 0 || !rest.is_empty() {
                return None;
            }
            return Some(BcInstruction { opcode, ..NO_BC_INSTRUCTION });
        }
        BC_MOV | BC_FRC | BC_ROUND_NE | BC_ROUND_NI | BC_ROUND_PI | BC_ROUND_Z
        | BC_RSQ | BC_SQRT | BC_EXP | BC_LOG => 1,
        BC_ADD | BC_MUL | BC_MIN | BC_MAX | BC_DP2 | BC_DP3 | BC_DP4 | BC_DIV | BC_EQ | BC_GE | BC_LT | BC_NE => 2,
        BC_MAD | BC_MOVC => 3,
        _ => return None,
    };
    // Saturate is control bit 2 (token bit 13); precise and every
    // other control stay refused.
    if controls & !4 != 0
        || (controls & 4 != 0 && matches!(opcode, BC_EQ | BC_GE | BC_LT | BC_NE | BC_MOVC))
    {
        return None; // comparisons and movc take no saturate
    }
    let mut instruction = BcInstruction {
        opcode,
        saturate: controls & 4 != 0,
        sources,
        ..NO_BC_INSTRUCTION
    };
    let (dst, mut used) = bc_operand(rest, true)?;
    instruction.dst = dst;
    match dst.kind {
        BC_TEMP if dst.reg < program.temps => {}
        BC_OUTPUT
            if dst.reg < 8
                && program.out_masks[dst.reg as usize] != 0
                && dst.mask & !program.out_masks[dst.reg as usize] == 0 => {}
        _ => return None,
    }
    for i in 0..sources {
        let (src, took) = bc_operand(rest.get(used..)?, false)?;
        used += took;
        match src.kind {
            BC_TEMP if src.reg < program.temps => {}
            BC_INPUT if bc_source_ok(program, &src) => {}
            BC_IMMEDIATE => {}
            BC_CONSTANT_BUFFER if src.reg < 4 && src.element < program.cb_sizes[src.reg as usize] => {}
            _ => return None,
        }
        instruction.src[i] = src;
    }
    if used != rest.len() {
        return None;
    }
    Some(instruction)
}


/// One compute body instruction of the named integer subset,
/// validated against the declarations whole: destinations are
/// temps, sources are temps, integer literals, constant-buffer
/// elements or the thread system values, and every t/u slot an
/// instruction names was declared with the shape it uses.
/// Float arithmetic, group-shared memory, append/consume and
/// every other SM5 opcode are refused, never half-decoded.
fn bc_cs_instruction(
    program: &BcProgram,
    opcode: u32,
    controls: u32,
    rest: &[u32],
) -> Option<BcInstruction> {
    let src_at = |rest: &[u32]| -> Option<(BcOperand, usize)> {
        let (src, used) = bc_operand_raw(rest, false, true)?;
        bc_source_ok(program, &src).then_some((src, used))
    };
    let dst_temp = |rest: &[u32]| -> Option<(BcOperand, usize)> {
        let (dst, used) = bc_operand_raw(rest, true, true)?;
        (dst.kind == BC_TEMP && dst.reg < program.temps).then_some((dst, used))
    };
    // A structured byte offset: a one-component immediate32, or
    // a select-1 four-component literal naming its x.  Both are
    // the shapes a compiler writes for l(offset).
    let offset_at = |rest: &[u32]| -> Option<(u32, usize)> {
        if rest.first() == Some(&(1 | BC_IMMEDIATE << 12)) {
            return Some((*rest.get(1)?, 2));
        }
        let (src, used) = bc_operand_raw(rest, false, true)?;
        (src.kind == BC_IMMEDIATE && src.scalar).then_some((src.immediate[0], used))
    };
    if matches!(
        opcode,
        BC_NOP | BC_RET | BC_ELSE | BC_ENDIF | BC_LOOP | BC_ENDLOOP | BC_BREAK
            | BC_CONTINUE | BC_DEFAULT | BC_ENDSWITCH
    ) {
        if controls != 0 || !rest.is_empty() {
            return None;
        }
        return Some(BcInstruction { opcode, ..NO_BC_INSTRUCTION });
    }
    if opcode == BC_SYNC {
        // sync _t/_g/_ugroup/_uglobal: execution here is
        // sequential, so a barrier is already true; the flags
        // are still proved to be a real combination.
        if controls == 0 || controls & !15 != 0 || !rest.is_empty() {
            return None;
        }
        return Some(BcInstruction { opcode, ..NO_BC_INSTRUCTION });
    }
    if matches!(opcode, BC_IF | BC_BREAKC | BC_CONTINUEC | BC_RETC) {
        if controls & !1 != 0 {
            return None;
        }
        let (src, used) = src_at(rest)?;
        if used != rest.len() || !src.scalar {
            return None;
        }
        let mut ins = BcInstruction {
            opcode,
            sources: 1,
            nonzero: controls != 0,
            ..NO_BC_INSTRUCTION
        };
        ins.src[0] = src;
        return Some(ins);
    }
    if opcode == BC_SWITCH {
        if controls != 0 {
            return None;
        }
        let (src, used) = src_at(rest)?;
        if used != rest.len() || !src.scalar {
            return None;
        }
        let mut ins = BcInstruction { opcode, sources: 1, ..NO_BC_INSTRUCTION };
        ins.src[0] = src;
        return Some(ins);
    }
    if opcode == BC_CASE {
        if controls != 0 || rest.len() != 2 || rest[0] != 1 | BC_IMMEDIATE << 12 {
            return None;
        }
        return Some(BcInstruction {
            opcode,
            value: rest[1] as i32 as i64,
            ..NO_BC_INSTRUCTION
        });
    }
    // Loads: ld_structured / ld_raw / ld (typed t) / ld_uav_typed.
    if matches!(opcode, BC_LD_STRUCTURED | BC_LD_RAW | BC_LD | BC_LD_UAV_TYPED) {
        if controls != 0 {
            return None;
        }
        let (dst, mut used) = dst_temp(rest)?;
        if !matches!(dst.mask, 1 | 3 | 7 | 15) {
            return None;
        }
        let (address, took) = src_at(rest.get(used..)?)?;
        used += took;
        // A buffer load addresses by one scalar index; a typed
        // Texture2D load by a texel coordinate in xy, proved
        // against the declared kind below.
        let mut ins = BcInstruction {
            opcode,
            dst,
            sources: 1,
            ..NO_BC_INSTRUCTION
        };
        ins.src[0] = address;
        if opcode == BC_LD_STRUCTURED {
            if !address.scalar {
                return None;
            }
            let (offset, took) = offset_at(rest.get(used..)?)?;
            used += took;
            let (res, took) = bc_operand_raw(rest.get(used..)?, false, true)?;
            used += took;
            if offset % 4 != 0 || res.swizzle != [0, 1, 2, 3] {
                return None;
            }
            let components = dst.mask.count_ones();
            match res.kind {
                BC_RESOURCE
                    if res.reg < 4
                        && program.resource_kind[res.reg as usize] == 2
                        && offset + components * 4
                            <= program.resource_stride[res.reg as usize] =>
                {
                    ins.resource = res.reg;
                }
                BC_UAV
                    if res.reg < 4
                        && program.uav_kind[res.reg as usize] == 2
                        && offset + components * 4
                            <= program.uav_stride[res.reg as usize] =>
                {
                    ins.uav = res.reg;
                }
                BC_TGSM
                    if program.compute
                        && res.reg < 4
                        && program.tgsm_stride[res.reg as usize] != 0
                        && offset + components * 4
                            <= program.tgsm_stride[res.reg as usize] =>
                {
                    ins.uav = res.reg;
                }
                _ => return None,
            }
            ins.dst2.kind = res.kind;
            ins.aux = offset;
        } else {
            let (res, took) = bc_operand_raw(rest.get(used..)?, false, true)?;
            used += took;
            if res.swizzle != [0, 1, 2, 3] {
                return None;
            }
            match (opcode, res.kind) {
                (BC_LD_RAW, BC_RESOURCE)
                    if res.reg < 4 && address.scalar
                        && program.resource_kind[res.reg as usize] == 3 =>
                {
                    ins.resource = res.reg;
                }
                (BC_LD_RAW, BC_UAV)
                    if res.reg < 4 && address.scalar
                        && program.uav_kind[res.reg as usize] == 3 =>
                {
                    ins.uav = res.reg;
                }
                (BC_LD_RAW, BC_TGSM)
                    if program.compute && res.reg < 4 && address.scalar
                        && program.tgsm_bytes[res.reg as usize] != 0
                        && program.tgsm_stride[res.reg as usize] == 0 =>
                {
                    ins.uav = res.reg;
                }
                (BC_LD_RAW, _) => return None,
                (BC_LD, BC_RESOURCE)
                    if res.reg < 4
                        && matches!(program.resource_kind[res.reg as usize], 1 | 4)
                        && address.scalar
                            == (program.resource_kind[res.reg as usize] == 1) =>
                {
                    ins.resource = res.reg;
                }
                (BC_LD_UAV_TYPED, BC_UAV)
                    if res.reg < 4
                        && matches!(program.uav_kind[res.reg as usize], 1 | 4)
                        && address.scalar
                            == (program.uav_kind[res.reg as usize] == 1)
                        && dst.mask & !program.uav_decl_mask[res.reg as usize] == 0 =>
                {
                    ins.uav = res.reg;
                }
                _ => return None,
            }
            ins.dst2.kind = res.kind;
        }
        if used != rest.len() {
            return None;
        }
        return Some(ins);
    }
    // Stores: store_structured / store_raw / store_uav_typed.
    // A structured or raw store writes four words at its
    // address; a typed store writes its mask's components.
    if matches!(opcode, BC_STORE_STRUCTURED | BC_STORE_RAW | BC_STORE_UAV_TYPED) {
        if controls != 0 {
            return None;
        }
        let (dst, mut used) = bc_operand_raw(rest, true, true)?;
        if !matches!(dst.kind, BC_UAV | BC_TGSM) || dst.reg >= 4 {
            return None;
        }
        let slot = dst.reg as usize;
        let tgsm = dst.kind == BC_TGSM;
        if tgsm && (!program.compute || program.tgsm_bytes[slot] == 0) {
            return None;
        }
        let (address, took) = src_at(rest.get(used..)?)?;
        used += took;
        // Scalar index for a buffer, texel coordinate for a
        // typed Texture2D, proved against the declaration below.
        if address.scalar != (tgsm || program.uav_kind[slot] != 4) {
            return None;
        }
        let mut ins = BcInstruction {
            opcode,
            dst,
            sources: 2,
            uav: dst.reg,
            ..NO_BC_INSTRUCTION
        };
        ins.dst2.kind = dst.kind;
        ins.src[0] = address;
        if opcode == BC_STORE_STRUCTURED {
            let (offset, took) = offset_at(rest.get(used..)?)?;
            used += took;
            let stride = if tgsm {
                program.tgsm_stride[slot]
            } else if program.uav_kind[slot] == 2 {
                program.uav_stride[slot]
            } else {
                0
            };
            if stride == 0
                || dst.mask != 15
                || offset % 4 != 0
                || offset + 16 > stride
            {
                return None;
            }
            ins.aux = offset;
        } else if opcode == BC_STORE_RAW {
            let raw = if tgsm {
                program.tgsm_stride[slot] == 0
            } else {
                program.uav_kind[slot] == 3
            };
            if !raw || dst.mask != 15 {
                return None;
            }
        } else if tgsm
            || !matches!(program.uav_kind[slot], 1 | 4)
            || !matches!(dst.mask, 1 | 3 | 7 | 15)
            || dst.mask & !program.uav_decl_mask[slot] != 0
        {
            return None;
        }
        let (value, took) = src_at(rest.get(used..)?)?;
        used += took;
        if value.scalar || used != rest.len() {
            return None;
        }
        ins.src[1] = value;
        return Some(ins);
    }
    // Atomics on a structured or raw UAV at a byte-offset
    // address, with or without the old value returned.
    let imm_atomic = matches!(
        opcode,
        BC_IMM_ATOMIC_IADD | BC_IMM_ATOMIC_AND | BC_IMM_ATOMIC_OR
            | BC_IMM_ATOMIC_XOR | BC_IMM_ATOMIC_EXCH | BC_IMM_ATOMIC_IMAX
            | BC_IMM_ATOMIC_IMIN | BC_IMM_ATOMIC_UMAX | BC_IMM_ATOMIC_UMIN
    );
    let plain_atomic = matches!(
        opcode,
        BC_ATOMIC_AND | BC_ATOMIC_OR | BC_ATOMIC_XOR | BC_ATOMIC_IADD
            | BC_ATOMIC_IMAX | BC_ATOMIC_IMIN | BC_ATOMIC_UMAX | BC_ATOMIC_UMIN
    );
    if imm_atomic || plain_atomic {
        if controls != 0 {
            return None;
        }
        let mut used = 0;
        let mut ins = BcInstruction { opcode, sources: 2, ..NO_BC_INSTRUCTION };
        if imm_atomic {
            let (dst, took) = dst_temp(rest)?;
            if dst.mask != 1 {
                return None;
            }
            ins.dst = dst;
            used += took;
        }
        let (dst, took) = bc_operand_raw(rest.get(used..)?, true, true)?;
        used += took;
        let shape_ok = dst.reg < 4
            && match dst.kind {
                BC_UAV => matches!(program.uav_kind[dst.reg as usize], 2 | 3),
                BC_TGSM => {
                    program.compute && program.tgsm_bytes[dst.reg as usize] != 0
                }
                _ => false,
            };
        if !shape_ok || dst.mask != 15 {
            return None;
        }
        ins.uav = dst.reg;
        ins.dst2.kind = dst.kind;
        if !imm_atomic {
            ins.dst = dst; // the UAV, never a temp destination
        }
        let (address, took) = src_at(rest.get(used..)?)?;
        used += took;
        let (value, took) = src_at(rest.get(used..)?)?;
        used += took;
        if !address.scalar || !value.scalar || used != rest.len() {
            return None;
        }
        ins.src[0] = address;
        ins.src[1] = value;
        return Some(ins);
    }
    if opcode == BC_BUFINFO {
        if controls != 0 {
            return None;
        }
        let (dst, mut used) = dst_temp(rest)?;
        let (res, took) = bc_operand_raw(rest.get(used..)?, false, true)?;
        used += took;
        if used != rest.len() || res.swizzle != [0, 1, 2, 3] {
            return None;
        }
        let mut ins = BcInstruction { opcode, dst, ..NO_BC_INSTRUCTION };
        match res.kind {
            BC_RESOURCE if res.reg < 4 && program.resource_kind[res.reg as usize] != 0 => {
                ins.resource = res.reg;
            }
            BC_UAV if res.reg < 4 && program.uav_kind[res.reg as usize] != 0 => {
                ins.uav = res.reg;
            }
            _ => return None,
        }
        ins.dst2.kind = res.kind;
        return Some(ins);
    }
    if matches!(opcode, BC_IMM_ATOMIC_ALLOC | BC_IMM_ATOMIC_CONSUME) {
        // imm_atomic_alloc/consume dst.x, uN: the hidden counter
        // of a structured append/consume UAV, incremented (old
        // value returned) or decremented (new value returned).
        // Mixing both on one slot in one shader is refused at
        // the end of the decode, as Direct3D forbids it.
        if controls != 0 {
            return None;
        }
        let (dst, mut used) = dst_temp(rest)?;
        if dst.mask != 1 {
            return None;
        }
        let (res, took) = bc_operand_raw(rest.get(used..)?, true, true)?;
        used += took;
        if used != rest.len()
            || res.kind != BC_UAV
            || res.reg >= 4
            || res.mask != 15
            || program.uav_kind[res.reg as usize] != 2
        {
            return None;
        }
        let mut ins = BcInstruction {
            opcode,
            dst,
            uav: res.reg,
            ..NO_BC_INSTRUCTION
        };
        ins.dst2.kind = BC_UAV;
        return Some(ins);
    }
    // Float arithmetic over the same u32 registers, values as
    // float bit patterns: add/mul/mad/div/dp2/dp3/dp4, min/max,
    // comparisons, frc/round/rsq/sqrt/exp/log and the four
    // conversions.  Execution is the kernel's 16.16 fixed point
    // (saturating at its range, the named bound, not IEEE
    // float); min/max and the comparisons order the bit
    // patterns exactly, and itof/utof/ftoi/ftou convert exactly
    // with saturation.  Double precision and sincos in compute
    // stay refused whole.
    let float_sources = match opcode {
        BC_FRC | BC_ROUND_NE | BC_ROUND_NI | BC_ROUND_PI | BC_ROUND_Z
        | BC_RSQ | BC_SQRT | BC_EXP | BC_LOG | BC_FTOI | BC_FTOU | BC_ITOF
        | BC_UTOF => Some(1),
        BC_ADD | BC_MUL | BC_MIN | BC_MAX | BC_DP2 | BC_DP3 | BC_DP4
        | BC_DIV | BC_EQ | BC_GE | BC_LT | BC_NE => Some(2),
        BC_MAD => Some(3),
        _ => None,
    };
    if let Some(sources) = float_sources {
        if controls & !4 != 0
            || (controls & 4 != 0
                && matches!(opcode, BC_EQ | BC_GE | BC_LT | BC_NE | BC_FTOI | BC_FTOU))
        {
            return None;
        }
        let (dst, mut used) = dst_temp(rest)?;
        let mut ins = BcInstruction {
            opcode,
            saturate: controls & 4 != 0,
            dst,
            sources,
            ..NO_BC_INSTRUCTION
        };
        for i in 0..sources {
            let (src, took) = src_at(rest.get(used..)?)?;
            used += took;
            ins.src[i] = src;
        }
        if used != rest.len() {
            return None;
        }
        return Some(ins);
    }
    // Integer arithmetic over u32 registers, wrapping as the
    // token format's integer ops do.
    let sources = match opcode {
        BC_MOV | BC_INEG | BC_NOT => 1,
        BC_AND | BC_OR | BC_XOR | BC_IADD | BC_IMUL | BC_IMAX | BC_IMIN
        | BC_IEQ | BC_INE | BC_IGE | BC_ILT | BC_ULT | BC_UGE | BC_UMUL
        | BC_UMAX | BC_UMIN | BC_ISHL | BC_ISHR | BC_USHR | BC_UDIV => 2,
        BC_IMAD | BC_UMAD | BC_MOVC => 3,
        _ => return None,
    };
    if controls != 0 {
        return None; // no saturate in the integer domain
    }
    let (dst, mut used) = dst_temp(rest)?;
    let mut ins = BcInstruction { opcode, dst, sources, ..NO_BC_INSTRUCTION };
    for i in 0..sources {
        let (src, took) = src_at(rest.get(used..)?)?;
        used += took;
        if src.scalar && opcode != BC_MOV {
            // A scalar source splats, as select-1 means; mov of a
            // scalar is the one shape kept exact below.
        }
        ins.src[i] = src;
    }
    if used != rest.len() {
        return None;
    }
    Some(ins)
}

/// One compute thread's resumable state, so a thread group can
/// run cooperatively: every thread runs to its next sync
/// barrier (or its end), the barrier releases, and only then
/// does any thread pass it.  That is what makes group-shared
/// memory mean what it says -- a thread reading what another
/// thread wrote before the barrier sees it, whichever order
/// the threads run in.  A thread that ends while others wait
/// at a barrier releases it too (divergent barriers are
/// undefined in Direct3D; hanging is not an option here).
#[derive(Clone, Copy)]
struct BcCsThread {
    temps: [[u32; 4]; 32],
    pc: usize,
    steps: u32,
    done: bool,
}
const NO_BC_CS_THREAD: BcCsThread =
    BcCsThread { temps: [[0; 4]; 32], pc: 0, steps: 0, done: false };

/// Float bit patterns ordered exactly, without an FPU: -1, 0
/// or 1, or none when either side is a NaN.  Signed zeros are
/// equal, as float comparison means.
fn bc_float_cmp(x: u32, y: u32) -> Option<i32> {
    let nan = |v: u32| v >> 23 & 0xff == 0xff && v & 0x7f_ffff != 0;
    if nan(x) || nan(y) {
        return None;
    }
    let key = |v: u32| -> i64 {
        if v & 0x7fff_ffff == 0 {
            0
        } else if v >> 31 != 0 {
            -((v & 0x7fff_ffff) as i64)
        } else {
            (v & 0x7fff_ffff) as i64
        }
    };
    Some(key(x).cmp(&key(y)) as i32)
}

/// An exact integer-to-float-bits conversion, round to
/// nearest even, for itof/utof.
fn bc_int_float_bits(value: i64) -> u32 {
    if value == 0 {
        return 0;
    }
    let sign = if value < 0 { 0x8000_0000u32 } else { 0 };
    let magnitude = value.unsigned_abs();
    let top = 63 - magnitude.leading_zeros() as i64;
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
    let mut exponent = top;
    if mantissa >= 1 << 24 {
        mantissa >>= 1;
        exponent += 1;
    }
    sign | ((exponent + 127) as u32) << 23 | (mantissa as u32 & 0x7f_ffff)
}

/// ftoi/ftou: truncate toward zero, saturate at the integer
/// range, a NaN becomes 0.
fn bc_float_to_int(bits: u32, unsigned: bool) -> u32 {
    let exponent = (bits >> 23 & 0xff) as i64 - 127;
    if exponent == 128 {
        // Infinity saturates, NaN is 0.
        if bits & 0x7f_ffff != 0 {
            return 0;
        }
        return if bits >> 31 != 0 {
            if unsigned { 0 } else { i32::MIN as u32 }
        } else if unsigned {
            u32::MAX
        } else {
            i32::MAX as u32
        };
    }
    if exponent < 0 {
        return 0;
    }
    let mantissa = (0x80_0000 | (bits & 0x7f_ffff)) as u64;
    let magnitude = if exponent >= 23 {
        mantissa << (exponent - 23).min(40)
    } else {
        mantissa >> (23 - exponent)
    };
    if bits >> 31 != 0 {
        if unsigned || magnitude >= 0x8000_0000 {
            if unsigned { 0 } else { i32::MIN as u32 }
        } else {
            (magnitude as i64 * -1) as i32 as u32
        }
    } else if unsigned {
        magnitude.min(u32::MAX as u64) as u32
    } else {
        magnitude.min(i32::MAX as u64) as u32
    }
}

/// One float operation over bit patterns, in the kernel's
/// 16.16 fixed point: results saturate at the fixed range
/// (the named bound, not IEEE float), a NaN input reads as 0
/// in arithmetic and false in comparisons (ne true), min/max
/// pick the exact operand, and the conversions are exact.
fn bc_float_op(opcode: u32, x: u32, y: u32, z: u32, saturate: bool) -> u32 {
    let fixed = |bits: u32| -> i64 {
        match dx_fixed(bits) {
            Some(v) => v,
            None => {
                if bits & 0x7f_ffff != 0 && bits >> 23 & 0xff == 0xff {
                    0 // NaN
                } else if bits >> 31 != 0 {
                    -(32768 << 16)
                } else {
                    32768 << 16
                }
            }
        }
    };
    let clamp = |v: i128| v.clamp(-(32768i128 << 16), 32768i128 << 16) as i64;
    let out = |v: i64| -> u32 {
        dx_float_bits(if saturate { v.clamp(0, 65536) } else { v })
    };
    let (a, b, c) = (fixed(x), fixed(y), fixed(z));
    match opcode {
        BC_ADD => out(clamp(a as i128 + b as i128)),
        BC_MUL => out(clamp(a as i128 * b as i128 / 65536)),
        BC_MAD => out(clamp(a as i128 * b as i128 / 65536 + c as i128)),
        BC_DIV => out(if b == 0 {
            if a == 0 { 0 } else { clamp((a as i128).signum() << 40) }
        } else {
            clamp(a as i128 * 65536 / b as i128)
        }),
        BC_MIN => match bc_float_cmp(x, y) {
            Some(ord) if ord > 0 => y,
            _ => x,
        },
        BC_MAX => match bc_float_cmp(x, y) {
            Some(ord) if ord < 0 => y,
            _ => x,
        },
        BC_EQ => if bc_float_cmp(x, y) == Some(0) { u32::MAX } else { 0 },
        BC_NE => if bc_float_cmp(x, y) != Some(0) { u32::MAX } else { 0 },
        BC_GE => if bc_float_cmp(x, y).is_some_and(|o| o >= 0) { u32::MAX } else { 0 },
        BC_LT => if bc_float_cmp(x, y).is_some_and(|o| o < 0) { u32::MAX } else { 0 },
        BC_FRC => out(a.rem_euclid(65536)),
        BC_SQRT => out(if a <= 0 { 0 } else { bc_isqrt(a as i128 * 65536) as i64 }),
        BC_RSQ => out(if a <= 0 {
            0
        } else {
            clamp((65536i128 * 65536) / bc_isqrt(a as i128 * 65536))
        }),
        BC_ROUND_NI => out(a.div_euclid(65536) * 65536),
        BC_ROUND_PI => out(-((-a).div_euclid(65536)) * 65536),
        BC_ROUND_Z => out(a / 65536 * 65536),
        BC_ROUND_NE => {
            let f = a.div_euclid(65536);
            let r = a.rem_euclid(65536);
            out((f + i64::from(r > 32768 || (r == 32768 && f % 2 != 0))) * 65536)
        }
        BC_EXP => out(bc_exp2(a)),
        BC_LOG => out(bc_log2(a)),
        BC_FTOI => bc_float_to_int(x, false),
        BC_FTOU => bc_float_to_int(x, true),
        BC_ITOF => bc_int_float_bits(x as i32 as i64),
        BC_UTOF => bc_int_float_bits(x as i64),
        _ => x,
    }
}

/// Run one compute thread until it ends, reaches a sync
/// barrier, or exceeds its step bound.  Answers (done, over):
/// done false with over false means it is waiting at a
/// barrier.  `constants` is cb0..cb3's raw words (64 float4
/// elements each, flattened).  Loads, stores, atomics,
/// append/consume and bufinfo go through `io`, which owns
/// every bound view and the group-shared blocks and discards
/// an access outside them; this function never names a byte
/// itself.
#[allow(clippy::too_many_arguments)]
fn bc_cs_run_thread(
    program: &BcProgram,
    thread: &mut BcCsThread,
    dispatch_id: [u32; 3],
    group_id: [u32; 3],
    in_group: [u32; 3],
    flat: u32,
    constants: &[[u32; 4]],
    io: &mut dyn FnMut(&BcInstruction, [u32; 4], [u32; 4]) -> [u32; 4],
) -> (bool, bool) {
    let source = |src: &BcOperand, temps: &[[u32; 4]; 32]| -> [u32; 4] {
        let row = match src.kind {
            BC_IMMEDIATE => src.immediate,
            BC_CONSTANT_BUFFER => constants
                .get(src.reg as usize * 64 + src.element as usize)
                .copied()
                .unwrap_or([0; 4]),
            BC_THREAD_ID => [dispatch_id[0], dispatch_id[1], dispatch_id[2], 0],
            BC_GROUP_ID => [group_id[0], group_id[1], group_id[2], 0],
            BC_THREAD_ID_IN_GROUP => [in_group[0], in_group[1], in_group[2], 0],
            BC_THREAD_ID_FLAT => [flat, 0, 0, 0],
            _ => temps[src.reg as usize],
        };
        core::array::from_fn(|c| row[src.swizzle[c] as usize])
    };
    while thread.pc < program.count {
        let instruction = &program.instructions[thread.pc];
        thread.pc += 1;
        thread.steps += 1;
        if thread.steps > 4096 {
            return (false, true); // named bound: 4096 steps per thread
        }
        match instruction.opcode {
            BC_RET => {
                thread.done = true;
                return (true, false);
            }
            BC_SYNC => return (false, false), // wait at the barrier
            BC_NOP | BC_ENDIF | BC_LOOP | BC_CASE | BC_DEFAULT
            | BC_ENDSWITCH => continue,
            BC_IF => {
                let v = source(&instruction.src[0], &thread.temps)[0];
                if (v != 0) != instruction.nonzero {
                    thread.pc = instruction.jump;
                }
                continue;
            }
            BC_ELSE => {
                thread.pc = instruction.jump;
                continue;
            }
            BC_SWITCH => {
                let want = source(&instruction.src[0], &thread.temps)[0] as i32 as i64;
                let end = instruction.jump;
                let (mut nested, mut target) = (0i32, end + 1);
                for j in thread.pc..end {
                    let ins = &program.instructions[j];
                    match ins.opcode {
                        BC_SWITCH => nested += 1,
                        BC_ENDSWITCH => nested -= 1,
                        BC_CASE if nested == 0 && ins.value == want => {
                            target = j + 1;
                            break;
                        }
                        BC_DEFAULT if nested == 0 => target = j + 1,
                        _ => {}
                    }
                }
                thread.pc = target;
                continue;
            }
            BC_ENDLOOP | BC_BREAK | BC_CONTINUE => {
                thread.pc = instruction.jump;
                continue;
            }
            BC_RETC => {
                let v = source(&instruction.src[0], &thread.temps)[0];
                if (v != 0) == instruction.nonzero {
                    thread.done = true;
                    return (true, false);
                }
                continue;
            }
            BC_BREAKC | BC_CONTINUEC => {
                let v = source(&instruction.src[0], &thread.temps)[0];
                if (v != 0) == instruction.nonzero {
                    thread.pc = instruction.jump;
                }
                continue;
            }
            _ => {}
        }
        if matches!(
            instruction.opcode,
            BC_LD_STRUCTURED | BC_LD_RAW | BC_LD | BC_LD_UAV_TYPED | BC_BUFINFO
                | BC_IMM_ATOMIC_ALLOC | BC_IMM_ATOMIC_CONSUME
        ) {
            let address = if instruction.sources > 0 {
                source(&instruction.src[0], &thread.temps)
            } else {
                [0; 4]
            };
            let got = io(instruction, address, [0; 4]);
            let dst = &mut thread.temps[instruction.dst.reg as usize];
            for i in 0..4 {
                if instruction.dst.mask & 1 << i != 0 {
                    dst[i] = got[i];
                }
            }
            continue;
        }
        if matches!(
            instruction.opcode,
            BC_STORE_STRUCTURED | BC_STORE_RAW | BC_STORE_UAV_TYPED
                | BC_ATOMIC_AND | BC_ATOMIC_OR | BC_ATOMIC_XOR | BC_ATOMIC_IADD
                | BC_ATOMIC_IMAX | BC_ATOMIC_IMIN | BC_ATOMIC_UMAX | BC_ATOMIC_UMIN
                | BC_IMM_ATOMIC_IADD | BC_IMM_ATOMIC_AND | BC_IMM_ATOMIC_OR
                | BC_IMM_ATOMIC_XOR | BC_IMM_ATOMIC_EXCH | BC_IMM_ATOMIC_IMAX
                | BC_IMM_ATOMIC_IMIN | BC_IMM_ATOMIC_UMAX | BC_IMM_ATOMIC_UMIN
        ) {
            let address = source(&instruction.src[0], &thread.temps);
            let value = source(&instruction.src[1], &thread.temps);
            let old = io(instruction, address, value);
            if instruction.dst.kind == BC_TEMP {
                thread.temps[instruction.dst.reg as usize][0] = old[0];
            }
            continue;
        }
        let a = source(&instruction.src[0], &thread.temps);
        let b = if instruction.sources > 1 {
            source(&instruction.src[1], &thread.temps)
        } else {
            [0; 4]
        };
        let c = if instruction.sources > 2 {
            source(&instruction.src[2], &thread.temps)
        } else {
            [0; 4]
        };
        let mut result = [0u32; 4];
        for i in 0..4 {
            let (x, y, z) = (a[i], b[i], c[i]);
            result[i] = match instruction.opcode {
                BC_MOV => x,
                BC_INEG => x.wrapping_neg(),
                BC_NOT => !x,
                BC_AND => x & y,
                BC_OR => x | y,
                BC_XOR => x ^ y,
                BC_IADD => x.wrapping_add(y),
                BC_IMUL | BC_UMUL => x.wrapping_mul(y),
                BC_IMAD | BC_UMAD => x.wrapping_mul(y).wrapping_add(z),
                BC_IMAX => (x as i32).max(y as i32) as u32,
                BC_IMIN => (x as i32).min(y as i32) as u32,
                BC_UMAX => x.max(y),
                BC_UMIN => x.min(y),
                BC_IEQ => if x == y { u32::MAX } else { 0 },
                BC_INE => if x != y { u32::MAX } else { 0 },
                BC_IGE => if x as i32 >= y as i32 { u32::MAX } else { 0 },
                BC_ILT => if (x as i32) < y as i32 { u32::MAX } else { 0 },
                BC_ULT => if x < y { u32::MAX } else { 0 },
                BC_UGE => if x >= y { u32::MAX } else { 0 },
                BC_ISHL => x << (y & 31),
                BC_ISHR => ((x as i32) >> (y & 31)) as u32,
                BC_USHR => x >> (y & 31),
                // Division by zero is u32::MAX, the named bound.
                BC_UDIV => if y == 0 { u32::MAX } else { x / y },
                BC_MOVC => if x != 0 { y } else { z },
                BC_DP2 | BC_DP3 | BC_DP4 => x, // summed below, whole
                _ => bc_float_op(instruction.opcode, x, y, z, instruction.saturate),
            };
        }
        if matches!(instruction.opcode, BC_DP2 | BC_DP3 | BC_DP4) {
            let n = match instruction.opcode {
                BC_DP2 => 2,
                BC_DP3 => 3,
                _ => 4,
            };
            let fixed = |bits: u32| dx_fixed(bits).unwrap_or(0);
            let sum: i128 = (0..n)
                .map(|i| fixed(a[i]) as i128 * fixed(b[i]) as i128 / 65536)
                .sum();
            let v = sum.clamp(-(32768i128 << 16), 32768i128 << 16) as i64;
            result = [dx_float_bits(if instruction.saturate {
                v.clamp(0, 65536)
            } else {
                v
            }); 4];
        }
        let dst = &mut thread.temps[instruction.dst.reg as usize];
        for i in 0..4 {
            if instruction.dst.mask & 1 << i != 0 {
                dst[i] = result[i];
            }
        }
    }
    thread.done = true;
    (true, false)
}

/// Integer square root of a non-negative i128, by Newton steps
/// from its bit length; the kernel touches no FPU.
fn bc_isqrt(n: i128) -> i128 {
    if n <= 0 { return 0; }
    let mut x = 1i128 << ((128 - n.leading_zeros() + 1) / 2);
    loop { let y = (x + n / x) / 2; if y >= x { return x; } x = y; }
}

/// A pixel UAV address/value source: an immediate is the
/// integer it encodes (1, 12345), not the float its bits would
/// name; everything else is the fixed-point value already.
fn bc_int_source(src: &BcOperand, inputs: &[[[i64; 4]; 8]], temps: &[[i64; 4]; 32], constants: &[[i64; 4]]) -> [i64; 4] {
    if src.kind == BC_IMMEDIATE {
        return core::array::from_fn(|c| {
            (src.immediate[src.swizzle[c] as usize] as i32 as i64) << 16
        });
    }
    bc_source(src, inputs, temps, constants)
}

fn bc_source(src: &BcOperand, inputs: &[[[i64; 4]; 8]], temps: &[[i64; 4]; 32], constants: &[[i64; 4]]) -> [i64; 4] {
    let row = match src.kind {
        // One input row for a vertex/pixel program; a geometry
        // program's rows are its primitive's vertices, proved
        // inside the primitive at decode.
        BC_INPUT => inputs
            .get(if src.vertex == u32::MAX { 0 } else { src.vertex as usize })
            .map_or([0; 4], |vertex| vertex[src.reg as usize]),
        BC_IMMEDIATE => core::array::from_fn(|c| dx_fixed(src.immediate[c]).unwrap_or(0)),
        // Constants arrive flattened: cb0..cb3, 64 elements each.
        BC_CONSTANT_BUFFER => constants
            .get(src.reg as usize * 64 + src.element as usize)
            .copied()
            .unwrap_or([0; 4]),
        _ => temps[src.reg as usize],
    };
    core::array::from_fn(|c| row[src.swizzle[c] as usize])
}

/// 2^x and log2(x) in 16.16 fixed point, series only, no FPU.
/// exp saturates past the fixed range and is 0 far below it;
/// log of a non-positive value is the range low end.  Named
/// bounds, not IEEE float or its special values.
fn bc_exp2(x: i64) -> i64 {
    if x < -16 * 65536 { return 0; }
    if x >= 15 * 65536 { return 32768 << 16; }
    let e = x.div_euclid(65536);
    let f = x.rem_euclid(65536) as i128;
    // 2^f = e^(f ln2), Taylor to the 8th term in 16.16.
    let t = f * 45426 / 65536; // ln2 in 16.16
    let (mut sum, mut term) = (65536i128, 65536i128);
    for n in 1..=8 { term = term * t / 65536 / n; sum += term; }
    let v = if e >= 0 { sum << e } else { sum >> -e };
    v.clamp(0, 32768i128 << 16) as i64
}
fn bc_log2(x: i64) -> i64 {
    if x <= 0 { return -(32768 << 16); }
    let mut m = x as i128;
    let mut e = 0i128;
    while m >= 131072 { m /= 2; e += 1; }
    while m < 65536 { m *= 2; e -= 1; }
    // log2(m) for m in [1,2): 2/ln2 * atanh((m-1)/(m+1)) series.
    let y = (m - 65536) * 65536 / (m + 65536);
    let y2 = y * y / 65536;
    let (mut sum, mut term) = (y, y);
    for n in [3i128, 5, 7, 9, 11] { term = term * y2 / 65536; sum += term / n; }
    (e * 65536 + sum * 189092 / 65536) as i64 // 2/ln2 in 16.16
}

/// sin and cos in 16.16 fixed point: range-reduced modulo 2pi to
/// one quadrant, then Taylor series.  No FPU, not IEEE float; very
/// large angles lose precision in the reduction, the named bound.
fn bc_sincos(x: i64) -> (i64, i64) {
    const PI: i128 = 205887; // pi in 16.16
    let mut a = (x as i128).rem_euclid(2 * PI);
    let (mut ss, mut cs) = (1i128, 1i128);
    if a >= PI { a -= PI; ss = -1; cs = -1; }
    if a > PI / 2 { a = PI - a; cs = -cs; }
    let a2 = a * a / 65536;
    let (mut sin, mut term) = (a, a);
    for n in [6i128, 20, 42, 72, 110] { term = -term * a2 / 65536 / n; sin += term; }
    let (mut cos, mut term) = (65536i128, 65536i128);
    for n in [2i128, 12, 30, 56, 90] { term = -term * a2 / 65536 / n; cos += term; }
    ((ss * sin) as i64, (cs * cos) as i64)
}

/// Execute one decoded program in 16.16 fixed point, the kernel
/// touching no FPU.  Registers start at zero, sources swizzle,
/// destinations take only their masked components, saturate clamps
/// to [0, 1], and every result saturates at the fixed-point range
/// instead of wrapping -- the named arithmetic bound, not IEEE
/// float.  `constants` is cb0..cb3's float4 elements (64 each,
/// flattened), already proved by the draw; a program with no
/// constant buffer never reads it.  The texture callback is
/// handed the sample instruction's own t and s slots.  `inputs`
/// is one row of registers for a vertex/pixel program and one
/// row per primitive vertex for a geometry program, whose
/// emit/cut instructions hand the current output registers to
/// the emit callback as (has-vertex, cut-after): emit is
/// (true, false), cut is (false, true), emit_then_cut is
/// (true, true).  The callback answers false when the draw's
/// emitted-vertex bound is exceeded, and execution stops there
/// so the caller refuses the whole draw before a pixel changes.
fn bc_execute(
    program: &BcProgram,
    inputs: &[[[i64; 4]; 8]],
    constants: &[[i64; 4]],
    texture: &dyn Fn(u32, u32, i64, i64, Option<i64>) -> [i64; 4],
    emit: &mut dyn FnMut(&[[i64; 4]; 8], bool, bool) -> bool,
    uav: &mut dyn FnMut(&BcInstruction, [i64; 4], [i64; 4]) -> [i64; 4],
) -> ([[i64; 4]; 8], bool) {
    let mut temps = [[0i64; 4]; 32];
    let mut outputs = [[0i64; 4]; 8];
    let clamp = |v: i128| v.clamp(-(32768i128 << 16), 32768i128 << 16) as i64;
    let mut pc = 0usize;
    let mut steps = 0u32;
    while pc < program.count {
        let instruction = &program.instructions[pc];
        pc += 1;
        steps += 1;
        if steps > 4096 { break; } // named bound: 4096 steps per invocation
        if matches!(instruction.opcode, BC_NOP | BC_RET | BC_ENDIF | BC_LOOP | BC_CASE | BC_DEFAULT | BC_ENDSWITCH) {
            continue;
        }
        if instruction.opcode == BC_IF {
            let v = bc_source(&instruction.src[0], inputs, &temps, constants)[0];
            if (v != 0) != instruction.nonzero { pc = instruction.jump; }
            continue;
        }
        if instruction.opcode == BC_ELSE { pc = instruction.jump; continue; }
        if instruction.opcode == BC_SWITCH {
            // Jump to this switch's own matching case, its default,
            // or past endswitch; labels themselves are no-ops, so a
            // case with no break falls through, as encoded.
            let want = bc_source(&instruction.src[0], inputs, &temps, constants)[0] / 65536;
            let end = instruction.jump;
            let (mut nested, mut target) = (0i32, end + 1);
            for j in pc..end {
                let ins = &program.instructions[j];
                match ins.opcode {
                    BC_SWITCH => nested += 1,
                    BC_ENDSWITCH => nested -= 1,
                    BC_CASE if nested == 0 && ins.value == want => { target = j + 1; break; }
                    BC_DEFAULT if nested == 0 => target = j + 1,
                    _ => {}
                }
            }
            pc = target;
            continue;
        }
        if matches!(instruction.opcode, BC_ENDLOOP | BC_BREAK | BC_CONTINUE) {
            pc = instruction.jump; continue;
        }
        if instruction.opcode == BC_RETC {
            let v = bc_source(&instruction.src[0], inputs, &temps, constants)[0];
            if (v != 0) == instruction.nonzero { return (outputs, false); }
            continue;
        }
        if instruction.opcode == BC_DISCARD {
            let v = bc_source(&instruction.src[0], inputs, &temps, constants)[0];
            if (v != 0) == instruction.nonzero { return (outputs, true); }
            continue;
        }
        if matches!(instruction.opcode, BC_EMIT | BC_CUT | BC_EMIT_THEN_CUT) {
            // The current output registers are one emitted
            // vertex; cut ends the strip after it (or alone).
            // A false answer is the emitted bound exceeded:
            // stop, and the caller refuses the draw whole.
            let has_vertex = instruction.opcode != BC_CUT;
            let cut = instruction.opcode != BC_EMIT;
            if !emit(&outputs, has_vertex, cut) {
                return (outputs, true);
            }
            continue;
        }
        if matches!(instruction.opcode, BC_BREAKC | BC_CONTINUEC) {
            let v = bc_source(&instruction.src[0], inputs, &temps, constants)[0];
            if (v != 0) == instruction.nonzero { pc = instruction.jump; }
            continue;
        }
        let mut sources = [[0i64; 4]; 3];
        for (i, src) in instruction.src[..instruction.sources].iter().enumerate() {
            let row = match src.kind {
                BC_INPUT => inputs
                    .get(if src.vertex == u32::MAX { 0 } else { src.vertex as usize })
                    .map_or([0; 4], |vertex| vertex[src.reg as usize]),
                BC_IMMEDIATE => core::array::from_fn(|c| {
                    dx_fixed(src.immediate[c]).unwrap_or(0)
                }),
                BC_CONSTANT_BUFFER => constants
                    .get(src.reg as usize * 64 + src.element as usize)
                    .copied()
                    .unwrap_or([0; 4]),
                _ => temps[src.reg as usize],
            };
            sources[i] = core::array::from_fn(|c| row[src.swizzle[c] as usize]);
        }
        let (a, b, c) = (sources[0], sources[1], sources[2]);
        let dot = |n: usize| -> i64 {
            clamp((0..n).map(|i| a[i] as i128 * b[i] as i128 / 65536).sum())
        };
        if instruction.opcode == BC_SINCOS {
            let src = bc_source(&instruction.src[0], inputs, &temps, constants);
            let (mut sin, mut cos) = ([0i64; 4], [0i64; 4]);
            for i in 0..4 { (sin[i], cos[i]) = bc_sincos(src[i]);
                if instruction.saturate { sin[i] = sin[i].clamp(0, 65536); cos[i] = cos[i].clamp(0, 65536); } }
            for (d, got) in [(instruction.dst, sin), (instruction.dst2, cos)] {
                if d.kind == BC_NULL { continue; }
                let dst = if d.kind == BC_OUTPUT { &mut outputs[d.reg as usize] }
                    else { &mut temps[d.reg as usize] };
                for i in 0..4 { if d.mask & 1 << i != 0 { dst[i] = got[i]; } }
            }
            continue;
        }
        if matches!(
            instruction.opcode,
            BC_LD_STRUCTURED | BC_LD_RAW | BC_LD_UAV_TYPED | BC_BUFINFO
                | BC_IMM_ATOMIC_ALLOC | BC_IMM_ATOMIC_CONSUME
        ) {
            // A pixel UAV load: the caller owns the bound views
            // and converts between this fixed-point domain and
            // the view's words; the result lands masked.
            let address = if instruction.sources > 0 {
                bc_int_source(&instruction.src[0], inputs, &temps, constants)
            } else {
                [0; 4]
            };
            let got = uav(instruction, address, [0; 4]);
            let dst = &mut temps[instruction.dst.reg as usize];
            for i in 0..4 {
                if instruction.dst.mask & 1 << i != 0 {
                    dst[i] = got[i];
                }
            }
            continue;
        }
        if matches!(
            instruction.opcode,
            BC_STORE_STRUCTURED | BC_STORE_RAW | BC_STORE_UAV_TYPED
                | BC_ATOMIC_AND | BC_ATOMIC_OR | BC_ATOMIC_XOR | BC_ATOMIC_IADD
                | BC_ATOMIC_IMAX | BC_ATOMIC_IMIN | BC_ATOMIC_UMAX | BC_ATOMIC_UMIN
                | BC_IMM_ATOMIC_IADD | BC_IMM_ATOMIC_AND | BC_IMM_ATOMIC_OR
                | BC_IMM_ATOMIC_XOR | BC_IMM_ATOMIC_EXCH | BC_IMM_ATOMIC_IMAX
                | BC_IMM_ATOMIC_IMIN | BC_IMM_ATOMIC_UMAX | BC_IMM_ATOMIC_UMIN
        ) {
            let address = bc_int_source(&instruction.src[0], inputs, &temps, constants);
            let value = bc_int_source(&instruction.src[1], inputs, &temps, constants);
            let old = uav(instruction, address, value);
            if instruction.dst.kind == BC_TEMP {
                temps[instruction.dst.reg as usize][0] = old[0];
            }
            continue;
        }
        if matches!(instruction.opcode, BC_SAMPLE | BC_SAMPLE_L) {
            // The CPU rasterizer's own sampler over the bound view's
            // snapshot, at the primitive LOD: not GPU sampling.
            let coord = bc_source(&instruction.src[0], inputs, &temps, constants);
            let explicit = (instruction.opcode == BC_SAMPLE_L)
                .then(|| bc_source(&instruction.src[1], inputs, &temps, constants)[0]);
            let got = texture(instruction.resource, instruction.sampler, coord[0], coord[1], explicit);
            let dst = if instruction.dst.kind == BC_OUTPUT {
                &mut outputs[instruction.dst.reg as usize]
            } else { &mut temps[instruction.dst.reg as usize] };
            for i in 0..4 { if instruction.dst.mask & 1 << i != 0 { dst[i] = got[i]; } }
            continue;
        }
        let mut result = [0i64; 4];
        for i in 0..4 {
            result[i] = match instruction.opcode {
                BC_ADD => clamp(a[i] as i128 + b[i] as i128),
                BC_MUL => clamp(a[i] as i128 * b[i] as i128 / 65536),
                BC_MAD => {
                    clamp(a[i] as i128 * b[i] as i128 / 65536 + c[i] as i128)
                }
                BC_MIN => a[i].min(b[i]),
                BC_MAX => a[i].max(b[i]),
                BC_DIV => if b[i] == 0 {
                    // No infinity in fixed point: the named bound is
                    // the range end with the dividend's sign, 0/0 = 0.
                    if a[i] == 0 { 0 } else { clamp((a[i] as i128).signum() << 40) }
                } else { clamp(a[i] as i128 * 65536 / b[i] as i128) },
                BC_FRC => a[i].rem_euclid(65536),
                BC_SQRT => if a[i] <= 0 { 0 } else { bc_isqrt(a[i] as i128 * 65536) as i64 },
                BC_RSQ => if a[i] <= 0 { 0 } else {
                    clamp((65536i128 * 65536) / bc_isqrt(a[i] as i128 * 65536))
                },
                BC_ROUND_NI => a[i].div_euclid(65536) * 65536,
                BC_ROUND_PI => -((-a[i]).div_euclid(65536)) * 65536,
                BC_ROUND_Z => a[i] / 65536 * 65536,
                BC_ROUND_NE => {
                    let f = a[i].div_euclid(65536);
                    let r = a[i].rem_euclid(65536);
                    (f + i64::from(r > 32768 || (r == 32768 && f % 2 != 0))) * 65536
                }
                // True is -1.0 in this fixed-point domain, the
                // named stand-in for the all-bits pattern; movc
                // tests it as nonzero, arithmetic on it is not
                // bit-pattern arithmetic.
                BC_EQ => if a[i] == b[i] { -65536 } else { 0 },
                BC_NE => if a[i] != b[i] { -65536 } else { 0 },
                BC_GE => if a[i] >= b[i] { -65536 } else { 0 },
                BC_LT => if a[i] < b[i] { -65536 } else { 0 },
                BC_MOVC => if a[i] != 0 { b[i] } else { c[i] },
                BC_EXP => bc_exp2(a[i]),
                BC_LOG => bc_log2(a[i]),
                BC_DP2 => dot(2),
                BC_DP3 => dot(3),
                BC_DP4 => dot(4),
                _ => a[i], // mov
            };
            if instruction.saturate {
                result[i] = result[i].clamp(0, 65536);
            }
        }
        let dst = if instruction.dst.kind == BC_OUTPUT {
            &mut outputs[instruction.dst.reg as usize]
        } else {
            &mut temps[instruction.dst.reg as usize]
        };
        for i in 0..4 {
            if instruction.dst.mask & 1 << i != 0 {
                dst[i] = result[i];
            }
        }
    }
    (outputs, false)
}

/// One fixed-point channel as an 8-bit UNORM, clamped and rounded.
fn bc_unorm(value: i64) -> u32 {
    ((value.clamp(0, 65536) * 255 + 32768) / 65536) as u32
}
