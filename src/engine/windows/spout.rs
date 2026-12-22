//! Fuente «Spout2»: lo que manda otro programa (VTube Studio, VSeeFace,
//! Warudo, VNyan…) con su fondo transparente, sin pasar por la pantalla.
//!
//! Un hilo por emisor mira unas 60 veces por segundo si hay imagen nueva y la
//! copia en la tarjeta gráfica; no copia nada mientras nadie mira.

use super::capture::FrameSlot;
use platform::spout::{Received, Receiver};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Cada cuánto se mira si hay imagen nueva.
const TICK: Duration = Duration::from_micros(16_667);
/// Sin emisor, cada cuánto se vuelve a buscar.
const RETRY: Duration = Duration::from_millis(500);

/// Recibe de un emisor Spout. Al soltarla se para.
pub struct SpoutCapture {
    stop: Arc<AtomicBool>,
}

impl SpoutCapture {
    /// `sender` vacío: el que esté activo en Spout (o el primero que haya).
    pub fn start(sender: &str, slot: Arc<FrameSlot>, active: Arc<AtomicBool>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, thread_stop) = (sender.to_owned(), stop.clone());
        let spawned = std::thread::Builder::new()
            .name("midulive-spout".into())
            .spawn(move || run(&sender, &slot, &active, &thread_stop));
        if let Err(e) = spawned {
            log::warn!("No se pudo arrancar el hilo de Spout: {e}");
        }
        Self { stop }
    }
}

impl Drop for SpoutCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(sender: &str, slot: &FrameSlot, active: &AtomicBool, stop: &AtomicBool) {
    let mut receiver = Receiver::new(sender);
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if !active.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
            next = Instant::now();
            continue;
        }
        let wait = match platform::d3d::shared().map(|gpu| receiver.receive(&gpu)) {
            Some(Received::Frame(frame)) => {
                slot.publish(frame);
                TICK
            }
            Some(Received::Same) => TICK,
            Some(Received::Missing) | None => RETRY,
        };
        next += wait;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform::spout::TestSender;

    #[test]
    fn the_source_receives_the_avatar_only_while_someone_looks() {
        let name = format!("NexaraPruebaFuente{}", std::process::id());
        let _sender = TestSender::new(&name, (32, 64), [40, 50, 60, 100], true, false).expect("emisor");
        let slot = Arc::new(FrameSlot::default());
        let active = Arc::new(AtomicBool::new(false));
        let capture = SpoutCapture::start(&name, slot.clone(), active.clone());
        assert!(slot.wait_newer(0, Duration::from_millis(300)).is_none(), "nadie mira: no copia");
        active.store(true, Ordering::Relaxed);
        let (frame, generation) = slot.wait_newer(0, Duration::from_secs(3)).expect("llega el avatar");
        assert_eq!((frame.width(), frame.height()), (32, 64));
        assert!(frame.gpu_image().is_some_and(|image| image.has_alpha()), "con su transparencia");
        let pixel: [u8; 4] = frame.lock_read().unwrap().plane(0).unwrap().data[..4].try_into().unwrap();
        assert_eq!(pixel, [60, 50, 40, 100], "RGBA llega como BGRA");
        assert!(slot.wait_newer(generation, Duration::from_secs(1)).is_some(), "y sigue llegando");
        drop(capture);
    }
}

/// Los emisores que hay ahora, para elegir en la fuente. En las pruebas, ninguno:
/// no miran lo que tenga abierto el equipo.
#[cfg(test)]
pub fn senders() -> Vec<String> {
    Vec::new()
}

/// Los emisores que hay ahora, para elegir en la fuente.
#[cfg(not(test))]
pub fn senders() -> Vec<String> {
    platform::spout::senders()
}
