//! Live H.264 and AAC decoders, for what a phone sends while it happens: one
//! unit in, its image or sound out. The data comes from outside, so bad data
//! is an error after which the decoder starts over, never a crash.

use crate::cv::{ColorMatrix, PixelBuffer, PixelBufferMut, formats::*};
use crate::mf::{self, Error, filled_sample, find_transform, invalid, memory_sample, pack, read_sample};
use std::mem::ManuallyDrop;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{GUID, Interface};

/// Media Foundation counts in 100 ns; MPEG-TS in 1/90000 s.
fn to_ticks(pts: u64) -> i64 {
    i64::try_from(u128::from(pts) * 1000 / 9).unwrap_or(i64::MAX)
}

fn to_pts(ticks: i64) -> u64 {
    (u64::try_from(ticks).unwrap_or(0) * 9 + 500) / 1000
}

/// A synchronous transform, with the type it currently puts out.
struct Decoder {
    mft: IMFTransform,
    kind: GUID,
    output: IMFMediaType,
    /// Keeps the device alive while the transform uses it.
    _d3d: Option<IMFDXGIDeviceManager>,
}

impl Decoder {
    fn open(mft: IMFTransform, input: &IMFMediaType, kind: GUID, d3d: Option<IMFDXGIDeviceManager>) -> Result<Self, Error> {
        // SAFETY: valid transform and media types.
        unsafe {
            mft.SetInputType(0, input, 0)?;
            let output = choose(&mft, kind)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { mft, kind, output, _d3d: d3d })
        }
    }

    /// Feeds one unit and hands over each output with its type.
    fn run(
        &mut self,
        data: &[u8],
        pts: u64,
        mut out: impl FnMut(&IMFMediaType, u64, Vec<u8>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let sample = filled_sample(data.len(), |dst| dst.copy_from_slice(data))?;
        // SAFETY: valid sample.
        unsafe { sample.SetSampleTime(to_ticks(pts)) }?;
        for _ in 0..2 {
            // SAFETY: valid transform and sample.
            let full = match unsafe { self.mft.ProcessInput(0, &sample, 0) } {
                Err(e) if e.code() == MF_E_NOTACCEPTING => true,
                other => other.map(|()| false)?,
            };
            while let Some(sample) = self.output()? {
                let unit = read_sample(&sample)?;
                out(&self.output, to_pts(unit.time), unit.data)?;
            }
            if !full {
                break;
            }
        }
        Ok(())
    }

    fn output(&mut self) -> Result<Option<IMFSample>, Error> {
        // A stream that changes its type over and over is not worth following.
        for _ in 0..8 {
            // SAFETY: valid transform; each field of the buffer is taken once.
            let (result, sample) = unsafe {
                let info = self.mft.GetOutputStreamInfo(0)?;
                let provides = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
                let own = if info.dwFlags & provides != 0 { None } else { Some(memory_sample(info.cbSize.max(64 * 1024))?) };
                let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(own),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let result = self.mft.ProcessOutput(0, &mut buffers, &mut status);
                drop(ManuallyDrop::take(&mut buffers[0].pEvents));
                (result, ManuallyDrop::take(&mut buffers[0].pSample))
            };
            match result {
                Ok(()) => return Ok(sample),
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.output = choose(&self.mft, self.kind)?,
                Err(e) => return Err(e),
            }
        }
        Err(invalid())
    }
}

/// Sets and returns the output type of the wanted kind that the transform offers.
fn choose(mft: &IMFTransform, kind: GUID) -> Result<IMFMediaType, Error> {
    // SAFETY: valid transform; the loop ends with its list of types.
    unsafe {
        for i in 0.. {
            let offered = mft.GetOutputAvailableType(0, i)?;
            if offered.GetGUID(&MF_MT_SUBTYPE)? == kind {
                mft.SetOutputType(0, &offered, 0)?;
                return Ok(offered);
            }
        }
    }
    Err(invalid())
}

/// H.264 in Annex B, one image per call. Opened by the first keyframe.
pub struct VideoDecoder {
    wants_hardware: bool,
    hardware: bool,
    decoder: Option<Decoder>,
    /// A keyframe has gone in: what follows can be decoded.
    started: bool,
}

