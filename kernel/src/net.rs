//! A small, real IPv4 network stack on an Intel e1000.
//!
//! The driver is for the legacy 82540/82541/82544/82545/82546/82547
//! register layout -- QEMU's 82540EM (8086:100e) first of all -- and
//! deliberately not for the later e1000e parts, whose rings and
//! EEPROM access differ in ways that should not be guessed at.  It is
//! polling only: the PCI interrupt is disabled, the card's interrupt
//! mask is clear, and every wait is bounded.  On top of the rings sit
//! Ethernet, ARP with a small expiring cache, IPv4, ICMP echo, UDP,
//! a real DHCP discover/offer/request/ack exchange with lease timers,
//! DNS A lookups including TCP retry on truncation, one blocking
//! bidirectional TCP client stream, and plain
//! HTTP/1.1 and verified HTTPS (https.rs) GETs on top of it.  Checksums are computed on the way out and verified on
//! the way in, and every length a packet claims is checked against
//! the bytes actually received before any of it is trusted.
//!
//! What is NOT here, plainly: listening sockets, congestion
//! control, window scaling, SACK, out-of-order reassembly,
//! IPv6, VLAN tags, multicast,
//! fragmented IPv4 (incoming fragments are dropped, not reassembled,
//! and we never send anything large enough to fragment), and network
//! interrupts. Cable reconnect does
//! run a fresh, nonblocking DHCP exchange. If DHCP fails the address stays
//! zero; nothing here invents an IP address to look connected.
//!
//! Concurrency is as simple as the rest of the kernel: one CPU, the
//! interrupt handlers never touch this module, and calls come from
//! boot and the UI task.  A single atomic claim still guards the
//! rings, so if some other task calls `poll` while a ping is waiting,
//! it gets turned away instead of interleaving descriptor work.  No
//! operation holds interrupts off: `ping` and `dns_lookup` need the
//! timer ticking to know when to give up, and a lock the scheduler
//! could sleep on would be a lie at this stage.

use super::{account, https, io, ptr, rtc, serial, x509, Frames, PAGE, TICKS};
use core::sync::atomic::{fence, AtomicBool, Ordering};

const RX_COUNT: usize = 32;
const TX_COUNT: usize = 16;
const BUFFER: usize = 2048; // the e1000's default receive buffer size
const MAX_FRAME: usize = 1514; // Ethernet without the stripped CRC
const MAX_IP: usize = 1500;
const BROADCAST_MAC: [u8; 6] = [0xff; 6];
const BROADCAST_IP: [u8; 4] = [0xff; 4];

/// PCI device ids that share the legacy register layout used here:
/// 82544GC, 82540EM/EP, 82545EM, 82546EB, 82541EI/ER and 82547EI,
/// copper and fibre variants included.
const DEVICES: [u16; 14] = [
    0x100c, 0x100d, 0x100e, 0x100f, 0x1010, 0x1011, 0x1012, 0x1013, 0x1014, 0x1015, 0x1016, 0x1017,
    0x1019, 0x101a,
];

// ---- PCI --------------------------------------------------------------------
//
// storage.rs keeps its own PCI helpers private, and rightly so: two
// twenty-line copies of the 0xcf8/0xcfc dance are cheaper than a
// shared module neither driver can change without the other.  If a
// third PCI driver arrives, that is the moment to merge them.

#[derive(Clone, Copy)]
#[allow(dead_code)] // PCI identity is logged at discovery and kept for diagnosis
pub struct Device {
    pub mmio: u64,
    pub mmio_bytes: u64,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub device_id: u16,
}

fn pci_read(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | (offset as u32 & 0xfc);
    unsafe {
        io::outl(0xcf8, address);
        io::inl(0xcfc)
    }
}

fn pci_write(bus: u8, device: u8, function: u8, offset: u8, value: u32) {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | (offset as u32 & 0xfc);
    unsafe {
        io::outl(0xcf8, address);
        io::outl(0xcfc, value);
    }
}

/// Read BAR0, size it the way PCI requires (all ones in, mask out,
/// with memory decoding off meanwhile), put it back exactly as found,
/// and only then enable memory space and bus mastering.  The
/// interrupt-disable bit is set too: this is a polling driver, and an
/// interrupt nobody handles would be worse than none.
fn bar0(bus: u8, device: u8, function: u8) -> Option<(u64, u64)> {
    let low = pci_read(bus, device, function, 0x10);
    if low & 1 != 0 {
        return None; // an I/O BAR is not the register window
    }
    let kind = (low >> 1) & 3;
    if kind != 0 && kind != 2 {
        return None; // only 32-bit and 64-bit memory BARs exist here
    }
    let wide = kind == 2;
    let high = if wide {
        pci_read(bus, device, function, 0x14)
    } else {
        0
    };
    let base = ((high as u64) << 32) | (low & !0xf) as u64;
    if base == 0 {
        return None;
    }
    // The top half of 0x04 is status, with write-one-to-clear bits;
    // never write back what we read there.
    let command = pci_read(bus, device, function, 0x04) & 0xffff;
    pci_write(
        bus,
        device,
        function,
        0x04,
        command & !((1 << 1) | (1 << 2)),
    );
    pci_write(bus, device, function, 0x10, u32::MAX);
    if wide {
        pci_write(bus, device, function, 0x14, u32::MAX);
    }
    let size_low = pci_read(bus, device, function, 0x10);
    let size_high = if wide {
        pci_read(bus, device, function, 0x14)
    } else {
        0
    };
    if wide {
        pci_write(bus, device, function, 0x14, high);
    }
    pci_write(bus, device, function, 0x10, low);
    let bytes = if wide {
        let mask = ((size_high as u64) << 32) | (size_low & !0xf) as u64;
        if mask == 0 {
            0
        } else {
            (!mask).wrapping_add(1)
        }
    } else {
        let mask = size_low & !0xf;
        if mask == 0 {
            0
        } else {
            (!mask).wrapping_add(1) as u64
        }
    };
    // The registers used here end below 0x5500 and a real e1000
    // window is 128 KiB; anything outside this range is not a card
    // this driver understands, whatever its id said.
    if !(0x8000..=16 * 1024 * 1024).contains(&bytes)
        || !bytes.is_power_of_two()
        || base % bytes != 0
    {
        pci_write(bus, device, function, 0x04, command);
        return None;
    }
    pci_write(
        bus,
        device,
        function,
        0x04,
        command | (1 << 1) | (1 << 2) | (1 << 10),
    );
    Some((base, bytes))
}

/// Scan PCI configuration space through port I/O.  This runs before
/// paging is activated, so the caller can map exactly the MMIO window
/// found here -- uncached, and nothing else -- into the kernel
/// tables.  Nothing in this function touches the card's registers.
/// The first supported card wins; a second one would need a second
/// stack, which is not a thing Flow OS pretends to have.
pub fn discover() -> Option<Device> {
    for bus in 0..=255u16 {
        for device in 0..32u8 {
            if pci_read(bus as u8, device, 0, 0) & 0xffff == 0xffff {
                continue;
            }
            let header = (pci_read(bus as u8, device, 0, 0x0c) >> 16) as u8;
            let functions = if header & 0x80 != 0 { 8 } else { 1 };
            for function in 0..functions {
                let id = pci_read(bus as u8, device, function, 0);
                let device_id = (id >> 16) as u16;
                if id & 0xffff != 0x8086 || !DEVICES.contains(&device_id) {
                    continue;
                }
                let Some((mmio, mmio_bytes)) = bar0(bus as u8, device, function) else {
                    serial::write(b"NET e1000 with an unusable BAR0, skipped\n");
                    continue;
                };
                serial::write(b"PCI e1000 at ");
                serial::num(bus as u64);
                serial::write(b":");
                serial::num(device as u64);
                serial::write(b".");
                serial::num(function as u64);
                serial::write(b" MMIO=");
                serial::num(mmio);
                serial::write(b" bytes=");
                serial::num(mmio_bytes);
                serial::write(b"\n");
                return Some(Device {
                    mmio,
                    mmio_bytes,
                    bus: bus as u8,
                    device,
                    function,
                    device_id,
                });
            }
        }
    }
    serial::write(b"NET no Intel e1000 found\n");
    None
}

// ---- the card ---------------------------------------------------------------

const CTRL: u64 = 0x0000;
const STATUS: u64 = 0x0008;
const EERD: u64 = 0x0014;
const ICR: u64 = 0x00c0;
const IMC: u64 = 0x00d8;
const RCTL: u64 = 0x0100;
const TCTL: u64 = 0x0400;
const TIPG: u64 = 0x0410;
const RDBAL: u64 = 0x2800;
const RDLEN: u64 = 0x2808;
const RDH: u64 = 0x2810;
const RDT: u64 = 0x2818;
const TDBAL: u64 = 0x3800;
const TDLEN: u64 = 0x3808;
const TDH: u64 = 0x3810;
const TDT: u64 = 0x3818;
const MTA: u64 = 0x5200;
const RAL: u64 = 0x5400;

const CTRL_LRST: u32 = 1 << 3;
const CTRL_ASDE: u32 = 1 << 5;
const CTRL_SLU: u32 = 1 << 6;
const CTRL_RST: u32 = 1 << 26;
const STATUS_LU: u32 = 1 << 1;
const ICR_LINK_CHANGE: u32 = 1 << 2;

// Receive: enabled, broadcast accepted, CRC stripped, 2048-byte
// buffers.  No promiscuous bits, no long packets, no loopback: the
// hardware filter is the first length check, not an inconvenience.
const RCTL_VALUE: u32 = (1 << 1) | (1 << 15) | (1 << 26);
// Transmit: enabled, short packets padded by the card, the collision
// threshold and distance Intel recommends for full duplex.
const TCTL_VALUE: u32 = (1 << 1) | (1 << 3) | (15 << 4) | (64 << 12);
const TIPG_VALUE: u32 = 10 | (8 << 10) | (6 << 20);

const DESC_DD: u8 = 1 << 0;
const RX_EOP: u8 = 1 << 1;
const TX_CMD: u8 = (1 << 0) | (1 << 1) | (1 << 3); // end of packet, FCS, report status

fn reg(address: u64) -> u32 {
    unsafe { (address as *const u32).read_volatile() }
}

fn set_reg(address: u64, value: u32) {
    unsafe { (address as *mut u32).write_volatile(value) }
}

/// Descriptor fields are shared with the card, so they are read and
/// written volatile, one field at a time, never through a struct
/// reference the compiler could cache or tear.
fn rd8(address: u64) -> u8 {
    unsafe { (address as *const u8).read_volatile() }
}
fn rd16(address: u64) -> u16 {
    unsafe { (address as *const u16).read_volatile() }
}
fn wr8(address: u64, value: u8) {
    unsafe { (address as *mut u8).write_volatile(value) }
}
fn wr16(address: u64, value: u16) {
    unsafe { (address as *mut u16).write_volatile(value) }
}
fn wr64(address: u64, value: u64) {
    unsafe { (address as *mut u64).write_volatile(value) }
}

#[derive(Clone, Copy)]
struct ArpEntry {
    ip: [u8; 4],
    mac: [u8; 6],
    learned: u64, // timer ticks; entries older than a minute expire
}

const NO_ENTRY: ArpEntry = ArpEntry {
    ip: [0; 4],
    mac: [0; 6],
    learned: 0,
};

struct Net {
    present: bool,
    mmio: u64,
    mac: [u8; 6],
    ip: [u8; 4],
    mask: [u8; 4],
    gateway: [u8; 4],
    dns: [u8; 4],
    dhcp: bool,
    /// Who acked the lease, and where the card sits: Settings shows
    /// the card that was found, not a generic "Ethernet".
    dhcp_server: [u8; 4],
    bus: u8,
    device: u8,
    function: u8,
    device_id: u16,
    rx_ring: u64,
    tx_ring: u64,
    rx_buffers: u64,
    tx_buffers: u64,
    rx_next: usize,
    tx_next: usize,
    rx: u64,
    tx: u64,
    arp: [ArpEntry; 8],
    arp_next: usize,
    ip_id: u16,
    icmp_seq: u16,
    queries: u16,
    carrier: bool,
    recovery: DhcpRecovery,
    dhcp_sequence: u32,
    lease_clock: Option<LeaseClock>,
    retries: u8,
}

