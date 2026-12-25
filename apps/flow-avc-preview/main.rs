#![no_std]
#![no_main]

extern crate alloc;

use alloc::{vec, vec::Vec};
use core::{
    alloc::{GlobalAlloc, Layout},
    panic::PanicInfo,
    ptr,
};
use z264::{
    nal::{parse_avcc, parse_avcc_config},
    Decoder, Frame, NalUnitType,
};

// Use the same bounded MP4 sample index as the built-in player. The
// decoder and its allocations remain in a separate ring-3 PE process.
mod embedded;
mod sound;
#[path = "../../kernel/src/video.rs"]
#[allow(dead_code)]
mod video;
use sound::{Position, Sound};

type Handle = usize;
type WindowProc = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;

#[repr(C)]
struct WindowClass {
    style: u32,
    proc: WindowProc,
    class_extra: i32,
    window_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu_name: *const u8,
    class_name: *const u8,
}

#[repr(C)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bpp: u16,
    compression: u32,
    image_size: u32,
    xppm: i32,
    yppm: i32,
    colors: u32,
    important: u32,
}

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn ExitProcess(code: u32) -> !;
    fn GetCommandLineA() -> *const u8;
    fn GetModuleHandleA(name: *const u8) -> Handle;
    fn GetProcessHeap() -> Handle;
    fn HeapAlloc(heap: Handle, flags: u32, size: usize) -> *mut u8;
    fn HeapFree(heap: Handle, flags: u32, address: *mut u8) -> i32;
    fn GetTickCount() -> u32;
    fn GetStdHandle(which: u32) -> Handle;
    fn WriteConsoleA(
        handle: Handle,
        buf: *const u8,
        n: u32,
        done: *mut u32,
        reserved: usize,
    ) -> i32;
    fn CreateFileA(
        path: *const u8,
        access: u32,
        share: u32,
        security: usize,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn GetFileSize(handle: Handle, high: *mut u32) -> u32;
    fn ReadFile(handle: Handle, buf: *mut u8, n: u32, done: *mut u32, overlapped: usize) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
}

#[link(name = "user32", kind = "raw-dylib")]
extern "system" {
    fn RegisterClassA(class: *const WindowClass) -> u16;
    fn CreateWindowExA(
        ex: u32,
        class: *const u8,
        title: *const u8,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        param: usize,
    ) -> Handle;
    fn ShowWindow(window: Handle, command: i32) -> i32;
    fn GetMessageA(message: *mut u64, window: Handle, first: u32, last: u32) -> i32;
    fn DispatchMessageA(message: *const u64) -> isize;
    fn DefWindowProcA(window: Handle, message: u32, w: usize, l: isize) -> isize;
    fn BeginPaint(window: Handle, paint: *mut u64) -> Handle;
    fn EndPaint(window: Handle, paint: *const u64) -> i32;
    fn GetClientRect(window: Handle, rect: *mut i32) -> i32;
    fn SetTimer(window: Handle, id: usize, delay_ms: u32, callback: usize) -> usize;
    fn KillTimer(window: Handle, id: usize) -> i32;
    fn InvalidateRect(window: Handle, rect: usize, erase: i32) -> i32;
    fn SetWindowTextA(window: Handle, title: *const u8) -> i32;
    fn DestroyWindow(window: Handle) -> i32;
    fn PostQuitMessage(code: i32);
}

#[link(name = "gdi32", kind = "raw-dylib")]
extern "system" {
    fn StretchDIBits(
        dc: Handle,
        dx: i32,
        dy: i32,
        dw: i32,
        dh: i32,
        sx: i32,
        sy: i32,
        sw: i32,
        sh: i32,
        bits: *const u8,
        info: *const BitmapInfo,
        usage: u32,
        rop: u32,
    ) -> i32;
}

struct ProcessHeap;
#[global_allocator]
static HEAP: ProcessHeap = ProcessHeap;

