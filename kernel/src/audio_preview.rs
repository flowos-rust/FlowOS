//! One process-owned finite stereo PCM16 buffer. User code never gets an
//! address in the driver; the syscall copies at most 32 KiB from checked pages.
//! All codec/reset operations run in the desktop task (with IRQs on). The
//! timer owns the hard stop so a busy desktop cannot loop the HDA buffer.
use super::*;

const MAX_FRAMES: usize = 480_000;
const CACHE_PAGES: u64 = ((MAX_FRAMES + 48_000) * 4).div_ceil(PAGE as usize) as u64;
const EOT: i64 = 1 << 32;
const ERROR: i64 = -1;
const PENDING: i64 = -2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Loading,
    Queued,
    Playing,
    Paused,
    Finished,
    Failed,
    Abandoned,
}

struct Voice {
    owner: usize,
    rate: u32,
    // Only whole frames, in the application's byte order (little-endian).
    bytes: usize,
    written: usize,
    phase: Phase,
    preparing: bool,
    start: usize,
    position: usize,
    // MMIO address, nonzero only while HDA owns this buffer.
    stream: u64,
    deadline: u64,
    tail_until: u64,
}

static mut CACHE: u64 = 0;
static mut VOICE: Option<Voice> = None;

pub(super) fn init(frames: &mut Frames, gcap: u16) {
    // Keep this optional and off 32-bit controllers' unreachable pages.
    if frames.usable_pages.saturating_sub(frames.handed_out) < CACHE_PAGES + 4096 {
        return;
    }
    if let Some(region) = frames.regions[..frames.count].iter().find(|r| {
        r.next
            .checked_add(CACHE_PAGES * PAGE)
            .is_some_and(|end| end <= r.end)
    }) {
        if gcap & 1 != 0 || region.next + CACHE_PAGES * PAGE <= 1u64 << 32 {
            unsafe { CACHE = frames.alloc(CACHE_PAGES).unwrap_or(0) };
        }
    }
}

// Every reference into VOICE is held with IRQs off, on Flow's single CPU.
// The desktop runs the short lock only around state transitions, never
// around hardware waits. A dying owner cannot free a buffer being prepared.
fn critical<T>(f: impl FnOnce() -> T) -> T {
    let flags: u64;
    unsafe { asm!("pushfq", "pop {}", "cli", out(reg) flags) };
    let result = f();
    if flags & (1 << 9) != 0 {
        unsafe { asm!("sti") };
    }
    result
}

impl Voice {
    fn stop(&mut self) {
        if self.stream != 0 {
            unsafe { (self.stream as *mut u16).write_volatile(0) };
            self.stream = 0;
        }
    }

    fn tick(&mut self, now: u64) {
        if self.stream == 0 {
            return;
        }
        let status = unsafe { ((self.stream + 3) as *const u8).read_volatile() };
        let cursor = unsafe { ((self.stream + 4) as *const u32).read_volatile() };
        self.position = self
            .position
            .max((self.start + cursor as usize / 4).min(self.bytes / 4));
        if status & (1 << 2) != 0 && self.tail_until == 0 {
            self.tail_until = now + 3; // allow FIFO to drain into the silent tail
            self.position = self.bytes / 4;
        }
        if self.tail_until != 0 && now >= self.tail_until {
            self.stop();
            self.phase = Phase::Finished;
        } else if status & 0x18 != 0 || now >= self.deadline {
            self.stop();
            self.phase = Phase::Failed;
        }
    }
}

pub(crate) fn timer() {
    // Timer handler already runs with IRQs off. No format work or logging here.
    if let Some(voice) = unsafe { (&mut *ptr::addr_of_mut!(VOICE)).as_mut() } {
        voice.tick(ticks());
    }
}

pub(crate) fn close(owner: usize) {
    critical(|| {
        let active = unsafe { &mut *ptr::addr_of_mut!(VOICE) };
        if let Some(v) = active.as_mut().filter(|v| v.owner == owner) {
            v.stop();
            if v.preparing {
                v.phase = Phase::Abandoned;
            } else {
                *active = None;
            }
        }
    });
}