static mut STATE: Net = Net {
    present: false,
    mmio: 0,
    mac: [0; 6],
    ip: [0; 4],
    mask: [0; 4],
    gateway: [0; 4],
    dns: [0; 4],
    dhcp: false,
    dhcp_server: [0; 4],
    bus: 0,
    device: 0,
    function: 0,
    device_id: 0,
    rx_ring: 0,
    tx_ring: 0,
    rx_buffers: 0,
    tx_buffers: 0,
    rx_next: 0,
    tx_next: 0,
    rx: 0,
    tx: 0,
    arp: [NO_ENTRY; 8],
    arp_next: 0,
    ip_id: 0,
    icmp_seq: 0,
    queries: 0,
    carrier: false,
    recovery: DhcpRecovery::Idle,
    dhcp_sequence: 0,
    lease_clock: None,
    retries: 0,
};

fn state() -> &'static mut Net {
    unsafe { &mut *ptr::addr_of_mut!(STATE) }
}

static CLAIMED: AtomicBool = AtomicBool::new(false);

struct Claim;

impl Drop for Claim {
    fn drop(&mut self) {
        CLAIMED.store(false, Ordering::SeqCst);
    }
}

/// One ring user at a time.  Failing to claim is a normal outcome,
/// not a wait: nothing here may sleep with the timer as its only
/// way out.
fn claim() -> Option<Claim> {
    if CLAIMED.swap(true, Ordering::SeqCst) {
        None
    } else {
        Some(Claim)
    }
}

fn ticks() -> u64 {
    TICKS.load(Ordering::SeqCst)
}

fn log_mac(mac: [u8; 6]) {
    for (i, byte) in mac.iter().enumerate() {
        if i > 0 {
            serial::write(b":");
        }
        let digits = b"0123456789abcdef";
        serial::write(&[digits[(byte >> 4) as usize], digits[(byte & 0xf) as usize]]);
    }
}

fn log_ip(ip: [u8; 4]) {
    for (i, byte) in ip.iter().enumerate() {
        if i > 0 {
            serial::write(b".");
        }
        serial::num(*byte as u64);
    }
}

fn valid_mac(mac: [u8; 6]) -> bool {
    mac != [0; 6] && mac != BROADCAST_MAC && mac[0] & 1 == 0
}

/// One EEPROM word through EERD: start bit, address, then poll the
/// done bit.  Bounded, because a card without a readable EEPROM
/// should cost a fallback, not the boot.
fn eeprom_word(mmio: u64, address: u16) -> Option<u16> {
    set_reg(mmio + EERD, 1 | ((address as u32) << 8));
    for _ in 0..100_000 {
        let value = reg(mmio + EERD);
        if value & (1 << 4) != 0 {
            return Some((value >> 16) as u16);
        }
        core::hint::spin_loop();
    }
    None
}

/// The station address, from RAL/RAH when the card says it is valid
/// (firmware and the card's own power-on load usually see to that),
/// otherwise from the first three EEPROM words.  Read before the
/// reset, so a card that clears its registers cannot lose it.
fn read_mac(mmio: u64) -> Option<[u8; 6]> {
    let low = reg(mmio + RAL).to_le_bytes();
    let high = reg(mmio + RAL + 4);
    let loaded = [
        low[0],
        low[1],
        low[2],
        low[3],
        high as u8,
        (high >> 8) as u8,
    ];
    if high & (1 << 31) != 0 && valid_mac(loaded) {
        return Some(loaded);
    }
    let mut mac = [0u8; 6];
    for word in 0..3 {
        let value = eeprom_word(mmio, word as u16)?;
        mac[word * 2] = value as u8;
        mac[word * 2 + 1] = (value >> 8) as u8;
    }
    if valid_mac(mac) {
        Some(mac)
    } else if valid_mac(loaded) {
        Some(loaded) // present but unflagged beats an invented address
    } else {
        None
    }
}

/// Bring the card up and ask DHCP for an address.  Interrupts may
/// still be off, so every wait in here and in the DHCP exchange is a
/// bounded spin, never the timer.  Absence and failure are ordinary
/// outcomes with a serial line each; this function does not panic,
/// and a failed lease leaves the address honestly zero.
pub fn init(device: Option<Device>, frames: &mut Frames) {
    let Some(device) = device else {
        return; // discover already said so
    };
    let Some(_claim) = claim() else {
        return;
    };
    let n = state();
    if n.present {
        return;
    }
    // One page of descriptors (both rings, page aligned as the card
    // likes), then the buffers.  Conventional memory is identity
    // mapped, so these addresses are the DMA addresses as they stand.
    let (Some(rings), Some(rx_buffers), Some(tx_buffers)) = (
        frames.alloc(1),
        frames.alloc((RX_COUNT * BUFFER) as u64 / PAGE),
        frames.alloc((TX_COUNT * BUFFER) as u64 / PAGE),
    ) else {
        serial::write(b"NET no frames for the e1000 rings\n");
        return;
    };
    unsafe {
        ptr::write_bytes(rings as *mut u8, 0, PAGE as usize);
        ptr::write_bytes(rx_buffers as *mut u8, 0, RX_COUNT * BUFFER);
        ptr::write_bytes(tx_buffers as *mut u8, 0, TX_COUNT * BUFFER);
    }
    let mmio = device.mmio;
    let Some(mac) = read_mac(mmio) else {
        serial::write(b"NET e1000 has no readable MAC address\n");
        return;
    };

    // Quiet the card, reset it, and wait for the reset bit to clear
    // itself.  A card that never comes back is left alone.
    set_reg(mmio + IMC, u32::MAX);
    set_reg(mmio + RCTL, 0);
    set_reg(mmio + TCTL, 0);
    set_reg(mmio + CTRL, reg(mmio + CTRL) | CTRL_RST);
    let mut reset = false;
    for _ in 0..1_000_000 {
        if reg(mmio + CTRL) & CTRL_RST == 0 {
            reset = true;
            break;
        }
        core::hint::spin_loop();
    }
    if !reset {
        serial::write(b"NET e1000 reset never finished\n");
        return;
    }
    set_reg(mmio + IMC, u32::MAX);
    let _ = reg(mmio + ICR); // clear anything the reset latched
                             // Set the link up and let the PHY pick its speed.
    set_reg(
        mmio + CTRL,
        (reg(mmio + CTRL) | CTRL_SLU | CTRL_ASDE) & !CTRL_LRST,
    );

    // Our address in slot 0, nothing in the other fifteen, and an
    // empty multicast table: unicast and broadcast only, whatever
    // firmware had been listening to.
    for i in 0..16u64 {
        set_reg(mmio + RAL + i * 8, 0);
        set_reg(mmio + RAL + i * 8 + 4, 0);
    }
    set_reg(
        mmio + RAL,
        u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]),
    );
    set_reg(
        mmio + RAL + 4,
        mac[4] as u32 | ((mac[5] as u32) << 8) | (1 << 31),
    );
    for i in 0..128u64 {
        set_reg(mmio + MTA + i * 4, 0);
    }

    n.mmio = mmio;
    n.bus = device.bus;
    n.device = device.device;
    n.function = device.function;
    n.device_id = device.device_id;
    n.mac = mac;
    n.rx_ring = rings;
    n.tx_ring = rings + 2048;
    n.rx_buffers = rx_buffers;
    n.tx_buffers = tx_buffers;
    n.rx_next = 0;
    n.tx_next = 0;
    for i in 0..RX_COUNT {
        wr64(
            n.rx_ring + (i * 16) as u64,
            rx_buffers + (i * BUFFER) as u64,
        );
    }
    for i in 0..TX_COUNT {
        let desc = n.tx_ring + (i * 16) as u64;
        wr64(desc, tx_buffers + (i * BUFFER) as u64);
        wr8(desc + 12, DESC_DD); // free for its first packet
    }
    fence(Ordering::SeqCst);
    set_reg(mmio + RDBAL, n.rx_ring as u32);
    set_reg(mmio + RDBAL + 4, (n.rx_ring >> 32) as u32);
    set_reg(mmio + RDLEN, (RX_COUNT * 16) as u32);
    set_reg(mmio + RDH, 0);
    // The tail is one past the last buffer the card owns, so one
    // descriptor always stays ours and full never looks like empty.
    set_reg(mmio + RDT, (RX_COUNT - 1) as u32);
    set_reg(mmio + TDBAL, n.tx_ring as u32);
    set_reg(mmio + TDBAL + 4, (n.tx_ring >> 32) as u32);
    set_reg(mmio + TDLEN, (TX_COUNT * 16) as u32);
    set_reg(mmio + TDH, 0);
    set_reg(mmio + TDT, 0);
    set_reg(mmio + TIPG, TIPG_VALUE);
    set_reg(mmio + TCTL, TCTL_VALUE);
    set_reg(mmio + RCTL, RCTL_VALUE);
    n.present = true;

    serial::write(b"NET e1000 MAC ");
    log_mac(mac);
    // Auto-negotiation on real hardware is not instant; QEMU's link
    // is already up.  A bounded look, not a boot stall.
    let mut link = false;
    for _ in 0..50_000 {
        if reg(mmio + STATUS) & STATUS_LU != 0 {
            link = true;
            break;
        }
        for _ in 0..200 {
            core::hint::spin_loop();
        }
    }
    n.carrier = link;
    // Clear reset/initial negotiation events. After boot, a latched
    // link-change marks even a short outage that happened between polls.
    let _ = reg(mmio + ICR);
    if !link {
        serial::write(b" link down, DHCP skipped\n");
        return;
    }
    serial::write(b" link up\n");
    if dhcp(n) {
        serial::write(b"NET DHCP ");
        log_ip(n.ip);
        serial::write(b" mask ");
        log_ip(n.mask);
        serial::write(b" gateway ");
        log_ip(n.gateway);
        serial::write(b" dns ");
        log_ip(n.dns);
        serial::write(b"\n");
    } else {
        serial::write(b"NET DHCP got no lease, address stays zero\n");
        n.recovery = delay_recovery(n, ticks());
    }
}

#[derive(Clone, Copy)]
pub struct Status {
    pub present: bool,
    pub link: bool,
    pub mac: [u8; 6],
    pub ip: [u8; 4],
    pub mask: [u8; 4],
    pub gateway: [u8; 4],
    pub dns: [u8; 4],
    pub dhcp: bool,
    pub dhcp_server: [u8; 4],
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub device_id: u16,
    pub rx: u64,
    pub tx: u64,
}

pub fn status() -> Status {
    let n = state();
    let link = n.present && reg(n.mmio + STATUS) & STATUS_LU != 0;
    let leased = link && n.carrier && n.dhcp && !lease_expired(n, ticks());
    Status {
        present: n.present,
        link,
        mac: n.mac,
        ip: if leased { n.ip } else { [0; 4] },
        mask: if leased { n.mask } else { [0; 4] },
        gateway: if leased { n.gateway } else { [0; 4] },
        dns: if leased { n.dns } else { [0; 4] },
        dhcp: leased,
        dhcp_server: if leased { n.dhcp_server } else { [0; 4] },
        bus: n.bus,
        device: n.device,
        function: n.function,
        device_id: n.device_id,
        rx: n.rx,
        tx: n.tx,
    }
}

// ---- rings ------------------------------------------------------------------

enum Received {
    Empty,
    Dropped,
    Frame([u8; MAX_FRAME], usize),
}