unsafe impl GlobalAlloc for ProcessHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // HeapAlloc promises 16-byte alignment on x64 Windows.
        if layout.align() > 16 {
            return ptr::null_mut();
        }
        HeapAlloc(GetProcessHeap(), 0, layout.size())
    }
    unsafe fn dealloc(&self, p: *mut u8, _: Layout) {
        HeapFree(GetProcessHeap(), 0, p);
    }
}

const MAX_SAMPLE: usize = 1024 * 1024;
const CLASS: &[u8] = b"FlowAvc\0";
const TITLE: &[u8] = b"H.264 Preview | Space: pause\0";
const TITLE_AUDIO: &[u8] = b"H.264 + AAC | Space: pause\0";
const TITLE_MUTE: &[u8] = b"H.264 | Audio unavailable | Space: pause\0";
const PAUSED: &[u8] = b"H.264 Preview | Paused\0";
const ENDED: &[u8] = b"H.264 Preview | Ended\0";
const BAD: &[u8] = b"H.264 Preview | Decode error\0";
const UNSUPPORTED: &str =
    "use Baseline avc1 MP4, constant frame rate, no nonidentity video edits or composition offsets";

// Only the app's UI thread touches these. The shared parser writes
// into INDEX before the first window exists and never changes it again.
static mut INDEX: video::Index = video::Index::new();
static mut PLAYER: Option<Player> = None;

struct Player {
    bytes: Vec<u8>,
    decoder: Decoder,
    next: usize,
    total: usize,
    displayed: usize,
    fps_num: u32,
    fps_den: u32,
    nal_len: usize,
    size: (usize, usize),
    pixels: Vec<u8>,
    anchor: u32,
    elapsed: u32,
    paused: bool,
    ended: bool,
    error: bool,
    sound: Option<Sound>,
    sound_clock: Option<u32>,
    audio_unavailable: bool,
}

