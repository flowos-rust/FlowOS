//! First real power management: ACPI shutdown and reset.
//!
//! The loader stage takes the RSDP address from the UEFI
//! configuration tables before `ExitBootServices` (main.rs); this
//! module runs after the exit but before our paging exists, walks
//! RSDP -> XSDT/RSDT -> FADT -> DSDT once, and keeps only the few
//! register descriptions and sleep values it verified.  Nothing
//! here points back into firmware tables afterwards, so paging does
//! not have to keep ACPI memory reachable for our sake (the tables
//! still get the read-only mapping the memory map already earned
//! them; we simply never look again).
//!
//! Every table is treated as hostile input, firmware or not: the
//! whole claimed range must lie inside one reserved or ACPI
//! (reclaim/NVS) region of the UEFI memory map, signatures and
//! checksums must match, lengths are capped, entry counts are
//! capped, and a table that fails any of that is skipped rather
//! than half-trusted.  `_S5_` is read from the DSDT's AML with a
//! deliberately narrow parser: a `Name` object called `_S5_` (with
//! an optional root prefix) holding a `Package` whose first two
//! elements are plain integer constants of three bits each, all
//! bounds-checked against the package and the table, and ambiguous
//! duplicates are refused.  That is not an AML interpreter and does
//! not pretend to be one: no battery, no thermal zones, no methods,
//! no `_S3_`, no sleep of any kind beyond S5 power-off.
//!
//! Shutdown writes the verified SLP_TYP values with SLP_EN to the
//! FADT's PM1 control registers -- the real ACPI mechanism, in
//! system I/O or system memory as the FADT says.  There is no
//! QEMU/Bochs magic-port fallback (0x604, 0xB004 and friends): a
//! machine whose ACPI we could not verify gets an honest refusal,
//! not a guess at somebody else's chipset.  Reboot uses the FADT
//! reset register when the FADT says it is supported; only if that
//! is absent or the machine is still alive afterwards does it fall
//! back to the documented 8042 keyboard-controller reset pulse,
//! and the serial log says which path ran.  Hardware-reduced ACPI
//! (no PM1 registers at all) is reported as such, not driven.

use super::{io, ptr, serial, BootInfo, MemoryDescriptor};
use core::arch::asm;

/// One verified ACPI register: system memory (0) or system I/O (1),
/// the two address spaces the FADT fields we use may legally name.
/// PCI-configuration and embedded-controller spaces are refused at
/// parse time rather than approximated.
#[derive(Clone, Copy)]
struct Reg {
    space: u8,
    addr: u64,
    width: u8, // bits: 8, 16 or 32
}

impl Reg {
    fn read(&self) -> u32 {
        unsafe {
            match (self.space, self.width) {
                (1, 8) => io::inb(self.addr as u16) as u32,
                (1, 16) => io::inw(self.addr as u16) as u32,
                (1, _) => io::inl(self.addr as u16),
                (_, 8) => (self.addr as *const u8).read_volatile() as u32,
                (_, 16) => (self.addr as *const u16).read_volatile() as u32,
                _ => (self.addr as *const u32).read_volatile(),
            }
        }
    }

    fn write(&self, value: u32) {
        unsafe {
            match (self.space, self.width) {
                (1, 8) => io::outb(self.addr as u16, value as u8),
                (1, 16) => io::outw(self.addr as u16, value as u16),
                (1, _) => io::outl(self.addr as u16, value),
                (_, 8) => (self.addr as *mut u8).write_volatile(value as u8),
                (_, 16) => (self.addr as *mut u16).write_volatile(value as u16),
                _ => (self.addr as *mut u32).write_volatile(value),
            }
        }
    }
}

/// What the Terminal and the System window may say.  Every field was
/// read out of a checksum-verified table; there is no battery field
/// because no AML battery is read.
#[derive(Clone, Copy)]
pub struct Info {
    pub present: bool,
    pub rsdp_revision: u8,
    pub xsdt: bool,
    pub oem: [u8; 6],
    pub fadt_revision: u8,
    pub dsdt_bytes: u32,
    pub hw_reduced: bool,
    /// (SLP_TYPa, SLP_TYPb) from `_S5_`, when S5 can really run.
    pub s5: Option<(u8, u8)>,
    /// (address space, address) of PM1a control.
    pub pm1a: Option<(u8, u64)>,
    pub pm1b: bool,
    /// (address space, address, value) of the FADT reset register.
    pub reset: Option<(u8, u64, u8)>,
}

