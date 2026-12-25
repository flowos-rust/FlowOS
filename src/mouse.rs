//! A PS/2 mouse driver, written from the controller's public behaviour.
//!
//! Plenty of firmware (the OVMF build we test with included) ships no
//! mouse driver at all, so the UEFI pointer protocols alone leave the
//! desktop without a pointer. This talks to the 8042 controller
//! directly: enable the auxiliary port, ask the mouse to report, then
//! poll three-byte packets. Keyboard bytes are left exactly where they
//! are -- only bytes the controller flags as auxiliary are read -- so
//! the firmware keyboard keeps working beside us.

const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
const COMMAND: u16 = 0x64;

const OUTPUT_FULL: u8 = 0x01;
const INPUT_FULL: u8 = 0x02;
const AUX_DATA: u8 = 0x20;

unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe {
        core::arch::asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack));
    }
    value
}

unsafe fn outb(port: u16, value: u8) {
    unsafe {
        core::arch::asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack));
    }
}

fn wait_writable() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(STATUS) } & INPUT_FULL == 0 {
            return true;
        }
    }
    false
}

fn command(cmd: u8) {
    if wait_writable() {
        unsafe { outb(COMMAND, cmd) };
    }
}

fn write_data(value: u8) {
    if wait_writable() {
        unsafe { outb(DATA, value) };
    }
}

/// Read a byte the controller is offering, with a bounded wait.
fn read_byte() -> Option<u8> {
    for _ in 0..100_000 {
        if unsafe { inb(STATUS) } & OUTPUT_FULL != 0 {
            return Some(unsafe { inb(DATA) });
        }
    }
    None
}

/// Send a command to the mouse itself and expect its 0xFA acknowledgement.
fn mouse_command(cmd: u8) -> bool {
    command(0xd4); // next data byte goes to the auxiliary device
    write_data(cmd);
    read_byte() == Some(0xfa)
}

pub struct Ps2Mouse {
    pub present: bool,
    packet: [u8; 3],
    index: usize,
}

impl Ps2Mouse {
    pub fn init() -> Self {
        let mut mouse = Ps2Mouse {
            present: false,
            packet: [0; 3],
            index: 0,
        };
        command(0xa8); // enable the auxiliary port
        command(0x20); // read the controller configuration
        let Some(config) = read_byte() else {
            return mouse;
        };
        // Mouse clock on (bit 5 clear), no IRQ12 (bit 1 clear): we poll.
        command(0x60);
        write_data(config & !0x22);
        // Defaults, then start reporting. No acknowledgement, no mouse.
        mouse.present = mouse_command(0xf6) && mouse_command(0xf4);
        mouse
    }

    /// One movement packet if a whole one is waiting:
    /// (dx, dy in screen direction, left button).
    pub fn poll(&mut self) -> Option<(i32, i32, bool)> {
        if !self.present {
            return None;
        }
        loop {
            let status = unsafe { inb(STATUS) };
            if status & OUTPUT_FULL == 0 || status & AUX_DATA == 0 {
                return None; // nothing, or a keyboard byte that is not ours
            }
            let byte = unsafe { inb(DATA) };
            if self.index == 0 && byte & 0x08 == 0 {
                continue; // out of sync; packet headers always set bit 3
            }
            self.packet[self.index] = byte;
            self.index += 1;
            if self.index == 3 {
                self.index = 0;
                let (flags, dx, dy) = (self.packet[0], self.packet[1], self.packet[2]);
                let dx = dx as i32 - (((flags as i32) << 4) & 0x100);
                let dy = dy as i32 - (((flags as i32) << 3) & 0x100);
                return Some((dx, -dy, flags & 0x01 != 0));
            }
        }
    }
}
