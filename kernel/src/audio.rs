//! First real sound: an Intel High Definition Audio controller.
//!
//! HDA over AC'97 on purpose.  AC'97 is the easier QEMU device and
//! dead hardware: no machine of the last fifteen years has one,
//! while the HDA register and codec model here is what QEMU's
//! ich9-intel-hda and essentially every modern PC sound device
//! speak.  The price is real -- a CORB/RIRB verb ring, codec widget
//! discovery and stream descriptors instead of a handful of I/O
//! ports -- and it is the price of the driver meaning anything off
//! the emulator.
//!
//! What this is: one controller (PCI class 04/03, BAR0 sized and
//! bounded before paging maps exactly that window), polling only
//! with the PCI interrupt disabled, the first codec with a usable
//! analogue output, and one output stream.  Widgets are discovered,
//! not assumed: function groups, then pins that can drive output,
//! then a bounded walk back through connection lists (selectors and
//! mixers included) to a stereo DAC that advertises 48 kHz 16-bit.
//! Playback is one bounded DMA buffer of our own frames behind a
//! two-entry BDL -- the sound, then 100 ms of silence so the stream
//! can be stopped after the buffer-complete status without hearing
//! the loop wrap -- and every wait has a deadline on the tick.
//!
//! On top: a generated sine tone and small PCM16 WAV files from
//! FLOWDATA (plus bounded MPEG Layer III files; mono or stereo, the sample rates HDA can name and the
//! DAC advertises, converted to stereo).  What is NOT here, plainly:
//! recording, HDMI/DisplayPort audio, more than one codec or stream,
//! mixing, volume UI (amplifiers are unmuted at their 0 dB step),
//! resampling, other compressed formats, interrupts, hot-plug, and any
//! claim about real hardware: this is proven on QEMU's
//! ich9-intel-hda with hda-output, recorded through its wav
//! audiodev and measured, and nowhere else yet.
//!
//! Concurrency follows the other polling drivers: boot and the UI
//! task call in, interrupt handlers never touch this module, disk
//! reads take the same interrupts-off lock the desktop uses, and a
//! playback blocks the Terminal for its own length while the timer
//! keeps scheduling everything else.

use super::{io, ptr, serial, storage, Frames, PAGE, TICKS};
use core::arch::asm;
use core::sync::atomic::{fence, Ordering};

#[path = "audio_preview.rs"]
mod preview;
pub(crate) use preview::{call as preview_call, close as preview_close,
    poll as preview_poll, timer as preview_timer};
#[path = "mp3.rs"]
mod mp3;

const BUFFER_PAGES: u64 = 64; // 256 KiB of DMA, silence tail included
/// Streaming (the video player's sound): the same DMA buffer as a
/// ring of eight 8192-frame segments the desktop refills behind the
/// hardware position, so sound runs beside the picture instead of
/// blocking the task the way one-shot playback does.
const STREAM_SEGMENTS: usize = 8;
const STREAM_SEGMENT_FRAMES: u64 = 8192;
const STREAM_BUFFER_FRAMES: u64 = STREAM_SEGMENTS as u64 * STREAM_SEGMENT_FRAMES;
const FILE_PAGES: u64 = 64; // a WAV file of at most 256 KiB
const STREAM_TAG: u32 = 1;
const MP3_PAGES: u64 = mp3::MAX_BYTES as u64 / PAGE;
const MP3_PCM_RESERVE_PAGES: u64 = 16 * 1024 * 1024 / PAGE;

// ---- PCI --------------------------------------------------------------------
//
// The fourth copy of the 0xcf8/0xcfc dance (storage, net, usb, now
// this).  net.rs predicted a merge at the third driver; the merge is
// still owed, and noted here rather than silently grown.

#[derive(Clone, Copy)]
pub struct Device {
    pub mmio: u64,
    pub mmio_bytes: u64,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor: u16,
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

/// Size BAR0 the way PCI requires, put it back exactly, then enable
/// memory space and bus mastering with the interrupt disabled: this
/// is a polling driver.  HDA register windows are 16 KiB in QEMU and
/// on real controllers; anything wildly else is refused.
fn bar0(bus: u8, device: u8, function: u8) -> Option<(u64, u64)> {
    let low = pci_read(bus, device, function, 0x10);
    if low & 1 != 0 {
        return None;
    }
    let kind = (low >> 1) & 3;
    if kind != 0 && kind != 2 {
        return None;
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
    if !(0x1000..=1024 * 1024).contains(&bytes) || !bytes.is_power_of_two() || base % bytes != 0 {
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

/// The first HDA controller by class, before paging, touching no
/// registers: the caller maps exactly the window found here.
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
                if id & 0xffff == 0xffff {
                    continue;
                }
                // Class 04 (multimedia), subclass 03 (HD Audio).
                if pci_read(bus as u8, device, function, 0x08) >> 16 != 0x0403 {
                    continue;
                }
                let Some((mmio, mmio_bytes)) = bar0(bus as u8, device, function) else {
                    serial::write(b"AUDIO HDA with an unusable BAR0, skipped\n");
                    continue;
                };
                serial::write(b"PCI HDA at ");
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
                    vendor: id as u16,
                    device_id: (id >> 16) as u16,
                });
            }
        }
    }
    serial::write(b"AUDIO no HD Audio controller found\n");
    None
}

// ---- controller registers -----------------------------------------------------

const GCAP: u64 = 0x00;
const GCTL: u64 = 0x08;
const WAKEEN: u64 = 0x0c;
const STATESTS: u64 = 0x0e;
const INTCTL: u64 = 0x20;
const CORBLBASE: u64 = 0x40;
const CORBWP: u64 = 0x48;
const CORBRP: u64 = 0x4a;
const CORBCTL: u64 = 0x4c;
const CORBSIZE: u64 = 0x4e;
const RIRBLBASE: u64 = 0x50;
const RIRBWP: u64 = 0x58;
const RINTCNT: u64 = 0x5a;
const RIRBCTL: u64 = 0x5c;
const RIRBSIZE: u64 = 0x5e;

fn ticks() -> u64 {
    TICKS.load(Ordering::SeqCst)
}

