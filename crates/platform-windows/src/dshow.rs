//! Virtual cameras that only exist in DirectShow (NVIDIA Broadcast, OBS
//! Virtual Camera...): Media Foundation doesn't list them.
//!
//! The graph is camera → sample grabber → null renderer, without a clock, so
//! frames arrive as the camera makes them. They are converted to BGRA here.

// The COM interfaces below keep the names of `qedit.h`.
#![allow(non_snake_case)]

use crate::camera::{Device, Error, Mode, best_mode};
use crate::capture::Frame;
use crate::mf;
use std::mem::ManuallyDrop;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{E_FAIL, E_POINTER, S_OK};
use windows::Win32::Media::DirectShow::*;
use windows::Win32::Media::IReferenceClock;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::IPropertyBag;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IBindCtx, IErrorLog, IMoniker,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, implement, interface, w};

/// Starts the ids of these cameras; the rest is the moniker's display name.
pub const PREFIX: &str = "dshow:";
/// Software cameras; the physical ones (`@device:pnp:`) come from Media Foundation.
const SOFTWARE: &str = "@device:sw:";

const CLSID_SAMPLE_GRABBER: GUID = GUID::from_u128(0xc1f400a0_3f08_11d3_9f0b_006008039e37);
const CLSID_NULL_RENDERER: GUID = GUID::from_u128(0xc1f400a4_3f08_11d3_9f0b_006008039e37);
/// How long `read` waits for a frame before reporting a gap.
const FRAME_WAIT: Duration = Duration::from_millis(250);
/// Without frames for this long the camera is taken for gone.
const SILENCE: Duration = Duration::from_secs(5);

// `qedit.h` is no longer in the SDK (nor in the `windows` crate), but the
// filter still ships with Windows.
#[interface("6b652fff-11fe-4fce-92ad-0266b5d7c78f")]
unsafe trait ISampleGrabber: IUnknown {
    fn SetOneShot(&self, one_shot: i32) -> HRESULT;
    fn SetMediaType(&self, media_type: *const AM_MEDIA_TYPE) -> HRESULT;
    fn GetConnectedMediaType(&self, media_type: *mut AM_MEDIA_TYPE) -> HRESULT;
    fn SetBufferSamples(&self, buffer: i32) -> HRESULT;
    fn GetCurrentBuffer(&self, size: *mut i32, buffer: *mut i32) -> HRESULT;
    fn GetCurrentSample(&self, sample: *mut *mut core::ffi::c_void) -> HRESULT;
    fn SetCallback(&self, callback: *mut core::ffi::c_void, method: i32) -> HRESULT;
}

#[interface("0579154a-2b53-4994-b0d0-e773148eff85")]
unsafe trait ISampleGrabberCB: IUnknown {
    fn SampleCB(&self, time: f64, sample: *mut core::ffi::c_void) -> HRESULT;
    fn BufferCB(&self, time: f64, buffer: *const u8, len: i32) -> HRESULT;
}

/// The newest frame not read yet.
#[derive(Default)]
struct Latest {
    frame: Mutex<(Vec<u8>, bool)>,
    arrived: Condvar,
}

#[implement(ISampleGrabberCB)]
struct Callback(Arc<Latest>);

impl ISampleGrabberCB_Impl for Callback_Impl {
    unsafe fn SampleCB(&self, _: f64, _: *mut core::ffi::c_void) -> HRESULT {
        S_OK
    }

    unsafe fn BufferCB(&self, _: f64, buffer: *const u8, len: i32) -> HRESULT {
        if buffer.is_null() || len <= 0 {
            return E_POINTER;
        }
        // SAFETY: the grabber lends `len` readable bytes for this call.
        let data = unsafe { std::slice::from_raw_parts(buffer, len as usize) };
        if let Ok(mut frame) = self.0.frame.lock() {
            frame.0.clear();
            frame.0.extend_from_slice(data);
            frame.1 = true;
            self.0.arrived.notify_one();
        }
        S_OK
    }
}

/// Pixel formats converted here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pixels {
    Nv12,
    /// Planar 4:2:0, U before V.
    I420,
    Yuy2,
    Bgr24,
    Bgr32,
}