const ABSENT: Info = Info {
    present: false,
    rsdp_revision: 0,
    xsdt: false,
    oem: [0; 6],
    fadt_revision: 0,
    dsdt_bytes: 0,
    hw_reduced: false,
    s5: None,
    pm1a: None,
    pm1b: false,
    reset: None,
};

struct State {
    info: Info,
    pm1a: Option<Reg>,
    pm1b: Option<Reg>,
    reset: Option<(Reg, u8)>,
    smi_cmd: u32,
    acpi_enable: u8,
}

static mut STATE: State = State {
    info: ABSENT,
    pm1a: None,
    pm1b: None,
    reset: None,
    smi_cmd: 0,
    acpi_enable: 0,
};

pub fn info() -> Info {
    unsafe { (*ptr::addr_of!(STATE)).info }
}

/// Pages paging must map because a verified ACPI register lives in
/// system memory there.  I/O registers (QEMU and most PCs) need no
/// mapping, and nothing else ACPI-shaped is mapped for us.
pub fn mmio_windows() -> ([(u64, u64); 3], usize) {
    let state = unsafe { &*ptr::addr_of!(STATE) };
    let mut out = [(0u64, 0u64); 3];
    let mut n = 0;
    for reg in [state.pm1a, state.pm1b, state.reset.map(|(r, _)| r)]
        .into_iter()
        .flatten()
    {
        if reg.space == 0 {
            out[n] = (reg.addr & !0xfff, 4096);
            n += 1;
        }
    }
    (out, n)
}

// ---- bounded table access -----------------------------------------------------

/// The claimed range must sit wholly inside one reserved (0), ACPI
/// reclaim (9) or ACPI NVS (10) region of the UEFI map.  ACPI
/// tables have no business in conventional, loader or runtime-code
/// memory, and a pointer into a hole in the map is a firmware bug
/// we decline to follow.
fn range_ok(info: &BootInfo, start: u64, len: u64) -> bool {
    let Some(end) = start.checked_add(len) else {
        return false;
    };
    if start < 4096 || len == 0 || end > 1 << 48 || info.descriptor_size == 0 {
        return false;
    }
    let entries = info.map_size / info.descriptor_size;
    for i in 0..entries {
        let d = unsafe {
            &*((info.map as usize + i * info.descriptor_size) as *const MemoryDescriptor)
        };
        if matches!(d.kind, 0 | 9 | 10)
            && start >= d.physical_start
            && end <= d.physical_start + d.pages * 4096
        {
            return true;
        }
    }
    false
}

fn bytes(info: &BootInfo, start: u64, len: u64) -> Option<&'static [u8]> {
    range_ok(info, start, len)
        .then(|| unsafe { core::slice::from_raw_parts(start as *const u8, len as usize) })
}

fn checksum_ok(b: &[u8]) -> bool {
    b.iter().fold(0u8, |sum, &x| sum.wrapping_add(x)) == 0
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(raw)
}

/// A standard ACPI table: signature, capped length inside the map,
/// and a checksum over exactly the claimed bytes.
fn table(info: &BootInfo, addr: u64, signature: &[u8; 4], max: u64) -> Option<&'static [u8]> {
    let head = bytes(info, addr, 36)?;
    if &head[..4] != signature {
        return None;
    }
    let len = u32_at(head, 4) as u64;
    if !(36..=max).contains(&len) {
        return None;
    }
    let full = bytes(info, addr, len)?;
    checksum_ok(full).then_some(full)
}

/// A 12-byte Generic Address Structure, or nothing.  Bit offset
/// must be zero and the width a real access size: PM1 control and
/// the reset register are never bitfields.
fn gas(b: &[u8], at: usize) -> Option<Reg> {
    let (space, width, offset) = (b[at], b[at + 1], b[at + 2]);
    let addr = u64_at(b, at + 4);
    if space > 1 || offset != 0 || !matches!(width, 8 | 16 | 32) || addr == 0 {
        return None;
    }
    let size = (width / 8) as u64;
    if space == 1 && addr + size > 0x1_0000 {
        return None;
    }
    if space == 0 && (addr % size != 0 || addr >= 1 << 48) {
        return None;
    }
    Some(Reg { space, addr, width })
}

fn legacy_port(port: u32) -> Option<Reg> {
    (port != 0 && port < 0x1_0000).then_some(Reg {
        space: 1,
        addr: port as u64,
        width: 16,
    })
}

// ---- _S5_ in AML, narrowly ----------------------------------------------------