fn sleep_ticks(n: u64) {
    let end = ticks() + n;
    while ticks() < end {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}

#[derive(Clone, Copy)]
struct Widget {
    nid: u8,
    kind: u32, // 0 DAC, 2 mixer, 3 selector, 4 pin
    cap: u32,
}

struct State {
    device: Device,
    stream: u64, // MMIO offset of our output stream descriptor
    corb: u64,
    rirb: u64,
    corb_entries: usize,
    rirb_entries: usize,
    rirb_rp: usize,
    bdl: u64,
    buffer: u64,
    file: u64,
    // Optional larger input cache: failure leaves WAV and small MP3 intact.
    mp3_file: Option<u64>,
    // Optional finite PCM staging, never reused while DMA is running.
    mp3_pcm: Option<(u64, usize)>,
    codec: u8,
    codec_vendor: u32,
    afg: u8,
    dac: Widget,
    pin: Widget,
    pin_cap: u32,
    pcm: u32,
    /// Pin first, DAC last; the connection index each node uses to
    /// reach the next (meaningless on the DAC itself).
    path: [(Widget, u8); 8],
    path_len: usize,
    plays: u64,
    last_frames: u64,
    /// Streaming state: timeline frame the ring started at, the next
    /// timeline frame to fill, and the loop accounting that turns
    /// the hardware LPIB into an absolute timeline position.
    stream_active: bool,
    stream_rate: u32,
    stream_start_frame: u64,
    stream_next_frame: u64,
    stream_loops: u64,
    stream_last_lpib: u64,
    stream_refills: u64,
}

static mut FOUND: Option<Device> = None;
static mut STATE: Option<State> = None;
static mut MP3_PLAYBACK: mp3::Playback = mp3::Playback::new();

#[derive(Clone, Copy)]
pub struct Status {
    pub present: bool,
    pub ready: bool,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor: u16,
    pub device_id: u16,
    pub codec: u8,
    pub codec_vendor: u32,
    pub dac: u8,
    pub pin: u8,
    pub plays: u64,
    pub last_frames: u64,
}

pub fn status() -> Status {
    let found = unsafe { *ptr::addr_of!(FOUND) };
    let mut s = Status {
        present: found.is_some(),
        ready: false,
        bus: 0,
        device: 0,
        function: 0,
        vendor: 0,
        device_id: 0,
        codec: 0,
        codec_vendor: 0,
        dac: 0,
        pin: 0,
        plays: 0,
        last_frames: 0,
    };
    if let Some(d) = found {
        s.bus = d.bus;
        s.device = d.device;
        s.function = d.function;
        s.vendor = d.vendor;
        s.device_id = d.device_id;
    }
    if let Some(state) = unsafe { &*ptr::addr_of!(STATE) } {
        s.ready = true;
        s.codec = state.codec;
        s.codec_vendor = state.codec_vendor;
        s.dac = state.dac.nid;
        s.pin = state.pin.nid;
        s.plays = state.plays;
        s.last_frames = state.last_frames;
    }
    s
}

impl State {
    fn r8(&self, at: u64) -> u8 {
        unsafe { ((self.device.mmio + at) as *const u8).read_volatile() }
    }
    fn r16(&self, at: u64) -> u16 {
        unsafe { ((self.device.mmio + at) as *const u16).read_volatile() }
    }
    fn r32(&self, at: u64) -> u32 {
        unsafe { ((self.device.mmio + at) as *const u32).read_volatile() }
    }
    fn w8(&self, at: u64, value: u8) {
        unsafe { ((self.device.mmio + at) as *mut u8).write_volatile(value) }
    }
    fn w16(&self, at: u64, value: u16) {
        unsafe { ((self.device.mmio + at) as *mut u16).write_volatile(value) }
    }
    fn w32(&self, at: u64, value: u32) {
        unsafe { ((self.device.mmio + at) as *mut u32).write_volatile(value) }
    }

    // ---- codec verbs over CORB/RIRB ------------------------------------------

    /// One verb, one answer, a deadline.  Unsolicited responses are
    /// stepped over; an answer from another codec is not ours.
    fn verb(&mut self, nid: u8, payload: u32) -> Option<u32> {
        let wp = (self.r16(CORBWP) & 0xff) as usize;
        let next = (wp + 1) % self.corb_entries;
        let command = (self.codec as u32) << 28 | (nid as u32) << 20 | payload & 0xf_ffff;
        unsafe { ((self.corb + (next as u64) * 4) as *mut u32).write_volatile(command) };
        fence(Ordering::SeqCst);
        self.w16(CORBWP, next as u16);
        let deadline = ticks() + 50;
        loop {
            let rirb_wp = (self.r16(RIRBWP) & 0xff) as usize;
            if rirb_wp != self.rirb_rp {
                self.rirb_rp = (self.rirb_rp + 1) % self.rirb_entries;
                let at = self.rirb + (self.rirb_rp as u64) * 8;
                let response = unsafe { (at as *const u32).read_volatile() };
                let extended = unsafe { ((at + 4) as *const u32).read_volatile() };
                if extended & (1 << 4) != 0 {
                    continue; // unsolicited; we asked for none
                }
                if (extended >> 28) as u8 != self.codec {
                    continue;
                }
                return Some(response);
            }
            if ticks() >= deadline {
                return None;
            }
            core::hint::spin_loop();
        }
    }

    fn param(&mut self, nid: u8, parameter: u32) -> Option<u32> {
        self.verb(nid, 0xf_0000 | parameter)
    }

    fn subnodes(&mut self, nid: u8) -> Option<(u8, u8)> {
        let value = self.param(nid, 0x04)?;
        let (start, count) = ((value >> 16) as u8, value as u8);
        (count > 0 && count <= 64 && start > 0 && (start as u16) + (count as u16) <= 128)
            .then_some((start, count))
    }

    /// A widget's connection list, range entries expanded, capped.
    fn connections(&mut self, widget: Widget) -> ([u8; 32], usize) {
        let nid = widget.nid;
        let mut out = [0u8; 32];
        let mut n = 0;
        let Some(info) = self.param(nid, 0x0f) else {
            return (out, 0);
        };
        let wanted = (info & 0x7f) as usize;
        let long = info & 0x80 != 0;
        if wanted > 32 {
            return (out, 0);
        }
        if wanted == 0 {
            // QEMU's hda-output pin does this: the widget capability
            // says a connection list exists and entry zero names its
            // DAC, while the length parameter answers zero.  Believe
            // the entries, bounded to the first group and stopping
            // at the first empty slot, rather than the length.
            if widget.cap & (1 << 8) != 0 {
                if let Some(response) = self.verb(nid, 0xf_0200) {
                    for slot in 0..4 {
                        let raw = ((response >> (slot * 8)) & 0x7f) as u8;
                        if raw == 0 {
                            break;
                        }
                        out[n] = raw;
                        n += 1;
                    }
                }
            }
            return (out, n);
        }
        let per = if long { 2 } else { 4 };
        let mut index = 0;
        while n < wanted && index < 32 {
            let Some(response) = self.verb(nid, 0xf_0200 | index as u32) else {
                break;
            };
            for slot in 0..per {
                if n >= wanted {
                    break;
                }
                let (raw, range) = if long {
                    let raw = (response >> (slot * 16)) & 0xffff;
                    ((raw & 0x7fff) as u8, raw & 0x8000 != 0)
                } else {
                    let raw = (response >> (slot * 8)) & 0xff;
                    ((raw & 0x7f) as u8, raw & 0x80 != 0)
                };
                if raw == 0 {
                    continue;
                }
                if range && n > 0 && raw > out[n - 1] {
                    let mut fill = out[n - 1] + 1;
                    while fill <= raw && n < wanted {
                        out[n] = fill;
                        n += 1;
                        fill += 1;
                    }
                } else {
                    out[n] = raw;
                    n += 1;
                }
            }
            index += per;
        }
        (out, n)
    }

    /// Walk from a pin back to a usable DAC.  Bounded depth, no
    /// revisiting, only selectors and mixers in between: a path we
    /// cannot describe is a path we do not drive.
    fn find_path(
        &mut self,
        widgets: &[Widget],
        node: Widget,
        visited: &mut [bool; 128],
        path: &mut [(Widget, u8); 8],
        depth: usize,
    ) -> Option<usize> {
        if depth >= path.len() || visited[node.nid as usize] {
            return None;
        }
        visited[node.nid as usize] = true;
        let (list, count) = self.connections(node);
        for (index, &nid) in list[..count].iter().enumerate() {
            let Some(&next) = widgets.iter().find(|w| w.nid == nid) else {
                continue;
            };
            path[depth] = (node, index as u8);
            if next.kind == 0 {
                if self.usable_dac(next) && depth + 1 < path.len() {
                    path[depth + 1] = (next, 0);
                    return Some(depth + 2);
                }
                continue;
            }
            if matches!(next.kind, 2 | 3) {
                if let Some(len) = self.find_path(widgets, next, visited, path, depth + 1) {
                    return Some(len);
                }
            }
        }
        visited[node.nid as usize] = false;
        None
    }

    fn pcm_cap(&mut self, widget: Widget) -> u32 {
        // Format override (cap bit 4) means the widget answers for
        // itself; otherwise the function group does.
        let nid = if widget.cap & (1 << 4) != 0 {
            widget.nid
        } else {
            self.afg
        };
        self.param(nid, 0x0a).unwrap_or(0)
    }

    fn usable_dac(&mut self, widget: Widget) -> bool {
        if widget.cap & 1 == 0 {
            return false; // not stereo
        }
        let pcm = self.pcm_cap(widget);
        // 48 kHz is bit 6, 16-bit is bit 17.  A codec that reports
        // nothing at all gets the benefit of the doubt; one that
        // reports and excludes them is believed.
        pcm == 0 || pcm & (1 << 6) != 0 && pcm & (1 << 17) != 0
    }

    /// One codec: an audio function group, its widgets, and the
    /// best output pin that really reaches a DAC.  Line out,
    /// speaker and headphone pins that claim a connection win over
    /// the rest; a pin with no path is decoration.
    fn probe_codec(&mut self, codec: u8) -> bool {
        self.codec = codec;
        let Some(vendor) = self.param(0, 0x00) else {
            return false;
        };
        let Some((start, count)) = self.subnodes(0) else {
            return false;
        };
        for afg in start..start + count {
            if self.param(afg, 0x05).map(|t| t & 0x7f) != Some(1) {
                continue; // not an audio function group
            }
            self.afg = afg;
            let Some((wstart, wcount)) = self.subnodes(afg) else {
                continue;
            };
            let blank = Widget {
                nid: 0,
                kind: 99,
                cap: 0,
            };
            let mut widgets = [blank; 64];
            let mut n = 0;
            for nid in wstart..wstart + wcount {
                if let Some(cap) = self.param(nid, 0x09) {
                    widgets[n] = Widget {
                        nid,
                        kind: (cap >> 20) & 0xf,
                        cap,
                    };
                    n += 1;
                }
            }
            // Candidate pins, best first.
            let mut pins: [(i32, Widget, u32); 16] = [(i32::MIN, blank, 0); 16];
            let mut pin_count = 0;
            for &widget in &widgets[..n] {
                if widget.kind != 4 || pin_count >= pins.len() {
                    continue;
                }
                let pin_cap = self.param(widget.nid, 0x0c).unwrap_or(0);
                if pin_cap & (1 << 4) == 0 {
                    continue; // cannot drive output
                }
                let config = self.verb(widget.nid, 0xf_1c00).unwrap_or(0);
                let connectivity = config >> 30;
                let device = (config >> 20) & 0xf;
                let mut score = match device {
                    0 => 40, // line out
                    1 => 30, // speaker
                    2 => 20, // headphone out
                    _ => 0,
                };
                if connectivity == 1 {
                    score -= 100; // "no physical connection"
                }
                pins[pin_count] = (score, widget, pin_cap);
                pin_count += 1;
            }
            pins[..pin_count].sort_unstable_by(|a, b| b.0.cmp(&a.0));
            for &(_, pin, pin_cap) in &pins[..pin_count] {
                let mut visited = [false; 128];
                let mut path = [(blank, 0u8); 8];
                if let Some(len) = self.find_path(&widgets[..n], pin, &mut visited, &mut path, 0) {
                    self.codec_vendor = vendor;
                    self.pin = pin;
                    self.pin_cap = pin_cap;
                    self.dac = path[len - 1].0;
                    self.pcm = self.pcm_cap(self.dac);
                    self.path = path;
                    self.path_len = len;
                    return true;
                }
            }
        }
        false
    }

    // ---- configuring the path --------------------------------------------------

    fn unmute(&mut self, widget: Widget, output: bool, index: u8) -> Option<()> {
        let present = if output { 1 << 2 } else { 1 << 1 };
        if widget.cap & present == 0 {
            return Some(());
        }
        let nid = if widget.cap & (1 << 3) != 0 {
            widget.nid
        } else {
            self.afg
        };
        let cap = self
            .param(nid, if output { 0x0e } else { 0x0d })
            .unwrap_or(0);
        // The offset step is 0 dB, not maximum.  A codec that
        // claims an amplifier and then reports no capability at all
        // (QEMU's hda-output) gets full scale instead: step zero
        // there is silence, measured, not 0 dB.
        let gain = if cap == 0 { 0x7f } else { cap & 0x7f };
        let payload = 0x3_0000
            | if output { 1 << 15 } else { 1 << 14 }
            | 1 << 13
            | 1 << 12
            | (index as u32) << 8
            | gain;
        self.verb(widget.nid, payload).map(|_| ())
    }

    fn configure(&mut self, format: u16) -> Option<()> {
        self.verb(self.afg, 0x7_0500)?; // D0
        for i in 0..self.path_len {
            let (widget, index) = self.path[i];
            self.verb(widget.nid, 0x7_0500)?;
            if i + 1 < self.path_len {
                if widget.kind != 2 {
                    // Selectors and pins choose; a mixer sums.
                    self.verb(widget.nid, 0x7_0100 | index as u32)?;
                }
                self.unmute(widget, false, index)?;
            }
            self.unmute(widget, true, 0)?;
        }
        self.verb(self.dac.nid, 0x2_0000 | format as u32)?;
        self.verb(self.dac.nid, 0x7_0600 | STREAM_TAG << 4)?; // tag, channel 0
        if self.pin_cap & (1 << 16) != 0 {
            self.verb(self.pin.nid, 0x7_0c02)?; // EAPD on
        }
        let hp = if self.pin_cap & (1 << 3) != 0 {
            0x80
        } else {
            0
        };
        self.verb(self.pin.nid, 0x7_0700 | 0x40 | hp)?; // output enable
        Some(())
    }

    // ---- the stream --------------------------------------------------------------

    fn sd_ctl(&self) -> u32 {
        self.r32(self.stream) & 0xff_ffff
    }
    fn set_sd_ctl(&self, value: u32) {
        self.w16(self.stream, value as u16);
        self.w8(self.stream + 2, (value >> 16) as u8);
    }

    fn reset_stream(&self) -> bool {
        self.set_sd_ctl(0);
        self.set_sd_ctl(1); // SRST
        // QEMU 6.2's emulated stream performs the reset in the write
        // handler, then clears SRST immediately. Do not waive the latch
        // check on physical codecs. FIFORDY is set by the emulator's reset.
        if self.codec_vendor >> 16 == 0x1af4
            && self.sd_ctl() & 3 == 0 && self.r8(self.stream + 3) & (1 << 5) != 0
        {
            return true;
        }
        let deadline = ticks() + 50;
        while self.sd_ctl() & 1 == 0 {
            if ticks() >= deadline {
                return false;
            }
            core::hint::spin_loop();
        }
        self.set_sd_ctl(0);
        let deadline = ticks() + 50;
        while self.sd_ctl() & 1 != 0 {
            if ticks() >= deadline {
                return false;
            }
            core::hint::spin_loop();
        }
        true
    }

    /// Play `data` bytes already sitting in the DMA buffer, once.
    /// The BDL is the sound (padded to the 128 bytes HDA wants,
    /// interrupt-on-complete set) and then 100 ms of silence: the
    /// buffer-complete status lands at the end of the sound, and
    /// the stream is stopped inside the silence instead of wrapping
    /// round to the start again.
    fn play_dma(&mut self, data: usize, rate: u32, format: u16) -> Result<u64, &'static str> {
        self.play_dma_at(self.buffer, (BUFFER_PAGES * PAGE) as usize, data, rate, format, false)
    }

    /// Finite DMA over one checked contiguous PCM region. MP3 uses an
    /// optional larger cache and one second of silent tail to ensure
    /// even a slow virtual machine can stop before the loop wraps.
    fn play_dma_at(
        &mut self, address: u64, capacity: usize, data: usize, rate: u32,
        format: u16, mp3: bool,
    ) -> Result<u64, &'static str> {
        let padded = self.prepare_finite_dma(address, capacity, data, rate, format, mp3)?;
        fence(Ordering::SeqCst);
        let started = ticks();
        self.set_sd_ctl(STREAM_TAG << 20 | 1 << 1); // RUN
        let expected = (padded as u64) * 100 / ((rate as u64) * 4);
        let deadline = started + if mp3 { expected.saturating_mul(4) + 1000 } else { expected + 200 };
        let mut done = false;
        while ticks() < deadline {
            if self.r8(self.stream + 3) & (1 << 2) != 0 {
                done = true; // BCIS: the sound buffer completed
                break;
            }
            unsafe { asm!("hlt", options(nomem, nostack)) };
        }
        if done {
            sleep_ticks(3); // let the FIFO drain into the silence
        }
        let lpib = self.r32(self.stream + 0x04);
        self.set_sd_ctl(STREAM_TAG << 20); // stop
        if !done {
            return Err("sound: the stream never completed");
        }
        self.plays += 1;
        self.last_frames = (data / 4) as u64;
        serial::write(b"AUDIO played frames=");
        serial::num(self.last_frames);
        serial::write(b" rate=");
        serial::num(rate as u64);
        serial::write(b" ticks=");
        serial::num(ticks() - started);
        serial::write(b" LPIB=");
        serial::num(lpib as u64);
        serial::write(b"\n");
        Ok(ticks() - started)
    }

    /// Install a finite buffer and silence tail, but leave RUN off.
    fn prepare_finite_dma(
        &mut self, address: u64, capacity: usize, data: usize, rate: u32,
        format: u16, long_tail: bool,
    ) -> Result<usize, &'static str> {
        // One output stream: a one-shot sound ends any video stream
        // rather than fighting it for the descriptor.
        self.stop_stream();
        let padded = data.div_ceil(128) * 128;
        let silence = ((rate as usize) * 4 / if long_tail { 1 } else { 10 }).div_ceil(128) * 128;
        if data == 0 || padded.checked_add(silence).is_none_or(|total| total > capacity) {
            return Err("sound: longer than the DMA buffer");
        }
        // Only the real decoded samples were written. Pad the first BDL
        // entry and clear the entire terminal silence entry.
        unsafe {
            ptr::write_bytes((address as *mut u8).add(data), 0, padded + silence - data);
        }
        if !self.reset_stream() {
            return Err("sound: the stream would not reset");
        }
        self.w8(self.stream + 3, 0x1c); // clear BCIS/FIFOE/DESE
        for (i, (offset, len, ioc)) in [(0usize, padded, 1u32), (padded, silence, 0)]
            .iter()
            .enumerate()
        {
            let at = self.bdl + (i as u64) * 16;
            unsafe {
                (at as *mut u64).write_volatile(address + *offset as u64);
                ((at + 8) as *mut u32).write_volatile(*len as u32);
                ((at + 12) as *mut u32).write_volatile(*ioc);
            }
        }
        self.w32(self.stream + 0x08, (padded + silence) as u32); // CBL
        self.w16(self.stream + 0x0c, 1); // LVI: two entries
        self.w16(self.stream + 0x12, format);
        self.w32(self.stream + 0x18, self.bdl as u32);
        self.w32(self.stream + 0x1c, (self.bdl >> 32) as u32);
        self.set_sd_ctl(STREAM_TAG << 20);
        self.configure(format)
            .ok_or("sound: the codec stopped answering")?;
        Ok(padded)
    }

    fn buffer_bytes(&mut self) -> &'static mut [u8] {
        unsafe {
            core::slice::from_raw_parts_mut(self.buffer as *mut u8, (BUFFER_PAGES * PAGE) as usize)
        }
    }

    /// Fill one ring segment: `fill` writes stereo PCM16 for the
    /// timeline frames starting at `frame` (silence past the end is
    /// the caller's fact to write).
    fn fill_segment(&mut self, frame: u64, fill: &mut dyn FnMut(&mut [u8], u64)) {
        let offset = ((frame - self.stream_start_frame) % STREAM_BUFFER_FRAMES) as usize * 4;
        let segment = unsafe {
            core::slice::from_raw_parts_mut(
                (self.buffer as *mut u8).add(offset),
                STREAM_SEGMENT_FRAMES as usize * 4,
            )
        };
        fill(segment, frame);
    }

    /// Start the ring at timeline frame `start_frame`.  The whole
    /// ring is filled before RUN, so the first refill is a full
    /// buffer (about 1.4 s at 48 kHz, 3 s at 22.05 kHz) away.
    fn start_stream(
        &mut self,
        rate: u32,
        start_frame: u64,
        fill: &mut dyn FnMut(&mut [u8], u64),
    ) -> Result<(), &'static str> {
        self.stop_stream();
        let (format, bit) = format_for(rate).ok_or("sound: a sample rate HDA cannot name here")?;
        if self.pcm != 0 && self.pcm & (1 << bit) == 0 {
            return Err("sound: this DAC does not advertise that rate");
        }
        if !self.reset_stream() {
            return Err("sound: the stream would not reset");
        }
        self.w8(self.stream + 3, 0x1c); // clear BCIS/FIFOE/DESE
        for i in 0..STREAM_SEGMENTS {
            let at = self.bdl + (i as u64) * 16;
            unsafe {
                (at as *mut u64).write_volatile(
                    self.buffer + (i as u64) * STREAM_SEGMENT_FRAMES * 4,
                );
                ((at + 8) as *mut u32)
                    .write_volatile((STREAM_SEGMENT_FRAMES * 4) as u32);
                ((at + 12) as *mut u32).write_volatile(0);
            }
        }
        self.w32(self.stream + 0x08, (STREAM_BUFFER_FRAMES * 4) as u32); // CBL
        self.w16(self.stream + 0x0c, (STREAM_SEGMENTS - 1) as u16); // LVI
        self.w16(self.stream + 0x12, format);
        self.w32(self.stream + 0x18, self.bdl as u32);
        self.w32(self.stream + 0x1c, (self.bdl >> 32) as u32);
        self.set_sd_ctl(STREAM_TAG << 20);
        self.configure(format)
            .ok_or("sound: the codec stopped answering")?;
        self.stream_rate = rate;
        self.stream_start_frame = start_frame;
        self.stream_loops = 0;
        self.stream_last_lpib = 0;
        self.stream_refills = 0;
        for i in 0..STREAM_SEGMENTS {
            self.fill_segment(start_frame + i as u64 * STREAM_SEGMENT_FRAMES, fill);
        }
        self.stream_next_frame = start_frame + STREAM_BUFFER_FRAMES;
        fence(Ordering::SeqCst);
        self.stream_active = true;
        self.plays += 1;
        self.set_sd_ctl(STREAM_TAG << 20 | 1 << 1); // RUN
        serial::write(b"AUDIO stream start rate=");
        serial::num(rate as u64);
        serial::write(b" frame=");
        serial::num(start_frame);
        serial::write(b"\n");
        Ok(())
    }

    /// Absolute timeline frame the hardware is sounding now, from
    /// LPIB plus the loops counted as it wraps.
    fn stream_position(&mut self) -> Option<u64> {
        if !self.stream_active {
            return None;
        }
        let lpib = (self.r32(self.stream + 0x04) / 4) as u64 % STREAM_BUFFER_FRAMES;
        if lpib < self.stream_last_lpib
            && self.stream_last_lpib - lpib > STREAM_BUFFER_FRAMES / 2
        {
            self.stream_loops += STREAM_BUFFER_FRAMES;
        }
        self.stream_last_lpib = lpib;
        Some(self.stream_start_frame + self.stream_loops + lpib)
    }

    /// Refill every segment the hardware has finished with, keeping
    /// one segment of distance from the sounding position.  Returns
    /// the sounding timeline frame for the caller's sync check.
    fn refill_stream(&mut self, fill: &mut dyn FnMut(&mut [u8], u64)) -> Option<u64> {
        let pos = self.stream_position()?;
        while self.stream_next_frame
            <= pos + STREAM_BUFFER_FRAMES - STREAM_SEGMENT_FRAMES
        {
            let frame = self.stream_next_frame;
            self.fill_segment(frame, fill);
            self.stream_next_frame += STREAM_SEGMENT_FRAMES;
            self.stream_refills += 1;
        }
        Some(pos)
    }

    fn stop_stream(&mut self) {
        if !self.stream_active {
            return;
        }
        let pos = self.stream_position().unwrap_or(self.stream_start_frame);
        self.set_sd_ctl(STREAM_TAG << 20); // RUN off
        self.stream_active = false;
        self.last_frames = pos.saturating_sub(self.stream_start_frame);
        serial::write(b"AUDIO stream stop frame=");
        serial::num(pos);
        serial::write(b" refills=");
        serial::num(self.stream_refills);
        serial::write(b"\n");
    }
}

