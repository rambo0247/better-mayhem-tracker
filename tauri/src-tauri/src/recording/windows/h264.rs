//! The H.264 encoder writes Annex B: start codes, parameter sets and access
//! unit delimiters in band. The muxer wants AVCC: each NAL unit behind a
//! 4-byte big-endian length, parameter sets out of band in an avcC record.

/// One encoder output, rewritten for the muxer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AccessUnit {
    /// Length-prefixed NAL units, without SPS, PPS or AUD
    pub data: Vec<u8>,
    /// Holds an IDR slice
    pub keyframe: bool,
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
}

const NAL_IDR: u8 = 5;
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
const NAL_AUD: u8 = 9;

/// The NAL units of an Annex B stream, start codes removed. A 4-byte start
/// code's extra zero, and any trailing_zero_8bits, end up after the previous
/// unit and are trimmed: a NAL unit never ends in a zero byte.
pub fn nal_units(stream: &[u8]) -> Vec<&[u8]> {
    let mut units = Vec::new();
    let mut start = None;
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 && stream[i + 2] == 1 {
            if let Some(from) = start {
                units.push(trim_zeros(&stream[from..i]));
            }
            i += 3;
            start = Some(i);
        } else {
            i += 1;
        }
    }
    if let Some(from) = start {
        units.push(trim_zeros(&stream[from..]));
    }
    units.retain(|unit| !unit.is_empty());
    units
}

fn trim_zeros(unit: &[u8]) -> &[u8] {
    let end = unit.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
    &unit[..end]
}

pub fn access_unit(stream: &[u8]) -> AccessUnit {
    let mut unit = AccessUnit::default();
    for nal in nal_units(stream) {
        match nal[0] & 0x1f {
            NAL_SPS => unit.sps = Some(nal.to_vec()),
            NAL_PPS => unit.pps = Some(nal.to_vec()),
            NAL_AUD => {}
            kind => {
                unit.keyframe |= kind == NAL_IDR;
                unit.data
                    .extend_from_slice(&(nal.len() as u32).to_be_bytes());
                unit.data.extend_from_slice(nal);
            }
        }
    }
    unit
}

/// The AVCDecoderConfigurationRecord (ISO/IEC 14496-15 5.3.3.1) for one SPS
/// and one PPS, NAL lengths 4 bytes. None for an SPS too short to read.
pub fn avcc_record(sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    if sps.len() < 4 || pps.is_empty() {
        return None;
    }
    let profile = sps[1];
    let mut out = vec![1, profile, sps[2], sps[3], 0xfc | 3, 0xe0 | 1];
    out.extend_from_slice(&u16::try_from(sps.len()).ok()?.to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1);
    out.extend_from_slice(&u16::try_from(pps.len()).ok()?.to_be_bytes());
    out.extend_from_slice(pps);
    // The High profiles add chroma format and bit depths
    if matches!(profile, 100 | 110 | 122 | 144) {
        let (chroma, luma_depth, chroma_depth) = high_profile_format(sps)?;
        out.extend_from_slice(&[0xfc | chroma, 0xf8 | luma_depth, 0xf8 | chroma_depth, 0]);
    }
    Some(out)
}

/// chroma_format_idc, bit_depth_luma_minus8 and bit_depth_chroma_minus8 from
/// a High profile SPS (H.264 7.3.2.1.1).
fn high_profile_format(sps: &[u8]) -> Option<(u8, u8, u8)> {
    let mut bits = BitReader::new(&sps[4..]);
    bits.ue()?; // seq_parameter_set_id
    let chroma = bits.ue()?;
    if chroma == 3 {
        bits.bit()?; // separate_colour_plane_flag
    }
    let luma_depth = bits.ue()?;
    let chroma_depth = bits.ue()?;
    Some((
        u8::try_from(chroma).ok()? & 3,
        u8::try_from(luma_depth).ok()? & 7,
        u8::try_from(chroma_depth).ok()? & 7,
    ))
}