/// One AML integer constant at `at`, bounded by `end`: the value
/// and the offset just past it.  Anything that is not a literal --
/// a name, a method call, an expression -- is refused, which is
/// the point: `_S5_` is data in every firmware we may drive, and
/// evaluating code to learn how to power off is out of scope.
fn aml_integer(b: &[u8], at: usize, end: usize) -> Option<(u64, usize)> {
    let op = *b.get(at)?;
    let (value, next) = match op {
        0x00 => (0, at + 1), // ZeroOp
        0x01 => (1, at + 1), // OneOp
        0x0a => (*b.get(at + 1)? as u64, at + 2),
        0x0b if at + 3 <= end => (u16_at(b, at + 1) as u64, at + 3),
        0x0c if at + 5 <= end => (u32_at(b, at + 1) as u64, at + 5),
        0x0e if at + 9 <= end => (u64_at(b, at + 1), at + 9),
        _ => return None,
    };
    (next <= end).then_some((value, next))
}

/// AML PkgLength: the length it claims (counting its own bytes)
/// and the offset of the first byte after it.
fn aml_pkg_length(b: &[u8], at: usize) -> Option<(usize, usize)> {
    let first = *b.get(at)?;
    let follow = (first >> 6) as usize;
    if at + 1 + follow > b.len() {
        return None;
    }
    let len = if follow == 0 {
        (first & 0x3f) as usize
    } else {
        let mut len = (first & 0x0f) as usize;
        for i in 0..follow {
            len |= (b[at + 1 + i] as usize) << (4 + i * 8);
        }
        len
    };
    (len >= 1 + follow).then_some((len, at + 1 + follow))
}

/// The `_S5_` sleep types, if the DSDT holds exactly one readable
/// answer.  Only `Name (_S5_, Package (..) { a, b, .. })` counts,
/// with an optional `\` root prefix; a second, different answer
/// makes the whole thing ambiguous and refused.
fn s5_types(dsdt: &[u8]) -> Option<(u8, u8)> {
    let mut found: Option<(u8, u8)> = None;
    let mut at = 36; // past the table header; AML starts here
    while at + 6 <= dsdt.len() {
        if dsdt[at] != 0x08 {
            at += 1; // not NameOp
            continue;
        }
        let mut name = at + 1;
        if dsdt.get(name) == Some(&0x5c) {
            name += 1; // RootChar
        }
        if dsdt.get(name..name + 4) != Some(b"_S5_") {
            at += 1;
            continue;
        }
        let parsed = (|| -> Option<(u8, u8)> {
            let package = name + 4;
            if dsdt.get(package) != Some(&0x12) {
                return None; // not PackageOp
            }
            let (len, body) = aml_pkg_length(dsdt, package + 1)?;
            let end = package + 1 + len;
            if end > dsdt.len() || body >= end {
                return None;
            }
            let elements = dsdt[body];
            if !(2..=8).contains(&elements) {
                return None;
            }
            let (a, next) = aml_integer(dsdt, body + 1, end)?;
            let (b, _) = aml_integer(dsdt, next, end)?;
            // SLP_TYP is three bits; wider is not a sleep type.
            (a <= 7 && b <= 7).then_some((a as u8, b as u8))
        })();
        if let Some(types) = parsed {
            match found {
                None => found = Some(types),
                Some(earlier) if earlier == types => {}
                Some(_) => return None, // two answers: trust neither
            }
        }
        at += 1;
    }
    found
}

// ---- bring-up -----------------------------------------------------------------

fn find_fadt(info: &BootInfo, root: u64, xsdt: bool) -> Option<&'static [u8]> {
    let root = table(info, root, if xsdt { b"XSDT" } else { b"RSDT" }, 64 * 1024)?;
    let width = if xsdt { 8 } else { 4 };
    let body = root.len() - 36;
    if body % width != 0 || body / width > 256 {
        return None;
    }
    for i in 0..body / width {
        let at = 36 + i * width;
        let addr = if xsdt {
            u64_at(root, at)
        } else {
            u32_at(root, at) as u64
        };
        // A bad neighbour does not poison the FADT, and a FACP that
        // fails its own checks is simply not the FADT.
        if let Some(fadt) = table(info, addr, b"FACP", 4096) {
            return (fadt.len() >= 116).then_some(fadt);
        }
    }
    None
}

