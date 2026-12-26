//! CMOS real-time clock (MC146818-compatible, ports 0x70/0x71).
//!
//! The kernel used to show uptime where a clock belongs because it had
//! no RTC driver; this is that driver.  It waits out the
//! update-in-progress bit, reads the registers twice and only trusts a
//! value that is stable, and honours the chip's own BCD/binary and
//! 12/24-hour flags instead of assuming QEMU's defaults.  The time is
//! whatever the firmware clock says (QEMU passes the host clock, UTC
//! unless told otherwise); there is no timezone database here and none
//! is pretended.

use super::io;
use core::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

// An atomic snapshot survives independently of application launches. Zero
// means there was no valid RTC read at kernel entry; packed dates have a year.
static BOOT: AtomicU64 = AtomicU64::new(0);

pub fn capture_boot() {
    if let Some(t) = now() {
        let packed = ((t.year as u64) << 40) | ((t.month as u64) << 32)
            | ((t.day as u64) << 24) | ((t.hour as u64) << 16)
            | ((t.minute as u64) << 8) | t.second as u64;
        BOOT.store(packed, Ordering::Relaxed);
    }
}

pub fn boot_time() -> Option<DateTime> {
    let packed = BOOT.load(Ordering::Relaxed);
    (packed != 0).then_some(DateTime {
        year: (packed >> 40) as u16,
        month: (packed >> 32) as u8,
        day: (packed >> 24) as u8,
        hour: (packed >> 16) as u8,
        minute: (packed >> 8) as u8,
        second: packed as u8,
    })
}

fn cmos(register: u8) -> u8 {
    unsafe {
        io::outb(0x70, register);
        io::inb(0x71)
    }
}

fn read_raw() -> [u8; 7] {
    // second, minute, hour, day, month, year, century
    [
        cmos(0x00),
        cmos(0x02),
        cmos(0x04),
        cmos(0x07),
        cmos(0x08),
        cmos(0x09),
        cmos(0x32),
    ]
}

pub fn now() -> Option<DateTime> {
    // Bounded wait for the update cycle to finish, then two identical
    // reads so a rollover mid-read cannot produce a nonsense time.
    let mut stable = None;
    for _ in 0..100 {
        let mut spins = 0;
        while cmos(0x0a) & 0x80 != 0 {
            spins += 1;
            if spins > 1_000_000 {
                return None;
            }
            core::hint::spin_loop();
        }
        let first = read_raw();
        if cmos(0x0a) & 0x80 != 0 {
            continue;
        }
        let second = read_raw();
        if first == second {
            stable = Some(first);
            break;
        }
    }
    let raw = stable?;
    let status_b = cmos(0x0b);
    let binary = status_b & 0x04 != 0;
    let hour_24 = status_b & 0x02 != 0;
    let decode = |v: u8| -> Option<u8> {
        if binary {
            Some(v)
        } else if v & 0x0f <= 9 && v >> 4 <= 9 {
            Some((v >> 4) * 10 + (v & 0x0f))
        } else {
            None
        }
    };
    let pm = !hour_24 && raw[2] & 0x80 != 0;
    let mut hour = decode(raw[2] & 0x7f)?;
    if !hour_24 {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = match (hour, pm) {
            (12, false) => 0,
            (12, true) => 12,
            (h, true) => h + 12,
            (h, false) => h,
        };
    }
    let century = decode(raw[6])
        .filter(|c| (19..=21).contains(c))
        .unwrap_or(20);
    let t = DateTime {
        second: decode(raw[0])?,
        minute: decode(raw[1])?,
        hour,
        day: decode(raw[3])?,
        month: decode(raw[4])?,
        year: century as u16 * 100 + decode(raw[5])? as u16,
    };
    (t.second < 60
        && t.minute < 60
        && t.hour < 24
        && (1..=31).contains(&t.day)
        && (1..=12).contains(&t.month)
        && (1980..=2107).contains(&t.year))
    .then_some(t)
}
