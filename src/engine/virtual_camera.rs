//! La cámara virtual: lo que sale, como una cámara más para Discord, el
//! navegador… Usa la que instala OBS Studio (ver `platform::virtual_camera`).

use super::capture::FrameSlot;
use crate::i18n::tr;
use anyhow::{Result, bail};
use platform::virtual_camera::{Error, VirtualCamera, is_installed};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Encendida mientras exista.
pub struct Output {
    /// El compositor deja aquí lo que sale. Leerlo de la GPU y copiarlo se hace
    /// en otro hilo, para no retrasar el directo.
    pub slot: Arc<FrameSlot>,
    stop: Arc<AtomicBool>,
}

impl Output {
    pub fn start(size: (u32, u32), fps: u32) -> Result<Self> {
        if !is_installed() {
            bail!(tr(
                "Hace falta la cámara virtual que instala OBS Studio. Instala OBS y vuelve a probar; no tiene que estar abierto.",
                "It needs the virtual camera that OBS Studio installs. Install OBS and try again; it doesn't have to be open.",
            ));
        }
        let camera = match VirtualCamera::open(size.0, size.1, fps) {
            Ok(camera) => camera,
            Err(Error::Busy) => bail!(tr(
                "OBS ya está usando la cámara virtual: apágala allí primero.",
                "OBS is already using the virtual camera: turn it off there first.",
            )),
            Err(Error::System) => bail!(tr("Windows no ha podido abrir la cámara virtual.", "Windows couldn't open the virtual camera.")),
        };
        let (slot, stop) = (Arc::new(FrameSlot::default()), Arc::new(AtomicBool::new(false)));
        let (frames, stopped) = (slot.clone(), stop.clone());
        std::thread::Builder::new().name("nexara-virtual-camera".into()).spawn(move || feed(Some(camera), &frames, &stopped, fps))?;
        Ok(Self { slot, stop })
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn feed(mut camera: Option<VirtualCamera>, frames: &FrameSlot, stop: &AtomicBool, fps: u32) {
    let (start, mut last) = (Instant::now(), 0);
    while !stop.load(Ordering::Relaxed) {
        let Some((frame, generation)) = frames.wait_newer(last, Duration::from_millis(100)) else { continue };
        last = generation;
        let size = (frame.width() as u32, frame.height() as u32);
        if camera.as_ref().is_none_or(|c| c.size() != size) {
            // Otro tamaño (al empezar un directo a 1440p): hay que abrirla de
            // nuevo, cuando quien la mira suelte la anterior.
            drop(camera.take());
            camera = VirtualCamera::open(size.0, size.1, fps).ok();
        }
        if let Some(camera) = &mut camera {
            camera.write(&frame, start.elapsed().as_nanos() as u64);
        }
    }
}