/// Parse ACPI once, before paging.  Absence or any failed check
/// leaves power management honestly unavailable; the desktop boots
/// either way.
pub fn init(info: &BootInfo) {
    if info.acpi_rsdp == 0 {
        serial::write(b"POWER no ACPI RSDP in the UEFI configuration tables\n");
        return;
    }
    let Some(head) = bytes(info, info.acpi_rsdp, 20) else {
        serial::write(b"POWER RSDP outside reserved/ACPI memory, refused\n");
        return;
    };
    if &head[..8] != b"RSD PTR " || !checksum_ok(head) {
        serial::write(b"POWER RSDP signature or checksum failed, refused\n");
        return;
    }
    let revision = head[15];
    let mut oem = [0u8; 6];
    oem.copy_from_slice(&head[9..15]);
    let rsdt = u32_at(head, 16) as u64;
    let mut xsdt_addr = 0u64;
    if revision >= 2 {
        // The ACPI 2.0+ RSDP is longer and carries its own length
        // and a checksum over all of it; both must hold before the
        // XSDT address inside is believed.
        let Some(mid) = bytes(info, info.acpi_rsdp, 36) else {
            serial::write(b"POWER short ACPI 2.0 RSDP, refused\n");
            return;
        };
        let len = u32_at(mid, 20) as u64;
        let Some(full) = (36..=4096)
            .contains(&len)
            .then(|| bytes(info, info.acpi_rsdp, len))
            .flatten()
        else {
            serial::write(b"POWER RSDP length outside bounds, refused\n");
            return;
        };
        if !checksum_ok(full) {
            serial::write(b"POWER RSDP extended checksum failed, refused\n");
            return;
        }
        xsdt_addr = u64_at(full, 24);
    }
    let (fadt, xsdt) = match (xsdt_addr != 0)
        .then(|| find_fadt(info, xsdt_addr, true))
        .flatten()
    {
        Some(fadt) => (fadt, true),
        None => match find_fadt(info, rsdt, false) {
            Some(fadt) => (fadt, false),
            None => {
                serial::write(b"POWER no verified FADT behind the RSDP\n");
                return;
            }
        },
    };

    let flags = u32_at(fadt, 112);
    let hw_reduced = flags & (1 << 20) != 0;
    // Extended (GAS) registers win when the FADT is new enough to
    // hold them and they parse; the legacy I/O ports are the ACPI
    // 1.0 truth and QEMU's.  PM1 control is 16 bits either way.
    let extended = |at: usize| -> Option<Reg> {
        (fadt.len() >= at + 12)
            .then(|| gas(fadt, at))
            .flatten()
            .filter(|r| r.width == 16)
    };
    let (mut pm1a, mut pm1b) = (None, None);
    if !hw_reduced {
        pm1a = extended(172).or_else(|| {
            (fadt[89] == 2)
                .then(|| legacy_port(u32_at(fadt, 64)))
                .flatten()
        });
        pm1b = extended(184).or_else(|| {
            (fadt[89] == 2)
                .then(|| legacy_port(u32_at(fadt, 68)))
                .flatten()
        });
    }
    let reset = (flags & (1 << 10) != 0 && fadt.len() >= 129)
        .then(|| gas(fadt, 116).map(|reg| (reg, fadt[128])))
        .flatten();

    // X_DSDT when present and in bounds, else the 32-bit field.
    let dsdt_addr = if fadt.len() >= 148 && u64_at(fadt, 140) != 0 {
        u64_at(fadt, 140)
    } else {
        u32_at(fadt, 40) as u64
    };
    let dsdt = table(info, dsdt_addr, b"DSDT", 4 * 1024 * 1024);
    let s5 = dsdt
        .and_then(s5_types)
        .filter(|_| pm1a.is_some() && !hw_reduced);

    let found = Info {
        present: true,
        rsdp_revision: revision,
        xsdt,
        oem,
        fadt_revision: fadt[8],
        dsdt_bytes: dsdt.map_or(0, |d| d.len() as u32),
        hw_reduced,
        s5,
        pm1a: pm1a.map(|r| (r.space, r.addr)),
        pm1b: pm1b.is_some(),
        reset: reset.map(|(r, value)| (r.space, r.addr, value)),
    };
    unsafe {
        *ptr::addr_of_mut!(STATE) = State {
            info: found,
            pm1a,
            pm1b,
            reset,
            smi_cmd: u32_at(fadt, 48),
            acpi_enable: fadt[52],
        };
    }
    serial::write(b"POWER ACPI RSDP rev=");
    serial::num(revision as u64);
    serial::write(if xsdt { b" XSDT" } else { b" RSDT" });
    serial::write(b" OEM=");
    serial::write(&oem);
    serial::write(b" FADT rev=");
    serial::num(fadt[8] as u64);
    serial::write(b" DSDT bytes=");
    serial::num(found.dsdt_bytes as u64);
    match (s5, pm1a) {
        (Some((a, b)), Some(reg)) => {
            serial::write(b" S5 typA=");
            serial::num(a as u64);
            serial::write(b" typB=");
            serial::num(b as u64);
            serial::write(if reg.space == 1 {
                b" PM1a IO "
            } else {
                b" PM1a MEM "
            });
            serial::num(reg.addr);
        }
        _ => serial::write(b" S5 unavailable"),
    }
    match reset {
        Some((reg, value)) => {
            serial::write(if reg.space == 1 {
                b" reset IO "
            } else {
                b" reset MEM "
            });
            serial::num(reg.addr);
            serial::write(b" value=");
            serial::num(value as u64);
        }
        None => serial::write(b" no FADT reset register"),
    }
    serial::write(b"\n");
}