/// Take one descriptor back from the card.  The length in it is a
/// claim, not a fact: anything with an error bit, without end of
/// packet (one buffer is 2048 bytes and long packets are off, so a
/// split frame is a card lying to us), or longer than an Ethernet
/// frame is dropped where it stands.  Either way the descriptor is
/// recycled by moving the tail onto it, which hands the card the
/// buffer that was being kept in reserve.
fn receive(n: &mut Net) -> Received {
    let index = n.rx_next;
    let desc = n.rx_ring + (index * 16) as u64;
    let status = rd8(desc + 12);
    if status & DESC_DD == 0 {
        return Received::Empty;
    }
    fence(Ordering::SeqCst);
    let length = rd16(desc + 8) as usize;
    let errors = rd8(desc + 13);
    let mut frame = [0u8; MAX_FRAME];
    let good = errors == 0 && status & RX_EOP != 0 && (14..=MAX_FRAME).contains(&length);
    if good {
        unsafe {
            ptr::copy_nonoverlapping(
                (n.rx_buffers + (index * BUFFER) as u64) as *const u8,
                frame.as_mut_ptr(),
                length,
            )
        };
    }
    wr8(desc + 12, 0);
    wr8(desc + 13, 0);
    fence(Ordering::SeqCst);
    n.rx_next = (index + 1) % RX_COUNT;
    set_reg(n.mmio + RDT, index as u32);
    if good {
        n.rx += 1;
        Received::Frame(frame, length)
    } else {
        Received::Dropped
    }
}