// SAFETY: the transform and its device are free-threaded MTA objects, used by
// one thread at a time through &mut self.
unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    pub fn new(hardware: bool) -> Result<Self, Error> {
        mf::startup()?;
        Ok(Self { wants_hardware: hardware, hardware: false, decoder: None, started: false })
    }

    /// Whether the graphics card decodes; known after the first keyframe.
    pub fn hardware(&self) -> bool {
        self.hardware
    }

    /// Images ready after this unit, with their times. Everything before a
    /// keyframe with its parameters is ignored. After an error it waits for
    /// the next keyframe.
    pub fn decode(&mut self, data: &[u8], pts: u64) -> Result<Vec<(u64, PixelBuffer)>, Error> {
        if !self.started {
            let (mut parameters, mut key) = (false, false);
            for w in data.windows(4).filter(|w| w[..3] == [0, 0, 1]) {
                parameters |= w[3] & 31 == 7;
                key |= w[3] & 31 == 5;
            }
            if !(parameters && key) {
                return Ok(Vec::new());
            }
        }
        let result = self.feed(data, pts);
        self.started = result.is_ok();
        if result.is_err() {
            self.decoder = None;
        }
        result
    }

    fn feed(&mut self, data: &[u8], pts: u64) -> Result<Vec<(u64, PixelBuffer)>, Error> {
        if self.decoder.is_none() {
            let hardware = self.wants_hardware.then(|| video(true)).and_then(|opened| {
                opened.inspect_err(|e| log::info!("Phone video decoded on the CPU: {e}")).ok()
            });
            self.hardware = hardware.is_some();
            self.decoder = Some(hardware.map_or_else(|| video(false), Ok)?);
        }
        let decoder = self.decoder.as_mut().ok_or_else(invalid)?;
        let mut out = Vec::new();
        decoder.run(data, pts, |kind, pts, data| {
            out.push((pts, image(kind, &data)?));
            Ok(())
        })?;
        Ok(out)
    }
}

fn video(hardware: bool) -> Result<Decoder, Error> {
    // The system decoder is synchronous also when the card does the work.
    let mft = find_transform(MFT_CATEGORY_VIDEO_DECODER, MFMediaType_Video, MFVideoFormat_H264, MFVideoFormat_NV12, false, None)?;
    // SAFETY: plain attribute writes, object creation and messages on live objects.
    unsafe {
        let attributes = mft.GetAttributes()?;
        let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
        let d3d = if hardware {
            if attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                return Err(Error::from_hresult(MF_E_UNSUPPORTED_D3D_TYPE));
            }
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or_else(invalid)?;
            manager.ResetDevice(&crate::d3d::decode_device()?, token)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            Some(manager)
        } else {
            None
        };
        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        // Only a first guess: the real size is in the stream.
        input.SetUINT64(&MF_MT_FRAME_SIZE, pack(1280, 720))?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_MixedInterlaceOrProgressive.0 as u32)?;
        Decoder::open(mft, &input, MFVideoFormat_NV12, d3d)
    }
}