impl Pixels {
    fn of(subtype: &GUID) -> Option<Self> {
        Some(match *subtype {
            MEDIASUBTYPE_NV12 => Self::Nv12,
            MEDIASUBTYPE_I420 | MEDIASUBTYPE_IYUV => Self::I420,
            MEDIASUBTYPE_YUY2 => Self::Yuy2,
            MEDIASUBTYPE_RGB24 => Self::Bgr24,
            MEDIASUBTYPE_RGB32 | MEDIASUBTYPE_ARGB32 => Self::Bgr32,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Format {
    pixels: Pixels,
    width: usize,
    height: usize,
    /// RGB rows go from the bottom up unless the height is negative.
    bottom_up: bool,
    fps: f64,
}

impl Format {
    /// Bytes of a whole frame.
    fn size(&self) -> usize {
        let (w, h) = (self.width, self.height);
        match self.pixels {
            Pixels::Nv12 | Pixels::I420 => w * h + 2 * (w.div_ceil(2) * h.div_ceil(2)),
            _ => self.stride() * h,
        }
    }

    fn stride(&self) -> usize {
        match self.pixels {
            Pixels::Nv12 | Pixels::I420 => self.width,
            Pixels::Yuy2 => self.width.div_ceil(2) * 4,
            Pixels::Bgr24 => (self.width * 3).next_multiple_of(4),
            Pixels::Bgr32 => self.width * 4,
        }
    }

    /// Converts a frame to top-down BGRA. `data` holds at least `size` bytes.
    fn to_bgra(self, data: &[u8], out: &mut Vec<u8>) {
        let (w, h) = (self.width, self.height);
        out.resize(w * h * 4, 255);
        // HD video uses BT.709; smaller sizes, BT.601. Both limited range.
        let yuv = if h >= 720 { Yuv::BT709 } else { Yuv::BT601 };
        let stride = self.stride();
        let (chroma_w, chroma_h) = (w.div_ceil(2), h.div_ceil(2));
        for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
            let line = if self.bottom_up { h - 1 - y } else { y };
            let src = &data[line * stride..];
            match self.pixels {
                Pixels::Nv12 => {
                    let uv = &data[w * h + (y / 2) * chroma_w * 2..];
                    for (x, px) in row.chunks_exact_mut(4).enumerate() {
                        yuv.write(px, src[x], uv[x / 2 * 2], uv[x / 2 * 2 + 1]);
                    }
                }
                Pixels::I420 => {
                    let u = &data[w * h + (y / 2) * chroma_w..];
                    let v = &data[w * h + chroma_w * chroma_h + (y / 2) * chroma_w..];
                    for (x, px) in row.chunks_exact_mut(4).enumerate() {
                        yuv.write(px, src[x], u[x / 2], v[x / 2]);
                    }
                }
                Pixels::Yuy2 => {
                    for (x, px) in row.chunks_exact_mut(4).enumerate() {
                        let pair = x / 2 * 4;
                        yuv.write(px, src[x * 2], src[pair + 1], src[pair + 3]);
                    }
                }
                Pixels::Bgr24 => {
                    for (px, bgr) in row.chunks_exact_mut(4).zip(src.chunks_exact(3)) {
                        px[..3].copy_from_slice(bgr);
                        px[3] = 255;
                    }
                }
                Pixels::Bgr32 => {
                    row.copy_from_slice(&src[..w * 4]);
                    for alpha in row.iter_mut().skip(3).step_by(4) {
                        *alpha = 255;
                    }
                }
            }
        }
    }
}

/// Limited range YUV to RGB, in 1/256 units.
struct Yuv {
    rv: i32,
    gu: i32,
    gv: i32,
    bu: i32,
}

impl Yuv {
    const BT601: Yuv = Yuv { rv: 409, gu: 100, gv: 208, bu: 516 };
    const BT709: Yuv = Yuv { rv: 459, gu: 55, gv: 136, bu: 541 };

    #[inline]
    fn write(&self, px: &mut [u8], y: u8, u: u8, v: u8) {
        let luma = 298 * (i32::from(y) - 16) + 128;
        let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
        let clamp = |c: i32| (c >> 8).clamp(0, 255) as u8;
        px[0] = clamp(luma + self.bu * u);
        px[1] = clamp(luma - self.gu * u - self.gv * v);
        px[2] = clamp(luma + self.rv * v);
        px[3] = 255;
    }
}

/// A media type that frees its format block when dropped.
struct MediaType(AM_MEDIA_TYPE);

impl MediaType {
    /// Takes over a media type allocated by a filter.
    ///
    /// # Safety
    /// `raw` is null or comes from `CoTaskMemAlloc` and is not used again.
    unsafe fn take(raw: *mut AM_MEDIA_TYPE) -> Option<Self> {
        if raw.is_null() {
            return None;
        }
        // SAFETY: guaranteed by the caller; the contents move out first.
        unsafe {
            let media_type = std::ptr::read(raw);
            CoTaskMemFree(Some(raw as *const _));
            Some(Self(media_type))
        }
    }

    fn format(&self) -> Option<Format> {
        let t = &self.0;
        if t.majortype != MEDIATYPE_Video || t.pbFormat.is_null() {
            return None;
        }
        let pixels = Pixels::of(&t.subtype)?;
        let size = t.cbFormat as usize;
        // SAFETY: the format type says which struct the block starts with, and
        // its size is checked; `read_unaligned` needs no alignment.
        let (bitmap, duration) = unsafe {
            if t.formattype == FORMAT_VideoInfo && size >= size_of::<VIDEOINFOHEADER>() {
                let info = t.pbFormat.cast::<VIDEOINFOHEADER>().read_unaligned();
                (info.bmiHeader, info.AvgTimePerFrame)
            } else if t.formattype == FORMAT_VideoInfo2 && size >= size_of::<VIDEOINFOHEADER2>() {
                let info = t.pbFormat.cast::<VIDEOINFOHEADER2>().read_unaligned();
                (info.bmiHeader, info.AvgTimePerFrame)
            } else {
                return None;
            }
        };
        let (width, height) = (bitmap.biWidth, bitmap.biHeight.unsigned_abs());
        if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
            return None;
        }
        Some(Format {
            pixels,
            width: width as usize,
            height: height as usize,
            bottom_up: matches!(pixels, Pixels::Bgr24 | Pixels::Bgr32) && bitmap.biHeight > 0,
            fps: if duration > 0 { 1e7 / duration as f64 } else { 30.0 },
        })
    }
}

impl Drop for MediaType {
    fn drop(&mut self) {
        // SAFETY: this value owns the block and the reference.
        unsafe {
            CoTaskMemFree(Some(self.0.pbFormat as *const _));
            ManuallyDrop::drop(&mut self.0.pUnk);
        }
    }
}

fn fail() -> Error {
    Error::from_hresult(E_FAIL)
}

/// Software cameras registered now, with their monikers.
fn monikers() -> Result<Vec<(Device, IMoniker)>, Error> {
    mf::startup()?;
    let mut found = Vec::new();
    // SAFETY: COM calls with valid out pointers; strings are copied and freed.
    // Reading the property bag doesn't load the camera's own library.
    unsafe {
        let devices: ICreateDevEnum = CoCreateInstance(&CLSID_SystemDeviceEnum, None, CLSCTX_INPROC_SERVER)?;
        let mut list = None;
        devices.CreateClassEnumerator(&CLSID_VideoInputDeviceCategory, &mut list, 0)?;
        // An empty category answers S_FALSE and no enumerator.
        let Some(list) = list else { return Ok(found) };
        loop {
            let mut next = [None];
            if list.Next(&mut next, None) != S_OK {
                break;
            }
            let Some(moniker) = next[0].take() else { break };
            let Ok(raw) = moniker.GetDisplayName(None::<&IBindCtx>, None::<&IMoniker>) else { continue };
            let path = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as *const _));
            if !path.starts_with(SOFTWARE) {
                continue;
            }
            let Ok(bag) = moniker.BindToStorage::<_, _, IPropertyBag>(None::<&IBindCtx>, None::<&IMoniker>) else { continue };
            let mut value = VARIANT::default();
            if bag.Read(w!("FriendlyName"), &mut value, None::<&IErrorLog>).is_err() {
                continue;
            }
            let name = BSTR::try_from(&value).map(|s| s.to_string()).unwrap_or_default();
            if !name.is_empty() {
                found.push((Device { id: format!("{PREFIX}{path}"), name }, moniker));
            }
        }
    }
    Ok(found)
}