/// Send one frame and poll its descriptor to completion.  Synchronous
/// on purpose: at this scale a transmit queue would be machinery in
/// search of a workload, and a bounded spin means a dead link costs
/// a refusal, not a hang.
fn transmit(n: &mut Net, frame: &[u8]) -> bool {
    if !(14..=MAX_FRAME).contains(&frame.len()) {
        return false;
    }
    let index = n.tx_next;
    let desc = n.tx_ring + (index * 16) as u64;
    let mut free = false;
    for _ in 0..1_000_000 {
        if rd8(desc + 12) & DESC_DD != 0 {
            free = true;
            break;
        }
        core::hint::spin_loop();
    }
    if !free {
        return false;
    }
    unsafe {
        ptr::copy_nonoverlapping(
            frame.as_ptr(),
            (n.tx_buffers + (index * BUFFER) as u64) as *mut u8,
            frame.len(),
        )
    };
    wr64(desc, n.tx_buffers + (index * BUFFER) as u64);
    wr16(desc + 8, frame.len() as u16);
    wr8(desc + 10, 0); // no checksum offload; we computed our own
    wr8(desc + 11, TX_CMD);
    wr8(desc + 13, 0);
    wr16(desc + 14, 0);
    wr8(desc + 12, 0);
    fence(Ordering::SeqCst);
    n.tx_next = (index + 1) % TX_COUNT;
    set_reg(n.mmio + TDT, n.tx_next as u32);
    for _ in 0..10_000_000 {
        if rd8(desc + 12) & DESC_DD != 0 {
            n.tx += 1;
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

// ---- Ethernet, ARP, IPv4 ----------------------------------------------------

fn be16(bytes: &[u8], at: usize) -> u16 {
    ((bytes[at] as u16) << 8) | bytes[at + 1] as u16
}

fn put16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at] = (value >> 8) as u8;
    bytes[at + 1] = value as u8;
}

/// The Internet checksum over chained parts, so a pseudo header
/// never has to be copied next to its payload.
fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum: u32 = 0;
    let mut high: Option<u8> = None;
    for part in parts {
        for &byte in *part {
            match high {
                None => high = Some(byte),
                Some(h) => {
                    sum += ((h as u32) << 8) | byte as u32;
                    high = None;
                }
            }
        }
    }
    if let Some(h) = high {
        sum += (h as u32) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn ethernet(n: &Net, frame: &mut [u8], to: [u8; 6], kind: u16) {
    frame[0..6].copy_from_slice(&to);
    frame[6..12].copy_from_slice(&n.mac);
    put16(frame, 12, kind);
}

fn learn(n: &mut Net, ip: [u8; 4], mac: [u8; 6]) {
    if ip == [0; 4] || !valid_mac(mac) || (n.ip != [0; 4] && ip == n.ip) {
        return;
    }
    let slot = n
        .arp
        .iter()
        .position(|e| e.ip == ip)
        .or_else(|| n.arp.iter().position(|e| e.ip == [0; 4]))
        .unwrap_or_else(|| {
            let slot = n.arp_next;
            n.arp_next = (n.arp_next + 1) % n.arp.len();
            slot
        });
    n.arp[slot] = ArpEntry {
        ip,
        mac,
        learned: ticks(),
    };
}

fn cached(n: &Net, ip: [u8; 4]) -> Option<[u8; 6]> {
    n.arp
        .iter()
        .find(|e| e.ip == ip && ticks().saturating_sub(e.learned) < 6000)
        .map(|e| e.mac)
}

fn arp_packet(n: &mut Net, operation: u16, to_mac: [u8; 6], to_ip: [u8; 4]) -> bool {
    if n.ip == [0; 4] || lease_expired(n, ticks()) { return false; }
    let mut frame = [0u8; 42];
    ethernet(n, &mut frame, to_mac, 0x0806);
    put16(&mut frame, 14, 1); // Ethernet
    put16(&mut frame, 16, 0x0800); // IPv4
    frame[18] = 6;
    frame[19] = 4;
    put16(&mut frame, 20, operation);
    frame[22..28].copy_from_slice(&n.mac);
    frame[28..32].copy_from_slice(&n.ip);
    if operation == 2 {
        frame[32..38].copy_from_slice(&to_mac);
    }
    frame[38..42].copy_from_slice(&to_ip);
    transmit(n, &frame)
}

/// One incoming ARP packet: strict shape, sender matching the
/// Ethernet source, learned either way, answered only when it asks
/// for the address we actually hold.
fn handle_arp(n: &mut Net, frame: &[u8]) {
    if frame.len() < 42
        || be16(frame, 14) != 1
        || be16(frame, 16) != 0x0800
        || frame[18] != 6
        || frame[19] != 4
    {
        return;
    }
    let operation = be16(frame, 20);
    if operation != 1 && operation != 2 {
        return;
    }
    let mut sender_mac = [0u8; 6];
    let mut sender_ip = [0u8; 4];
    let mut target_ip = [0u8; 4];
    sender_mac.copy_from_slice(&frame[22..28]);
    sender_ip.copy_from_slice(&frame[28..32]);
    target_ip.copy_from_slice(&frame[38..42]);
    if frame[6..12] != sender_mac || !valid_mac(sender_mac) {
        return;
    }
    learn(n, sender_ip, sender_mac);
    if operation == 1 && n.ip != [0; 4] && target_ip == n.ip {
        arp_packet(n, 2, sender_mac, sender_ip);
    }
}

#[derive(Clone, Copy)]
struct Ipv4 {
    source: [u8; 4],
    destination: [u8; 4],
    protocol: u8,
    at: usize,    // payload offset in the frame
    bytes: usize, // payload length, from the header, not the padding
}

/// Validate an IPv4 header completely or not at all: version, header
/// length, total length inside the frame, checksum, no fragments,
/// and an address that is ours.  `any_destination` exists for DHCP
/// alone, where the address being offered is not ours yet and the
/// transaction id and hardware address do the identifying.
fn parse_ipv4(n: &Net, frame: &[u8], any_destination: bool) -> Option<Ipv4> {
    if frame.len() < 34 || be16(frame, 12) != 0x0800 {
        return None;
    }
    if frame[0..6] != n.mac && frame[0..6] != BROADCAST_MAC {
        return None;
    }
    let ip = &frame[14..];
    if ip[0] >> 4 != 4 {
        return None;
    }
    let header = (ip[0] & 0xf) as usize * 4;
    let total = be16(ip, 2) as usize;
    if header < 20 || total < header || total > ip.len() || total > MAX_IP {
        return None;
    }
    if checksum(&[&ip[..header]]) != 0 {
        return None;
    }
    let fragments = be16(ip, 6);
    if fragments & 0x2000 != 0 || fragments & 0x1fff != 0 {
        return None; // more-fragments or an offset: dropped, honestly
    }
    let mut source = [0u8; 4];
    let mut destination = [0u8; 4];
    source.copy_from_slice(&ip[12..16]);
    destination.copy_from_slice(&ip[16..20]);
    if source == [0; 4] || source == BROADCAST_IP || source[0] >= 224 {
        return None;
    }
    if !any_destination && destination != BROADCAST_IP && destination != n.ip {
        return None;
    }
    Some(Ipv4 {
        source,
        destination,
        protocol: ip[9],
        at: 14 + header,
        bytes: total - header,
    })
}

fn send_ipv4(
    n: &mut Net,
    to_mac: [u8; 6],
    source: [u8; 4],
    destination: [u8; 4],
    protocol: u8,
    payload: &[u8],
) -> bool {
    if payload.len() > MAX_IP - 20
        || (source != [0; 4] && (source != n.ip || lease_expired(n, ticks())))
    {
        return false;
    }
    let mut frame = [0u8; MAX_FRAME];
    ethernet(n, &mut frame, to_mac, 0x0800);
    let total = 20 + payload.len();
    frame[14] = 0x45;
    put16(&mut frame, 16, total as u16);
    n.ip_id = n.ip_id.wrapping_add(1);
    put16(&mut frame, 18, n.ip_id);
    put16(&mut frame, 20, 0x4000); // do not fragment; nothing here is large
    frame[22] = 64; // TTL
    frame[23] = protocol;
    frame[26..30].copy_from_slice(&source);
    frame[30..34].copy_from_slice(&destination);
    let sum = checksum(&[&frame[14..34]]);
    put16(&mut frame, 24, sum);
    frame[34..34 + payload.len()].copy_from_slice(payload);
    transmit(n, &frame[..14 + total])
}

#[derive(Clone, Copy)]
struct Udp {
    source_port: u16,
    destination_port: u16,
    at: usize,
    bytes: usize,
}

fn pseudo(source: [u8; 4], destination: [u8; 4], protocol: u8, bytes: usize) -> [u8; 12] {
    let mut header = [0u8; 12];
    header[0..4].copy_from_slice(&source);
    header[4..8].copy_from_slice(&destination);
    header[9] = protocol;
    put16(&mut header, 10, bytes as u16);
    header
}

/// A UDP datagram inside an already validated IPv4 packet.  Its own
/// length must fit the IP payload, and a checksum, when the sender
/// bothered with one, must be right.
fn parse_udp(frame: &[u8], ip: &Ipv4) -> Option<Udp> {
    if ip.protocol != 17 || ip.bytes < 8 {
        return None;
    }
    let udp = &frame[ip.at..ip.at + ip.bytes];
    let length = be16(udp, 4) as usize;
    if !(8..=ip.bytes).contains(&length) || be16(udp, 0) == 0 {
        return None;
    }
    if be16(udp, 6) != 0
        && checksum(&[
            &pseudo(ip.source, ip.destination, 17, length),
            &udp[..length],
        ]) != 0
    {
        return None;
    }
    Some(Udp {
        source_port: be16(udp, 0),
        destination_port: be16(udp, 2),
        at: ip.at + 8,
        bytes: length - 8,
    })
}

fn send_udp(
    n: &mut Net,
    to_mac: [u8; 6],
    source: [u8; 4],
    destination: [u8; 4],
    source_port: u16,
    destination_port: u16,
    payload: &[u8],
) -> bool {
    if payload.len() > MAX_IP - 28 {
        return false;
    }
    let mut udp = [0u8; MAX_IP - 20];
    let length = 8 + payload.len();
    put16(&mut udp, 0, source_port);
    put16(&mut udp, 2, destination_port);
    put16(&mut udp, 4, length as u16);
    udp[8..length].copy_from_slice(payload);
    let mut sum = checksum(&[&pseudo(source, destination, 17, length), &udp[..length]]);
    if sum == 0 {
        sum = 0xffff; // zero on the wire means "no checksum"
    }
    put16(&mut udp, 6, sum);
    send_ipv4(n, to_mac, source, destination, 17, &udp[..length])
}

/// The work every received frame gets, whoever was waiting for it:
/// ARP learned and answered, ICMP echo requests to our own address
/// replied to with their own data.  Broadcast echo requests are not
/// answered; being an amplifier is not a feature.
fn handle_background(n: &mut Net, frame: &[u8]) {
    lease_receive(n, frame);
    if frame.len() < 14 {
        return;
    }
    match be16(frame, 12) {
        0x0806 => handle_arp(n, frame),
        0x0800 => {
            let Some(ip) = parse_ipv4(n, frame, false) else {
                return;
            };
            if ip.protocol != 1 || n.ip == [0; 4] || ip.destination != n.ip || ip.bytes < 8 {
                return;
            }
            let icmp = &frame[ip.at..ip.at + ip.bytes];
            if icmp[0] != 8 || icmp[1] != 0 || checksum(&[icmp]) != 0 {
                return;
            }
            let mut reply = [0u8; MAX_IP - 20];
            reply[..ip.bytes].copy_from_slice(icmp);
            reply[0] = 0;
            put16(&mut reply, 2, 0);
            let sum = checksum(&[&reply[..ip.bytes]]);
            put16(&mut reply, 2, sum);
            let mut to_mac = [0u8; 6];
            to_mac.copy_from_slice(&frame[6..12]);
            if valid_mac(to_mac) {
                let source = n.ip;
                send_ipv4(n, to_mac, source, ip.source, 1, &reply[..ip.bytes]);
            }
        }
        _ => {}
    }
}

/// Drain whatever has accumulated and answer ARP and echo requests
/// addressed to us.  Bounded at twice the ring, so a flooded wire
/// cannot keep the desktop in here, and silent when there is no
/// card or another operation holds the rings.
pub fn poll() -> bool {
    let Some(_claim) = claim() else {
        return false;
    };
    let n = state();
    if !n.present {
        return false;
    }
    let previous = (n.ip, n.mask, n.gateway, n.dns, n.dhcp_server);
    let changed = observe_carrier(n);
    if lease_expired(n, ticks()) {
        lose_lease(n, b"NET DHCP lease expired; IPv4 cleared\n");
    }
    for _ in 0..RX_COUNT * 2 {
        match receive(n) {
            Received::Empty => break,
            Received::Dropped => {}
            Received::Frame(frame, length) if n.carrier && !changed => {
                let frame = &frame[..length];
                recovery_receive(n, frame);
                handle_background(n, frame);
            }
            // Frames buffered before a carrier transition belong to the
            // old link. Recycle their descriptors without interpreting them.
            Received::Frame(..) => {}
        }
    }
    recovery_poll(n);
    lease_poll(n);
    changed || previous != (n.ip, n.mask, n.gateway, n.dns, n.dhcp_server)
}

// ---- DHCP -------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Lease {
    ip: [u8; 4],
    mask: [u8; 4],
    gateway: [u8; 4],
    dns: [u8; 4],
    server: [u8; 4],
    duration: u32,
    t1: u32,
    t2: u32,
    kind: u8,
}

fn valid_mask(mask: [u8; 4]) -> bool {
    let value = u32::from_be_bytes(mask);
    value != 0 && (!value).wrapping_add(1).is_power_of_two()
}

fn dhcp_send(
    n: &mut Net, xid: u32, kind: u8, offer: Option<&Lease>,
    target: Option<([u8; 6], [u8; 4])>,
) -> bool {
    let mut packet = [0u8; 320];
    packet[0] = 1; // request
    packet[1] = 1; // Ethernet
    packet[2] = 6;
    packet[4..8].copy_from_slice(&xid.to_be_bytes());
    let source = if target.is_some() { n.ip } else { [0; 4] };
    if source == [0; 4] {
        put16(&mut packet, 10, 0x8000); // no usable address yet
    } else {
        packet[12..16].copy_from_slice(&source); // ciaddr for renew/rebind
    }
    packet[28..34].copy_from_slice(&n.mac);
    packet[236..240].copy_from_slice(&[99, 130, 83, 99]);
    let mut at = 240;
    let mut option = |packet: &mut [u8; 320], code: u8, value: &[u8]| {
        packet[at] = code;
        packet[at + 1] = value.len() as u8;
        packet[at + 2..at + 2 + value.len()].copy_from_slice(value);
        at += 2 + value.len();
    };
    option(&mut packet, 53, &[kind]);
    if let Some(offer) = offer {
        option(&mut packet, 50, &offer.ip); // the address we were offered
        option(&mut packet, 54, &offer.server); // and who offered it
    }
    option(&mut packet, 55, &[1, 3, 6, 51, 58, 59]); // lease, T1, T2
    packet[at] = 255;
    at += 1;
    let (mac, ip) = target.unwrap_or((BROADCAST_MAC, BROADCAST_IP));
    send_udp(n, mac, source, ip, 68, 67, &packet[..at])
}

/// One DHCP reply, checked against the transaction we started: our
/// xid, our hardware address, the magic cookie, and options that
/// stay inside the packet.  A mask that is not a mask, or an address
/// that is not a unicast address, fails the whole reply.
fn parse_dhcp(n: &Net, frame: &[u8], xid: u32) -> Option<Lease> {
    let ip = parse_ipv4(n, frame, true)?;
    let udp = parse_udp(frame, &ip)?;
    if udp.source_port != 67 || udp.destination_port != 68 || udp.bytes < 240 {
        return None;
    }
    let p = &frame[udp.at..udp.at + udp.bytes];
    if p[0] != 2
        || p[1] != 1
        || p[2] != 6
        || p[4..8] != xid.to_be_bytes()
        || p[28..34] != n.mac
        || p[236..240] != [99, 130, 83, 99]
    {
        return None;
    }
    let mut lease = Lease {
        ip: [p[16], p[17], p[18], p[19]],
        mask: [0; 4],
        gateway: [0; 4],
        dns: [0; 4],
        server: ip.source,
        duration: 0,
        t1: 0,
        t2: 0,
        kind: 0,
    };
    let mut at = 240;
    while at < p.len() {
        let code = p[at];
        at += 1;
        if code == 0 {
            continue;
        }
        if code == 255 {
            break;
        }
        let length = *p.get(at)? as usize;
        at += 1;
        let value = p.get(at..at + length)?;
        at += length;
        match code {
            53 if length == 1 => lease.kind = value[0],
            1 if length == 4 => lease.mask.copy_from_slice(value),
            3 if length >= 4 => lease.gateway.copy_from_slice(&value[..4]),
            6 if length >= 4 => lease.dns.copy_from_slice(&value[..4]),
            54 if length == 4 => lease.server.copy_from_slice(value),
            51 | 58 | 59 => {
                let seconds = u32::from_be_bytes(value.try_into().ok()?);
                match code {
                    51 => lease.duration = seconds,
                    58 => lease.t1 = seconds,
                    _ => lease.t2 = seconds,
                }
            }
            _ => {}
        }
    }
    // DHCPNAK does not assign yiaddr. Do not mistake a zero address
    // there for a malformed offer, or a NAK for an address to install.
    if !matches!(lease.kind, 2 | 5 | 6)
        || (lease.kind != 6 && !unicast_ipv4(lease.ip))
        || (lease.kind == 5 && lease.duration == 0)
        || !unicast_ipv4(lease.server)
        || (lease.mask != [0; 4] && !valid_mask(lease.mask))
    {
        return None;
    }
    Some(lease)
}

fn unicast_ipv4(ip: [u8; 4]) -> bool {
    ip[0] != 0 && ip[0] != 127 && ip[0] < 224
}

// Relative bounds in 100 Hz PIT ticks. The desktop never waits for a
// response here. A silent wire gets a paced retry, not a UI stall.
const DHCP_REPLY_WAIT: u64 = 400;

fn delay_recovery(n: &mut Net, now: u64) -> DhcpRecovery {
    // Exponential retries, capped at one request per roughly 64 seconds
    // on an unresponsive link. Perturb each delay per card/attempt so
    // multiple guests do not continually retry in lockstep.
    let delay = 400u64 << n.retries.min(4);
    let variation = u64::from(n.dhcp_sequence.wrapping_mul(0x9e37_79b9) ^
        u32::from_be_bytes([n.mac[2], n.mac[3], n.mac[4], n.mac[5]])) % 201;
    n.retries = n.retries.saturating_add(1);
    DhcpRecovery::RetryAt(now + delay - 100 + variation)
}

#[derive(Clone, Copy)]
enum DhcpRecovery {
    Idle,
    RetryAt(u64),
    Offer { xid: u32, until: u64 },
    Ack { xid: u32, offer: Lease, requested: u64, until: u64 },
}

fn clear_lease(n: &mut Net) {
    n.ip = [0; 4];
    n.mask = [0; 4];
    n.gateway = [0; 4];
    n.dns = [0; 4];
    n.dhcp = false;
    n.lease_clock = None;
    n.dhcp_server = [0; 4];
    n.arp = [NO_ENTRY; 8];
    n.arp_next = 0;
}

fn observe_carrier(n: &mut Net) -> bool {
    // Interrupts are masked. ICR is read here only for its latched
    // link-change bit, so a down/up between two polls is visible too.
    let event = reg(n.mmio + ICR) & ICR_LINK_CHANGE != 0;
    let up = reg(n.mmio + STATUS) & STATUS_LU != 0;
    if n.carrier == up && !(up && event) { return false; }
    n.carrier = up;
    n.retries = 0;
    clear_lease(n);
    if up {
        serial::write(b"NET link up, starting fresh DHCP\n");
        n.recovery = DhcpRecovery::RetryAt(ticks());
    } else {
        serial::write(b"NET link down, IPv4 lease and routes cleared\n");
        n.recovery = DhcpRecovery::Idle;
    }
    true
}

fn next_dhcp_xid(n: &mut Net) -> u32 {
    // This is a transaction identifier, not an authentication token.
    n.dhcp_sequence = n.dhcp_sequence.wrapping_add(1);
    u32::from_be_bytes([n.mac[2], n.mac[3], n.mac[4], n.mac[5]])
        ^ 0x464c_4f57 ^ (ticks() as u32).rotate_left(9)
        ^ n.dhcp_sequence.wrapping_mul(0x9e37_79b9)
}

fn install_lease(n: &mut Net, offer: Lease, ack: Lease, requested: u64) {
    clear_lease(n);
    n.ip = ack.ip;
    n.mask = if ack.mask != [0; 4] { ack.mask } else { offer.mask };
    n.gateway = if ack.gateway != [0; 4] { ack.gateway } else { offer.gateway };
    n.dns = if ack.dns != [0; 4] { ack.dns } else { offer.dns };
    n.dhcp = true;
    n.dhcp_server = ack.server;
    n.lease_clock = make_lease_clock(ack, requested);
    n.retries = 0;
    n.recovery = DhcpRecovery::Idle;
}

// RFC 2131 §4.4.5: unicast at T1, broadcast at T2, no use past
// expiration. Keep the first send time for the current transaction.
#[derive(Clone, Copy)]
struct LeaseClock {
    retry_at: u64,
    t2: u64,
    expires: u64,
    rebinding: bool,
    transaction: Option<(u32, u64)>,
}

fn make_lease_clock(ack: Lease, requested: u64) -> Option<LeaseClock> {
    if ack.duration == u32::MAX { return None; } // DHCP's infinite lease
    let ticks = u64::from(ack.duration) * 100;
    let mut t1 = u64::from(ack.t1) * 100;
    let mut t2 = u64::from(ack.t2) * 100;
    if t1 == 0 { t1 = ticks / 2; }
    if t2 == 0 { t2 = ticks * 7 / 8; }
    if t1 >= t2 || t2 >= ticks {
        (t1, t2) = (ticks / 2, ticks * 7 / 8);
    }
    Some(LeaseClock {
        retry_at: requested + t1, t2: requested + t2, expires: requested + ticks,
        rebinding: false, transaction: None,
    })
}

fn dhcp_reply_expired(ack: Lease, requested: u64) -> bool {
    make_lease_clock(ack, requested).is_some_and(|clock| ticks() >= clock.expires)
}

fn lease_expired(n: &Net, now: u64) -> bool {
    n.lease_clock.is_some_and(|clock| now >= clock.expires)
}

fn lose_lease(n: &mut Net, notice: &[u8]) {
    clear_lease(n);
    n.retries = 0;
    n.recovery = DhcpRecovery::RetryAt(ticks());
    serial::write(notice);
}

fn lease_receive(n: &mut Net, frame: &[u8]) {
    let Some(clock) = n.lease_clock else { return; };
    let Some((xid, requested)) = clock.transaction else { return; };
    let now = ticks();
    if now >= clock.expires || (!clock.rebinding && now >= clock.t2) { return; }
    let Some(reply) = parse_dhcp(n, frame, xid) else { return; };
    if (!clock.rebinding && reply.server != n.dhcp_server) || reg(n.mmio + STATUS) & STATUS_LU == 0 {
        return;
    }
    if reply.kind == 6 {
        lose_lease(n, b"NET DHCP lease rejected; IPv4 cleared\n");
    } else if reply.kind == 5 && reply.ip == n.ip && !dhcp_reply_expired(reply, requested) {
        let old = Lease { mask: n.mask, gateway: n.gateway, dns: n.dns, ..reply };
        install_lease(n, old, reply, requested);
        serial::write(if clock.rebinding { b"NET DHCP lease rebound\n" } else { b"NET DHCP lease renewed\n" });
    }
}

fn lease_poll(n: &mut Net) {
    let Some(mut clock) = n.lease_clock else { return; };
    let now = ticks();
    if !n.carrier || now >= clock.expires { return; }
    if !clock.rebinding && now >= clock.t2 {
        clock.rebinding = true;
        clock.retry_at = now;
        clock.transaction = None;
    }
    if now < clock.retry_at { return; }
    let target = if clock.rebinding {
        Some((BROADCAST_MAC, BROADCAST_IP))
    } else if let Ok(hop) = next_hop(n, n.dhcp_server) {
        if let Some(mac) = cached(n, hop) {
            Some((mac, n.dhcp_server))
        } else {
            arp_packet(n, 1, BROADCAST_MAC, hop);
            None
        }
    } else {
        None
    };
    let boundary = if clock.rebinding { clock.expires } else { clock.t2 };
    if let Some(target) = target {
        let (xid, requested) = clock.transaction.unwrap_or_else(|| (next_dhcp_xid(n), now));
        if dhcp_send(n, xid, 3, None, Some(target)) {
            clock.transaction = Some((xid, requested));
            clock.retry_at = (now + ((boundary - now) / 2).max(6000)).min(boundary);
        } else {
            clock.retry_at = (now + 100).min(boundary);
        }
    } else {
        // ARP will be handled by normal RX; never wait on it here.
        clock.retry_at = (now + 100).min(boundary);
    }
    n.lease_clock = Some(clock);
}

fn recovery_receive(n: &mut Net, frame: &[u8]) {
    match n.recovery {
        DhcpRecovery::Offer { xid, until } if ticks() < until => {
            let Some(offer) = parse_dhcp(n, frame, xid).filter(|lease| lease.kind == 2) else {
                return;
            };
            let requested = ticks();
            n.recovery = if dhcp_send(n, xid, 3, Some(&offer), None) {
                DhcpRecovery::Ack { xid, offer, requested, until: requested + DHCP_REPLY_WAIT }
            } else {
                delay_recovery(n, ticks())
            };
        }
        DhcpRecovery::Ack { xid, offer, requested, until } if ticks() < until => {
            let Some(reply) = parse_dhcp(n, frame, xid).filter(|lease| lease.server == offer.server) else {
                return;
            };
            if reply.kind == 5 && reply.ip == offer.ip && !dhcp_reply_expired(reply, requested) {
                // Carrier may have dropped while DMA was delivering the ACK.
                if reg(n.mmio + STATUS) & STATUS_LU == 0 { return; }
                install_lease(n, offer, reply, requested);
                serial::write(b"NET DHCP reconnected ");
                log_ip(n.ip);
                serial::write(b"\n");
            } else if reply.kind == 6 {
                n.recovery = delay_recovery(n, ticks());
            }
        }
        _ => {}
    }
}

fn recovery_poll(n: &mut Net) {
    if !n.carrier { return; }
    let now = ticks();
    match n.recovery {
        DhcpRecovery::RetryAt(at) if now >= at => {
            let xid = next_dhcp_xid(n);
            n.recovery = if dhcp_send(n, xid, 1, None, None) {
                DhcpRecovery::Offer { xid, until: ticks() + DHCP_REPLY_WAIT }
            } else {
                delay_recovery(n, ticks())
            };
        }
        DhcpRecovery::Offer { until, .. } | DhcpRecovery::Ack { until, .. } if now >= until => {
            n.recovery = delay_recovery(n, now);
        }
        _ => {}
    }
}

enum DhcpWait {
    Reply(Lease),
    Refused,
    Silence,
}

/// Wait out one DHCP step by spinning: the timer may not be running
/// yet, and QEMU's user network answers at once, so the bound is
/// really about how long a silent wire may hold the boot.
fn dhcp_wait(n: &mut Net, xid: u32, wanted: u8) -> DhcpWait {
    for _ in 0..20_000_000 {
        match receive(n) {
            Received::Empty => core::hint::spin_loop(),
            Received::Dropped => {}
            Received::Frame(frame, length) => {
                let frame = &frame[..length];
                handle_background(n, frame);
                if let Some(lease) = parse_dhcp(n, frame, xid) {
                    if lease.kind == wanted {
                        return DhcpWait::Reply(lease);
                    }
                    if lease.kind == 6 {
                        return DhcpWait::Refused; // NAK: start over
                    }
                }
            }
        }
    }
    DhcpWait::Silence
}

/// Discover, offer, request, ack -- and only the ack becomes our
/// address.  The xid is built from the MAC, which is the one unique
/// thing this machine certainly has at this point in the boot.
fn dhcp(n: &mut Net) -> bool {
    let xid = next_dhcp_xid(n);
    for _ in 0..3 {
        if !dhcp_send(n, xid, 1, None, None) {
            return false; // the card itself would not transmit
        }
        let DhcpWait::Reply(offer) = dhcp_wait(n, xid, 2) else {
            continue;
        };
        for _ in 0..3 {
            let requested = ticks();
            if !dhcp_send(n, xid, 3, Some(&offer), None) {
                return false;
            }
            match dhcp_wait(n, xid, 5) {
                DhcpWait::Reply(ack) if ack.ip == offer.ip && ack.server == offer.server
                    && !dhcp_reply_expired(ack, requested) => {
                    install_lease(n, offer, ack, requested);
                    return true;
                }
                DhcpWait::Reply(_) | DhcpWait::Refused => break,
                DhcpWait::Silence => {}
            }
        }
    }
    false
}

/// Settings' "Renew DHCP": the same discover/offer/request/ack the
/// boot ran, under the same one-ring-user claim.  Only an ack changes
/// the address, so a silent server leaves the old lease in place and
/// the error says so.  It blocks the desktop task while it waits,
/// exactly as ping and HTTP do. Normal timed renewals do not wait.
pub fn dhcp_renew() -> Result<(), &'static str> {
    let Some(_claim) = claim() else {
        return Err("network busy; try again");
    };
    let n = state();
    if !n.present {
        return Err("no e1000 found");
    }
    observe_carrier(n);
    if !n.carrier {
        return Err("network link is down");
    }
    serial::write(b"NET DHCP renew asked from Settings\n");
    if dhcp(n) {
        serial::write(b"NET DHCP renewed ");
        log_ip(n.ip);
        serial::write(b" server ");
        log_ip(n.dhcp_server);
        serial::write(b" rx=");
        serial::num(n.rx);
        serial::write(b" tx=");
        serial::num(n.tx);
        serial::write(b"\n");
        Ok(())
    } else if n.dhcp && !lease_expired(n, ticks()) {
        serial::write(b"NET DHCP renew got no ack; old address kept\n");
        Err("no DHCP ack; old address kept")
    } else {
        clear_lease(n);
        n.recovery = delay_recovery(n, ticks());
        serial::write(b"NET DHCP renew got no ack; no address\n");
        Err("no DHCP ack; no address")
    }
}