/// The visible part of a decoded image, which is padded to whole blocks.
fn image(kind: &IMFMediaType, data: &[u8]) -> Result<PixelBuffer, Error> {
    // SAFETY: attribute reads into correctly sized values.
    let (size, area, matrix, range) = unsafe {
        let mut area = MFVideoArea::default();
        let bytes = std::slice::from_raw_parts_mut((&raw mut area).cast::<u8>(), size_of::<MFVideoArea>());
        let area = kind.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None).is_ok().then_some(area);
        (
            kind.GetUINT64(&MF_MT_FRAME_SIZE)?,
            area,
            kind.GetUINT32(&MF_MT_YUV_MATRIX).unwrap_or(0) as i32,
            kind.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).unwrap_or(0) as i32,
        )
    };
    let (full_w, full_h) = ((size >> 32) as usize, size as u32 as usize);
    let (x, y, w, h) = area.map_or((0, 0, full_w, full_h), |a| {
        let at = |v: i32| usize::try_from(v).unwrap_or(0);
        // Chroma goes in pairs: an odd corner would swap the colours.
        (at(a.OffsetX.value.into()) & !1, at(a.OffsetY.value.into()) & !1, at(a.Area.cx), at(a.Area.cy))
    });
    if w == 0 || h == 0 || x + w > full_w || y + h > full_h || data.len() < full_w * full_h * 3 / 2 {
        return Err(invalid());
    }
    let matrix = match matrix {
        m if m == MFVideoTransferMatrix_BT601.0 => ColorMatrix::Bt601,
        m if m == MFVideoTransferMatrix_Unknown.0 && full_w * full_h < 1280 * 720 => ColorMatrix::Bt601,
        _ => ColorMatrix::Bt709,
    };
    let format = if range == MFNominalRange_0_255.0 {
        kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
    } else {
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
    };
    let mut frame = PixelBufferMut::new(w as u32, h as u32, format, matrix).ok_or_else(invalid)?;
    let mut lock = frame.lock().ok_or_else(invalid)?;
    let (luma, chroma) = data.split_at(full_w * full_h);
    for (index, src, top, rows, len) in [(0, luma, y, h, w), (1, chroma, y / 2, h.div_ceil(2), w.div_ceil(2) * 2)] {
        let plane = lock.plane_mut(index).ok_or_else(invalid)?;
        for (row, dst) in plane.data.chunks_mut(plane.stride).take(rows).enumerate() {
            let from = (top + row) * full_w + x;
            dst[..len].copy_from_slice(src.get(from..from + len).ok_or_else(invalid)?);
        }
    }
    drop(lock);
    Ok(frame.into_shared())
}

/// AAC with ADTS headers, to interleaved stereo.
pub struct AudioDecoder {
    decoder: Option<(Decoder, [u8; 2])>,
}

// SAFETY: as for the video decoder.
unsafe impl Send for AudioDecoder {}

const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

impl AudioDecoder {
    pub fn new() -> Result<Self, Error> {
        mf::startup()?;
        Ok(Self { decoder: None })
    }

    /// The sound of these frames: time, sample rate and stereo samples.
    pub fn decode(&mut self, adts: &[u8], pts: u64) -> Result<Vec<(u64, u32, Vec<f32>)>, Error> {
        let result = self.feed(adts, pts);
        if result.is_err() {
            self.decoder = None;
        }
        result
    }

    fn feed(&mut self, mut adts: &[u8], pts: u64) -> Result<Vec<(u64, u32, Vec<f32>)>, Error> {
        let (mut out, mut frames) = (Vec::new(), 0u64);
        while !adts.is_empty() {
            let h = adts.get(..7).filter(|h| h[0] == 0xFF && h[1] & 0xF6 == 0xF0).ok_or_else(invalid)?;
            let start = if h[1] & 1 == 1 { 7 } else { 9 };
            let len = usize::from(h[3] & 3) << 11 | usize::from(h[4]) << 3 | usize::from(h[5] >> 5);
            let (profile, rate, channels) = (h[2] >> 6, h[2] >> 2 & 15, (h[2] & 1) << 2 | h[3] >> 6);
            let data = adts.get(start..len).ok_or_else(invalid)?;
            let hz = *RATES.get(usize::from(rate)).ok_or_else(invalid)?;
            if channels == 0 {
                return Err(invalid());
            }
            // AudioSpecificConfig: object type, rate and channels.
            let config = [(profile + 1) << 3 | rate >> 1, rate << 7 | channels << 3];
            if self.decoder.as_ref().is_none_or(|(_, c)| *c != config) {
                self.decoder = Some((audio(hz, channels.into(), config)?, config));
            }
            let (decoder, _) = self.decoder.as_mut().ok_or_else(invalid)?;
            // The system decoder repeats its first time: the unit's own is right.
            let mut at = pts + frames * 1024 * 90_000 / u64::from(hz);
            decoder.run(data, at, |kind, _, data| {
                // SAFETY: plain attribute reads.
                let (rate, channels) = unsafe {
                    (kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?)
                };
                let samples = data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b));
                let stereo: Vec<f32> = match channels {
                    1 => samples.flat_map(|s| [s, s]).collect(),
                    2 => samples.collect(),
                    _ => return Err(invalid()),
                };
                let length = stereo.len() as u64 / 2 * 90_000 / u64::from(rate.max(1));
                out.push((at, rate, stereo));
                at += length;
                Ok(())
            })?;
            (adts, frames) = (&adts[len..], frames + 1);
        }
        Ok(out)
    }
}