/// Software cameras installed, whether or not their program is running.
pub fn cameras() -> Vec<Device> {
    match monikers() {
        Ok(list) => list.into_iter().map(|(device, _)| device).collect(),
        Err(e) => {
            log::warn!("Could not list virtual cameras: {e}");
            Vec::new()
        }
    }
}

fn pin(filter: &IBaseFilter, direction: PIN_DIRECTION) -> Result<IPin, Error> {
    // SAFETY: enumeration with valid out pointers.
    unsafe {
        let pins = filter.EnumPins()?;
        loop {
            let mut next = [None];
            if pins.Next(&mut next, None) != S_OK {
                return Err(fail());
            }
            if let Some(pin) = next[0].take()
                && pin.QueryDirection()? == direction
            {
                return Ok(pin);
            }
        }
    }
}

/// Formats the camera offers that can be converted here.
fn formats(output: &IPin) -> Vec<(MediaType, Format)> {
    let mut found = Vec::new();
    // SAFETY: `caps` is as big as the camera says each entry is, and every
    // media type is owned from here on.
    unsafe {
        let Ok(config) = output.cast::<IAMStreamConfig>() else { return found };
        let (mut count, mut size) = (0, 0);
        if config.GetNumberOfCapabilities(&mut count, &mut size).is_err() {
            return found;
        }
        let mut caps = vec![0u64; (size.max(0) as usize).max(size_of::<VIDEO_STREAM_CONFIG_CAPS>()).div_ceil(8)];
        for i in 0..count {
            let mut raw = std::ptr::null_mut();
            if config.GetStreamCaps(i, &mut raw, caps.as_mut_ptr().cast()).is_err() {
                continue;
            }
            if let Some(media_type) = MediaType::take(raw)
                && let Some(format) = media_type.format()
            {
                found.push((media_type, format));
            }
        }
    }
    found
}