// ---- bring-up -------------------------------------------------------------------

fn ring_size(cap: u8) -> (usize, u8) {
    if cap & (1 << 6) != 0 {
        (256, 2)
    } else if cap & (1 << 5) != 0 {
        (16, 1)
    } else {
        (2, 0)
    }
}

/// After interrupts, like USB: controller reset and codec
/// enumeration delays run on the tick.  Failure at any step only
/// means no sound; the desktop boots either way.
pub fn init(device: Option<Device>, frames: &mut Frames) {
    let Some(device) = device else { return };
    unsafe { *ptr::addr_of_mut!(FOUND) = Some(device) };
    let (Some(corb), Some(rirb), Some(bdl), Some(buffer), Some(file)) = (
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(1),
        frames.alloc(BUFFER_PAGES),
        frames.alloc(FILE_PAGES),
    ) else {
        serial::write(b"AUDIO out of frames\n");
        return;
    };
    for (at, pages) in [(corb, 1), (rirb, 1), (bdl, 1), (buffer, BUFFER_PAGES)] {
        unsafe { ptr::write_bytes(at as *mut u8, 0, (pages * PAGE) as usize) };
    }
    let blank = Widget {
        nid: 0,
        kind: 99,
        cap: 0,
    };
    let mut state = State {
        device,
        stream: 0,
        corb,
        rirb,
        corb_entries: 0,
        rirb_entries: 0,
        rirb_rp: 0,
        bdl,
        buffer,
        file,
        mp3_file: None,
        mp3_pcm: None,
        codec: 0,
        codec_vendor: 0,
        afg: 0,
        dac: blank,
        pin: blank,
        pin_cap: 0,
        pcm: 0,
        path: [(blank, 0); 8],
        path_len: 0,
        plays: 0,
        last_frames: 0,
        stream_active: false,
        stream_rate: 0,
        stream_start_frame: 0,
        stream_next_frame: 0,
        stream_loops: 0,
        stream_last_lpib: 0,
        stream_refills: 0,
    };

    let gcap = state.r16(GCAP);
    let (iss, oss) = ((gcap >> 12) as u64, ((gcap >> 8) & 0xf) as u64);
    if oss == 0 || 0x80 + (iss + oss) * 0x20 > device.mmio_bytes {
        serial::write(b"AUDIO no output stream in the register window\n");
        return;
    }
    if gcap & 1 == 0
        && [corb, rirb, bdl, buffer + BUFFER_PAGES * PAGE]
            .iter()
            .any(|&at| at >= 1 << 32)
    {
        serial::write(b"AUDIO controller is 32-bit only and our frames are not\n");
        return;
    }
    state.stream = 0x80 + iss * 0x20;

    // Reset the controller, then give codecs time to announce
    // themselves in STATESTS.
    state.w32(INTCTL, 0);
    state.w16(WAKEEN, 0);
    state.w32(GCTL, 0);
    let deadline = ticks() + 100;
    while state.r32(GCTL) & 1 != 0 && ticks() < deadline {
        core::hint::spin_loop();
    }
    sleep_ticks(2);
    state.w32(GCTL, 1); // CRST, no unsolicited responses
    let deadline = ticks() + 100;
    while state.r32(GCTL) & 1 == 0 && ticks() < deadline {
        core::hint::spin_loop();
    }
    if state.r32(GCTL) & 1 == 0 {
        serial::write(b"AUDIO controller would not come out of reset\n");
        return;
    }
    sleep_ticks(5);
    let codecs = state.r16(STATESTS) & 0x7fff;
    state.w16(STATESTS, codecs);
    if codecs == 0 {
        serial::write(b"AUDIO controller up, no codec answered\n");
        return;
    }

    // CORB and RIRB: sized from their capability bits, based on our
    // frames, pointers reset the way the specification insists.
    let (corb_entries, corb_code) = ring_size(state.r8(CORBSIZE));
    let (rirb_entries, rirb_code) = ring_size(state.r8(RIRBSIZE));
    state.corb_entries = corb_entries;
    state.rirb_entries = rirb_entries;
    state.w8(CORBCTL, 0);
    state.w8(RIRBCTL, 0);
    state.w8(CORBSIZE, corb_code);
    state.w8(RIRBSIZE, rirb_code);
    state.w32(CORBLBASE, corb as u32);
    state.w32(CORBLBASE + 4, (corb >> 32) as u32);
    state.w32(RIRBLBASE, rirb as u32);
    state.w32(RIRBLBASE + 4, (rirb >> 32) as u32);
    state.w16(CORBWP, 0);
    state.w16(CORBRP, 1 << 15);
    let deadline = ticks() + 50;
    while state.r16(CORBRP) & (1 << 15) == 0 && ticks() < deadline {
        core::hint::spin_loop();
    }
    state.w16(CORBRP, 0);
    let deadline = ticks() + 50;
    while state.r16(CORBRP) & (1 << 15) != 0 && ticks() < deadline {
        core::hint::spin_loop();
    }
    state.w16(RIRBWP, 1 << 15);
    state.w16(RINTCNT, 255); // polling: never pause the ring for an interrupt nobody takes
    state.w8(CORBCTL, 1 << 1); // run
    state.w8(RIRBCTL, 1 << 1); // DMA on, interrupts off

    for codec in 0..15u8 {
        if codecs & (1 << codec) == 0 {
            continue;
        }
        if state.probe_codec(codec) {
            serial::write(b"AUDIO HDA codec ");
            serial::num(codec as u64);
            serial::write(b" vendor=");
            serial::num(state.codec_vendor as u64);
            serial::write(b" AFG=");
            serial::num(state.afg as u64);
            serial::write(b" DAC=");
            serial::num(state.dac.nid as u64);
            serial::write(b" pin=");
            serial::num(state.pin.nid as u64);
            serial::write(b" path nodes=");
            serial::num(state.path_len as u64);
            serial::write(b" output streams=");
            serial::num(oss);
            serial::write(b"\n");
            // Keep at least 16 MiB of the reported RAM unallocated.
            // A failed optional reservation cannot prevent WAV/audio init.
            if frames.usable_pages.saturating_sub(frames.handed_out)
                >= MP3_PAGES + MP3_PCM_RESERVE_PAGES
            {
                state.mp3_file = frames.alloc(MP3_PAGES);
            }
            for bytes in [32 * 1024 * 1024usize, 8 * 1024 * 1024] {
                let pages = bytes as u64 / PAGE;
                if frames.usable_pages.saturating_sub(frames.handed_out)
                    < pages + MP3_PCM_RESERVE_PAGES {
                    continue;
                }
                // Frames::alloc uses the first suitable region. Don't
                // consume a region unreachable by a 32-bit-only HDA.
                let Some(region) = frames.regions[..frames.count].iter()
                    .find(|r| r.next.checked_add(pages * PAGE).is_some_and(|end| end <= r.end))
                else { continue };
                if gcap & 1 == 0 && region.next + pages * PAGE > (1u64 << 32) {
                    continue;
                }
                state.mp3_pcm = frames.alloc(pages).map(|at| (at, bytes));
                if state.mp3_pcm.is_some() { break; }
            }
            serial::write(b"AUDIO MP3 compressed cache bytes=");
            serial::num(if state.mp3_file.is_some() { mp3::MAX_BYTES as u64 } else { FILE_PAGES * PAGE });
            serial::write(b" PCM cache bytes=");
            serial::num(state.mp3_pcm.map_or(BUFFER_PAGES * PAGE, |(_, len)| len as u64));
            serial::write(b"\n");
            preview::init(frames, gcap);
            unsafe { *ptr::addr_of_mut!(STATE) = Some(state) };
            return;
        }
    }
    serial::write(b"AUDIO codecs present, no usable analogue output path\n");
}