// ---- ping and DNS -----------------------------------------------------------

fn ready(n: &Net) -> Result<(), &'static str> {
    if !n.present {
        Err("no network device")
    } else if reg(n.mmio + STATUS) & STATUS_LU == 0 {
        Err("network link is down")
    } else if !n.carrier || n.ip == [0; 4] || lease_expired(n, ticks()) {
        Err("no DHCP address yet")
    } else {
        Ok(())
    }
}

/// The address ARP actually has to find: the target on our own
/// subnet, the gateway for everything else.
fn next_hop(n: &Net, target: [u8; 4]) -> Result<[u8; 4], &'static str> {
    let local = n.mask != [0; 4] && (0..4).all(|i| target[i] & n.mask[i] == n.ip[i] & n.mask[i]);
    if local {
        Ok(target)
    } else if n.gateway != [0; 4] {
        Ok(n.gateway)
    } else if n.mask == [0; 4] {
        Ok(target) // no mask and no gateway: asking directly is all there is
    } else {
        Err("no gateway for that address")
    }
}

/// Resolve one address, from the cache when it is fresh, otherwise
/// by asking -- again every half second, for two seconds.  The
/// timer is running by the time anything calls this, so ticks, not
/// spins, set the bound.
fn resolve(n: &mut Net, ip: [u8; 4]) -> Result<[u8; 6], &'static str> {
    if let Some(mac) = cached(n, ip) {
        return Ok(mac);
    }
    if !arp_packet(n, 1, BROADCAST_MAC, ip) {
        return Err("the network card would not transmit");
    }
    let deadline = ticks() + 200;
    let mut again = ticks() + 50;
    while ticks() < deadline {
        match receive(n) {
            Received::Empty => core::hint::spin_loop(),
            Received::Dropped => {}
            Received::Frame(frame, length) => {
                handle_background(n, &frame[..length]);
                if let Some(mac) = cached(n, ip) {
                    return Ok(mac);
                }
            }
        }
        if ticks() >= again {
            again = ticks() + 50;
            arp_packet(n, 1, BROADCAST_MAC, ip);
        }
    }
    Err("ARP got no answer")
}

/// One ICMP echo, timed in 100 Hz timer ticks.  The reply has to
/// come from the target, carry our identifier and sequence, pass
/// its checksum, and return our data unchanged before it counts --
/// an echo reply that merely exists proves nothing.  Zero ticks is
/// a real answer on a fast virtual wire, not a failure.
pub fn ping(target: [u8; 4]) -> Result<u64, &'static str> {
    let Some(_claim) = claim() else {
        return Err("the network is busy");
    };
    let n = state();
    ready(n)?;
    if target == [0; 4] || target == BROADCAST_IP || target[0] == 0 || target[0] >= 224 {
        return Err("not a unicast IPv4 address");
    }
    if target == n.ip {
        return Err("that is this machine's own address");
    }
    let hop = next_hop(n, target)?;
    let mac = resolve(n, hop)?;
    n.icmp_seq = n.icmp_seq.wrapping_add(1);
    let sequence = n.icmp_seq;
    let mut icmp = [0u8; 40];
    icmp[0] = 8;
    put16(&mut icmp, 4, 0x464c); // "FL"
    put16(&mut icmp, 6, sequence);
    icmp[8..20].copy_from_slice(b"Flow OS ping");
    for (i, byte) in icmp[20..].iter_mut().enumerate() {
        *byte = i as u8;
    }
    let sum = checksum(&[&icmp]);
    put16(&mut icmp, 2, sum);
    let started = ticks();
    let source = n.ip;
    if !send_ipv4(n, mac, source, target, 1, &icmp) {
        return Err("the network card would not transmit");
    }
    while ticks() < started + 300 {
        match receive(n) {
            Received::Empty => core::hint::spin_loop(),
            Received::Dropped => {}
            Received::Frame(frame, length) => {
                let frame = &frame[..length];
                handle_background(n, frame);
                let Some(ip) = parse_ipv4(n, frame, false) else {
                    continue;
                };
                if ip.protocol != 1 || ip.source != target || ip.destination != n.ip {
                    continue;
                }
                let reply = &frame[ip.at..ip.at + ip.bytes];
                if reply.len() == icmp.len()
                    && reply[0] == 0
                    && reply[1] == 0
                    && checksum(&[reply]) == 0
                    && be16(reply, 4) == 0x464c
                    && be16(reply, 6) == sequence
                    && reply[8..] == icmp[8..]
                {
                    return Ok(ticks().saturating_sub(started));
                }
            }
        }
    }
    Err("no echo reply in three seconds")
}