/// Connects the camera at the format closest to the canvas. Cameras may list
/// formats they then refuse, so it goes on to the next best one.
fn connect_best(graph: &IGraphBuilder, output: &IPin, input: &IPin, canvas_height: u32, fps: f64) -> bool {
    let mut formats = formats(output);
    // `best_mode` takes the last of equal modes: leave the 32-bit ones there,
    // which only need copying.
    formats.sort_by_key(|(_, f)| f.pixels == Pixels::Bgr32);
    while !formats.is_empty() {
        let modes: Vec<Mode> = formats
            .iter()
            .map(|(_, f)| Mode { width: f.width as u32, height: f.height as u32, fps: f.fps })
            .collect();
        let Some(best) = best_mode(&modes, canvas_height, fps) else { break };
        let (media_type, _) = formats.remove(best);
        // SAFETY: valid interfaces, and the media type outlives both calls.
        let connected = unsafe {
            // Some cameras only look at one of the two.
            if let Ok(config) = output.cast::<IAMStreamConfig>() {
                let _ = config.SetFormat(&media_type.0);
            }
            graph.ConnectDirect(output, input, Some(&media_type.0))
        };
        if connected.is_ok() {
            return true;
        }
    }
    false
}

/// An open virtual camera; frames come from `read`.
pub struct Camera {
    control: IMediaControl,
    grabber: ISampleGrabber,
    _graph: IGraphBuilder,
    latest: Arc<Latest>,
    format: Format,
    raw: Vec<u8>,
    pixels: Vec<u8>,
    last: Instant,
}

// SAFETY: created and used in the multithreaded apartment (see
// `mf::startup`), and only through `&mut self`.
unsafe impl Send for Camera {}

impl Camera {
    pub fn open(id: &str, canvas_height: u32, fps: f64) -> Result<Self, Error> {
        let (_, moniker) = monikers()?.into_iter().find(|(d, _)| d.id == id).ok_or_else(fail)?;
        let latest = Arc::new(Latest::default());
        // SAFETY: COM calls with valid interfaces and media types; the
        // grabber keeps its own reference to the callback.
        unsafe {
            let graph: IGraphBuilder = CoCreateInstance(&CLSID_FilterGraph, None, CLSCTX_INPROC_SERVER)?;
            let source: IBaseFilter = moniker.BindToObject(None::<&IBindCtx>, None::<&IMoniker>)?;
            let grab: IBaseFilter = CoCreateInstance(&CLSID_SAMPLE_GRABBER, None, CLSCTX_INPROC_SERVER)?;
            let sink: IBaseFilter = CoCreateInstance(&CLSID_NULL_RENDERER, None, CLSCTX_INPROC_SERVER)?;
            for filter in [&source, &grab, &sink] {
                graph.AddFilter(filter, PCWSTR::null())?;
            }
            let grabber: ISampleGrabber = grab.cast()?;
            let output = pin(&source, PINDIR_OUTPUT)?;

            let video = AM_MEDIA_TYPE { majortype: MEDIATYPE_Video, ..Default::default() };
            grabber.SetMediaType(&video).ok()?;
            let input = pin(&grab, PINDIR_INPUT)?;
            if !connect_best(&graph, &output, &input, canvas_height, fps) {
                graph.ConnectDirect(&output, &input, None)?;
            }
            graph.ConnectDirect(&pin(&grab, PINDIR_OUTPUT)?, &pin(&sink, PINDIR_INPUT)?, None)?;

            let mut connected = MediaType(AM_MEDIA_TYPE::default());
            grabber.GetConnectedMediaType(&mut connected.0).ok()?;
            let format = connected.format().ok_or_else(fail)?;

            grabber.SetBufferSamples(0).ok()?;
            let callback: ISampleGrabberCB = Callback(latest.clone()).into();
            grabber.SetCallback(callback.as_raw(), 1).ok()?;
            graph.cast::<IMediaFilter>()?.SetSyncSource(None::<&IReferenceClock>)?;
            let control: IMediaControl = graph.cast()?;
            let camera = Self {
                control,
                grabber,
                _graph: graph,
                latest,
                format,
                raw: Vec::new(),
                pixels: Vec::new(),
                last: Instant::now(),
            };
            camera.control.Run()?;
            log::info!("Virtual camera open: {format:?}");
            Ok(camera)
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.format.width as u32, self.format.height as u32)
    }

