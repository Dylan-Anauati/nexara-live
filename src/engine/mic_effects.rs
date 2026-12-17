//! Efectos del micrófono hechos en casa: puerta de ruido, ecualizador, control
//! de las eses, cambio de tono, radio y sala. Sin complementos de terceros: uno
//! que falle se llevaría por delante el directo.
//!
//! Van en dos tramos, antes y después del compresor de `voice`: la puerta tiene
//! que decidir con el nivel de verdad, y la sala no debe comprimirse.

use super::audio::SAMPLE_RATE;
use crate::config::MicEffects;

const CHANNELS: usize = 2;
type Frame = [f32; CHANNELS];

fn gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Coeficiente de un filtro de un polo con la constante de tiempo dada.
fn smoothing(ms: f32) -> f32 {
    (-1.0 / (ms * 0.001 * SAMPLE_RATE as f32)).exp()
}

/// Filtro de segundo orden (recetas de Robert Bristow-Johnson).
#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    state: [[f64; 2]; CHANNELS],
}

enum Curve {
    LowPass,
    HighPass,
    LowShelf(f32),
    Peak(f32),
    HighShelf(f32),
}

impl Biquad {
    fn new(curve: Curve, hz: f64, q: f64) -> Self {
        let w = std::f64::consts::TAU * hz / f64::from(SAMPLE_RATE);
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let amp = |db: f32| 10f64.powf(f64::from(db) / 40.0);
        let (b, a) = match curve {
            Curve::LowPass => ([(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0], [1.0 + alpha, -2.0 * cos, 1.0 - alpha]),
            Curve::HighPass => ([(1.0 + cos) / 2.0, -1.0 - cos, (1.0 + cos) / 2.0], [1.0 + alpha, -2.0 * cos, 1.0 - alpha]),
            Curve::Peak(db) => {
                let g = amp(db);
                ([1.0 + alpha * g, -2.0 * cos, 1.0 - alpha * g], [1.0 + alpha / g, -2.0 * cos, 1.0 - alpha / g])
            }
            Curve::LowShelf(db) | Curve::HighShelf(db) => {
                let g = amp(db);
                // La de agudos es la de graves con el coseno cambiado de signo.
                let side = if matches!(curve, Curve::LowShelf(_)) { 1.0 } else { -1.0 };
                let (c, r) = (cos * side, 2.0 * g.sqrt() * alpha);
                (
                    [
                        g * ((g + 1.0) - (g - 1.0) * c + r),
                        side * 2.0 * g * ((g - 1.0) - (g + 1.0) * c),
                        g * ((g + 1.0) - (g - 1.0) * c - r),
                    ],
                    [(g + 1.0) + (g - 1.0) * c + r, side * -2.0 * ((g - 1.0) + (g + 1.0) * c), (g + 1.0) + (g - 1.0) * c - r],
                )
            }
        };
        Self { b: b.map(|v| v / a[0]), a: [a[1] / a[0], a[2] / a[0]], state: Default::default() }
    }

    #[inline(always)]
    fn run(&mut self, frame: Frame) -> Frame {
        let Self { b, a, state } = self;
        let mut out = frame;
        for (x, z) in out.iter_mut().zip(state) {
            let input = f64::from(*x);
            let y = b[0] * input + z[0];
            z[0] = b[1] * input - a[0] * y + z[1];
            z[1] = b[2] * input - a[1] * y;
            *x = y as f32;
        }
        out
    }
}

fn peak(frame: Frame) -> f32 {
    frame[0].abs().max(frame[1].abs())
}

/// Puerta de ruido: calla el micrófono mientras nadie habla.
struct Gate {
    open_at: f32,
    /// Más abajo que el de abrir: no tartamudea con una voz al límite.
    close_at: f32,
    hold: u32,
    gain: f32,
    attack: f32,
    release: f32,
}

impl Gate {
    const HOLD: u32 = SAMPLE_RATE / 4;

    fn new(db: f32) -> Self {
        Self { open_at: gain(db), close_at: gain(db - 6.0), hold: 0, gain: 0.0, attack: smoothing(1.5), release: smoothing(60.0) }
    }

