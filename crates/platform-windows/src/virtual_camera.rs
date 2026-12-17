//! Feeds the virtual camera that OBS Studio installs, so other programs
//! (Discord, the browser...) can pick our picture as a camera. Its filter reads
//! NV12 frames from a named block of shared memory; the layout below is that of
//! `shared-memory-queue.c` in OBS.

use crate::cv::PixelBuffer;
use crate::cv::formats::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
use std::sync::atomic::{AtomicU32, Ordering, fence};
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS,
    MapViewOfFile, OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::w;

/// What its name starts with in the list of cameras.
const NAME: &str = "OBS Virtual Camera";
const STARTING: u32 = 1;
const READY: u32 = 2;
const STOPPING: u32 = 3;
/// Before each frame: its time, padded.
const FRAME_HEADER: usize = 32;

#[repr(C)]
struct Header {
    write_index: AtomicU32,
    read_index: AtomicU32,
    state: AtomicU32,
    offsets: [u32; 3],
    kind: u32,
    width: u32,
    height: u32,
    /// Duration of a frame, in 100 ns units.
    interval: u64,
    reserved: [u32; 8],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// OBS, or another program, is already feeding the camera.
    Busy,
    System,
}

/// Whether OBS's camera is installed on this PC.
pub fn is_installed() -> bool {
    crate::dshow::cameras().iter().any(|c| c.name.starts_with(NAME))
}

pub struct VirtualCamera {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    size: (u32, u32),
}

// SAFETY: the mapping belongs to the process, not to the thread that made it.
unsafe impl Send for VirtualCamera {}

impl VirtualCamera {
    pub fn open(width: u32, height: u32, fps: u32) -> Result<Self, Error> {
        let frame = frame_bytes(width, height);
        let mut size = size_of::<Header>().next_multiple_of(32);
        let offsets = [(); 3].map(|()| {
            let offset = size as u32;
            size = (size + frame + FRAME_HEADER).next_multiple_of(32);
            offset
        });
        let name = w!("OBSVirtualCamVideo");
        // SAFETY: plain calls; every handle and view is closed on failure, and
        // the new mapping is zeroed and bigger than a `Header`.
        unsafe {
            if let Ok(other) = OpenFileMappingW(FILE_MAP_READ.0, false, name) {
                let _ = CloseHandle(other);
                return Err(Error::Busy);
            }
            let mapping = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size as u32, name)
                .map_err(|_| Error::System)?;
            let view = MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, 0);
            if view.Value.is_null() {
                let _ = CloseHandle(mapping);
                return Err(Error::System);
            }
            view.Value.cast::<Header>().write(Header {
                write_index: AtomicU32::new(0),
                read_index: AtomicU32::new(0),
                state: AtomicU32::new(STARTING),
                offsets,
                kind: 0,
                width,
                height,
                interval: 10_000_000 / u64::from(fps.max(1)),
                reserved: [0; 8],
            });
            Ok(Self { mapping, view, size: (width, height) })
        }
    }

    fn header(&self) -> &Header {
        // SAFETY: written in `open`, and mapped while `self` lives.
        unsafe { &*self.view.Value.cast::<Header>() }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Writes an NV12 frame (video range, like the program output) of the
    /// camera's size; returns whether it did.
    pub fn write(&mut self, frame: &PixelBuffer, time_ns: u64) -> bool {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        if frame.pixel_format() != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            || (frame.width(), frame.height()) != (w, h)
        {
            return false;
        }
        let Some(lock) = frame.lock_read() else { return false };
        let (Some(luma), Some(chroma)) = (lock.plane(0), lock.plane(1)) else { return false };
        let header = self.header();
        let index = header.write_index.load(Ordering::Relaxed).wrapping_add(1);
        header.write_index.store(index, Ordering::Relaxed);
        let offset = header.offsets[index as usize % 3] as usize;
        // SAFETY: the mapping holds three slots of this size at `offsets`, only
        // this object writes, and the reader is on another slot.
        let pixels = unsafe {
            let slot = self.view.Value.cast::<u8>().add(offset);
            slot.cast::<u64>().write(time_ns);
            std::slice::from_raw_parts_mut(slot.add(FRAME_HEADER), frame_bytes(self.size.0, self.size.1))
        };
        let (to_luma, to_chroma) = pixels.split_at_mut(w * h);
        for (to, from) in [(to_luma, luma), (to_chroma, chroma)] {
            for (to, from) in to.chunks_exact_mut(w).zip(from.data.chunks(from.stride)) {
                to.copy_from_slice(&from[..w]);
            }
        }
        fence(Ordering::Release);
        header.read_index.store(index, Ordering::Release);
        header.state.store(READY, Ordering::Release);
        true
    }
}