    pub fn fps(&self) -> f64 {
        self.format.fps
    }

    /// Like `camera::Camera::read`.
    pub fn read(&mut self, deliver: impl FnOnce(Frame<'_>)) -> Result<bool, Error> {
        {
            let guard = self.latest.frame.lock().map_err(|_| fail())?;
            let (mut frame, _) = self
                .latest
                .arrived
                .wait_timeout_while(guard, FRAME_WAIT, |frame| !frame.1)
                .map_err(|_| fail())?;
            if !frame.1 {
                // Its program closed or stopped: reopen to notice it coming back.
                return if self.last.elapsed() > SILENCE { Err(fail()) } else { Ok(false) };
            }
            frame.1 = false;
            std::mem::swap(&mut frame.0, &mut self.raw);
        }
        // A size change mid-stream needs a new connection.
        if self.raw.len() < self.format.size() {
            return Err(fail());
        }
        self.last = Instant::now();
        self.format.to_bgra(&self.raw, &mut self.pixels);
        deliver(Frame {
            width: self.format.width as u32,
            height: self.format.height as u32,
            stride: self.format.width * 4,
            data: &self.pixels,
        });
        Ok(true)
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        // SAFETY: after Stop no more callbacks arrive; clearing the callback
        // releases it before the graph goes away.
        unsafe {
            let _ = self.control.Stop();
            let _ = self.grabber.SetCallback(std::ptr::null_mut(), 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgra(pixels: Pixels, (width, height): (usize, usize), bottom_up: bool, data: &[u8]) -> Vec<u8> {
        let format = Format { pixels, width, height, bottom_up, fps: 30. };
        assert_eq!(format.size(), data.len());
        let mut out = Vec::new();
        format.to_bgra(data, &mut out);
        out
    }

    #[test]
    fn white_and_black_survive_every_yuv_layout() {
        let white_black = [255, 255, 255, 255, 0, 0, 0, 255].repeat(2);
        let luma = [235, 16, 235, 16];
        let planar = [&luma[..], &[128, 128]].concat();
        assert_eq!(bgra(Pixels::Nv12, (2, 2), false, &planar), white_black);
        assert_eq!(bgra(Pixels::I420, (2, 2), false, &planar), white_black);
        assert_eq!(bgra(Pixels::Yuy2, (2, 2), false, &[235, 128, 16, 128].repeat(2)), white_black);
    }

    #[test]
    fn chroma_goes_to_the_right_channel() {
        // Red in BT.601: V high, U low.
        let red = bgra(Pixels::Nv12, (2, 2), false, &[81, 81, 81, 81, 90, 240]);
        assert!(red[2] > 250 && red[0] < 5 && red[1] < 5, "{:?}", &red[..4]);
        let same = bgra(Pixels::I420, (2, 2), false, &[81, 81, 81, 81, 90, 240]);
        assert_eq!(red, same);
        assert_eq!(red, bgra(Pixels::Yuy2, (2, 2), false, &[81, 90, 81, 240].repeat(2)));
    }

    #[test]
    fn rgb_rows_are_flipped_and_unpadded() {
        // 1×2 in 24 bits: each row is padded to 4 bytes.
        let data = [1, 2, 3, 0, 4, 5, 6, 0];
        assert_eq!(bgra(Pixels::Bgr24, (1, 2), true, &data), [4, 5, 6, 255, 1, 2, 3, 255]);
        assert_eq!(bgra(Pixels::Bgr32, (1, 2), false, &data), [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn odd_sizes_stay_in_bounds() {
        for pixels in [Pixels::Nv12, Pixels::I420, Pixels::Yuy2, Pixels::Bgr24, Pixels::Bgr32] {
            let format = Format { pixels, width: 5, height: 3, bottom_up: false, fps: 30. };
            let mut out = Vec::new();
            format.to_bgra(&vec![128; format.size()], &mut out);
            assert_eq!(out.len(), 5 * 3 * 4);
        }
    }

    #[test]
    fn virtual_cameras_have_their_own_ids() {
        for camera in cameras() {
            assert!(camera.id.starts_with("dshow:@device:sw:") && !camera.name.is_empty(), "{camera:?}");
        }
    }
}