// ---- sounds ---------------------------------------------------------------------

/// HDA stream format for 16-bit stereo at a rate the format can
/// name, with the DAC's PCM capability bit for it.
fn format_for(rate: u32) -> Option<(u16, u32)> {
    // (rate, base 44.1k, multiple-1, divisor-1, PCM bit)
    let table: [(u32, bool, u16, u16, u32); 11] = [
        (8000, false, 0, 5, 0),
        (11025, true, 0, 3, 1),
        (16000, false, 0, 2, 2),
        (22050, true, 0, 1, 3),
        (32000, false, 1, 2, 4),
        (44100, true, 0, 0, 5),
        (48000, false, 0, 0, 6),
        (88200, true, 1, 0, 7),
        (96000, false, 1, 0, 8),
        (176400, true, 3, 0, 9),
        (192000, false, 3, 0, 10),
    ];
    table
        .iter()
        .find(|t| t.0 == rate)
        .map(|&(_, base, mul, div, bit)| {
            (
                // HDA SDFMT bit 15 is TYPE (0=PCM); bit 14 is BASE.
                if base { 1 << 14 } else { 0 } | mul << 11 | div << 8 | 1 << 4 | 1,
                bit,
            )
        })
}

pub struct Played {
    pub frames: u64,
    pub rate: u32,
    pub ticks: u64,
    pub channels: u16,
}