impl Player {
    fn new(bytes: Vec<u8>) -> Result<Self, &'static str> {
        let index = unsafe { &mut *ptr::addr_of_mut!(INDEX) };
        let info = video::parse(&bytes, index);
        if &info.codec != b"avc1" {
            return Err(UNSUPPORTED);
        }
        if index.avc_config.len == 0 {
            return Err(info.refusal);
        }
        if !index.avc_simple_timing || info.h264_profile != 66 {
            return Err(UNSUPPORTED);
        }
        if info.frame_count == 0
            || info.h264_idr == 0
            || info.h264_width != info.width
            || info.h264_height != info.height
            || info.width < 16
            || info.height < 16
            || info.width > video::MAX_WIDTH
            || info.height > video::MAX_HEIGHT
            || info.width % 2 != 0
            || info.height % 2 != 0
            || (info.fps_num as u64) > (info.fps_den as u64) * (video::MAX_FPS as u64)
        {
            return Err("clip exceeds preview size, rate, or keyframe limits");
        }
        let avcc = parse_avcc_config(section(&bytes, index.avc_config).ok_or("missing avcC")?)?;
        if avcc.sps_nals.len() != 1 || avcc.pps_nals.len() != 1 {
            return Err("preview needs exactly one SPS and one PPS");
        }
        let mut decoder = Decoder::new();
        for n in avcc.sps_nals.iter().chain(&avcc.pps_nals) {
            decoder
                .decode_nal(n)
                .map_err(|_| "H.264 parameter sets rejected")?;
        }
        let nal_len = avcc.length_size;
        let size = (info.width as usize, info.height as usize);
        Ok(Self {
            bytes,
            decoder,
            next: 0,
            total: info.frame_count,
            displayed: 0,
            fps_num: info.fps_num,
            fps_den: info.fps_den,
            nal_len,
            size,
            pixels: vec![0; size.0 * size.1 * 4],
            anchor: 0,
            elapsed: 0,
            paused: false,
            ended: false,
            error: false,
            sound: None,
            sound_clock: None,
            audio_unavailable: info.audio_kind != 0,
        })
    }

    fn frame(&mut self) -> Result<Option<Frame>, &'static str> {
        // z264 produces the previous picture when the next slice begins.
        // The last picture is explicitly drained at EOF, with no assumed B-frame order.
        while self.next < self.total {
            let index = unsafe { &*ptr::addr_of!(INDEX) };
            let span = index.frames[self.next];
            if span.len as usize > MAX_SAMPLE {
                return Err("H.264 sample exceeds 1 MiB");
            }
            let bytes = section(&self.bytes, span).ok_or("missing H.264 sample")?;
            // Cap NALs before parse_avcc allocates for them.
            let mut tail = bytes;
            for _ in 0..16 {
                if tail.is_empty() {
                    break;
                }
                let prefix = tail.get(..self.nal_len).ok_or("incomplete NAL prefix")?;
                let n = prefix.iter().fold(0usize, |v, &b| (v << 8) | b as usize);
                tail = tail.get(self.nal_len + n..).ok_or("incomplete NAL")?;
            }
            if !tail.is_empty() {
                return Err("too many NAL units in one sample");
            }
            let nals = parse_avcc(bytes, self.nal_len);
            let mut picture = None;
            for n in &nals {
                match n.nal_unit_type {
                    NalUnitType::Slice | NalUnitType::SliceIdr => {
                        if picture.replace(n).is_some() {
                            return Err("preview needs one slice per sample");
                        }
                    }
                    NalUnitType::Sei
                    | NalUnitType::AccessUnitDelimiter
                    | NalUnitType::FillerData => (),
                    _ => return Err("unexpected H.264 NAL type"),
                }
            }
            let n = picture.ok_or("sample contains no H.264 picture")?;
            if self.next == 0 && n.nal_unit_type != NalUnitType::SliceIdr {
                return Err("clip does not begin with an IDR picture");
            }
            self.next += 1;
            if let Some(frame) = self
                .decoder
                .decode_nal(n)
                .map_err(|_| "H.264 picture rejected")?
            {
                return Ok(Some(frame));
            }
        }
        Ok(self.decoder.flush())
    }

    fn step(&mut self) -> Result<bool, &'static str> {
        if self.displayed == self.total {
            return Ok(false);
        }
        let f = self
            .frame()?
            .ok_or("decoder returned fewer frames than indexed")?;
        let (w, h) = self.size;
        if (f.width as usize, f.height as usize) != (w, h)
            || f.y.len() != w * h
            || f.u.len() != w * h / 4
            || f.v.len() != w * h / 4
        {
            return Err("decoded frame does not match clip dimensions");
        }
        for row in 0..h {
            for col in 0..w {
                let pix = row * w + col;
                let uv = (row / 2) * (w / 2) + col / 2;
                let luma = (i32::from(f.y[pix]) - 16).max(0) * 298;
                let u = i32::from(f.u[uv]) - 128;
                let v = i32::from(f.v[uv]) - 128;
                let rgb = |c: i32| ((c + 128) >> 8).clamp(0, 255) as u8;
                self.pixels[4 * pix..4 * pix + 4].copy_from_slice(&[
                    rgb(luma + 516 * u),
                    rgb(luma - 100 * u - 208 * v),
                    rgb(luma + 409 * v),
                    0,
                ]);
            }
        }
        self.displayed += 1;
        Ok(true)
    }

    fn load_sound(&mut self) {
        let index = unsafe { &*ptr::addr_of!(INDEX) };
        if let Some(track) = index.aac {
            match Sound::upload(
                &self.bytes,
                track,
                &index.audio,
                self.total,
                self.fps_num,
                self.fps_den,
            ) {
                Ok(sound) => {
                    self.sound = Some(sound);
                    self.audio_unavailable = false;
                }
                Err(why) => unsafe { log(why) },
            }
        }
    }

    fn start_sound(&mut self) {
        if let Some(sound) = &self.sound {
            if sound.play() {
                self.sound_clock = Some(self.elapsed);
            } else {
                self.sound = None;
                self.audio_unavailable = true;
            }
        }
    }

    fn title(&self) -> &'static [u8] {
        if self.paused {
            PAUSED
        } else if self.audio_unavailable {
            TITLE_MUTE
        } else if self.sound.is_some() {
            TITLE_AUDIO
        } else {
            TITLE
        }
    }

    fn timeline(&mut self, now: u32) -> u32 {
        if let (Some(sound), Some(last)) = (&self.sound, self.sound_clock) {
            let (position, lost) = match sound.position() {
                Position::Waiting => return last,
                Position::Sounding(ms) => {
                    let next = last.max(ms);
                    self.sound_clock = Some(next);
                    return next;
                }
                Position::Finished(ms) => (last.max(ms), false),
                Position::Lost => (last, true),
            };
            self.elapsed = position;
            self.anchor = now;
            self.sound_clock = None;
            if lost {
                self.sound = None;
                self.audio_unavailable = true;
                unsafe { log("Flow AVC: audio unavailable; continuing with picture") };
            }
        }
        self.elapsed.saturating_add(now.wrapping_sub(self.anchor))
    }

    fn due_ms(&self) -> u32 {
        (self.displayed as u64 * 1000 * self.fps_den as u64 / self.fps_num as u64)
            .min(u32::MAX as u64) as u32
    }
}