    #[inline(always)]
    fn run(&mut self, frame: Frame) -> Frame {
        let level = peak(frame);
        if level >= self.open_at || (self.hold > 0 && level >= self.close_at) {
            self.hold = Self::HOLD;
        }
        let (target, speed) = if self.hold > 0 { (1.0, self.attack) } else { (0.0, self.release) };
        self.hold = self.hold.saturating_sub(1);
        self.gain = target + (self.gain - target) * speed;
        if self.gain < 1e-5 {
            self.gain = 0.0;
        }
        frame.map(|x| x * self.gain)
    }
}

/// Baja las eses sólo cuando dominan el sonido, sin apagar la voz.
struct DeEsser {
    /// Sólo las eses, para medirlas.
    band: Biquad,
    /// La voz con los agudos bajados, hacia la que se va.
    soft: Biquad,
    amount: f32,
    /// Nivel de las eses y del total.
    levels: [f32; 2],
    level_speed: f32,
    cut: f32,
    cut_speed: f32,
}

impl DeEsser {
    fn new(amount: f32) -> Self {
        Self {
            band: Biquad::new(Curve::HighPass, 5500.0, 0.707),
            soft: Biquad::new(Curve::HighShelf(-16.0), 5000.0, 0.707),
            amount: amount.clamp(0.0, 1.0),
            levels: [0.0; 2],
            level_speed: smoothing(8.0),
            cut: 0.0,
            cut_speed: smoothing(3.0),
        }
    }

    #[inline(always)]
    fn run(&mut self, frame: Frame) -> Frame {
        let (high, soft) = (self.band.run(frame), self.soft.run(frame));
        for (level, now) in self.levels.iter_mut().zip([peak(high), peak(frame)]) {
            *level = now + (*level - now) * self.level_speed;
        }
        let share = self.levels[0] / (self.levels[1] + 1e-4);
        let wanted = ((share - 0.35) / 0.35).clamp(0.0, 1.0) * self.amount;
        self.cut = wanted + (self.cut - wanted) * self.cut_speed;
        [0, 1].map(|ch| frame[ch] + (soft[ch] - frame[ch]) * self.cut)
    }
}

/// Cambia el tono sin cambiar la velocidad: lee un retraso variable desde dos
/// puntos que se funden, uno a medio tramo del otro. Retrasa la voz unos 20 ms.
struct Pitch {
    buffer: Vec<Frame>,
    at: usize,
    phase: f32,
    step: f32,
}

impl Pitch {
    const SPAN: usize = SAMPLE_RATE as usize / 25;

    fn new(semitones: f32) -> Self {
        let ratio = 2f32.powf(semitones / 12.0);
        Self { buffer: vec![[0.0; CHANNELS]; Self::SPAN + 2], at: 0, phase: 0.0, step: (1.0 - ratio) / Self::SPAN as f32 }
    }

    #[inline(always)]
    fn run(&mut self, frame: Frame) -> Frame {
        let len = self.buffer.len();
        self.buffer[self.at] = frame;
        let mut out = [0.0; CHANNELS];
        for phase in [self.phase, (self.phase + 0.5).fract()] {
            let delay = phase * Self::SPAN as f32;
            let (whole, part) = (delay as usize, delay.fract());
            let (near, far) = (self.buffer[(self.at + len - whole) % len], self.buffer[(self.at + len - whole - 1) % len]);
            // Cero justo cuando el punto de lectura salta.
            let weight = (std::f32::consts::PI * phase).sin().powi(2);
            for ch in 0..CHANNELS {
                out[ch] += weight * (near[ch] + (far[ch] - near[ch]) * part);
            }
        }
        self.phase = (self.phase + self.step).rem_euclid(1.0);
        self.at = (self.at + 1) % len;
        out
    }
}

/// Voz de radio: sólo los medios, y algo saturada.
struct Radio([Biquad; 4]);

impl Radio {
    fn new() -> Self {
        let (low, high) = (Biquad::new(Curve::HighPass, 450.0, 0.707), Biquad::new(Curve::LowPass, 2800.0, 0.707));
        Self([low, low, high, high])
    }

    #[inline(always)]
    fn run(&mut self, frame: Frame) -> Frame {
        let [a, b, c, d] = &mut self.0;
        let driven = b.run(a.run(frame)).map(|x| (x * 5.0).tanh() * 0.45);
        d.run(c.run(driven))
    }
}

/// Un eco corto que se realimenta, perdiendo agudos en cada vuelta.
struct Comb {
    buffer: Vec<f32>,
    at: usize,
    dull: f32,
}

/// Sala: el esquema de Schroeder, con un par de longitudes por canal.
struct Room {
    wet: f32,
    combs: [[Comb; 4]; CHANNELS],
    /// Difunden los ecos para que no se distingan sueltos.
    spread: [[(Vec<f32>, usize); 2]; CHANNELS],
}

impl Room {
    fn new(amount: f32) -> Self {
        let line = |samples: usize| vec![0.0; samples * SAMPLE_RATE as usize / 44_100];
        Self {
            wet: amount.clamp(0.0, 1.0) * 0.35,
            combs: [0, 23].map(|side| {
                [1116, 1277, 1422, 1617].map(|n| Comb { buffer: line(n + side), at: 0, dull: 0.0 })
            }),
            spread: [0, 23].map(|side| [556, 225].map(|n| (line(n + side), 0))),
        }
    }