fn with_state<T>(f: impl FnOnce(&mut State) -> Result<T, &'static str>) -> Result<T, &'static str> {
    match unsafe { &mut *ptr::addr_of_mut!(STATE) } {
        Some(state) => f(state),
        None => Err("sound: no usable HD Audio output"),
    }
}

/// One period of sine, 128 steps.  The kernel saves FPU state per
/// task now, but a table is still the honest small answer here.
#[rustfmt::skip]
const SINE: [i32; 128] = [
    0, 1608, 3212, 4808, 6393, 7962, 9512, 11039,
    12539, 14010, 15446, 16846, 18204, 19519, 20787, 22005,
    23170, 24279, 25329, 26319, 27245, 28105, 28898, 29621,
    30273, 30852, 31356, 31785, 32137, 32412, 32609, 32728,
    32767, 32728, 32609, 32412, 32137, 31785, 31356, 30852,
    30273, 29621, 28898, 28105, 27245, 26319, 25329, 24279,
    23170, 22005, 20787, 19519, 18204, 16846, 15446, 14010,
    12539, 11039, 9512, 7962, 6393, 4808, 3212, 1608,
    0, -1608, -3212, -4808, -6393, -7962, -9512, -11039,
    -12539, -14010, -15446, -16846, -18204, -19519, -20787, -22005,
    -23170, -24279, -25329, -26319, -27245, -28105, -28898, -29621,
    -30273, -30852, -31356, -31785, -32137, -32412, -32609, -32728,
    -32767, -32728, -32609, -32412, -32137, -31785, -31356, -30852,
    -30273, -29621, -28898, -28105, -27245, -26319, -25329, -24279,
    -23170, -22005, -20787, -19519, -18204, -16846, -15446, -14010,
    -12539, -11039, -9512, -7962, -6393, -4808, -3212, -1608,
];

/// A generated sine at 48 kHz, faded at both ends so it starts and
/// stops like a tone and not like a click.
pub fn beep(freq: u32, ms: u32) -> Result<Played, &'static str> {
    if !(100..=4000).contains(&freq) || !(50..=1200).contains(&ms) {
        return Err("beep [100-4000 Hz] [50-1200 ms]");
    }
    preview::preempt();
    with_state(|state| {
        let frames = (48000 * ms / 1000) as usize;
        let buffer = state.buffer_bytes();
        buffer.fill(0);
        let step = (freq as u64) * 128 * 65536 / 48000;
        let mut phase = 0u64;
        for i in 0..frames {
            let fade = i.min(frames - 1 - i).min(480) as i32;
            let sample = SINE[((phase >> 16) % 128) as usize] * 12000 / 32767 * fade / 480;
            phase += step;
            let raw = (sample as i16).to_le_bytes();
            buffer[i * 4..i * 4 + 2].copy_from_slice(&raw);
            buffer[i * 4 + 2..i * 4 + 4].copy_from_slice(&raw);
        }
        let (format, _) = format_for(48000).unwrap();
        let ticks = state.play_dma(frames * 4, 48000, format)?;
        Ok(Played {
            frames: frames as u64,
            rate: 48000,
            ticks,
            channels: 2,
        })
    })
}