fn section(bytes: &[u8], span: video::Span) -> Option<&[u8]> {
    let start = span.offset as usize;
    bytes.get(start..start.checked_add(span.len as usize)?)
}

unsafe fn log(msg: &str) {
    let mut done = 0;
    let out = GetStdHandle((-11i32) as u32);
    for part in [msg.as_bytes(), b"\r\n"] {
        WriteConsoleA(out, part.as_ptr(), part.len() as u32, &mut done, 0);
    }
}

unsafe fn read_clip() -> Result<(Vec<u8>, bool), &'static str> {
    let mut line = [0u8; 129];
    let command = GetCommandLineA();
    if command.is_null() {
        return Err("no command line");
    }
    let mut n = 0;
    while n < line.len() - 1 {
        let c = *command.add(n);
        if c == 0 {
            break;
        }
        line[n] = c;
        n += 1;
    }
    let args = &line[..n];
    let split = if args.first() == Some(&b'"') {
        args[1..].iter().position(|&b| b == b'"').map(|p| p + 2)
    } else {
        args.iter().position(|&b| b.is_ascii_whitespace())
    };
    let path = split
        .and_then(|p| args.get(p..))
        .unwrap_or(&[])
        .trim_ascii();
    let embedded = path.strip_prefix(b"--flow-video ");
    if embedded.is_some() && !embedded::attached() {
        return Err("built-in Video did not launch this worker");
    }
    let path = embedded.unwrap_or(path);
    let path = path
        .strip_prefix(b"\"")
        .and_then(|p| p.strip_suffix(b"\""))
        .unwrap_or(path);
    if path.is_empty() || path.len() >= 96 {
        return Err("usage: run flowavc.exe clip.mp4");
    }
    let mut name = [0u8; 96];
    name[..path.len()].copy_from_slice(path);
    let f = CreateFileA(name.as_ptr(), 0x8000_0000, 1, 0, 3, 0x80, 0);
    if f == usize::MAX {
        return Err("could not open MP4 file read-only");
    }
    let mut high = 0;
    let size = GetFileSize(f, &mut high) as usize;
    if high != 0 || size == 0 || size > video::MAX_FILE {
        CloseHandle(f);
        return Err("preview needs a nonempty clip of at most 16 MiB");
    }
    let mut bytes = vec![0; size];
    let mut read = 0;
    let ok = ReadFile(f, bytes.as_mut_ptr(), size as u32, &mut read, 0);
    CloseHandle(f);
    if ok == 0 || read as usize != size {
        return Err("could not read the complete clip");
    }
    Ok((bytes, embedded.is_some()))
}