/// Skip a DNS name, compression pointers included, without ever
/// trusting it: labels stay inside the message, pointers point
/// inside it too, and sixteen jumps is already far more than an
/// honest name needs.  Returns where the name ends in the place it
/// was written, which is what the caller parses next.
fn skip_name(message: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    let mut end = None;
    let mut jumps = 0;
    loop {
        let length = *message.get(at)? as usize;
        if length == 0 {
            return Some(end.unwrap_or(at + 1));
        }
        if length & 0xc0 == 0xc0 {
            let low = *message.get(at + 1)? as usize;
            if end.is_none() {
                end = Some(at + 2);
            }
            jumps += 1;
            if jumps > 16 {
                return None;
            }
            at = ((length & 0x3f) << 8) | low;
            if at >= message.len() {
                return None;
            }
            continue;
        }
        if length & 0xc0 != 0 {
            return None;
        }
        at = at.checked_add(1 + length)?;
        if at > message.len() {
            return None;
        }
    }
}

enum DnsReply {
    Address([u8; 4]),
    Refused(&'static str),
    Truncated,
    NotOurs,
}

/// Read one DNS response: our transaction, a response to a standard
/// query, the question we asked, then answers walked one by one --
/// CNAMEs stepped over -- until an A record or the end.  A name
/// error is reported as itself instead of being waited out.
fn parse_dns(message: &[u8], query: &[u8]) -> DnsReply {
    if message.len() < 12 || be16(message, 0) != be16(query, 0) {
        return DnsReply::NotOurs;
    }
    let flags = be16(message, 2);
    if flags & 0x8000 == 0 || flags & 0x7800 != 0 || be16(message, 4) != 1 {
        return DnsReply::NotOurs; // not a response to our one standard question
    }
    // The first question has no earlier name to compress against. Match
    // its entire wire form (QNAME, QTYPE and QCLASS), ignoring case.
    let Some(question) = message.get(12..query.len()) else {
        return DnsReply::NotOurs;
    };
    if !question.eq_ignore_ascii_case(&query[12..]) {
        return DnsReply::NotOurs;
    }
    if flags & 0x0200 != 0 {
        return DnsReply::Truncated;
    }
    match flags & 0xf {
        0 => {}
        3 => return DnsReply::Refused("DNS says that name does not exist"),
        _ => return DnsReply::Refused("the DNS server refused the question"),
    }
    let mut at = query.len();
    for _ in 0..be16(message, 6) {
        let Some(record) = skip_name(message, at) else {
            return DnsReply::NotOurs;
        };
        if record + 10 > message.len() {
            return DnsReply::NotOurs;
        }
        let kind = be16(message, record);
        let class = be16(message, record + 2);
        let bytes = be16(message, record + 8) as usize;
        let data = record + 10;
        if data + bytes > message.len() {
            return DnsReply::NotOurs;
        }
        if kind == 1 && class == 1 && bytes == 4 {
            let mut ip = [0u8; 4];
            ip.copy_from_slice(&message[data..data + 4]);
            if ip != [0; 4] {
                return DnsReply::Address(ip);
            }
        }
        at = data + bytes;
    }
    DnsReply::Refused("DNS answered without an IPv4 address")
}

/// One A lookup against the server DHCP named. Asked twice over
/// three seconds if UDP is silent. Retry the same accepted question
/// via TCP only when the matching datagram says it was truncated.
pub fn dns_lookup(name: &[u8]) -> Result<[u8; 4], &'static str> {
    let Some(_claim) = claim() else {
        return Err("the network is busy");
    };
    let n = state();
    ready(n)?;
    if n.dns == [0; 4] {
        return Err("DHCP named no DNS server");
    }
    let name = if name.last() == Some(&b'.') {
        &name[..name.len() - 1]
    } else {
        name
    };
    if name.is_empty() || name.len() > 253 {
        return Err("not a DNS name");
    }
    n.queries = n.queries.wrapping_add(1);
    let id = 0x464c ^ n.queries;
    let port = 0xc000 | (n.queries & 0x3fff);
    let mut query = [0u8; 512];
    put16(&mut query, 0, id);
    put16(&mut query, 2, 0x0100); // recursion desired
    put16(&mut query, 4, 1);
    let mut at = 12;
    for label in name.split(|&b| b == b'.') {
        if label.is_empty()
            || label.len() > 63
            || !label
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("not a DNS name");
        }
        query[at] = label.len() as u8;
        query[at + 1..at + 1 + label.len()].copy_from_slice(label);
        at += 1 + label.len();
    }
    query[at] = 0;
    put16(&mut query, at + 1, 1); // A
    put16(&mut query, at + 3, 1); // IN
    let query = &query[..at + 5];

    let server = n.dns;
    let hop = next_hop(n, server)?;
    let mac = resolve(n, hop)?;
    let source = n.ip;
    if !send_udp(n, mac, source, server, port, 53, query) {
        return Err("the network card would not transmit");
    }
    let started = ticks();
    let mut again = started + 150;
    while ticks() < started + 300 {
        match receive(n) {
            Received::Empty => core::hint::spin_loop(),
            Received::Dropped => {}
            Received::Frame(frame, length) => {
                let frame = &frame[..length];
                handle_background(n, frame);
                let Some(ip) = parse_ipv4(n, frame, false) else {
                    continue;
                };
                if ip.source != server || ip.destination != n.ip {
                    continue;
                }
                let Some(udp) = parse_udp(frame, &ip) else {
                    continue;
                };
                if udp.source_port != 53 || udp.destination_port != port {
                    continue;
                }
                match parse_dns(&frame[udp.at..udp.at + udp.bytes], query) {
                    DnsReply::Address(ip) => return Ok(ip),
                    DnsReply::Refused(why) => return Err(why),
                    DnsReply::Truncated => {
                        serial::write(b"NET DNS truncated UDP reply; retrying by TCP\n");
                        return dns_over_tcp(n, server, query);
                    }
                    DnsReply::NotOurs => {}
                }
            }
        }
        if ticks() >= again {
            again = ticks() + 150;
            send_udp(n, mac, source, server, port, 53, query);
        }
    }
    Err("the DNS server did not answer")
}

/// RFC 1035 section 4.2.2: one TCP message prefixed by its two-byte
/// network-order length. Bound both the response storage and the time
/// for this one exchange; a peer cannot reset the clock by dribbling.
fn dns_over_tcp(n: &mut Net, server: [u8; 4], query: &[u8]) -> Result<[u8; 4], &'static str> {
    let mut request = [0; 514];
    put16(&mut request, 0, query.len() as u16);
    request[2..2 + query.len()].copy_from_slice(query);
    let mut stream = tcp_connect(n, server, 53)?;
    let deadline = ticks() + 500;
    let result = (|| {
        stream_write_until(n, &mut stream, &request[..2 + query.len()], deadline)?;
        let mut len = [0; 2];
        stream_read_exact_until(n, &mut stream, &mut len, deadline)?;
        let len = u16::from_be_bytes(len) as usize;
        let mut response = [0; 4096];
        if len < 12 || len > response.len() {
            return Err("DNS TCP reply length outside 12 to 4096 bytes");
        }
        stream_read_exact_until(n, &mut stream, &mut response[..len], deadline)?;
        match parse_dns(&response[..len], query) {
            DnsReply::Address(ip) => Ok(ip),
            DnsReply::Refused(why) => Err(why),
            DnsReply::Truncated => Err("the DNS TCP reply was truncated"),
            DnsReply::NotOurs => Err("the DNS TCP reply did not match the question"),
        }
    })();
    stream_close(n, &mut stream, result.is_err());
    result
}

fn stream_read_exact_until(n: &mut Net, s: &mut TcpStream, mut out: &mut [u8],
                           deadline: u64) -> Result<(), &'static str> {
    while !out.is_empty() {
        let count = stream_read_until(n, s, out, deadline)?;
        if count == 0 { return Err("DNS TCP reply ended early"); }
        out = &mut out[count..];
    }
    Ok(())
}

// ---- TCP client and HTTP ----------------------------------------------------
//
// Deliberately one blocking client connection at a time, which is
// what a Terminal command needs and all this kernel can honestly
// schedule today: no listening sockets, no congestion control worth
// the name, no window scaling, SACK, timestamps or out-of-order
// reassembly.  What is real: the three-way handshake with an MSS
// option, sequence and acknowledgement tracking in both directions,
// retransmission of an unacknowledged SYN, request or FIN on a
// timer, duplicate and overlapping segments trimmed, future
// segments answered with a duplicate ACK so the peer resends what
// is missing, RST handling, and a graceful FIN close.  The stream
// is genuinely bidirectional, as TLS needs: writes are segmented
// to the peer's MSS and window and waited for, data that arrives
// while a write waits for its ACK is buffered in the one 16384-byte
// receive buffer the advertised window names, and reads drain that
// buffer before touching the ring again.  One segment in flight at
// a time (no congestion control worth the name), and every
// segment is checksum-verified and shape-checked before any of its
// numbers are trusted, and every wait has a deadline.

const TCP_FIN: u8 = 1 << 0;
const TCP_SYN: u8 = 1 << 1;
const TCP_RST: u8 = 1 << 2;
const TCP_PSH: u8 = 1 << 3;
const TCP_ACK: u8 = 1 << 4;
const TCP_WINDOW: u16 = 16384;
const TCP_MSS: u16 = 1200;

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// Sequence numbers wrap, so "after" is a signed distance, never a
/// plain comparison.
fn seq_after(a: u32, b: u32) -> bool {
    a.wrapping_sub(b) as i32 > 0
}

#[derive(Clone, Copy)]
struct Segment {
    seq: u32,
    ack: u32,
    flags: u8,
    at: usize,    // payload offset in the frame
    bytes: usize, // payload length
    window: u16,
    mss: Option<u16>,
}

#[derive(Clone, Copy)]
struct Conn {
    mac: [u8; 6],
    server: [u8; 4],
    local_port: u16,
    remote_port: u16,
    rcv_nxt: u32,
    window: u16, // what our receive buffer can really still hold
}

/// Validate one TCP segment completely or not at all: the IPv4
/// header was already checked, and here the ports, header length,
/// reserved and urgent bits, flag combinations that cannot occur
/// honestly, and the checksum over pseudo header and segment must
/// all agree before the caller sees a single number from it.
fn parse_tcp(frame: &[u8], ip: &Ipv4, c: &Conn) -> Option<Segment> {
    if ip.protocol != 6 || ip.bytes < 20 {
        return None;
    }
    let tcp = &frame[ip.at..ip.at + ip.bytes];
    if be16(tcp, 0) != c.remote_port || be16(tcp, 2) != c.local_port {
        return None;
    }
    let header = (tcp[12] >> 4) as usize * 4;
    let flags = tcp[13];
    if header < 20
        || header > ip.bytes
        || tcp[12] & 0x0e != 0 // reserved bits
        || flags & 0xe0 != 0 // urgent, ECE and CWR: we offered none of them
        || flags & (TCP_SYN | TCP_FIN) == TCP_SYN | TCP_FIN
        || flags == 0
    {
        return None;
    }
    if checksum(&[&pseudo(ip.source, ip.destination, 6, ip.bytes), tcp]) != 0 {
        return None;
    }
    // Options, walked exactly: end, padding, one MSS, and any other
    // well-shaped option skipped by its own length.  A cut or
    // zero-length option refuses the whole segment.
    let mut mss = None;
    let mut at = 20;
    while at < header {
        match tcp[at] {
            0 => break,
            1 => at += 1,
            kind => {
                let len = *tcp.get(at + 1)? as usize;
                if len < 2 || at + len > header {
                    return None;
                }
                if kind == 2 {
                    if len != 4 || mss.is_some() {
                        return None;
                    }
                    mss = Some(be16(tcp, at + 2));
                }
                at += len;
            }
        }
    }
    Some(Segment {
        seq: be32(tcp, 4),
        ack: be32(tcp, 8),
        flags,
        at: ip.at + header,
        bytes: ip.bytes - header,
        window: be16(tcp, 14),
        mss,
    })
}