/// A small PCM16 WAV from the data disk.  RIFF chunks are walked
/// with every length checked against the file actually read; float,
/// extensible, compressed and oversized files are refused by name
/// rather than played as noise.
pub fn play_file(path: &[u8]) -> Result<Played, &'static str> {
    preview::preempt();
    if path.len() >= 4 && path[path.len()-4..].eq_ignore_ascii_case(b".MP3") {
        return play_mp3(path);
    }
    with_state(|state| {
        let file = unsafe {
            core::slice::from_raw_parts_mut(state.file as *mut u8, (FILE_PAGES * PAGE) as usize)
        };
        // The desktop's disk lock: the polling storage driver must
        // not meet a syscall halfway through a transfer.
        let (info, read) = unsafe {
            asm!("cli", options(nomem, nostack));
            let info = storage::path_info(path);
            let read = match info {
                Some((false, size)) if (size as usize) <= file.len() => {
                    storage::read_file(path, file)
                }
                _ => None,
            };
            asm!("sti", options(nomem, nostack));
            (info, read)
        };
        match info {
            None => return Err("play: not found on the data disk"),
            Some((true, _)) => return Err("play: that is a folder"),
            Some((false, size)) if (size as usize) > file.len() => {
                return Err("play: WAV over 256 KiB; no streaming yet")
            }
            _ => {}
        }
        let n = read.ok_or("play: the disk read failed")?;
        let b = &file[..n];
        if b.len() < 44 || &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" {
            return Err("play: not a RIFF/WAVE file");
        }
        let u16_at = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        let u32_at = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let (mut fmt, mut data) = (None, None);
        let mut at = 12;
        while at + 8 <= b.len() {
            let len = u32_at(at + 4) as usize;
            let body = at + 8;
            if body + len > b.len() {
                return Err("play: a chunk claims bytes past the file");
            }
            match &b[at..at + 4] {
                b"fmt " if len >= 16 => fmt = Some(body),
                b"data" => data = Some((body, len)),
                _ => {}
            }
            at = body + len + (len & 1);
        }
        let fmt = fmt.ok_or("play: no fmt chunk")?;
        let (data_at, data_len) = data.ok_or("play: no data chunk")?;
        if u16_at(fmt) != 1 {
            return Err("play: PCM only (no float, extensible or compressed)");
        }
        let channels = u16_at(fmt + 2);
        let rate = u32_at(fmt + 4);
        if !matches!(channels, 1 | 2) || u16_at(fmt + 14) != 16 {
            return Err("play: 16-bit mono or stereo only");
        }
        if u16_at(fmt + 12) as usize != channels as usize * 2 {
            return Err("play: the fmt chunk disagrees with itself");
        }
        let (format, bit) = format_for(rate).ok_or("play: a sample rate HDA cannot name here")?;
        if state.pcm != 0 && state.pcm & (1 << bit) == 0 {
            return Err("play: this DAC does not advertise that rate");
        }
        let frames = data_len / (channels as usize * 2);
        if frames == 0 {
            return Err("play: no samples");
        }
        // Copy out before borrowing the DMA buffer: both are our
        // frames, but the borrow checker is right to ask.
        let samples_at = state.file as usize + data_at;
        let buffer = state.buffer_bytes();
        if frames * 4 > buffer.len() {
            return Err("play: longer than the DMA buffer; no streaming yet");
        }
        buffer.fill(0);
        for i in 0..frames {
            let src = unsafe {
                core::slice::from_raw_parts(
                    (samples_at + i * channels as usize * 2) as *const u8,
                    channels as usize * 2,
                )
            };
            buffer[i * 4..i * 4 + 2].copy_from_slice(&src[..2]);
            let right = if channels == 2 { &src[2..4] } else { &src[..2] };
            buffer[i * 4 + 2..i * 4 + 4].copy_from_slice(right);
        }
        let ticks = state.play_dma(frames * 4, rate, format)?;
        Ok(Played {
            frames: frames as u64,
            rate,
            ticks,
            channels,
        })
    })
}