unsafe extern "system" fn wndproc(hwnd: Handle, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        0x0010 => {
            DestroyWindow(hwnd);
            PostQuitMessage(0);
            return 0;
        } // WM_CLOSE
        0x0002 => {
            PostQuitMessage(0);
            return 0;
        } // WM_DESTROY
        0x0100 if w == 27 => {
            DestroyWindow(hwnd);
            PostQuitMessage(0);
            return 0;
        }
        _ => (),
    }
    let Some(p) = (&mut *ptr::addr_of_mut!(PLAYER)).as_mut() else {
        return DefWindowProcA(hwnd, msg, w, l);
    };
    match msg {
        0x000f => {
            // WM_PAINT
            let mut paint = [0u64; 9];
            let dc = BeginPaint(hwnd, paint.as_mut_ptr());
            if dc != 0 {
                let mut r = [0; 4];
                if GetClientRect(hwnd, r.as_mut_ptr()) != 0 {
                    let (width, height) = (p.size.0 as i32, p.size.1 as i32);
                    let max_w = r[2] - r[0];
                    let max_h = r[3] - r[1];
                    let dw = max_w.min(max_h * width / height);
                    let dh = dw * height / width;
                    let bi = BitmapInfo {
                        size: 40,
                        width,
                        height: -height,
                        planes: 1,
                        bpp: 32,
                        compression: 0,
                        image_size: 0,
                        xppm: 0,
                        yppm: 0,
                        colors: 0,
                        important: 0,
                    };
                    if dw > 0 && dh > 0 {
                        StretchDIBits(
                            dc,
                            (max_w - dw) / 2,
                            (max_h - dh) / 2,
                            dw,
                            dh,
                            0,
                            0,
                            width,
                            height,
                            p.pixels.as_ptr(),
                            &bi,
                            0,
                            0x00cc_0020,
                        );
                    }
                }
                EndPaint(hwnd, paint.as_ptr());
            }
            0
        }
        0x0113 if w == 1 => {
            // WM_TIMER; one frame per dispatch, UI stays responsive.
            if p.paused || p.ended || p.error {
                return 0;
            }
            let was_audio_unavailable = p.audio_unavailable;
            let elapsed = p.timeline(GetTickCount());
            if p.audio_unavailable != was_audio_unavailable {
                SetWindowTextA(hwnd, p.title().as_ptr());
            }
            if elapsed < p.due_ms() {
                return 0;
            }
            match p.step() {
                Ok(true) => {
                    InvalidateRect(hwnd, 0, 0);
                }
                Ok(false) => {
                    p.ended = true;
                    p.sound = None;
                    KillTimer(hwnd, 1);
                    SetWindowTextA(hwnd, ENDED.as_ptr());
                    log("Flow AVC: playback ended");
                }
                Err(why) => {
                    p.error = true;
                    p.sound = None;
                    KillTimer(hwnd, 1);
                    SetWindowTextA(hwnd, BAD.as_ptr());
                    log(why);
                }
            }
            0
        }
        0x0100 if w == 32 && !p.error && !p.ended && (l & (1 << 30)) == 0 => {
            let now = GetTickCount();
            if p.paused {
                p.anchor = now;
                // No restart once the shorter audio track has completed.
                if p.sound_clock.is_some() {
                    p.start_sound();
                }
                log("Flow AVC: resumed");
            } else {
                if let Some(sound) = &p.sound {
                    sound.pause();
                }
                p.elapsed = p.timeline(now);
                log("Flow AVC: paused");
            }
            p.paused = !p.paused;
            SetWindowTextA(hwnd, p.title().as_ptr());
            0
        }
        _ => DefWindowProcA(hwnd, msg, w, l),
    }
}

