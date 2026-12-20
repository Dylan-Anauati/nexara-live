//! El bitrate de cada destino durante el directo: cuánto se envía, cuándo baja y
//! por qué. Que baje con una imagen tranquila es normal (no hacen falta más
//! datos); con la conexión o el PC al límite, no.

use serde::{Deserialize, Serialize};

/// Por debajo de esta parte del elegido se busca la causa.
const LOW: f32 = 0.7;
/// Compresión (QP, de 0 a 51) desde la que la imagen agradecería más datos.
const HARD_QP: f32 = 30.;
/// Segundos seguidos con un problema antes de avisar.
const WARN_AFTER: u64 = 8;
/// Segundos sin repetir un aviso por la misma causa.
const WARN_AGAIN: u64 = 600;
/// Los primeros segundos en vivo, mientras se llena, no cuentan.
const SETTLE: u64 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// La imagen no necesitaba más.
    Calm,
    Network,
    /// El PC no da los fotogramas a tiempo.
    Frames,
    /// Comprime mucho y aun así envía poco: en plena acción.
    Encoder,
}

/// Lo que se sabe de un destino en un segundo del directo.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub kbps: u32,
    /// El elegido, con el sonido.
    pub target: u32,
    pub live: bool,
    /// La conexión no da abasto.
    pub reduced: bool,
    /// Fotogramas perdidos desde el principio.
    pub dropped: u64,
    /// Fotogramas por segundo que salen, sobre los elegidos.
    pub frames: f32,
    pub qp: Option<f32>,
}

impl Reading {
    /// `None`: va bien.
    fn cause(&self) -> Option<Cause> {
        if !self.live {
            return Some(Cause::Network);
        }
        if self.kbps as f32 >= self.target as f32 * LOW {
            return None;
        }
        Some(if self.reduced || self.kbps == 0 {
            Cause::Network
        } else if self.frames < 0.8 {
            Cause::Frames
        } else if self.qp.is_some_and(|qp| qp >= HARD_QP) {
            Cause::Encoder
        } else {
            Cause::Calm
        })
    }
}

/// Lo que queda guardado de un directo, por destino.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Summary {
    pub target: u32,
    /// Suma y número de lecturas, para la media.
    pub sum: u64,
    pub secs: u64,
    pub low: u32,
    /// Segundo del directo del más bajo.
    pub low_at: u64,
    /// Segundos por debajo, según la causa. Los problemas sólo cuentan si duran
    /// `WARN_AFTER`: en horas de directo se juntan muchos baches de un segundo.
    pub calm: u64,
    pub network: u64,
    pub frames: u64,
    #[serde(rename = "action")]
    pub encoder: u64,
}

impl Summary {
    pub fn average(&self) -> u64 {
        self.sum / self.secs.max(1)
    }

    /// La causa que más pesó, sin contar las imágenes tranquilas.
    pub fn problem(&self) -> Option<(Cause, u64)> {
        [(Cause::Network, self.network), (Cause::Frames, self.frames), (Cause::Encoder, self.encoder)]
            .into_iter()
            .filter(|(_, secs)| *secs >= WARN_AFTER)
            .max_by_key(|(_, secs)| *secs)
    }
}

#[derive(Default)]
struct Minute {
    sum: u64,
    secs: u64,
    low: u32,
    high: u32,
    qp: f32,
    qps: u32,
}

/// Sigue un destino durante un directo.
#[derive(Default)]
pub struct Watch {
    pub summary: Summary,
    minute: Minute,
    /// Segundos en vivo desde la última conexión; 0 antes de la primera.
    settled: u64,
    was_live: bool,
    dropped: u64,
    run: Option<(Cause, u64)>,
    warned: Vec<(Cause, u64)>,
}

impl Watch {
    /// Una lectura por segundo. Devuelve la causa si toca avisar.
    pub fn read(&mut self, name: &str, at: u64, mut r: Reading) -> Option<Cause> {
        let before = std::mem::replace(&mut self.dropped, r.dropped);
        if r.dropped > before {
            r.reduced = true;
            // Con la hora del registro se sabe cuándo fue y qué pasaba.
            log::info!(
                "{name}: {} fotogramas perdidos a los {at} s ({} en total); {} de {} kbps, {:.0} % de los fps",
                r.dropped - before, r.dropped, r.kbps, r.target, r.frames * 100.,
            );
        }
        self.summary.target = r.target;
        if r.live {
            self.was_live = true;
            self.settled += 1;
            if self.settled <= SETTLE {
                return None;
            }
        } else {
            self.settled = 0;
            // Aún conectando por primera vez.
            if !self.was_live {
                return None;
            }
        }
        let kbps = if r.live { r.kbps } else { 0 };
        let s = &mut self.summary;
        if s.secs == 0 || kbps < s.low {
            (s.low, s.low_at) = (kbps, at);
        }
        s.sum += u64::from(kbps);
        s.secs += 1;
        let cause = r.cause();
        self.run = cause.map(|cause| match self.run {
            Some((before, secs)) if before == cause => (cause, secs + 1),
            _ => (cause, 1),
        });
        // Al llegar a `WARN_AFTER` entran también los segundos anteriores.
        let lasting = self.run.map_or(0, |(_, secs)| match secs {
            WARN_AFTER => WARN_AFTER,
            secs if secs > WARN_AFTER => 1,
            _ => 0,
        });
        match cause {
            Some(Cause::Calm) => s.calm += 1,
            Some(Cause::Network) => s.network += lasting,
            Some(Cause::Frames) => s.frames += lasting,
            Some(Cause::Encoder) => s.encoder += lasting,
            None => {}
        }
        self.note(name, kbps, r.qp);
        let (cause, _) = self.run.filter(|(cause, secs)| *cause != Cause::Calm && *secs == WARN_AFTER)?;
        log::warn!("Bitrate de {name}: {kbps} de {} kbps; causa: {cause:?}, compresión {:?}", r.target, r.qp);
        if self.warned.iter().any(|(before, when)| *before == cause && at.saturating_sub(*when) < WARN_AGAIN) {
            return None;
        }
        self.warned.retain(|(before, _)| *before != cause);
        self.warned.push((cause, at));
        Some(cause)
    }