fn audio(rate: u32, channels: u32, config: [u8; 2]) -> Result<Decoder, Error> {
    let mft = find_transform(MFT_CATEGORY_AUDIO_DECODER, MFMediaType_Audio, MFAudioFormat_AAC, MFAudioFormat_Float, false, None)?;
    // What follows WAVEFORMATEX in HEAACWAVEINFO (raw AAC), and the config.
    let mut data = [0u8; 14];
    data[12..].copy_from_slice(&config);
    // SAFETY: media types are plain attribute stores.
    let input = unsafe {
        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        input.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        input.SetBlob(&MF_MT_USER_DATA, &data)?;
        input
    };
    Decoder::open(mft, &input, MFAudioFormat_Float, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mf::{AacTransform, VideoEncoder, VideoSettings};

    fn plain(w: u32, h: u32, yuv: [u8; 3]) -> PixelBuffer {
        let mut frame =
            PixelBufferMut::new(w, h, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, ColorMatrix::Bt709).unwrap();
        let mut lock = frame.lock().unwrap();
        lock.plane_mut(0).unwrap().data.fill(yuv[0]);
        for c in lock.plane_mut(1).unwrap().data.chunks_mut(2) {
            c.copy_from_slice(&yuv[1..]);
        }
        drop(lock);
        frame.into_shared()
    }

    fn colour(i: u8) -> [u8; 3] {
        [40 + i * 6, 90 + i * 2, 170 - i * 2]
    }

    /// Frames of one colour each, encoded with the parameters on keyframes.
    fn encoded(w: u32, h: u32, count: u8) -> Vec<Vec<u8>> {
        let settings = VideoSettings {
            hevc: false, hardware: false, width: w, height: h, fps: 30, bitrate_bps: 3_000_000, gop: 10,
            profile: 100, cbr: true, quality: None, low_latency: true,
        };
        let mut encoder = VideoEncoder::new(&settings).unwrap();
        let mut out = Vec::new();
        for i in 0..count {
            let frame = plain(w, h, colour(i));
            out.extend(encoder.encode(&frame, i64::from(i) * 333_333, 333_333, i % 10 == 0).unwrap());
        }
        out.extend(encoder.finish().unwrap());
        assert_eq!(out.len(), count.into());
        let header = encoder.sequence_header().unwrap_or_default();
        out.into_iter()
            .map(|e| if e.keyframe && !e.data.windows(4).any(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 7) { [header.clone(), e.data].concat() } else { e.data })
            .collect()
    }

    fn check(frame: &PixelBuffer, size: (usize, usize), yuv: [u8; 3]) {
        assert_eq!((frame.width(), frame.height()), size);
        // Nothing in the stream says it: small images are BT.601, HD is BT.709.
        assert_eq!(frame.is_bt601(), size.0 * size.1 < 1280 * 720);
        let lock = frame.lock_read().unwrap();
        for (x, y) in [(0, 0), (size.0 / 2 - 1, size.1 / 2 - 1), (size.0 - 1, size.1 - 1)] {
            let got = lock.plane(0).unwrap().row(y, size.0)[x];
            assert!(got.abs_diff(yuv[0]) <= 6, "{got} {yuv:?} en {x},{y}");
            let uv = lock.plane(1).unwrap().row(y / 2, size.0.div_ceil(2) * 2)[x & !1..][..2].to_vec();
            assert!(uv[0].abs_diff(yuv[1]) <= 6 && uv[1].abs_diff(yuv[2]) <= 6, "{uv:?} {yuv:?}");
        }
    }

    #[test]
    fn decodes_what_we_encode() {
        for hardware in [false, true] {
            let mut d = VideoDecoder::new(hardware).unwrap();
            let mut n = 0;
            // 1080 is not a multiple of 16: the padding must not show.
            for (i, data) in encoded(1920, 1080, 30).iter().enumerate() {
                let got = d.decode(data, i as u64 * 3000).unwrap();
                assert_eq!(got.len(), 1, "cada imagen sale en cuanto entra ({i}, tarjeta: {hardware})");
                assert_eq!(got[0].0, i as u64 * 3000);
                check(&got[0].1, (1920, 1080), colour(i as u8));
                n += 1;
            }
            assert_eq!(n, 30);
            if hardware && !d.hardware() {
                eprintln!("skipped: no hardware decoder");
            }
        }
    }

    #[test]
    fn follows_a_size_change() {
        for hardware in [false, true] {
            let mut d = VideoDecoder::new(hardware).unwrap();
            let mut sizes = Vec::new();
            for (w, h) in [(1280, 720), (720, 1280)] {
                for (i, data) in encoded(w, h, 5).iter().enumerate() {
                    for (_, frame) in d.decode(data, i as u64 * 3000).unwrap() {
                        sizes.push((frame.width(), frame.height()));
                    }
                }
            }
            assert_eq!(sizes, [[(1280, 720); 5], [(720, 1280); 5]].concat());
        }
    }

    #[test]
    fn waits_for_a_keyframe() {
        let data = encoded(640, 360, 15);
        let mut d = VideoDecoder::new(false).unwrap();
        for unit in &data[3..10] {
            assert!(d.decode(unit, 0).unwrap().is_empty());
        }
        let got = d.decode(&data[10], 30_000).unwrap();
        assert_eq!(got.len(), 1);
        check(&got[0].1, (640, 360), colour(10));
    }

    #[test]
    fn bad_data_is_an_error_not_a_crash() {
        let good = encoded(640, 360, 12);
        let (mut v, mut a) = (VideoDecoder::new(false).unwrap(), AudioDecoder::new().unwrap());
        // Deterministic noise, some of it behind believable headers.
        let mut seed = 7u32;
        let mut noise = |n: usize| -> Vec<u8> {
            (0..n).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 24) as u8 }).collect()
        };
        for i in 0..200usize {
            let _ = v.decode(&noise(i * 7), 0);
            let _ = v.decode(&[&[0, 0, 0, 1, 0x67][..], &noise(20), &[0, 0, 1, 0x68], &noise(5), &[0, 0, 1, 0x65], &noise(500)].concat(), 0);
            let mut broken = good[i % good.len()].clone();
            let at = i * 37 % broken.len();
            broken[at..].iter_mut().take(9).for_each(|b| *b ^= 0x5A);
            let _ = v.decode(&broken, 0);
            let _ = a.decode(&noise(i), 0);
            let _ = a.decode(&[&[0xFF, 0xF1, 0x4C, 0x80, 0x10, 0x1F, 0xFC][..], &noise(121)].concat(), 0);
        }
        assert!(a.decode(&[1, 2, 3], 0).is_err());
        let last = [&good[0], &good[10]].map(|k| v.decode(k, 9).ok().and_then(|f| f.into_iter().last()));
        check(&last.into_iter().flatten().next_back().unwrap().1, (640, 360), colour(10));
    }

    #[test]
    fn decodes_aac_tone() {
        let mut encoder = AacTransform::new(48_000, 2, 128_000).unwrap();
        let mut decoder = AudioDecoder::new().unwrap();
        let (mut left, mut times) = (Vec::new(), Vec::new());
        for block in 0..50usize {
            let pcm: Vec<i16> = (0..1024)
                .flat_map(|i| {
                    let t = (block * 1024 + i) as f32 / 48_000.0;
                    let s = ((t * 440.0 * std::f32::consts::TAU).sin() * 12_000.0) as i16;
                    [s, 0]
                })
                .collect();
            for unit in encoder.encode(&pcm).unwrap() {
                let len = unit.data.len() + 7;
                let head = [0xFF, 0xF1, 0x4C, 0x80 | (len >> 11) as u8, (len >> 3) as u8, (len << 5) as u8 | 0x1F, 0xFC];
                for (pts, rate, pcm) in decoder.decode(&[&head[..], &unit.data].concat(), times.len() as u64 * 1920).unwrap() {
                    assert_eq!(rate, 48_000);
                    times.push(pts);
                    assert!(pcm.chunks(2).all(|s| s[1].abs() < 0.02), "el derecho va callado");
                    left.extend(pcm.chunks(2).map(|s| s[0]));
                }
            }
        }
        assert!(times.windows(2).all(|w| w[1] - w[0] == 1920), "{times:?}");
        let tone = &left[9_600..33_600];
        let crossings = tone.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((218..=222).contains(&crossings), "440 Hz durante medio segundo: {crossings}");
        assert!(tone.iter().fold(0f32, |m, s| m.max(s.abs())) > 0.3);
    }
}