// ---- the two actions ------------------------------------------------------------

/// Roughly a second of port-0x80 delays with interrupts off: long
/// enough for real hardware to act, bounded so a machine that
/// ignores us gets its desktop back with an error instead of a hang.
fn wait_a_while() {
    for _ in 0..1_000_000 {
        unsafe { io::wait() };
    }
}

/// ACPI mode is usually already on under UEFI (SCI_EN set).  If it
/// is not and the FADT names an SMI command, ask once and wait a
/// bounded while; a PM1 write in legacy mode would do nothing.
fn ensure_acpi_enabled(state: &State, pm1a: Reg) {
    if pm1a.read() & 1 != 0 || state.smi_cmd == 0 || state.smi_cmd >= 0x1_0000 {
        return;
    }
    if state.acpi_enable == 0 {
        return;
    }
    unsafe { io::outb(state.smi_cmd as u16, state.acpi_enable) };
    for _ in 0..100_000 {
        if pm1a.read() & 1 != 0 {
            return;
        }
        unsafe { io::wait() };
    }
}

/// Real ACPI S5.  On success this never returns; the error is for
/// the machine still being alive to hear it.
pub fn shutdown() -> Result<(), &'static str> {
    let state = unsafe { &*ptr::addr_of!(STATE) };
    let (Some((typ_a, typ_b)), Some(pm1a)) = (state.info.s5, state.pm1a) else {
        return Err("shutdown: no verified ACPI S5 on this machine");
    };
    ensure_acpi_enabled(state, pm1a);
    serial::write(b"POWER ACPI S5 shutdown: PM1a=");
    serial::num(pm1a.addr);
    serial::write(b" typA=");
    serial::num(typ_a as u64);
    serial::write(b" typB=");
    serial::num(typ_b as u64);
    serial::write(if state.pm1b.is_some() {
        b" (PM1b first)\n"
    } else {
        b" (no PM1b)\n"
    });
    unsafe { asm!("cli", options(nomem, nostack)) };
    // SLP_TYP in bits 12:10, SLP_EN bit 13, SCI_EN kept as found.
    // PM1b first where it exists, so the PM1a write is the one that
    // can complete the pair.
    if let Some(pm1b) = state.pm1b {
        pm1b.write((pm1b.read() & 1) | (typ_b as u32) << 10 | 1 << 13);
    }
    pm1a.write((pm1a.read() & 1) | (typ_a as u32) << 10 | 1 << 13);
    wait_a_while();
    unsafe { asm!("sti", options(nomem, nostack)) };
    Err("shutdown: ACPI S5 was written but power stayed on")
}

/// The FADT reset register first; the 8042 pulse only as a logged
/// fallback.  On success this never returns.
pub fn reboot() -> Result<(), &'static str> {
    let state = unsafe { &*ptr::addr_of!(STATE) };
    unsafe { asm!("cli", options(nomem, nostack)) };
    if let Some((reg, value)) = state.reset {
        serial::write(b"POWER reboot via FADT reset register addr=");
        serial::num(reg.addr);
        serial::write(b" value=");
        serial::num(value as u64);
        serial::write(b"\n");
        reg.write(value as u32);
        wait_a_while();
        serial::write(b"POWER FADT reset did not take; 8042 fallback\n");
    } else {
        serial::write(b"POWER reboot: no FADT reset register; 8042 fallback\n");
    }
    // Wait for the 8042 input buffer, then pulse the CPU reset line.
    // Bounded: a machine with no 8042 (QEMU i8042=off) must not hang.
    for _ in 0..100_000 {
        if unsafe { io::inb(0x64) } & 2 == 0 {
            break;
        }
        unsafe { io::wait() };
    }
    unsafe { io::outb(0x64, 0xfe) };
    wait_a_while();
    unsafe { asm!("sti", options(nomem, nostack)) };
    Err("reboot: neither reset path took effect")
}