    fn note(&mut self, name: &str, kbps: u32, qp: Option<f32>) {
        let m = &mut self.minute;
        m.low = if m.secs == 0 { kbps } else { m.low.min(kbps) };
        m.high = m.high.max(kbps);
        m.sum += u64::from(kbps);
        m.secs += 1;
        if let Some(qp) = qp {
            m.qp += qp;
            m.qps += 1;
        }
        if m.secs == 60 {
            self.write(name);
        }
    }

    /// Escribe en el registro lo que lleve del último minuto.
    pub fn write(&mut self, name: &str) {
        let m = std::mem::take(&mut self.minute);
        if m.secs == 0 {
            return;
        }
        let qp = if m.qps > 0 { format!("{:.0}", m.qp / m.qps as f32) } else { "?".into() };
        log::info!(
            "Bitrate de {name}, {} s: media {}, entre {} y {} de {} kbps; compresión {qp}",
            m.secs, m.sum / m.secs, m.low, m.high, self.summary.target,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: Reading = Reading { kbps: 8000, target: 8160, live: true, reduced: false, dropped: 0, frames: 1., qp: Some(24.) };

    fn run(watch: &mut Watch, from: u64, secs: u64, r: Reading) -> Vec<(u64, Cause)> {
        (from..from + secs).filter_map(|at| Some((at, watch.read("Twitch", at, r)?))).collect()
    }

    #[test]
    fn a_calm_picture_is_not_a_problem() {
        let mut w = Watch::default();
        assert!(run(&mut w, 0, 60, GOOD).is_empty());
        assert!(run(&mut w, 60, 300, Reading { kbps: 4900, qp: Some(12.), ..GOOD }).is_empty());
        // Sin saber la compresión tampoco se inventa un problema.
        assert!(run(&mut w, 360, 30, Reading { kbps: 4900, qp: None, ..GOOD }).is_empty());
        let s = &w.summary;
        assert_eq!((s.calm, s.low, s.low_at, s.problem()), (330, 4900, 60, None));
        assert_eq!(s.secs, 390 - SETTLE);
    }

    #[test]
    fn says_why_it_fell_and_only_once() {
        let cases = [
            (Reading { kbps: 5000, qp: Some(36.), ..GOOD }, Cause::Encoder),
            (Reading { kbps: 3000, reduced: true, qp: Some(36.), ..GOOD }, Cause::Network),
            (Reading { kbps: 5000, frames: 0.6, qp: Some(36.), ..GOOD }, Cause::Frames),
            (Reading { live: false, ..GOOD }, Cause::Network),
        ];
        for (bad, cause) in cases {
            let mut w = Watch::default();
            run(&mut w, 0, 30, GOOD);
            assert_eq!(run(&mut w, 30, 7, bad), [], "un bache corto no avisa");
            run(&mut w, 37, 10, GOOD);
            assert_eq!(run(&mut w, 50, 60, bad), [(57, cause)]);
            run(&mut w, 110, 10, GOOD);
            assert_eq!(run(&mut w, 120, 60, bad), [], "recién avisado");
            run(&mut w, 180, 10, GOOD);
            assert_eq!(run(&mut w, 700, 60, bad).len(), 1, "diez minutos después sí");
            assert_eq!(w.summary.problem().map(|p| p.0), Some(cause));
        }
    }

    #[test]
    fn many_short_dips_are_not_a_problem() {
        let mut w = Watch::default();
        for n in 0..100 {
            assert!(run(&mut w, n * 60, 57, GOOD).is_empty());
            assert!(run(&mut w, n * 60 + 57, 3, Reading { kbps: 4000, qp: Some(36.), ..GOOD }).is_empty());
        }
        assert_eq!(w.summary.problem(), None);
        run(&mut w, 6000, 20, Reading { kbps: 4000, qp: Some(36.), ..GOOD });
        assert_eq!(w.summary.problem(), Some((Cause::Encoder, 23)));
    }

    #[test]
    fn lost_frames_blame_the_connection() {
        let mut w = Watch::default();
        run(&mut w, 0, 30, GOOD);
        let lost = |at: u64| Reading { kbps: 3000, dropped: at, qp: Some(12.), ..GOOD };
        let warned: Vec<_> = (30..50).filter_map(|at| w.read("Kick", at, lost(at))).collect();
        assert_eq!(warned, [Cause::Network]);
        assert_eq!((w.summary.network, w.summary.calm), (20, 0));
    }

    #[test]
    fn connecting_does_not_count() {
        let mut w = Watch::default();
        assert!(run(&mut w, 0, 60, Reading { live: false, kbps: 0, ..GOOD }).is_empty());
        assert!(run(&mut w, 60, SETTLE, Reading { kbps: 10, ..GOOD }).is_empty());
        assert_eq!(w.summary.secs, 0);
    }
}