    #[inline(always)]
    fn run(&mut self, frame: Frame) -> Frame {
        let input = (frame[0] + frame[1]) * 0.5;
        let mut out = frame;
        for (ch, out) in out.iter_mut().enumerate() {
            let mut sum = 0.0;
            for comb in &mut self.combs[ch] {
                let echo = comb.buffer[comb.at];
                comb.dull = echo + (comb.dull - echo) * 0.35;
                // Sin esto, el silencio acabaría en números diminutos y lentos.
                comb.buffer[comb.at] = flush(input + comb.dull * 0.8);
                comb.at = (comb.at + 1) % comb.buffer.len();
                sum += echo;
            }
            let mut wet = sum * 0.25;
            for (buffer, at) in &mut self.spread[ch] {
                let old = buffer[*at];
                buffer[*at] = flush(wet + old * 0.5);
                wet = old - wet * 0.5;
                *at = (*at + 1) % buffer.len();
            }
            *out += wet * self.wet;
        }
        out
    }
}

fn flush(x: f32) -> f32 {
    if x.abs() < 1e-15 { 0.0 } else { x }
}

/// La cadena, con sólo lo que está activado.
pub struct MicChain {
    gate: Option<Gate>,
    equalizer: Vec<Biquad>,
    de_esser: Option<DeEsser>,
    pitch: Option<Pitch>,
    radio: Option<Radio>,
    room: Option<Room>,
}

impl MicChain {
    /// `None` si no hay nada que hacer.
    pub fn new(s: MicEffects) -> Option<Self> {
        let bands = [
            (s.bass, Biquad::new(Curve::LowShelf(s.bass), 160.0, 0.707)),
            (s.mid, Biquad::new(Curve::Peak(s.mid), 1000.0, 0.8)),
            (s.treble, Biquad::new(Curve::HighShelf(s.treble), 5000.0, 0.707)),
        ];
        let chain = Self {
            gate: s.gate.then(|| Gate::new(s.gate_db)),
            equalizer: bands.into_iter().filter(|(db, _)| db.abs() >= 0.1).map(|(_, filter)| filter).collect(),
            de_esser: (s.de_esser > 0.01).then(|| DeEsser::new(s.de_esser)),
            pitch: (s.pitch.abs() >= 0.1).then(|| Pitch::new(s.pitch)),
            radio: s.radio.then(Radio::new),
            room: (s.room > 0.01).then(|| Room::new(s.room)),
        };
        let idle = chain.gate.is_none()
            && chain.equalizer.is_empty()
            && chain.de_esser.is_none()
            && chain.pitch.is_none()
            && chain.radio.is_none()
            && chain.room.is_none();
        (!idle).then_some(chain)
    }

    /// Antes del compresor.
    pub fn before(&mut self, frames: &mut [Frame]) {
        for frame in frames {
            if let Some(gate) = &mut self.gate {
                *frame = gate.run(*frame);
            }
            for band in &mut self.equalizer {
                *frame = band.run(*frame);
            }
            if let Some(de_esser) = &mut self.de_esser {
                *frame = de_esser.run(*frame);
            }
        }
    }