/// Take at most one frame off the ring and return it only if it is a
/// valid TCP segment for this connection, from the server, to our
/// address, through the hop we resolved.  ARP and echo requests in
/// passing still get their background answers.
fn poll_segment(n: &mut Net, c: &Conn) -> Option<([u8; MAX_FRAME], Segment)> {
    let Received::Frame(frame, length) = receive(n) else {
        return None;
    };
    let slice = &frame[..length];
    handle_background(n, slice);
    if slice[6..12] != c.mac {
        return None;
    }
    let ip = parse_ipv4(n, slice, false)?;
    if ip.source != c.server || ip.destination != n.ip {
        return None;
    }
    let segment = parse_tcp(slice, &ip, c)?;
    Some((frame, segment))
}

fn send_segment(n: &mut Net, c: &Conn, seq: u32, flags: u8, payload: &[u8], mss: bool) -> bool {
    let header = if mss { 24 } else { 20 };
    if payload.len() > MAX_IP - 20 - header {
        return false;
    }
    let mut tcp = [0u8; MAX_IP - 20];
    put16(&mut tcp, 0, c.local_port);
    put16(&mut tcp, 2, c.remote_port);
    put32(&mut tcp, 4, seq);
    if flags & TCP_ACK != 0 {
        put32(&mut tcp, 8, c.rcv_nxt);
    }
    tcp[12] = ((header / 4) as u8) << 4;
    tcp[13] = flags;
    put16(&mut tcp, 14, c.window);
    if mss {
        tcp[20] = 2; // MSS option
        tcp[21] = 4;
        put16(&mut tcp, 22, TCP_MSS);
    }
    tcp[header..header + payload.len()].copy_from_slice(payload);
    let length = header + payload.len();
    let sum = checksum(&[&pseudo(n.ip, c.server, 6, length), &tcp[..length]]);
    put16(&mut tcp, 16, sum);
    let source = n.ip;
    send_ipv4(n, c.mac, source, c.server, 6, &tcp[..length])
}

pub struct HttpReply {
    pub bytes: usize,
    pub truncated: bool,
    /// Certificates verified whole for HTTPS; 0 for plain HTTP.
    pub certificates: usize,
    /// Bytes of the one Mozilla root loaded; 0 for plain HTTP.
    pub root_bytes: usize,
}

fn parse_ipv4_text(text: &[u8]) -> Option<[u8; 4]> {
    let mut ip = [0u8; 4];
    let mut parts = text.split(|&b| b == b'.');
    for octet in &mut ip {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 {
            return None;
        }
        let mut value = 0u16;
        for &digit in part {
            if !digit.is_ascii_digit() {
                return None;
            }
            value = value * 10 + (digit - b'0') as u16;
        }
        *octet = u8::try_from(value).ok()?;
    }
    parts.next().is_none().then_some(ip)
}

/// One established TCP stream: sequence numbers both ways, the
/// peer's window and MSS, and the 16384-byte receive buffer our
/// advertised window honestly names.  Measured by the browser's RAM
/// receipt as `size_of::<TcpStream>()`.
pub struct TcpStream {
    c: Conn,
    snd_una: u32,
    snd_nxt: u32,
    peer_window: usize,
    peer_mss: usize,
    rx: [u8; TCP_WINDOW as usize],
    rx_at: usize,
    rx_len: usize,
    eof: bool,
}

/// Take one segment for this stream into account, whole: an ACK
/// that is really ours, data trimmed to what is missing and to the
/// buffer, a FIN only where the bytes say it belongs.  Returns
/// whether anything moved.
fn stream_segment(
    n: &mut Net,
    s: &mut TcpStream,
    frame: &[u8; MAX_FRAME],
    seg: Segment,
) -> Result<bool, &'static str> {
    if seg.flags & TCP_RST != 0 {
        return if seg.seq == s.c.rcv_nxt {
            Err("the server reset the connection (RST)")
        } else {
            Ok(false) // a reset for some other moment is not ours
        };
    }
    if seg.flags & TCP_SYN != 0 {
        return Ok(false); // a retransmitted SYN-ACK; the next ACK covers it
    }
    let mut moved = false;
    if seg.flags & TCP_ACK != 0 {
        if seq_after(seg.ack, s.snd_nxt) {
            return Ok(false); // acknowledging bytes never sent: trust none of it
        }
        if !seq_after(s.snd_una, seg.ack) {
            s.peer_window = seg.window as usize;
        }
        if seq_after(seg.ack, s.snd_una) {
            s.snd_una = seg.ack;
            moved = true;
        }
    }
    if seq_after(seg.seq, s.c.rcv_nxt) {
        // A gap.  Nothing is buffered out of order here; the
        // duplicate ACK is what makes an honest peer resend the
        // missing segment.
        send_segment(n, &s.c, s.snd_nxt, TCP_ACK, &[], false);
        return Ok(moved);
    }
    if s.rx_at > 0 {
        s.rx.copy_within(s.rx_at..s.rx_len, 0);
        s.rx_len -= s.rx_at;
        s.rx_at = 0;
    }
    let fin_seq = seg.seq.wrapping_add(seg.bytes as u32);
    let skip = (s.c.rcv_nxt.wrapping_sub(seg.seq) as usize).min(seg.bytes);
    let data = &frame[seg.at + skip..seg.at + seg.bytes];
    let take = data.len().min(s.rx.len() - s.rx_len);
    if take > 0 {
        s.rx[s.rx_len..s.rx_len + take].copy_from_slice(&data[..take]);
        s.rx_len += take;
        s.c.rcv_nxt = s.c.rcv_nxt.wrapping_add(take as u32);
        moved = true;
    }
    let fin = seg.flags & TCP_FIN != 0 && fin_seq == s.c.rcv_nxt && !s.eof;
    if fin {
        s.c.rcv_nxt = s.c.rcv_nxt.wrapping_add(1);
        s.eof = true;
        moved = true;
    }
    s.c.window = (s.rx.len() - s.rx_len) as u16;
    if take > 0 || fin {
        send_segment(n, &s.c, s.snd_nxt, TCP_ACK, &[], false);
    }
    Ok(moved)
}

/// Poll the ring once for this stream.
fn stream_poll(n: &mut Net, s: &mut TcpStream) -> Result<bool, &'static str> {
    match poll_segment(n, &s.c) {
        Some((frame, seg)) => stream_segment(n, s, &frame, seg),
        None => {
            core::hint::spin_loop();
            Ok(false)
        }
    }
}

/// Read what is buffered, or wait for more: 0 only for the peer's
/// FIN at exactly the bytes already drained, an error for silence
/// or a reset, so a cut reply never looks like a whole one.
fn stream_read(n: &mut Net, s: &mut TcpStream, out: &mut [u8]) -> Result<usize, &'static str> {
    stream_read_until(n, s, out, ticks() + 1000)
}

fn stream_read_until(n: &mut Net, s: &mut TcpStream, out: &mut [u8],
                     deadline: u64) -> Result<usize, &'static str> {
    if ticks() >= deadline { return Err("the server stopped sending"); }
    if s.rx_at == s.rx_len && !s.eof {
        s.rx_at = 0;
        s.rx_len = 0;
        if s.c.window != TCP_WINDOW {
            s.c.window = TCP_WINDOW;
            send_segment(n, &s.c, s.snd_nxt, TCP_ACK, &[], false); // the window reopened
        }
        while s.rx_len == 0 && !s.eof {
            if ticks() >= deadline {
                return Err("the server stopped sending");
            }
            stream_poll(n, s)?;
        }
    }
    let take = (s.rx_len - s.rx_at).min(out.len());
    out[..take].copy_from_slice(&s.rx[s.rx_at..s.rx_at + take]);
    s.rx_at += take;
    Ok(take)
}

/// Write every byte, segmented to the peer's MSS and window, one
/// segment in flight at a time, retransmitting the unacknowledged
/// tail each silent second.  Data that arrives while an ACK is
/// waited for is buffered by `stream_segment`, never dropped --
/// that is what makes this a stream TLS can handshake over.
fn stream_write(n: &mut Net, s: &mut TcpStream, bytes: &[u8]) -> Result<(), &'static str> {
    stream_write_until(n, s, bytes, u64::MAX)
}

fn stream_write_until(n: &mut Net, s: &mut TcpStream, bytes: &[u8],
                      until: u64) -> Result<(), &'static str> {
    let mut done = 0;
    while done < bytes.len() {
        if ticks() >= until { return Err("the TCP send deadline expired"); }
        let deadline = (ticks() + 1000).min(until);
        while s.peer_window == 0 {
            if s.eof {
                return Err("the server closed the connection while Flow was sending");
            }
            if ticks() >= deadline {
                return Err("the server's TCP window stayed shut");
            }
            stream_poll(n, s)?;
        }
        let take = (bytes.len() - done)
            .min(s.peer_mss)
            .min(s.peer_window)
            .min(MAX_IP - 40);
        let chunk = &bytes[done..done + take];
        let start = s.snd_nxt;
        if !send_segment(n, &s.c, start, TCP_PSH | TCP_ACK, chunk, false) {
            return Err("the network card would not transmit");
        }
        s.snd_nxt = s.snd_nxt.wrapping_add(take as u32);
        let mut last_send = ticks();
        let deadline = (ticks() + 1000).min(until);
        while s.snd_una != s.snd_nxt {
            if ticks() >= deadline {
                return Err("the server never acknowledged what Flow sent");
            }
            if !stream_poll(n, s)? && ticks() >= last_send + 100 {
                last_send = ticks();
                let offset = s.snd_una.wrapping_sub(start) as usize;
                send_segment(n, &s.c, s.snd_una, TCP_PSH | TCP_ACK, &chunk[offset..], false);
            }
        }
        done += take;
    }
    Ok(())
}

/// FIN and a bounded goodbye, or a reset when the reply was cut at
/// an announced bound or a check failed.  The result is already
/// decided either way, so a silent goodbye changes nothing.
fn stream_close(n: &mut Net, s: &mut TcpStream, abort: bool) {
    if abort {
        send_segment(n, &s.c, s.snd_nxt, TCP_RST | TCP_ACK, &[], false);
        return;
    }
    send_segment(n, &s.c, s.snd_nxt, TCP_FIN | TCP_ACK, &[], false);
    let fin = s.snd_nxt.wrapping_add(1);
    s.snd_nxt = fin;
    let deadline = ticks() + 200;
    let mut again = ticks() + 100;
    while ticks() < deadline && s.snd_una != fin {
        if stream_poll(n, s).is_err() {
            break;
        }
        if ticks() >= again {
            again = ticks() + 100;
            send_segment(
                n,
                &s.c,
                fin.wrapping_sub(1),
                TCP_FIN | TCP_ACK,
                &[],
                false,
            );
        }
    }
}

