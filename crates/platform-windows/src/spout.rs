//! Spout2 receiver: frames another program (VTube Studio, VSeeFace, Warudo…)
//! shares as a Direct3D 11 texture, transparency included.
//!
//! The protocol, as in the Spout SDK (`SpoutSenderNames.cpp`, `SpoutFrameCount.cpp`):
//! - `SpoutSenderNames`: shared memory with one 256-byte ANSI name per sender,
//!   ending at the first empty slot. `ActiveSenderName` holds the chosen one.
//! - A shared memory named as the sender holds `SharedTextureInfo` (280 bytes):
//!   a 32-bit legacy share handle, width, height and format at bytes 0, 4, 8, 12.
//! - The texture is read holding its keyed mutex if it has one, or else the
//!   `<sender>_SpoutAccessMutex` mutex, waiting 67 ms at most.
//! - `<sender>_Count_Semaphore`, when the sender counts frames, says whether
//!   there is a new one.

use crate::cv::PixelBuffer;
use crate::d3d::{FramePool, Gpu};
use std::sync::Arc;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingA, UnmapViewOfFile,
    VirtualQuery,
};
use windows::Win32::System::Threading::{
    OpenMutexW, OpenSemaphoreW, ReleaseMutex, ReleaseSemaphore, SEMAPHORE_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE,
    WaitForSingleObject,
};
use windows::core::{Interface, PCSTR, PCWSTR};

/// The list of senders.
pub const SENDER_NAMES: &str = "SpoutSenderNames";
/// The sender chosen in Spout's own tools.
pub const ACTIVE_SENDER: &str = "ActiveSenderName";
const NAME_LEN: usize = 256;
const INFO_LEN: usize = 280;
/// What a receiver waits for the sender to let go of the texture.
const ACCESS_WAIT_MS: u32 = 67;

/// A NUL-terminated copy of `name`, or `None` if it can't be one.
fn c_name(name: &str) -> Option<Vec<u8>> {
    if name.is_empty() || name.len() >= NAME_LEN || name.contains('\0') {
        return None;
    }
    Some(name.bytes().chain([0]).collect())
}

/// A handle closed on drop.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: a handle this value opened and nobody else closes.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// SAFETY: kernel handles may be used and closed from any thread.
unsafe impl Send for Owned {}

