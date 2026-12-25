//! Bounded link from the built-in Video window to its ring-3 AVC worker.
//! Flow only accepts frames of the selected clip's size, from the exact
//! process it launched. The desktop copies a snapshot before painting;
//! neither component gets a writable pointer into the other's memory.
use super::{ptr, video::Info};

const RGB_CAP: usize = 640 * 480 * 3;
const BAD: u64 = u64::MAX;
static mut RGB: [u8; RGB_CAP] = [0; RGB_CAP];
static mut SESSION: Option<Session> = None;

struct Session {
    process: usize,
    bytes: usize,
    total: usize,
    next: usize,
    desired: bool,
    dirty: bool,
    silent: bool,
    result: u8, // 0 running, 1 finished, 2 failed
}

// Called with interrupts off before the newly loaded player can run.
pub fn bind(process: usize, info: Info) {
    let bytes = info.width as usize * info.height as usize * 3;
    debug_assert!(bytes <= RGB_CAP);
    unsafe {
        SESSION = Some(Session {
            process,
            bytes,
            total: info.frame_count,
            next: 0,
            desired: true,
            dirty: false,
            silent: false,
            result: 0,
        })
    };
}

// Only the bound process may update the session.
pub fn call(
    process: usize,
    op: u64,
    a: u64,
    b: u64,
    copy: &impl Fn(u64, &mut [u8]) -> bool,
) -> u64 {
    let Some(s) = (unsafe { (&mut *ptr::addr_of_mut!(SESSION)).as_mut() }) else {
        return BAD;
    };
    if s.process != process || s.result != 0 {
        return BAD;
    }
    match op {
        0 => u64::from(s.desired),
        1 if b == s.next as u64 && s.next < s.total => {
            let rgb = unsafe { &mut *ptr::addr_of_mut!(RGB) };
            if !copy(a, &mut rgb[..s.bytes]) {
                return BAD;
            }
            s.next += 1;
            s.dirty = true;
            0
        }
        2 if s.next == s.total => {
            s.result = 1;
            0
        }
        3 => {
            s.silent = true;
            0
        }
        _ => BAD,
    }
}

// Exit and faults detach the process even if the scheduler reuses its slot.
pub fn exited(process: usize) {
    if let Some(s) = unsafe { (&mut *ptr::addr_of_mut!(SESSION)).as_mut() } {
        if s.process == process {
            if s.result != 1 {
                s.result = 2;
            }
        }
    }
}

// All desktop calls run with IRQs off only for state and frame copy.
pub fn detach() -> Option<usize> {
    let s = unsafe { (&mut *ptr::addr_of_mut!(SESSION)).take() }?;
    (s.result == 0).then_some(s.process)
}

pub fn play(on: bool) {
    if let Some(s) = unsafe { (&mut *ptr::addr_of_mut!(SESSION)).as_mut() } {
        s.desired = on;
    }
}

pub struct State {
    pub frame: Option<usize>,
    pub silent: bool,
    pub result: u8,
}

pub fn snapshot(out: &mut [u8; RGB_CAP]) -> Option<State> {
    let s = unsafe { (&mut *ptr::addr_of_mut!(SESSION)).as_mut() }?;
    let frame = if s.dirty {
        out[..s.bytes].copy_from_slice(unsafe { &(&*ptr::addr_of!(RGB))[..s.bytes] });
        s.dirty = false;
        Some(s.next - 1)
    } else {
        None
    };
    Some(State {
        frame,
        silent: s.silent,
        result: s.result,
    })
}
