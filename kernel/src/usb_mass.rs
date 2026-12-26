//! Bounded, read-only USB Mass Storage Bulk-Only Transport helpers.
//!
//! Only transparent SCSI (class 08, subclass 06, protocol 50), USB
//! full/high speed, alternate setting zero, and LUN zero. No WRITE CDB
//! can be constructed here. Reads support one addressed 512-byte sector.
//! This module is intentionally independent of xHCI and testable on a host.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BulkEp {
    pub number: u8,
    pub packet: u16,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BotInterface {
    pub interface: u8,
    pub input: BulkEp,
    pub output: BulkEp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescriptorError {
    Malformed,
    Endpoint,
}

/// Recognize exactly one valid matching interface within the selected
/// configuration. Duplicate bulk directions are malformed; endpoints on
/// unrelated or nonzero alternate interfaces are never paired with it.
pub fn parse_bot(config: &[u8], speed: u32) -> Result<Option<BotInterface>, DescriptorError> {
    if !matches!(speed, 1 | 3) {
        return Ok(None); // xHCI full-speed = 1, high-speed = 3
    }
    if config.len() < 9 || config[0] < 9 || config[1] != 2
        || u16::from_le_bytes([config[2], config[3]]) as usize != config.len()
        || config[5] == 0
    {
        return Err(DescriptorError::Malformed);
    }
    let mut best = None;
    let mut current = None;
    let mut input = None;
    let mut output = None;
    let mut count = 0;
    let complete = |current, input, output, count| match (current, input, output, count) {
        (Some(interface), Some(input), Some(output), 2) => Some(BotInterface { interface, input, output }),
        _ => None,
    };
    let mut at = 0;
    while at < config.len() {
        if at + 2 > config.len() {
            return Err(DescriptorError::Malformed);
        }
        let len = config[at] as usize;
        if len < 2 || at + len > config.len() {
            return Err(DescriptorError::Malformed);
        }
        let d = &config[at..at + len];
        match d[1] {
            4 => {
                if len < 9 {
                    return Err(DescriptorError::Malformed);
                }
                if best.is_none() {
                    best = complete(current, input, output, count);
                }
                current = if d[3] == 0 && d[4] == 2 && d[5] == 8 && d[6] == 6 && d[7] == 0x50 {
                    Some(d[2])
                } else {
                    None
                };
                input = None;
                output = None;
                count = 0;
            }
            5 if current.is_some() => {
                if len < 7 || d[2] & 0x70 != 0 || d[2] & 0x0f == 0 || d[3] != 2 {
                    return Err(DescriptorError::Endpoint);
                }
                let packet = u16::from_le_bytes([d[4], d[5]]);
                if (speed == 3 && packet != 512)
                    || (speed == 1 && !matches!(packet, 8 | 16 | 32 | 64))
                {
                    return Err(DescriptorError::Endpoint);
                }
                let ep = BulkEp { number: d[2] & 0x0f, packet };
                let target = if d[2] & 0x80 != 0 { &mut input } else { &mut output };
                if target.is_some() {
                    return Err(DescriptorError::Endpoint);
                }
                *target = Some(ep);
                count += 1;
            }
            _ => {}
        }
        at += len;
    }
    Ok(best.or_else(|| complete(current, input, output, count)))
}

const CBW_LEN: usize = 31;
pub const CSW_LEN: usize = 13;

#[derive(Clone, Copy)]
pub enum ReadCommand {
    Inquiry,
    RequestSense,
    ReadCapacity10,
    ReadSector(u32),
}
impl ReadCommand {
    pub fn data_len(self) -> usize {
        match self {
            Self::Inquiry => 36,
            Self::RequestSense => 18,
            Self::ReadCapacity10 => 8,
            Self::ReadSector(_) => 512,
        }
    }

    /// Generate only the four read-only SCSI CDB types used by this driver,
    /// with a fixed LUN 0 and IN direction. WRITE is not expressible.
    pub fn cbw(self, tag: u32) -> [u8; CBW_LEN] {
        let mut out = [0; CBW_LEN];
        out[..4].copy_from_slice(b"USBC");
        out[4..8].copy_from_slice(&tag.to_le_bytes());
        out[8..12].copy_from_slice(&(self.data_len() as u32).to_le_bytes());
        out[12] = 0x80;
        out[13] = 0; // LUN
        match self {
            Self::Inquiry => {
                out[14] = 6;
                out[15] = 0x12;
                out[19] = 36;
            }
            Self::RequestSense => {
                out[14] = 6;
                out[15] = 0x03;
                out[19] = 18;
            }
            Self::ReadCapacity10 => {
                out[14] = 10;
                out[15] = 0x25;
            }
            Self::ReadSector(lba) => {
                out[14] = 10;
                out[15] = 0x28;
                out[17..21].copy_from_slice(&lba.to_be_bytes());
                out[23] = 1; // one sector
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusError {
    Invalid,
    CommandFailed,
    PhaseError,
}

/// Validate the transaction's exact length, matching tag, residue,
/// and status; no partial successful READ is accepted.
pub fn check_csw(csw: &[u8], tag: u32, expected: usize, actual: usize) -> Result<(), StatusError> {
    if csw.len() != CSW_LEN || &csw[..4] != b"USBS"
        || u32::from_le_bytes(csw[4..8].try_into().unwrap()) != tag || actual > expected
    {
        return Err(StatusError::Invalid);
    }
    let residue = u32::from_le_bytes(csw[8..12].try_into().unwrap()) as usize;
    if residue > expected || expected - residue > actual {
        return Err(StatusError::Invalid);
    }
    // BOT can pad the requested data phase on a failed SCSI command;
    // the CSW residue counts unprocessed bytes, not necessarily bytes
    // absent from the wire. Never accept such data as a success.
    match csw[12] {
        0 if actual == expected && residue == 0 => Ok(()),
        1 => Err(StatusError::CommandFailed),
        2 => Err(StatusError::PhaseError),
        _ => Err(StatusError::Invalid),
    }
}

/// Only a direct access block device, LUN connected and 512-byte
/// logical sectors. RC(10)'s 0xffffffff sentinel requires RC(16),
/// which is deliberately not implemented here.
pub fn direct_access(inquiry: &[u8]) -> bool {
    inquiry.len() >= 36 && inquiry[0] == 0
}

pub fn sectors_512(cap: &[u8]) -> Option<u64> {
    if cap.len() != 8 {
        return None;
    }
    let last = u32::from_be_bytes(cap[..4].try_into().ok()?);
    let block = u32::from_be_bytes(cap[4..8].try_into().ok()?);
    if last == u32::MAX || block != 512 {
        return None;
    }
    Some(u64::from(last) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> [u8; 32] {
        [
            9, 2, 32, 0, 1, 1, 0, 0x80, 50,
            9, 4, 0, 0, 2, 8, 6, 0x50, 0,
            7, 5, 0x81, 2, 0, 2, 0,
            7, 5, 0x02, 2, 0, 2, 0,
        ]
    }
    #[test]
    fn bot_pair_and_speed() {
        let mut d = config();
        let expected = BotInterface { interface: 0, input: BulkEp { number: 1, packet: 512 }, output: BulkEp { number: 2, packet: 512 } };
        assert_eq!(parse_bot(&d, 3), Ok(Some(expected)));
        assert_eq!(parse_bot(&d, 4), Ok(None));
        assert_eq!(parse_bot(&d, 1), Err(DescriptorError::Endpoint));
        d[22]=64; d[23]=0; d[29]=64; d[30]=0;
        assert!(parse_bot(&d, 1).unwrap().is_some());
    }
    #[test]
    fn reject_malformed_and_duplicates() {
        let mut d = config();
        assert_eq!(parse_bot(&d[..31], 3), Err(DescriptorError::Malformed));
        d[27] = 0x82; // duplicate input
        assert_eq!(parse_bot(&d, 3), Err(DescriptorError::Endpoint));
        d = config(); d[18] = 0; // zero descriptor length
        assert_eq!(parse_bot(&d, 3), Err(DescriptorError::Malformed));
        d = config(); d[20] = 0; // endpoint zero
        assert_eq!(parse_bot(&d, 3), Err(DescriptorError::Endpoint));
        d = config(); d[12] = 1;
        assert_eq!(parse_bot(&d, 3), Ok(None));
        d = config(); d[16] = 0x62; // UAS
        assert_eq!(parse_bot(&d, 3), Ok(None));
    }
    #[test]
    fn readonly_command_encoding() {
        let cmds = [ReadCommand::Inquiry, ReadCommand::RequestSense, ReadCommand::ReadCapacity10, ReadCommand::ReadSector(0)];
        for (cmd, opcode) in cmds.into_iter().zip([0x12, 0x03, 0x25, 0x28]) {
            let cbw = cmd.cbw(42);
            assert_eq!(&cbw[..4], b"USBC");
            assert_eq!(&cbw[4..8], &42_u32.to_le_bytes());
            assert_eq!(&cbw[8..12], &(cmd.data_len() as u32).to_le_bytes());
            assert_eq!(cbw[12], 0x80);
            assert_eq!(cbw[13], 0);
            assert_eq!(cbw[15], opcode);
        }
        let read = ReadCommand::ReadSector(0).cbw(1);
        assert_eq!(&read[17..21], &[0; 4]);
        assert_eq!(&read[22..24], &[0, 1]);
        let nonzero = ReadCommand::ReadSector(0x0123_4567).cbw(1);
        assert_eq!(&nonzero[17..21], &[1, 0x23, 0x45, 0x67]);
    }
    #[test]
    fn reject_wrong_csw_and_partials() {
        let mut csw = [0; 13];
        csw[..4].copy_from_slice(b"USBS");
        csw[4..8].copy_from_slice(&42_u32.to_le_bytes());
        assert_eq!(check_csw(&csw, 42, 512, 512), Ok(()));
        assert_eq!(check_csw(&csw, 43, 512, 512), Err(StatusError::Invalid));
        assert_eq!(check_csw(&csw[..12], 42, 512, 512), Err(StatusError::Invalid));
        assert_eq!(check_csw(&csw, 42, 512, 0), Err(StatusError::Invalid));
        csw[8..12].copy_from_slice(&512_u32.to_le_bytes());
        assert_eq!(check_csw(&csw, 42, 512, 0), Err(StatusError::Invalid));
        csw[12] = 1;
        assert_eq!(check_csw(&csw, 42, 512, 0), Err(StatusError::CommandFailed));
        // QEMU and devices can pad a failed data stage; the bytes
        // cannot be accepted as real data despite full wire length.
        assert_eq!(check_csw(&csw, 42, 512, 512), Err(StatusError::CommandFailed));
        csw[12] = 0;
        assert_eq!(check_csw(&csw, 42, 512, 512), Err(StatusError::Invalid));
        csw[12] = 2;
        assert_eq!(check_csw(&csw, 42, 512, 0), Err(StatusError::PhaseError));
    }
    #[test]
    fn capacity_and_inquiry_are_bounded() {
        assert!(direct_access(&[0; 36]));
        assert!(!direct_access(&[0; 35]));
        let mut inq = [0; 36]; inq[0] = 0x20;
        assert!(!direct_access(&inq));
        assert_eq!(sectors_512(&[0, 0, 0, 255, 0, 0, 2, 0]), Some(256));
        assert_eq!(sectors_512(&[0xff, 0xff, 0xff, 0xff, 0, 0, 2, 0]), None);
        assert_eq!(sectors_512(&[0, 0, 0, 255, 0, 0, 16, 0]), None);
        assert_eq!(sectors_512(&[0; 4]), None);
    }
}