#[no_mangle]
unsafe extern "system" fn flow_entry() -> ! {
    let (mut player, embedded) = match read_clip()
        .and_then(|(bytes, embedded)| Player::new(bytes).map(|player| (player, embedded)))
    {
        Ok(p) => p,
        Err(why) => {
            log(why);
            ExitProcess(2);
        }
    };
    if let Err(why) = player.step() {
        log(why);
        ExitProcess(3);
    }
    player.load_sound();
    if embedded {
        match embedded::run(player) {
            Ok(()) => ExitProcess(0),
            Err(why) => {
                log(why);
                ExitProcess(3);
            }
        }
    }
    let title = player.title();
    ptr::addr_of_mut!(PLAYER).write(Some(player));
    let instance = GetModuleHandleA(ptr::null());
    let wc = WindowClass {
        style: 3,
        proc: wndproc,
        class_extra: 0,
        window_extra: 0,
        instance,
        icon: 0,
        cursor: 0,
        background: 0,
        menu_name: ptr::null(),
        class_name: CLASS.as_ptr(),
    };
    if RegisterClassA(&wc) == 0 {
        log("could not register playback window");
        ExitProcess(4);
    }
    let hwnd = CreateWindowExA(
        0,
        CLASS.as_ptr(),
        title.as_ptr(),
        0x00cf_0000,
        280,
        140,
        600,
        390,
        0,
        0,
        instance,
        0,
    );
    if hwnd == 0 || SetTimer(hwnd, 1, 10, 0) == 0 {
        log("could not start playback window");
        ExitProcess(4);
    }
    ShowWindow(hwnd, 1);
    if let Some(p) = (&mut *ptr::addr_of_mut!(PLAYER)).as_mut() {
        p.anchor = GetTickCount();
        p.start_sound();
        SetWindowTextA(hwnd, p.title().as_ptr());
    }
    let mut msg = [0u64; 6];
    loop {
        let result = GetMessageA(msg.as_mut_ptr(), 0, 0, 0);
        if result < 0 {
            ExitProcess(4);
        }
        if result == 0 {
            break;
        }
        DispatchMessageA(msg.as_ptr());
    }
    let failed = (&*ptr::addr_of!(PLAYER)).as_ref().is_none_or(|p| p.error);
    ExitProcess(if failed { 3 } else { 0 });
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    unsafe {
        log("Flow AVC: playback stopped in the isolated decoder");
        ExitProcess(5);
    }
}

// The PE has no CRT. Use only volatile registers, except for RSI/RDI
// which the Windows x64 ABI requires the string operations to preserve.
core::arch::global_asm!(
    r"
.text
.globl memcpy
memcpy:
    push rdi
    push rsi
    mov rdi, rcx
    mov rsi, rdx
    mov rax, rcx
    mov rcx, r8
    rep movsb
    pop rsi
    pop rdi
    ret
.globl memmove
memmove:
    cmp rcx, rdx
    jbe memcpy
    mov rax, rcx
    test r8, r8
    jz 2f
1:
    dec r8
    mov r9b, byte ptr [rdx + r8]
    mov byte ptr [rcx + r8], r9b
    jnz 1b
2:
    ret
.globl memset
memset:
    push rdi
    mov rdi, rcx
    mov r9, rcx
    mov al, dl
    mov rcx, r8
    rep stosb
    mov rax, r9
    pop rdi
    ret
.globl memcmp
memcmp:
    test r8, r8
    jz 4f
3:
    movzx eax, byte ptr [rcx]
    movzx r9d, byte ptr [rdx]
    sub eax, r9d
    jnz 5f
    inc rcx
    inc rdx
    dec r8
    jnz 3b
4:
    xor eax, eax
5:
    ret
.globl __chkstk
__chkstk:
    lea r10, [rsp + 8]
    mov r11, rax
6:
    cmp r11, 4096
    jb 7f
    sub r10, 4096
    test byte ptr [r10], 0
    sub r11, 4096
    jmp 6b
7:
    sub r10, r11
    test byte ptr [r10], 0
    ret
"
);

// The MSVC code generator expects this symbol when emitting FP operations.
#[no_mangle]
static _fltused: i32 = 0;