/// Reads RBSP bits, skipping emulation prevention bytes (00 00 03).
struct BitReader<'a> {
    bytes: &'a [u8],
    byte: usize,
    bit: u8,
    zeros: u8,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            byte: 0,
            bit: 0,
            zeros: 0,
        }
    }

    fn bit(&mut self) -> Option<u32> {
        if self.bit == 0 {
            let current = *self.bytes.get(self.byte)?;
            if self.zeros >= 2 && current == 3 {
                self.byte += 1;
                self.zeros = 0;
            }
        }
        let current = *self.bytes.get(self.byte)?;
        let value = u32::from(current >> (7 - self.bit)) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.byte += 1;
            self.zeros = if current == 0 { self.zeros + 1 } else { 0 };
        }
        Some(value)
    }

    /// An unsigned Exp-Golomb code.
    fn ue(&mut self) -> Option<u32> {
        let mut leading = 0;
        while self.bit()? == 0 {
            leading += 1;
            if leading > 31 {
                return None;
            }
        }
        let mut rest = 0;
        for _ in 0..leading {
            rest = (rest << 1) | self.bit()?;
        }
        Some((1 << leading) - 1 + rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A High profile level 3.1 SPS whose fields after the level read
    // seq_parameter_set_id 0, chroma_format_idc 1 (4:2:0), both depths 8, with
    // emulation prevention bytes in its tail, and a PPS
    const SPS: [u8; 25] = [
        0x67, 0x64, 0x00, 0x1f, 0xac, 0xd9, 0x40, 0x50, 0x05, 0xbb, 0x01, 0x10, 0x00, 0x00, 0x03,
        0x00, 0x10, 0x00, 0x00, 0x03, 0x03, 0xc0, 0xf1, 0x83, 0x19,
    ];
    const PPS: [u8; 6] = [0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0];

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        let stream = [
            0, 0, 0, 1, 0x09, 0xf0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x65, 0x88, 0x00, 0x00,
        ];
        assert_eq!(
            nal_units(&stream),
            vec![&[0x09, 0xf0][..], &[0x67, 0x42][..], &[0x65, 0x88][..]]
        );
    }

    #[test]
    fn an_idr_access_unit_loses_its_parameter_sets_and_delimiter() {
        let mut stream = vec![0, 0, 0, 1, 0x09, 0x10, 0, 0, 0, 1];
        stream.extend(SPS);
        stream.extend([0, 0, 0, 1]);
        stream.extend(PPS);
        stream.extend([0, 0, 1, 0x06, 0x05, 0x01, 0x80]);
        stream.extend([0, 0, 1, 0x65, 0x88, 0x84, 0x21]);
        let unit = access_unit(&stream);
        assert!(unit.keyframe);
        assert_eq!(unit.sps.as_deref(), Some(&SPS[..]));
        assert_eq!(unit.pps.as_deref(), Some(&PPS[..]));
        assert_eq!(
            unit.data,
            vec![
                0, 0, 0, 4, 0x06, 0x05, 0x01, 0x80, 0, 0, 0, 4, 0x65, 0x88, 0x84, 0x21
            ]
        );
    }

    #[test]
    fn a_p_slice_is_not_a_keyframe() {
        let unit = access_unit(&[0, 0, 0, 1, 0x41, 0x9a, 0x02]);
        assert!(!unit.keyframe);
        assert_eq!(unit.data, vec![0, 0, 0, 3, 0x41, 0x9a, 0x02]);
        assert_eq!(unit.sps, None);
    }

    #[test]
    fn avcc_of_a_high_profile_sps_carries_its_chroma_format_and_depths() {
        let record = avcc_record(&SPS, &PPS).unwrap();
        let mut expected = vec![1, 0x64, 0x00, 0x1f, 0xff, 0xe1, 0, 25];
        expected.extend(SPS);
        expected.extend([1, 0, 6]);
        expected.extend(PPS);
        // chroma_format_idc 1 (4:2:0), both depths 8
        expected.extend([0xfd, 0xf8, 0xf8, 0]);
        assert_eq!(record, expected);
    }

    #[test]
    fn avcc_of_a_main_profile_sps_has_no_extension() {
        let sps = [0x67, 0x4d, 0x40, 0x1f, 0xe8, 0x80];
        let record = avcc_record(&sps, &[0x68, 0xee]).unwrap();
        assert_eq!(
            record,
            vec![
                1, 0x4d, 0x40, 0x1f, 0xff, 0xe1, 0, 6, 0x67, 0x4d, 0x40, 0x1f, 0xe8, 0x80, 1, 0, 2,
                0x68, 0xee
            ]
        );
        assert_eq!(avcc_record(&[0x67, 0x4d], &[0x68]), None);
    }

    #[test]
    fn exp_golomb_skips_emulation_prevention() {
        // 00 00 03 01: the 03 is not data, so the bits read 0000 0000 0000
        // 0000 0000 0001, a ue with 23 leading zeros
        let mut bits = BitReader::new(&[0x00, 0x00, 0x03, 0x01, 0xff, 0xff, 0xff]);
        assert_eq!(bits.ue(), Some((1 << 23) - 1 + 0x7f_ffff));
        // 1 = 0, 010 = 1, 011 = 2, 00100 = 3
        let mut bits = BitReader::new(&[0b1010_0110, 0b0100_0000]);
        assert_eq!(
            (bits.ue(), bits.ue(), bits.ue(), bits.ue()),
            (Some(0), Some(1), Some(2), Some(3))
        );
    }
}