/// Flow interrupt 0x80 service 10: BEGIN(rate, frames), PUSH(ptr, bytes),
/// PLAY, PAUSE, POSITION, CLOSE. Only the caller's own voice is exposed.
pub(crate) fn call(
    owner: usize,
    op: u64,
    a: u64,
    b: u64,
    copy: &impl Fn(u64, &mut [u8]) -> bool,
) -> i64 {
    if op == 5 {
        close(owner);
        return 0;
    }
    // This function is called only from the interrupt gate, already masked.
    let active = unsafe { &mut *ptr::addr_of_mut!(VOICE) };
    let cache = unsafe { CACHE };
    if op == 0 {
        if cache == 0 || !matches!(a, 44100 | 48000) || !(1..=MAX_FRAMES as u64).contains(&b) {
            return ERROR;
        }
        if active.is_some() {
            // An exiting process may still be unwinding a desktop-side reset.
            return if active.as_ref().is_some_and(|v| v.phase == Phase::Abandoned) {
                PENDING
            } else {
                ERROR
            };
        }
        *active = Some(Voice {
            owner,
            rate: a as u32,
            bytes: b as usize * 4,
            written: 0,
            phase: Phase::Loading,
            preparing: false,
            start: 0,
            position: 0,
            stream: 0,
            deadline: 0,
            tail_until: 0,
        });
        return 0;
    }
    let Some(v) = active.as_mut().filter(|v| v.owner == owner) else {
        return ERROR;
    };
    match op {
        1 if v.phase == Phase::Loading && (4..=32768).contains(&b) && b % 4 == 0 => {
            let n = b as usize;
            if n > v.bytes - v.written {
                return ERROR;
            }
            let buf =
                unsafe { core::slice::from_raw_parts_mut((cache as *mut u8).add(v.written), n) };
            if !copy(a, buf) {
                return ERROR;
            }
            v.written += n;
            0
        }
        2 if (v.phase == Phase::Loading && v.written == v.bytes) || v.phase == Phase::Paused => {
            v.phase = if v.position == v.bytes / 4 {
                Phase::Finished
            } else {
                Phase::Queued
            };
            0
        }
        3 if matches!(v.phase, Phase::Queued | Phase::Playing) => {
            v.tick(ticks());
            v.stop();
            v.phase = if v.position == v.bytes / 4 {
                Phase::Finished
            } else {
                Phase::Paused
            };
            0
        }
        3 if v.phase == Phase::Finished => 0,
        4 => match v.phase {
            Phase::Finished => EOT | v.position as i64,
            Phase::Playing | Phase::Paused => v.position as i64,
            Phase::Queued | Phase::Loading => PENDING,
            _ => ERROR,
        },
        _ => ERROR,
    }
}

/// The built-in video ring and WAV/MP3 playback may take the one HDA output.
/// The EXE sees an error and its picture clock falls back to the timer.
pub(super) fn preempt() {
    critical(|| {
        if let Some(v) = unsafe { (&mut *ptr::addr_of_mut!(VOICE)).as_mut() } {
            if matches!(v.phase, Phase::Queued | Phase::Playing | Phase::Paused) {
                v.stop();
                v.phase = Phase::Failed;
            }
        }
    });
}

pub(crate) fn poll() {
    let work = critical(|| {
        let v = unsafe { (&mut *ptr::addr_of_mut!(VOICE)).as_mut() }?;
        if v.phase != Phase::Queued || v.preparing {
            return None;
        }
        v.preparing = true;
        // Align to the required 128-byte DMA boundary; resume can repeat
        // up to 31 samples (less than a millisecond at the supported rates).
        Some((v.position / 32 * 32, v.bytes, v.rate))
    });
    let Some((start, bytes, rate)) = work else {
        return;
    };
    let remaining = bytes - start * 4;
    let result = with_state(|state| {
        let (format, bit) = format_for(rate).ok_or("unsupported PCM rate")?;
        if state.pcm != 0 && state.pcm & (1 << bit) == 0 {
            return Err("DAC rate refused");
        }
        let at = unsafe { CACHE } + start as u64 * 4;
        state.prepare_finite_dma(
            at,
            (CACHE_PAGES * PAGE) as usize - start * 4,
            remaining,
            rate,
            format,
            true,
        )?;
        Ok(state.device.mmio + state.stream)
    });
    if let Err(why) = result {
        serial::write(b"AUDIO preview refused: ");
        serial::write(why.as_bytes());
        serial::write(b"\n");
    }
    let started = critical(|| {
        let active = unsafe { &mut *ptr::addr_of_mut!(VOICE) };
        let Some(v) = active.as_mut() else {
            return false;
        };
        v.preparing = false;
        if v.phase == Phase::Abandoned {
            *active = None;
            return false;
        }
        if v.phase != Phase::Queued {
            return false;
        }
        let Ok(stream) = result else {
            v.phase = Phase::Failed;
            return false;
        };
        v.tail_until = 0;
        v.start = start;
        v.deadline = ticks() + (remaining as u64 * 100 / (rate as u64 * 4)) * 4 + 1000;
        v.stream = stream;
        v.phase = Phase::Playing;
        fence(Ordering::SeqCst);
        unsafe { (stream as *mut u16).write_volatile(1 << 1) }; // start with tag set by prepare
        true
    });
    if started {
        serial::write(b"AUDIO preview start rate=");
        serial::num(rate as u64);
        serial::write(b" frame=");
        serial::num(start as u64);
        serial::write(b"\n");
    }
}