/// The three-way handshake: SYN retransmitted once a second for
/// five, only a SYN-ACK acknowledging exactly our SYN opens the
/// stream, and the peer's window and MSS are read from it, never
/// assumed.
fn tcp_connect(n: &mut Net, server: [u8; 4], port: u16) -> Result<TcpStream, &'static str> {
    ready(n)?;
    if server == [0; 4] || server == BROADCAST_IP || server[0] == 0 || server[0] >= 224 {
        return Err("not a unicast IPv4 address");
    }
    if server == n.ip {
        return Err("that is this machine's own address");
    }
    let hop = next_hop(n, server)?;
    let mac = resolve(n, hop)?;
    n.queries = n.queries.wrapping_add(1);
    let mut c = Conn {
        mac,
        server,
        local_port: 0xc000 | (n.queries & 0x3fff),
        remote_port: port,
        rcv_nxt: 0,
        window: TCP_WINDOW,
    };
    // An initial sequence from the one unique address this machine
    // has, the timer, and a counter: not a secret, just never the
    // same twice in a boot.
    let iss = (ticks() as u32).wrapping_mul(0x9e37_79b1)
        ^ u32::from_be_bytes([n.mac[2], n.mac[3], n.mac[4], n.mac[5]])
        ^ ((n.queries as u32) << 16);
    if !send_segment(n, &c, iss, TCP_SYN, &[], true) {
        return Err("the network card would not transmit");
    }
    let started = ticks();
    let mut last_send = started;
    let mut opened = None;
    while ticks() < started + 500 {
        if let Some((_, seg)) = poll_segment(n, &c) {
            if seg.flags & TCP_RST != 0 {
                if seg.flags & TCP_ACK == 0 || seg.ack == iss.wrapping_add(1) {
                    return Err("the server refused the connection (RST)");
                }
                continue;
            }
            if seg.flags & (TCP_SYN | TCP_ACK) == TCP_SYN | TCP_ACK
                && seg.ack == iss.wrapping_add(1)
                && seg.bytes == 0
            {
                c.rcv_nxt = seg.seq.wrapping_add(1);
                opened = Some((seg.window as usize, seg.mss));
                break;
            }
            // Anything else in this state is not an answer to our SYN.
        } else {
            core::hint::spin_loop();
        }
        if ticks() >= last_send + 100 {
            last_send = ticks();
            send_segment(n, &c, iss, TCP_SYN, &[], true);
        }
    }
    let (peer_window, mss) = opened.ok_or("TCP handshake got no answer in five seconds")?;
    if mss == Some(0) {
        return Err("the server offered an MSS of zero");
    }
    serial::write(b"NET TCP connected to ");
    log_ip(server);
    serial::write(b":");
    serial::num(port as u64);
    serial::write(b"\n");
    let s = TcpStream {
        c,
        snd_una: iss.wrapping_add(1),
        snd_nxt: iss.wrapping_add(1),
        peer_window,
        // 536 is the RFC's default when no MSS option came.
        peer_mss: mss.map_or(536, |m| m as usize),
        rx: [0; TCP_WINDOW as usize],
        rx_at: 0,
        rx_len: 0,
        eof: false,
    };
    send_segment(n, &s.c, s.snd_nxt, TCP_ACK, &[], false);
    Ok(s)
}

fn valid_get(
    host: &[u8],
    port: u16,
    path: &[u8],
    cookie: &[u8],
    body: &[u8],
    out: &[u8],
) -> Result<(), &'static str> {
    if port == 0
        || host.is_empty()
        || host.len() > 253
        || !host.iter().all(|&b| (0x21..0x7f).contains(&b))
        || path.is_empty()
        || path[0] != b'/'
        || path.len() > 384
        || !path.iter().all(|&b| (0x21..0x7f).contains(&b))
        || cookie.len() > 512
        || !cookie.iter().all(|&b| (0x20..0x7f).contains(&b))
        || body.len() > 768
        || !body.iter().all(|&b| (0x21..0x7f).contains(&b))
        || out.len() < 64
    {
        return Err("http <host> [port] [path], path starting with /");
    }
    Ok(())
}

/// The whole HTTP/1.1 GET request, built before any packet is sent
/// so one that cannot fit refuses first.  The browser may offer
/// gzip (it decodes one bounded, CRC-checked layer); the Terminal
/// asks identity, because it shows raw bytes.
fn build_request(
    host: &[u8],
    port: u16,
    default_port: u16,
    path: &[u8],
    accept_gzip: bool,
    kind: u8, // 0 page, 1 picture, 2 stylesheet
    cookie: &[u8],
    body: &[u8],
    request: &mut [u8; 2816],
) -> usize {
    let mut at = 0;
    let put = |request: &mut [u8; 2816], at: &mut usize, bytes: &[u8]| {
        request[*at..*at + bytes.len()].copy_from_slice(bytes);
        *at += bytes.len();
    };
    put(request, &mut at, if body.is_empty() { b"GET ".as_slice() } else { b"POST " });
    put(request, &mut at, path);
    put(request, &mut at, b" HTTP/1.1\r\nHost: ");
    put(request, &mut at, host);
    if port != default_port {
        let mut digits = [0u8; 6];
        digits[0] = b':';
        let mut value = port;
        let mut reversed = [0u8; 5];
        let mut count = 0;
        while value > 0 {
            reversed[count] = b'0' + (value % 10) as u8;
            value /= 10;
            count += 1;
        }
        for i in 0..count {
            digits[1 + i] = reversed[count - 1 - i];
        }
        put(request, &mut at, &digits[..1 + count]);
    }
    put(
        request,
        &mut at,
        if kind == 1 {
            b"\r\nUser-Agent: Flow-OS/1\r\nAccept: image/png, image/jpeg, image/gif\r\nAccept-Encoding: identity\r\n".as_slice()
        } else if kind == 2 {
            b"\r\nUser-Agent: Flow-OS/1\r\nAccept: text/css\r\nAccept-Encoding: identity\r\n"
        } else if accept_gzip {
            b"\r\nUser-Agent: Flow-OS/1\r\nAccept: text/html, text/plain\r\nAccept-Language: ar, en\r\nAccept-Encoding: gzip, identity\r\n".as_slice()
        } else {
            b"\r\nUser-Agent: Flow-OS/1\r\nAccept: text/html, text/plain\r\nAccept-Encoding: identity\r\n"
        },
    );
    if !cookie.is_empty() {
        put(request, &mut at, b"Cookie: ");
        put(request, &mut at, cookie);
        put(request, &mut at, b"\r\n");
    }
    if !body.is_empty() {
        put(request, &mut at, b"Content-Type: application/x-www-form-urlencoded\r\nContent-Length: ");
        let (mut v, mut rev, mut n) = (body.len(), [0u8; 6], 0);
        while v > 0 { rev[n] = b'0' + (v % 10) as u8; v /= 10; n += 1; }
        for i in 0..n { let d = rev[n-1-i]; put(request, &mut at, &[d]); }
        put(request, &mut at, b"\r\n");
    }
    put(request, &mut at, b"Connection: close\r\n\r\n");
    put(request, &mut at, body);
    at
}

/// One HTTP/1.1 GET over one TCP stream, into the caller's buffer.
/// The host may be an IPv4 address or a name our DNS can resolve.
/// A reply larger than the buffer is truncated and said so, never
/// silently completed.  One GET is all this is -- the browser
/// follows redirects by fetching again and decodes chunked coding
/// itself (browser.rs).  `Connection: close` is asked for, and the
/// peer's FIN is what ends a complete reply.
pub fn http_get(
    host: &[u8],
    port: u16,
    path: &[u8],
    accept_gzip: bool,
    kind: u8, // 0 page, 1 picture, 2 stylesheet
    cookie: &[u8],
    body: &[u8],
    out: &mut [u8],
) -> Result<HttpReply, &'static str> {
    valid_get(host, port, path, cookie, body, out)?;
    // DNS claims the rings itself, so a name is resolved before this
    // connection takes them.
    let server = match parse_ipv4_text(host) {
        Some(ip) => ip,
        None => dns_lookup(host)?,
    };
    let Some(_claim) = claim() else {
        return Err("the network is busy");
    };
    let n = state();
    let mut request = [0u8; 2816];
    let at = build_request(host, port, 80, path, accept_gzip, kind, cookie, body, &mut request);
    let mut s = tcp_connect(n, server, port)?;
    let result = (|| {
        stream_write(n, &mut s, &request[..at])?;
        let mut received = 0usize;
        let mut truncated = false;
        loop {
            if received == out.len() {
                let mut extra = [0u8; 1];
                truncated = stream_read(n, &mut s, &mut extra)? > 0;
                break;
            }
            let read = stream_read(n, &mut s, &mut out[received..])?;
            if read == 0 {
                break;
            }
            received += read;
        }
        if received == 0 {
            return Err("the server sent no reply");
        }
        Ok((received, truncated))
    })();
    let (received, truncated) = match result {
        Ok(done) => done,
        Err(e) => {
            stream_close(n, &mut s, true);
            return Err(e);
        }
    };
    stream_close(n, &mut s, truncated);
    if !out[..received].starts_with(b"HTTP/") {
        return Err("what answered was not an HTTP response");
    }
    serial::write(b"NET HTTP ");
    serial::num(received as u64);
    serial::write(if truncated {
        b" bytes, truncated\n"
    } else {
        b" bytes, closed by FIN\n"
    });
    Ok(HttpReply {
        bytes: received,
        truncated,
        certificates: 0,
        root_bytes: 0,
    })
}

/// net.rs's stream wearing https.rs's one transport shape.
struct StreamTransport<'a> {
    n: &'a mut Net,
    s: &'a mut TcpStream,
}

impl https::Transport for StreamTransport<'_> {
    fn read_some(&mut self, out: &mut [u8]) -> Result<usize, &'static str> {
        stream_read(self.n, self.s, out)
    }
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        stream_write(self.n, self.s, bytes)
    }
}

/// One verified HTTPS GET (https.rs has the order and the bounds).
/// The caller has already hashed Mozilla's root store whole against
/// the kernel's compiled-in hash (roots.rs) and hands in the lookup
/// that loads the one matching root during the handshake; RDRAND or
/// no connection and the RTC's UTC time for the dates are decided
/// here, before DNS or any packet.
#[allow(clippy::too_many_arguments)]
pub fn https_get(
    host: &[u8],
    port: u16,
    path: &[u8],
    accept_gzip: bool,
    kind: u8, // 0 page, 1 picture, 2 stylesheet
    cookie: &[u8],
    body: &[u8],
    trust: &mut https::Trust,
    out: &mut [u8],
) -> Result<HttpReply, &'static str> {
    valid_get(host, port, path, cookie, body, out)?;
    let mut entropy = [0u8; 96];
    if !account::rdrand_bytes(&mut entropy) {
        return Err("HTTPS refused: this CPU has no RDRAND, and TLS keys take nothing weaker");
    }
    let Some(now) = rtc::now().and_then(|t| {
        x509::unix_time(t.year, t.month, t.day, t.hour, t.minute, t.second)
    }) else {
        account::wipe(&mut entropy);
        return Err("HTTPS refused: the RTC gives no usable UTC time for the dates");
    };
    let address = parse_ipv4_text(host);
    let server = match address {
        Some(ip) => ip,
        None => dns_lookup(host)?,
    };
    let Some(_claim) = claim() else {
        account::wipe(&mut entropy);
        return Err("the network is busy");
    };
    let n = state();
    let mut request = [0u8; 2816];
    let at = build_request(host, port, 443, path, accept_gzip, kind, cookie, body, &mut request);
    let mut s = match tcp_connect(n, server, port) {
        Ok(s) => s,
        Err(e) => {
            account::wipe(&mut entropy);
            return Err(e);
        }
    };
    let mut workspace = https::Workspace::new();
    let result = https::get(
        &mut StreamTransport { n: &mut *n, s: &mut s },
        host,
        if address.is_some() { b"" } else { host },
        &request[..at],
        trust,
        now,
        &mut entropy,
        out,
        &mut workspace,
    );
    let reply = match result {
        Ok(reply) => reply,
        Err(e) => {
            // A failed check ends the connection at once; the request
            // was never sent, and nothing is shown from the reply.
            stream_close(n, &mut s, true);
            return Err(e);
        }
    };
    stream_close(n, &mut s, reply.truncated);
    if reply.bytes == 0 || !out[..reply.bytes].starts_with(b"HTTP/") {
        return Err("what answered over TLS was not an HTTP response");
    }
    serial::write(b"NET HTTPS ");
    serial::num(reply.bytes as u64);
    serial::write(b" bytes, certificates=");
    serial::num(reply.certificates as u64);
    serial::write(b", one Mozilla root loaded=");
    serial::num(reply.root_bytes as u64);
    serial::write(b" bytes");
    serial::write(if reply.truncated {
        b", truncated\n"
    } else {
        b", close_notify\n"
    });
    Ok(HttpReply {
        bytes: reply.bytes,
        truncated: reply.truncated,
        certificates: reply.certificates,
        root_bytes: reply.root_bytes,
    })
}