/// Decode MP3 to a finite PCM buffer before the HDA starts. This is
/// deliberate: the experimental cyclic ring can repeat audio if a slow
/// VM misses position wraps. Here the same finite BDL completion used by
/// WAV stops the sound. Oversized files refuse rather than looping.
/// Like WAV, v1 plays synchronously in the desktop task, without Stop.
fn play_mp3(path: &[u8]) -> Result<Played, &'static str> {
    if !super::tasks::FPU_ENABLED.load(Ordering::Relaxed) {
        return Err("MP3: CPU floating-point context not available");
    }
    with_state(|state| {
        let (file_addr, capacity) = match state.mp3_file {
            Some(at) => (at, mp3::MAX_BYTES),
            None => (state.file, (FILE_PAGES * PAGE) as usize),
        };
        let info = unsafe {
            asm!("cli", options(nomem, nostack));
            let info = storage::path_info(path);
            asm!("sti", options(nomem, nostack));
            info
        };
        let size = match info {
            None => return Err("MP3: file not found"),
            Some((true, _)) => return Err("MP3: that is a folder"),
            Some((false, n)) => n as usize,
        };
        if size == 0 || size > capacity {
            return Err("MP3: empty file or larger than available input cache");
        }
        let input = unsafe { core::slice::from_raw_parts_mut(file_addr as *mut u8, size) };
        // Keep interrupts-off intervals bounded just as in other disk users.
        // The compressed file stays private in RAM throughout playback.
        for (i, chunk) in input.chunks_mut(64 * 1024).enumerate() {
            let read = unsafe {
                asm!("cli", options(nomem, nostack));
                let n = storage::read_file_at(path, i * 64 * 1024, chunk);
                asm!("sti", options(nomem, nostack));
                n
            };
            if read != Some(chunk.len()) {
                return Err("MP3: short disk read");
            }
        }
        let info = mp3::inspect(input)?;
        let (format, bit) = format_for(info.rate).ok_or("MP3: unsupported sample rate for HDA")?;
        if state.pcm != 0 && state.pcm & (1 << bit) == 0 {
            return Err("MP3: this DAC does not advertise the sample rate");
        }
        let (pcm_addr, pcm_capacity) = state.mp3_pcm.unwrap_or((state.buffer, (BUFFER_PAGES * PAGE) as usize));
        let bytes = usize::try_from(info.frames.checked_mul(4).ok_or("MP3: PCM length overflow")?)
            .map_err(|_| "MP3: PCM length overflow")?;
        let padded = bytes.div_ceil(128) * 128;
        let silence = (info.rate as usize * 4).div_ceil(128) * 128;
        if padded.checked_add(silence).is_none_or(|total| total > pcm_capacity) {
            return Err("MP3: too long for available decoded PCM cache");
        }
        // The previous video stream must stop before we write any DMA
        // memory (including the small-buffer fallback).
        state.stop_stream();
        let pcm = unsafe { core::slice::from_raw_parts_mut(pcm_addr as *mut u8, bytes) };
        // Static scratch belongs only to this audio desktop task, and
        // input and PCM memory are disjoint and bounded.
        let decoder = unsafe { &mut *ptr::addr_of_mut!(MP3_PLAYBACK) };
        decoder.reset(info);
        // Decode every sample before RUN. A malformed frame therefore
        // cannot start or partially play an incorrect track.
        decoder.fill(input, info, pcm, 0)?;
        let ticks = state.play_dma_at(pcm_addr, pcm_capacity, bytes, info.rate, format, true)?;
        state.last_frames = info.frames;
        serial::write(b"AUDIO MP3 played frames=");
        serial::num(info.frames);
        serial::write(b" rate=");
        serial::num(info.rate as u64);
        serial::write(b"\n");
        Ok(Played { frames: info.frames, rate: info.rate, ticks, channels: info.channels })
    })
}

// ---- streaming sound (the video player) -----------------------------------
// The desktop owns the timeline: it starts the ring at the picture's
// position, refills it from its update loop, and restarts it if the
// hardware position and the picture ever drift apart.  `fill` writes
// stereo PCM16 for the timeline frames it is handed.

pub fn stream_start(
    rate: u32,
    start_frame: u64,
    fill: &mut dyn FnMut(&mut [u8], u64),
) -> Result<(), &'static str> {
    preview::preempt();
    with_state(|state| state.start_stream(rate, start_frame, fill))
}

pub fn stream_refill(fill: &mut dyn FnMut(&mut [u8], u64)) -> Option<u64> {
    with_state(|state| Ok(state.refill_stream(fill))).ok().flatten()
}

pub fn stream_position() -> Option<u64> {
    with_state(|state| Ok(state.stream_position())).ok().flatten()
}

pub fn stream_stop() {
    let _ = with_state(|state| {
        state.stop_stream();
        Ok(())
    });
}

#[allow(dead_code)]
pub fn stream_active() -> bool {
    with_state(|state| Ok(state.stream_active)).unwrap_or(false)
}
