//! Worker mode: no Win32 window. The native Video UI controls play/pause,
//! and receives exactly one bounded RGB frame at a time.
use crate::{log, GetTickCount, Player};
use alloc::vec;
use core::arch::asm;

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn Sleep(ms: u32);
}

fn call(op: u64, a: u64, b: u64) -> u64 {
    let result: u64;
    unsafe {
        asm!("int 0x80", inlateout("rax") 11u64 => result,
        in("rdi") op, in("rsi") a, in("rdx") b, options(nostack))
    };
    result
}

pub fn attached() -> bool {
    call(0, 0, 0) <= 1
}

pub fn run(mut player: Player) -> Result<(), &'static str> {
    let mut rgb = vec![0u8; player.size.0 * player.size.1 * 3];
    let mut submitted = 0;
    let mut playing = false;
    let mut started = false;
    let mut told_silent = false;
    loop {
        let next = match call(0, 0, 0) {
            0 => false,
            1 => true,
            _ => return Err("built-in Video worker detached"),
        };
        let now = unsafe { GetTickCount() };
        if next != playing {
            playing = next;
            if playing {
                player.anchor = now;
                if !started || player.sound_clock.is_some() {
                    player.start_sound();
                }
                started = true;
                unsafe { log("Flow AVC worker: playing") };
            } else {
                if let Some(sound) = &player.sound {
                    sound.pause();
                }
                player.elapsed = player.timeline(now);
                unsafe { log("Flow AVC worker: paused") };
            }
        }
        if submitted < player.displayed {
            for (bgr, rgb) in player.pixels.chunks_exact(4).zip(rgb.chunks_exact_mut(3)) {
                rgb.copy_from_slice(&[bgr[2], bgr[1], bgr[0]]);
            }
            if call(1, rgb.as_ptr() as u64, submitted as u64) != 0 {
                return Err("built-in Video refused the decoded frame");
            }
            submitted += 1;
        }
        if player.audio_unavailable && !told_silent {
            call(3, 0, 0);
            told_silent = true;
        }
        if playing && player.timeline(now) >= player.due_ms() {
            if !player.step()? {
                call(2, 0, 0);
                return Ok(());
            }
        } else {
            unsafe { Sleep(10) };
        }
    }
}
