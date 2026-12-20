//! Reads how hard an H.264 frame was compressed (its QP, 0 to 51) from the
//! stream itself: hardware encoders don't say it through Media Foundation.
//! Only what our encoders produce is understood; anything else gives `None`.

use super::{Bits, unescape};

/// More than any slice header up to its QP, emulation bytes included.
const HEADER_BYTES: usize = 96;

/// The parameter sets a slice header depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    frame_num_bits: u32,
    poc_type: u32,
    poc_lsb_bits: u32,
    poc_delta_zero: bool,
    frames_only: bool,
    cabac: bool,
    poc_in_frame: bool,
    weighted_p: bool,
    weighted_b: bool,
    first_qp: i32,
}

fn flag(bits: &mut Bits) -> Option<bool> {
    Some(bits.read(1)? == 1)
}

fn se(bits: &mut Bits) -> Option<i32> {
    let v = i64::from(bits.ue()?);
    i32::try_from(if v % 2 == 1 { (v + 1) / 2 } else { -(v / 2) }).ok()
}

impl Params {
    pub fn parse(sps: &[u8], pps: &[u8]) -> Option<Self> {
        let data = unescape(sps.get(1..)?);
        let mut s = Bits::new(&data);
        let profile = s.read(8)?;
        s.skip(16)?;
        s.ue()?; // seq_parameter_set_id
        if matches!(profile, 100 | 110 | 122 | 244) {
            if s.ue()? == 3 {
                return None;
            }
            s.ue()?;
            s.ue()?; // bit depths
            s.read(1)?;
            if flag(&mut s)? {
                return None; // Own scaling matrices.
            }
        }
        let frame_num_bits = s.ue()?.checked_add(4)?;
        let poc_type = s.ue()?;
        let (mut poc_lsb_bits, mut poc_delta_zero) = (0, true);
        match poc_type {
            0 => poc_lsb_bits = s.ue()?.checked_add(4)?,
            1 => {
                poc_delta_zero = flag(&mut s)?;
                s.ue()?;
                s.ue()?;
                for _ in 0..s.ue()?.min(255) {
                    s.ue()?;
                }
            }
            _ => {}
        }
        if frame_num_bits > 16 || poc_lsb_bits > 16 {
            return None;
        }
        s.ue()?; // max_num_ref_frames
        s.read(1)?;
        s.ue()?;
        s.ue()?; // size
        let frames_only = flag(&mut s)?;

        let data = unescape(pps.get(1..)?);
        let mut p = Bits::new(&data);
        p.ue()?;
        p.ue()?; // ids
        let cabac = flag(&mut p)?;
        let poc_in_frame = flag(&mut p)?;
        if p.ue()? != 0 {
            return None; // Slice groups.
        }
        p.ue()?;
        p.ue()?; // default reference counts
        let weighted_p = flag(&mut p)?;
        let weighted_b = p.read(2)? == 1;
        let first_qp = se(&mut p)?.checked_add(26)?;
        Some(Self {
            frame_num_bits,
            poc_type,
            poc_lsb_bits,
            poc_delta_zero,
            frames_only,
            cabac,
            poc_in_frame,
            weighted_p,
            weighted_b,
            first_qp,
        })
    }

    /// QP of a slice NAL unit (types 1 and 5).
    pub fn slice(&self, nal: &[u8]) -> Option<u8> {
        let head = *nal.first()?;
        let idr = match head & 0x1F {
            1 => false,
            5 => true,
            _ => return None,
        };
        let data = unescape(nal.get(1..nal.len().min(HEADER_BYTES))?);
        let mut b = Bits::new(&data);
        b.ue()?; // first_mb_in_slice
        let kind = b.ue()? % 5;
        if kind > 2 {
            return None;
        }
        b.ue()?; // pic_parameter_set_id
        b.read(self.frame_num_bits)?;
        if !self.frames_only && flag(&mut b)? {
            return None; // Interlaced.
        }
        if idr {
            b.ue()?;
        }
        if self.poc_type == 0 {
            b.read(self.poc_lsb_bits)?;
        }
        let deltas = match self.poc_type {
            0 => u32::from(self.poc_in_frame),
            1 if !self.poc_delta_zero => 1 + u32::from(self.poc_in_frame),
            _ => 0,
        };
        for _ in 0..deltas {
            b.ue()?;
        }
        let (p, bi) = (kind == 0, kind == 1);
        if bi {
            b.read(1)?;
        }
        if p || bi {
            if flag(&mut b)? {
                b.ue()?;
                if bi {
                    b.ue()?;
                }
            }
            for _ in 0..if bi { 2 } else { 1 } {
                if flag(&mut b)? {
                    while b.ue()? != 3 {
                        b.ue()?;
                    }
                }
            }
            if (p && self.weighted_p) || (bi && self.weighted_b) {
                return None;
            }
        }
        if head & 0x60 != 0 {
            if idr {
                b.read(2)?;
            } else if flag(&mut b)? {
                loop {
                    match b.ue()? {
                        0 => break,
                        1 | 2 | 4 | 6 => {
                            b.ue()?;
                        }
                        3 => {
                            b.ue()?;
                            b.ue()?;
                        }
                        5 => {}
                        _ => return None,
                    }
                }
            }
        }
        if self.cabac && (p || bi) {
            b.ue()?;
        }
        let qp = self.first_qp.checked_add(se(&mut b)?)?;
        u8::try_from(qp).ok().filter(|qp| *qp <= 51)
    }
}