    /// Después del compresor.
    pub fn after(&mut self, frames: &mut [Frame]) {
        for frame in frames {
            if let Some(pitch) = &mut self.pitch {
                *frame = pitch.run(*frame);
            }
            if let Some(radio) = &mut self.radio {
                *frame = radio.run(*frame);
            }
            if let Some(room) = &mut self.room {
                *frame = room.run(*frame);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, level: f32, secs: f32) -> Vec<Frame> {
        (0..(secs * SAMPLE_RATE as f32) as usize)
            .map(|i| [level * (std::f32::consts::TAU * hz * i as f32 / SAMPLE_RATE as f32).sin(); 2])
            .collect()
    }

    fn rms(frames: &[Frame]) -> f32 {
        (frames.iter().map(|f| f[0] * f[0]).sum::<f32>() / frames.len() as f32).sqrt()
    }

    /// Ganancia (dB) de un tono una vez asentado.
    fn response(settings: MicEffects, hz: f32) -> f32 {
        let mut chain = MicChain::new(settings).unwrap();
        let mut frames = tone(hz, 0.1, 1.0);
        let before = rms(&frames[24_000..]);
        chain.before(&mut frames);
        chain.after(&mut frames);
        20.0 * (rms(&frames[24_000..]) / before).log10()
    }

    fn near(value: f32, expected: f32, margin: f32) {
        assert!((value - expected).abs() <= margin, "{value} no es {expected}");
    }

    #[test]
    fn nothing_on_means_no_chain() {
        assert!(MicChain::new(MicEffects::default()).is_none());
    }

    #[test]
    fn each_band_moves_its_part_of_the_voice() {
        let bass = MicEffects { bass: 6.0, ..Default::default() };
        near(response(bass, 50.0), 6.0, 0.6);
        near(response(bass, 4000.0), 0.0, 0.2);
        let mid = MicEffects { mid: -8.0, ..Default::default() };
        near(response(mid, 1000.0), -8.0, 0.2);
        near(response(mid, 60.0), 0.0, 0.3);
        let treble = MicEffects { treble: 6.0, ..Default::default() };
        near(response(treble, 14_000.0), 6.0, 0.6);
        near(response(treble, 300.0), 0.0, 0.2);
    }

    #[test]
    fn the_gate_silences_noise_and_lets_the_voice_through() {
        let mut chain = MicChain::new(MicEffects { gate: true, gate_db: -40.0, ..Default::default() }).unwrap();
        let mut noise = tone(200.0, gain(-50.0), 1.0);
        chain.before(&mut noise);
        assert_eq!(rms(&noise[24_000..]), 0.0);
        let mut voice = tone(200.0, gain(-20.0), 0.5);
        let clean = rms(&voice[2400..]);
        chain.before(&mut voice);
        near(rms(&voice[2400..]) / clean, 1.0, 0.02);
        // Al callarse tarda un momento en cerrar: no corta los finales.
        let mut tail = tone(200.0, gain(-50.0), 1.0);
        chain.before(&mut tail);
        assert!(rms(&tail[..4800]) > 0.0 && rms(&tail[46_000..]) == 0.0);
    }

    #[test]
    fn esses_go_down_and_vowels_stay() {
        let on = MicEffects { de_esser: 1.0, ..Default::default() };
        assert!(response(on, 8000.0) < -8.0, "{}", response(on, 8000.0));
        near(response(on, 300.0), 0.0, 0.2);
    }

    #[test]
    fn the_pitch_moves_by_semitones() {
        for (semitones, expected) in [(12.0, 880.0), (-12.0, 220.0)] {
            let mut chain = MicChain::new(MicEffects { pitch: semitones, ..Default::default() }).unwrap();
            let mut frames = tone(440.0, 0.3, 2.0);
            chain.after(&mut frames);
            // Cuánto hay de cada nota en el resultado.
            let part = |hz: f32| {
                let (mut re, mut im) = (0.0f64, 0.0f64);
                for (i, f) in frames[4800..].iter().enumerate() {
                    let w = std::f64::consts::TAU * f64::from(hz) * i as f64 / f64::from(SAMPLE_RATE);
                    re += f64::from(f[0]) * w.cos();
                    im += f64::from(f[0]) * w.sin();
                }
                re.hypot(im)
            };
            let around = (-50..=50).map(|d| part(expected + d as f32)).fold(0.0, f64::max);
            assert!(around > part(440.0) * 4.0, "{semitones}: {around} frente a {}", part(440.0));
        }
    }

    #[test]
    fn everything_at_once_stays_bounded_and_dies_out() {
        let all = MicEffects {
            gate: true, gate_db: -45.0, bass: 12.0, mid: 12.0, treble: 12.0, de_esser: 1.0, pitch: 5.0, radio: true, room: 1.0,
        };
        let mut chain = MicChain::new(all).unwrap();
        let mut frames = tone(150.0, 1.0, 3.0);
        chain.before(&mut frames);
        chain.after(&mut frames);
        assert!(frames.iter().all(|f| f.iter().all(|x| x.is_finite() && x.abs() < 1.5)));
        let mut silence = vec![[0.0; 2]; SAMPLE_RATE as usize * 4];
        chain.before(&mut silence);
        chain.after(&mut silence);
        assert!(rms(&silence[SAMPLE_RATE as usize * 3..]) < 1e-4);
    }
}