fn frame_bytes(width: u32, height: u32) -> usize {
    width as usize * height as usize * 3 / 2
}

impl Drop for VirtualCamera {
    fn drop(&mut self) {
        // The camera goes back to its placeholder picture.
        self.header().state.store(STOPPING, Ordering::Release);
        // SAFETY: both were opened by `open` and are closed once.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.mapping);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cv::{ColorMatrix, PixelBufferMut};
    use std::time::{Duration, Instant};

    #[test]
    fn the_header_has_the_layout_obs_expects() {
        assert_eq!(std::mem::offset_of!(Header, offsets), 12);
        assert_eq!(std::mem::offset_of!(Header, width), 28);
        assert_eq!(std::mem::offset_of!(Header, interval), 40);
        assert_eq!(size_of::<Header>(), 80);
    }

    /// Written here, read back as any program would: through OBS's camera.
    #[test]
    fn obs_camera_shows_our_frames() {
        let Some(camera) = crate::dshow::cameras().into_iter().find(|c| c.name.starts_with(NAME)) else {
            eprintln!("OBS is not installed: not tested");
            return;
        };
        let (w, h) = (1280u32, 720u32);
        let mut frame = PixelBufferMut::new(w, h, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, ColorMatrix::Bt709).unwrap();
        {
            // Left half white, right half red.
            let mut lock = frame.lock().unwrap();
            let luma = lock.plane_mut(0).unwrap();
            for row in luma.data.chunks_mut(luma.stride) {
                for (x, v) in row[..w as usize].iter_mut().enumerate() {
                    *v = if x < w as usize / 2 { 235 } else { 63 };
                }
            }
            let chroma = lock.plane_mut(1).unwrap();
            for row in chroma.data.chunks_mut(chroma.stride) {
                for (x, v) in row[..w as usize].iter_mut().enumerate() {
                    *v = if x < w as usize / 2 { 128 } else if x % 2 == 0 { 102 } else { 240 };
                }
            }
        }
        let frame = frame.into_shared();
        let mut output = match VirtualCamera::open(w, h, 30) {
            Err(Error::Busy) => return eprintln!("in use by OBS: not tested"),
            other => other.ok().unwrap(),
        };
        assert_eq!(VirtualCamera::open(w, h, 30).err(), Some(Error::Busy));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = std::thread::spawn({
            let stop = stop.clone();
            move || {
                while !stop.load(Ordering::Relaxed) {
                    assert!(output.write(&frame, 0));
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        });
        std::thread::sleep(Duration::from_millis(100));
        let mut reader = crate::dshow::Camera::open(&camera.id, h, 30.0).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut seen = None;
        while Instant::now() < deadline {
            let _ = reader.read(|f| {
                let at = |quarter: usize| {
                    let i = (f.height as usize / 2) * f.stride + f.width as usize * quarter / 4 * 4;
                    [f.data[i + 2], f.data[i + 1], f.data[i]]
                };
                seen = Some((at(1), at(3)));
            });
            if seen.is_some_and(|(left, right)| left.iter().all(|v| *v > 230) && right[0] > 200 && right[1] < 60) {
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        let (left, right) = seen.expect("the camera gives frames");
        assert!(left.iter().all(|v| *v > 230), "{left:?}");
        assert!(right[0] > 200 && right[1] < 60 && right[2] < 60, "{right:?}");
    }
}