/// Another program's shared memory, read-only.
struct Mapping {
    _handle: Owned,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

impl Mapping {
    fn open(name: &str) -> Option<Self> {
        let name = c_name(name)?;
        // SAFETY: `name` is NUL-terminated and outlives the call.
        let handle = Owned(unsafe { OpenFileMappingA(FILE_MAP_READ.0, false, PCSTR(name.as_ptr())) }.ok()?);
        // SAFETY: a valid mapping handle; the view is unmapped on drop.
        let view = unsafe { MapViewOfFile(handle.0, FILE_MAP_READ, 0, 0, 0) };
        if view.Value.is_null() {
            return None;
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: `view` is mapped and `info` is the size given.
        let ok = unsafe { VirtualQuery(Some(view.Value), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        let len = if ok == 0 { 0 } else { info.RegionSize };
        Some(Self { _handle: handle, view, len })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the view maps `len` readable bytes while `self` lives.
        unsafe { std::slice::from_raw_parts(self.view.Value.cast::<u8>(), self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the view this value mapped.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
    }
}

fn name_in(slot: &[u8]) -> String {
    let end = slot.iter().position(|b| *b == 0).unwrap_or(slot.len());
    String::from_utf8_lossy(&slot[..end]).into_owned()
}

/// The programs sending now, in Spout's order.
pub fn senders() -> Vec<String> {
    senders_in(SENDER_NAMES)
}

/// The senders listed in the shared memory `list`.
pub fn senders_in(list: &str) -> Vec<String> {
    let Some(map) = Mapping::open(list) else { return Vec::new() };
    map.bytes().chunks_exact(NAME_LEN).map(name_in).take_while(|name| !name.is_empty()).collect()
}

/// The sender chosen as active in Spout, if it still sends.
pub fn active_sender() -> Option<String> {
    let map = Mapping::open(ACTIVE_SENDER)?;
    let name = name_in(map.bytes().get(..NAME_LEN)?);
    (!name.is_empty() && sender_info(&name).is_some()).then_some(name)
}

/// What a sender says about its texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SenderInfo {
    pub handle: u32,
    pub width: u32,
    pub height: u32,
    /// DXGI format (0 for a DirectX 9 sender).
    pub format: u32,
}

impl SenderInfo {
    /// The 280-byte `SharedTextureInfo` of the Spout SDK.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.get(..INFO_LEN)?;
        let at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        Some(Self { handle: at(0), width: at(4), height: at(8), format: at(12) })
    }
}

/// The texture of sender `name`, if it sends.
pub fn sender_info(name: &str) -> Option<SenderInfo> {
    SenderInfo::parse(Mapping::open(name)?.bytes())
}

/// The texture of a sender, opened on one device.
struct Opened {
    name: String,
    info: SenderInfo,
    gpu: Arc<Gpu>,
    texture: ID3D11Texture2D,
    keyed: Option<IDXGIKeyedMutex>,
    access: Option<Owned>,
    count: Option<Owned>,
    last_count: Option<i32>,
}

// SAFETY: Direct3D 11 objects are free-threaded; the receiver is used by one
// thread at a time.
unsafe impl Send for Opened {}

/// What one look at the sender found.
#[derive(Debug)]
pub enum Received {
    Frame(PixelBuffer),
    /// It sends, but nothing new (or it held the texture too long).
    Same,
    /// Nobody sends by that name, or its texture can't be opened here.
    Missing,
}

/// Receives the frames of a Spout sender.
pub struct Receiver {
    /// The sender asked for; empty, the active one (or else the first).
    wanted: String,
    opened: Option<Opened>,
    pool: FramePool,
    /// Last texture that failed to open, so as to log it once.
    failed: Option<(String, SenderInfo)>,
}

impl Receiver {
    pub fn new(sender: &str) -> Self {
        Self { wanted: sender.to_owned(), opened: None, pool: FramePool::default(), failed: None }
    }

    /// The sender it receives from now.
    pub fn sender(&self) -> Option<&str> {
        self.opened.as_ref().map(|o| o.name.as_str())
    }

    /// The size of the sender's frames.
    pub fn size(&self) -> Option<(u32, u32)> {
        self.opened.as_ref().map(|o| (o.info.width, o.info.height))
    }

    fn target(&self) -> Option<String> {
        if !self.wanted.is_empty() {
            return Some(self.wanted.clone());
        }
        active_sender().or_else(|| senders().into_iter().find(|name| sender_info(name).is_some()))
    }

    /// The latest frame of the sender, copied on `gpu`.
    pub fn receive(&mut self, gpu: &Arc<Gpu>) -> Received {
        let Some(name) = self.target() else {
            self.opened = None;
            return Received::Missing;
        };
        let Some(info) = sender_info(&name) else {
            self.opened = None;
            return Received::Missing;
        };
        let same = self
            .opened
            .as_ref()
            .is_some_and(|o| o.name == name && o.info == info && Arc::ptr_eq(&o.gpu, gpu));
        if !same {
            self.opened = None;
            match open(gpu, &name, info) {
                Some(opened) => {
                    log::info!("Receiving Spout sender ({}x{}, format {})", info.width, info.height, info.format);
                    self.failed = None;
                    self.opened = Some(opened);
                }
                None => {
                    if self.failed.as_ref() != Some(&(name.clone(), info)) {
                        log::warn!(
                            "Could not open a Spout texture ({}x{}, format {}): another graphics card or an unsupported format",
                            info.width,
                            info.height,
                            info.format
                        );
                        self.failed = Some((name, info));
                    }
                    return Received::Missing;
                }
            }
        }
        let opened = self.opened.as_mut().unwrap();
        if let Some(count) = &opened.count {
            let mut previous = 0;
            // SAFETY: a semaphore handle this receiver opened. As the SDK does:
            // take one (if any) and give it back, which tells the count.
            unsafe {
                let _ = WaitForSingleObject(count.0, 0);
                if ReleaseSemaphore(count.0, 1, Some(&mut previous)).is_ok() {
                    if opened.last_count == Some(previous) {
                        return Received::Same;
                    }
                    opened.last_count = Some(previous);
                }
            }
        }
        let size = (info.width, info.height);
        let frame = if let Some(keyed) = &opened.keyed {
            // SAFETY: the keyed mutex of the opened texture.
            if unsafe { keyed.AcquireSync(0, ACCESS_WAIT_MS) }.is_err() {
                return Received::Same;
            }
            let frame = gpu.copy_shared(&opened.texture, size, &mut self.pool);
            // SAFETY: acquired just above.
            unsafe {
                let _ = keyed.ReleaseSync(0);
            }
            frame
        } else if let Some(access) = &opened.access {
            // SAFETY: a mutex handle this receiver opened; released below.
            let wait = unsafe { WaitForSingleObject(access.0, ACCESS_WAIT_MS) };
            if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
                return Received::Same;
            }
            let frame = gpu.copy_shared(&opened.texture, size, &mut self.pool);
            // SAFETY: owned since the wait above.
            unsafe {
                let _ = ReleaseMutex(access.0);
            }
            frame
        } else {
            gpu.copy_shared(&opened.texture, size, &mut self.pool)
        };
        match frame {
            Some(frame) => Received::Frame(frame),
            None => Received::Missing,
        }
    }
}

/// Opens the mutex or semaphore `<name><suffix>` the sender made, if any.
fn open_named(name: &str, suffix: &str, open: impl FnOnce(PCWSTR) -> windows::core::Result<HANDLE>) -> Option<Owned> {
    let full: Vec<u16> = name.encode_utf16().chain(suffix.encode_utf16()).chain([0]).collect();
    open(PCWSTR(full.as_ptr())).ok().map(Owned)
}

fn open(gpu: &Arc<Gpu>, name: &str, info: SenderInfo) -> Option<Opened> {
    if info.width == 0 || info.height == 0 {
        return None;
    }
    let texture = gpu.open_shared(info.handle)?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: valid texture and out pointer.
    unsafe { texture.GetDesc(&mut desc) };
    let keyed = (desc.MiscFlags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32 != 0)
        .then(|| texture.cast::<IDXGIKeyedMutex>().ok())
        .flatten();
    // SAFETY: plain calls with NUL-terminated names.
    let access = open_named(name, "_SpoutAccessMutex", |n| unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, n) });
    let count = open_named(name, "_Count_Semaphore", |n| unsafe {
        OpenSemaphoreW(SYNCHRONIZATION_SYNCHRONIZE | SEMAPHORE_MODIFY_STATE, false, n)
    });
    Some(Opened { name: name.to_owned(), info, gpu: gpu.clone(), texture, keyed, access, count, last_count: None })
}

/// A Spout sender for tests: a shared texture of one color and its info, as a
/// program like VTube Studio publishes it. Not listed in `SpoutSenderNames`
/// (tests must not touch the user's list): a receiver asks for it by name.
#[doc(hidden)]
pub struct TestSender {
    _info: WritableMapping,
    _texture: ID3D11Texture2D,
}

// SAFETY: as `Opened`.
unsafe impl Send for TestSender {}

struct WritableMapping {
    _handle: Owned,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl WritableMapping {
    fn new(name: &str, len: usize) -> Option<Self> {
        use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows::Win32::System::Memory::{CreateFileMappingA, FILE_MAP_ALL_ACCESS, PAGE_READWRITE};
        let name = c_name(name)?;
        // SAFETY: `name` is NUL-terminated; a page-file backed mapping.
        let handle = Owned(
            unsafe { CreateFileMappingA(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, len as u32, PCSTR(name.as_ptr())) }
                .ok()?,
        );
        // SAFETY: a valid mapping of at least `len` bytes.
        let view = unsafe { MapViewOfFile(handle.0, FILE_MAP_ALL_ACCESS, 0, 0, len) };
        (!view.Value.is_null()).then_some(Self { _handle: handle, view })
    }

    fn write(&self, at: usize, bytes: &[u8]) {
        // SAFETY: callers write inside the `len` bytes the view maps.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.view.Value.cast::<u8>().add(at), bytes.len()) };
    }
}

impl Drop for WritableMapping {
    fn drop(&mut self) {
        // SAFETY: the view this value mapped.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
    }
}

impl TestSender {
    /// `rgba`: the texture is RGBA instead of BGRA; `keyed`: it has a keyed mutex.
    pub fn new(name: &str, (w, h): (u32, u32), pixel: [u8; 4], rgba: bool, keyed: bool) -> Option<Self> {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::Graphics::Dxgi::IDXGIResource;
        let gpu = crate::d3d::shared()?;
        let format = if rgba { DXGI_FORMAT_R8G8B8A8_UNORM } else { DXGI_FORMAT_B8G8R8A8_UNORM };
        let misc = if keyed { D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX } else { D3D11_RESOURCE_MISC_SHARED };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: misc.0 as u32,
        };
        let pixels = pixel.repeat((w * h) as usize);
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
        let mut texture = None;
        // SAFETY: `data` holds `h` rows of `w * 4` bytes and outlives the call.
        unsafe { gpu.device().CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.ok()?;
        let texture = texture?;
        // What any sender does: send the drawing before announcing it.
        gpu.flush();
        // SAFETY: a texture made shared just above.
        let handle = unsafe { texture.cast::<IDXGIResource>().ok()?.GetSharedHandle() }.ok()?;
        let info = WritableMapping::new(name, INFO_LEN)?;
        let mut bytes = [0u8; INFO_LEN];
        for (i, v) in [handle.0 as usize as u32, w, h, format.0 as u32].into_iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        info.write(0, &bytes);
        Some(Self { _info: info, _texture: texture })
    }

    /// The 280 bytes of its info, to make another sender look like this one.
    pub fn info_bytes(&self) -> Vec<u8> {
        // SAFETY: the view maps `INFO_LEN` bytes while `self` lives.
        unsafe { std::slice::from_raw_parts(self._info.view.Value.cast::<u8>(), INFO_LEN) }.to_vec()
    }

    /// Makes this sender announce `info` (see [`TestSender::info_bytes`]).
    pub fn announce(&self, info: &[u8]) {
        self._info.write(0, &info[..INFO_LEN.min(info.len())]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::d3d::shared;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::System::Threading::{CreateMutexA, CreateSemaphoreA};

    fn sender(name: &str, format: DXGI_FORMAT, keyed: bool, size: (u32, u32), pixel: [u8; 4]) -> TestSender {
        TestSender::new(name, size, pixel, format == DXGI_FORMAT_R8G8B8A8_UNORM, keyed).expect("emisor de prueba")
    }

    fn unique(what: &str) -> String {
        format!("NexaraPrueba{what}{}", std::process::id())
    }

    fn first_pixel(frame: &PixelBuffer) -> [u8; 4] {
        let lock = frame.lock_read().unwrap();
        lock.plane(0).unwrap().data[..4].try_into().unwrap()
    }

    #[test]
    fn the_info_is_read_as_the_sdk_writes_it() {
        let mut bytes = vec![0u8; INFO_LEN];
        bytes[..16].copy_from_slice(&[0x34, 0x12, 0, 0, 0x80, 7, 0, 0, 0x38, 4, 0, 0, 87, 0, 0, 0]);
        let info = SenderInfo::parse(&bytes).unwrap();
        assert_eq!(info, SenderInfo { handle: 0x1234, width: 1920, height: 1080, format: 87 });
        assert!(SenderInfo::parse(&bytes[..279]).is_none(), "corta, no se lee");
    }

    #[test]
    fn senders_are_listed_until_the_first_empty_slot() {
        let list_name = unique("Lista");
        let list = WritableMapping::new(&list_name, NAME_LEN * 8).unwrap();
        for (i, name) in ["VTubeStudioSpout", "VSeeFace"].iter().enumerate() {
            list.write(i * NAME_LEN, name.as_bytes());
        }
        list.write(3 * NAME_LEN, b"Perdido");
        assert_eq!(senders_in(&list_name), ["VTubeStudioSpout", "VSeeFace"]);
        assert!(senders_in(&unique("NoExiste")).is_empty());
        assert!(c_name(&"x".repeat(256)).is_none() && c_name("a\0b").is_none() && c_name("").is_none());
    }

    #[test]
    fn a_bgra_sender_arrives_with_its_transparency() {
        let gpu = shared().expect("Direct3D 11 or WARP");
        let name = unique("Bgra");
        let _sender = sender(&name, DXGI_FORMAT_B8G8R8A8_UNORM, false, (64, 32), [10, 20, 30, 128]);
        let mut rx = Receiver::new(&name);
        let Received::Frame(frame) = rx.receive(&gpu) else { panic!("no llegó") };
        assert_eq!((frame.width(), frame.height()), (64, 32));
        assert!(frame.gpu_image().unwrap().has_alpha());
        assert_eq!(first_pixel(&frame), [10, 20, 30, 128]);
        assert_eq!(rx.sender(), Some(name.as_str()));
        assert_eq!(rx.size(), Some((64, 32)));
        // Sin contador de fotogramas, cada vistazo trae una copia.
        assert!(matches!(rx.receive(&gpu), Received::Frame(_)));
    }

    #[test]
    fn an_rgba_sender_with_a_keyed_mutex_comes_out_as_bgra() {
        let gpu = shared().expect("Direct3D 11 or WARP");
        let name = unique("Rgba");
        let _sender = sender(&name, DXGI_FORMAT_R8G8B8A8_UNORM, true, (16, 16), [200, 100, 50, 255]);
        let mut rx = Receiver::new(&name);
        let Received::Frame(frame) = rx.receive(&gpu) else { panic!("no llegó") };
        assert_eq!(first_pixel(&frame), [50, 100, 200, 255], "rojo en su sitio");
        let texture = gpu.upload_frame(&frame).unwrap();
        drop(texture);
    }

    #[test]
    fn a_missing_or_busy_sender_gives_nothing() {
        let gpu = shared().expect("Direct3D 11 or WARP");
        assert!(matches!(Receiver::new(&unique("Nadie")).receive(&gpu), Received::Missing));
        let name = unique("Ocupado");
        let _sender = sender(&name, DXGI_FORMAT_B8G8R8A8_UNORM, false, (8, 8), [0, 0, 0, 0]);
        // El emisor está dibujando: tiene el mutex.
        let mutex_name = c_name(&format!("{name}_SpoutAccessMutex")).unwrap();
        let held = Owned(unsafe { CreateMutexA(None, true, PCSTR(mutex_name.as_ptr())) }.unwrap());
        let started = std::time::Instant::now();
        let busy = std::thread::scope(|s| s.spawn(|| matches!(Receiver::new(&name).receive(&gpu), Received::Same)).join().unwrap());
        assert!(busy, "espera y no copia");
        assert!(started.elapsed() >= std::time::Duration::from_millis(60));
        unsafe { ReleaseMutex(held.0) }.unwrap();
        assert!(matches!(Receiver::new(&name).receive(&gpu), Received::Frame(_)), "suelto, copia");
    }

    #[test]
    fn the_frame_count_skips_frames_already_received() {
        let gpu = shared().expect("Direct3D 11 or WARP");
        let name = unique("Cuenta");
        let _sender = sender(&name, DXGI_FORMAT_B8G8R8A8_UNORM, false, (8, 8), [1, 2, 3, 255]);
        let sem_name = c_name(&format!("{name}_Count_Semaphore")).unwrap();
        let count = Owned(unsafe { CreateSemaphoreA(None, 1, i32::MAX, PCSTR(sem_name.as_ptr())) }.unwrap());
        let mut rx = Receiver::new(&name);
        assert!(matches!(rx.receive(&gpu), Received::Frame(_)));
        assert!(matches!(rx.receive(&gpu), Received::Same), "nada nuevo");
        // Un fotograma nuevo, como `SetNewFrame` del SDK.
        unsafe {
            let _ = WaitForSingleObject(count.0, 0);
            ReleaseSemaphore(count.0, 2, None).unwrap();
        }
        assert!(matches!(rx.receive(&gpu), Received::Frame(_)));
    }

    #[test]
    fn a_new_texture_of_the_sender_is_opened_again() {
        let gpu = shared().expect("Direct3D 11 or WARP");
        let name = unique("Cambia");
        let first = sender(&name, DXGI_FORMAT_B8G8R8A8_UNORM, false, (8, 8), [1, 1, 1, 255]);
        let mut rx = Receiver::new(&name);
        assert!(matches!(rx.receive(&gpu), Received::Frame(_)));
        // VTube Studio cambia de tamaño: otra textura, la misma memoria.
        let second = sender(&unique("Otra"), DXGI_FORMAT_B8G8R8A8_UNORM, false, (12, 6), [9, 9, 9, 255]);
        first.announce(&second.info_bytes());
        let Received::Frame(frame) = rx.receive(&gpu) else { panic!("no llegó") };
        assert_eq!((frame.width(), frame.height()), (12, 6));
        assert_eq!(first_pixel(&frame), [9, 9, 9, 255]);
        drop(first);
    }

    /// Blanco a medio transparentar sobre negro: sale gris, no blanco ni negro.
    #[test]
    fn its_transparency_is_drawn_over_what_is_behind() {
        use crate::cv::{ColorMatrix, PixelBufferMut, formats::kCVPixelFormatType_420YpCbCr8BiPlanarFullRange};
        use crate::d3d::{Fill, Quad};
        let gpu = shared().expect("Direct3D 11 or WARP");
        let name = unique("Mezcla");
        let _sender = sender(&name, DXGI_FORMAT_B8G8R8A8_UNORM, false, (8, 8), [255, 255, 255, 128]);
        let Received::Frame(frame) = Receiver::new(&name).receive(&gpu) else { panic!("no llegó") };
        let texture = gpu.upload_frame(&frame).unwrap();
        let quad = Quad {
            fill: Fill::Texture(&texture),
            bounds: [0, 0, 8, 8],
            rect: [0.0, 0.0, 8.0, 8.0],
            region: [0.0, 0.0, 1.0, 1.0],
            opacity: 1.0,
            shape: None,
            person: None,
            grade: None,
        };
        let mut out = PixelBufferMut::new(8, 8, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, ColorMatrix::Bt709).unwrap();
        gpu.render(&mut None, 0x000000, &[quad], &mut out, false, false).unwrap();
        let out = out.into_shared();
        let lock = out.lock_read().unwrap();
        let luma = lock.plane(0).unwrap().data[0];
        assert!((120..=136).contains(&luma), "gris: {luma}");
    }

}
