//! Sonido de las alertas: sintetizado o de un archivo. Al directo llega por la
//! mezcla (la captura del sistema excluye a la propia app) y quien emite lo oye
//! por su salida de audio habitual.

use super::audio::{AudioInput, CHANNELS, Mixer, SAMPLE_RATE};
use crate::config::AlertSound;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// De un archivo suena como mucho este tiempo.
const MAX_SECONDS: usize = 15;
/// De una vez se entregan tramos así de largos…
const CHUNK: Duration = Duration::from_millis(20);
/// …y con este adelanto, para que un retraso del hilo no corte el sonido.
const AHEAD: Duration = Duration::from_millis(60);

/// Notas (frecuencia, cuándo entra), rapidez con que se apagan y duración.
fn score(sound: AlertSound) -> Option<(&'static [(f32, f32)], f32, f32)> {
    Some(match sound {
        AlertSound::Chime => (&[(659.25, 0.0), (830.61, 0.11), (987.77, 0.22)], 5.5, 1.1),
        AlertSound::Coin => (&[(987.77, 0.0), (1318.51, 0.08)], 7.0, 0.8),
        AlertSound::Fanfare => (&[(523.25, 0.0), (659.25, 0.13), (783.99, 0.26), (1046.5, 0.39)], 3.2, 1.8),
        AlertSound::Pop => (&[(440.0, 0.0), (880.0, 0.05)], 22.0, 0.35),
        _ => return None,
    })
}

/// Los tácticos: cada uno, su duración y el valor en cada instante. Todo está
/// sintetizado aquí; no hay grabaciones de ningún juego.
fn effect(sound: AlertSound) -> Option<Vec<f32>> {
    use std::f32::consts::TAU;
    let rate = SAMPLE_RATE as f32;
    // Golpe que entra en `start` y se apaga con `decay`.
    let hit = |now: f32, start: f32, decay: f32| {
        let t = now - start;
        if t > 0.0 { (t / 0.002).min(1.0) * (-t * decay).exp() } else { 0.0 }
    };
    // Tono sostenido entre `start` y `start + long`.
    let gate = |now: f32, start: f32, long: f32| {
        let t = now - start;
        (t / 0.004).min((long - t) / 0.004).clamp(0.0, 1.0)
    };
    let tone = |now: f32, freq: f32| (TAU * freq * now).sin();
    // Ruido siempre igual (xorshift), y su versión grave.
    let mut seed = 0x9E37_79B9u32;
    let mut low = 0.0f32;
    let mut noise = move |cutoff: f32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let white = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
        low += (white - low) * (1.0 - (-TAU * cutoff / rate).exp());
        (white, low)
    };
    type Voice = Box<dyn FnMut(f32) -> f32>;
    let (seconds, mut voice): (f32, Voice) = match sound {
        // Dos barridos que suben, sobre el zumbido de los motores.
        AlertSound::Drone => (
            0.9,
            Box::new(move |now| {
                let sweep = |start: f32| {
                    let t = (now - start).max(0.0);
                    gate(now, start, 0.16) * (TAU * (900.0 * t + 2200.0 * t * t)).sin()
                };
                let motor = (tone(now, 140.0) + 0.5 * tone(now, 283.0)) * gate(now, 0.0, 0.85);
                sweep(0.05) + sweep(0.3) + 0.25 * motor
            }),
        ),
        // Apertura del canal, dos pitidos y cierre.
        AlertSound::Radio => (
            0.75,
            Box::new(move |now| {
                let (white, low) = noise(1800.0);
                let squelch = gate(now, 0.0, 0.12) + gate(now, 0.52, 0.16);
                let beeps = gate(now, 0.16, 0.1) * tone(now, 1150.0) + gate(now, 0.3, 0.16) * tone(now, 1500.0);
                squelch * (0.5 * low + 0.2 * white) + 0.7 * beeps
            }),
        ),
        // Sale el cargador, entra otro y se acerroja.
        AlertSound::Reload => (
            0.8,
            Box::new(move |now| {
                let (white, low) = noise(3500.0);
                let mut value = 0.0;
                for (start, freq, level) in [(0.0, 2100.0, 0.5), (0.22, 1300.0, 0.8), (0.42, 1700.0, 0.7), (0.52, 900.0, 1.0)] {
                    value += level * hit(now, start, 70.0) * (low + 0.3 * white);
                    value += level * hit(now, start, 45.0) * 0.5 * tone(now - start, freq);
                }
                value
            }),
        ),
        // Dos golpes de chapa, con sus armónicos desafinados.
        AlertSound::Metal => (
            1.4,
            Box::new(move |now| {
                let (_, low) = noise(900.0);
                let mut value = 0.0;
                for start in [0.0, 0.32] {
                    let t = now - start;
                    for (freq, decay) in [(212.0, 5.0), (538.0, 6.0), (893.0, 8.0), (1371.0, 11.0), (2113.0, 15.0)] {
                        value += 0.3 * hit(now, start, decay) * tone(t, freq);
                    }
                    value += hit(now, start, 18.0) * (tone(t, 72.0) + low);
                }
                value
            }),
        ),
        // Pitidos cada vez más seguidos y la confirmación.
        AlertSound::Defuser => (
            1.5,
            Box::new(move |now| {
                let beeps: f32 = [0.0, 0.3, 0.54, 0.72, 0.85, 0.95].into_iter().map(|start| gate(now, start, 0.05)).sum();
                beeps * tone(now, 1900.0) + gate(now, 1.08, 0.36) * 0.6 * (tone(now, 660.0) + tone(now, 990.0))
            }),
        ),
        // Tres avisos y la explosión, que termina en escombros.
        AlertSound::Breach => (
            2.0,
            Box::new(move |now| {
                let (white, low) = noise(420.0);
                let beeps: f32 = [0.0, 0.14, 0.28].into_iter().map(|start| gate(now, start, 0.05)).sum();
                let t = (now - 0.45).max(0.0);
                let boom = hit(now, 0.45, 4.0) * (TAU * (45.0 * t + 4.0 * (1.0 - (-t * 12.0).exp()))).sin();
                let debris = hit(now, 0.45, 3.5) * low * 3.0 + hit(now, 0.45, 30.0) * white * 0.5;
                0.4 * beeps * tone(now, 1600.0) + ((boom + debris) * 1.4).tanh()
            }),
        ),
        _ => return None,
    };
    let frames = (seconds * rate) as usize;
    let mono: Vec<f32> = (0..frames)
        .map(|i| {
            let now = i as f32 / rate;
            voice(now) * (now / 0.002).min(1.0) * ((seconds - now) / 0.05).clamp(0.0, 1.0)
        })
        .collect();
    // Todos con el mismo pico, parecido al de las melodías.
    let peak = mono.iter().fold(0f32, |peak, s| peak.max(s.abs())).max(0.001);
    Some(mono.into_iter().flat_map(|s| [s * 0.45 / peak; CHANNELS]).collect())
}

/// Muestras estéreo intercaladas a `SAMPLE_RATE`.
fn synth(sound: AlertSound) -> Vec<f32> {
    if let Some(samples) = effect(sound) {
        return samples;
    }
    let Some((notes, decay, seconds)) = score(sound) else { return Vec::new() };
    let rate = SAMPLE_RATE as f32;
    let frames = (seconds * rate) as usize;
    let mut out = Vec::with_capacity(frames * CHANNELS);
    for i in 0..frames {
        let now = i as f32 / rate;
        let mut value = 0.0;
        for &(freq, start) in notes {
            let t = now - start;
            if t > 0.0 {
                // Ataque de 5 ms (sin chasquido) y caída de campana.
                let envelope = (t / 0.005).min(1.0) * (-t * decay).exp();
                let phase = std::f32::consts::TAU * freq * t;
                value += envelope * (phase.sin() + 0.25 * (phase * 2.0).sin());
            }
        }
        let fade = ((seconds - now) / 0.05).clamp(0.0, 1.0);
        out.extend([value * 0.25 * fade; CHANNELS]);
    }
    out
}

#[cfg(windows)]
fn from_file(path: &str) -> Option<Vec<f32>> {
    let asset = platform::media::Asset::open(path).ok()?;
    let reader = asset.reader(Duration::ZERO, false, SAMPLE_RATE, CHANNELS as u32).ok()?;
    let max = SAMPLE_RATE as usize * CHANNELS * MAX_SECONDS;
    let mut out = Vec::new();
    while out.len() < max {
        let Some(sample) = reader.next_audio() else { break };
        out.extend(sample.data);
    }
    out.truncate(max);
    (!out.is_empty()).then_some(out)
}

#[cfg(not(windows))]
fn from_file(_: &str) -> Option<Vec<f32>> {
    None
}

fn samples(sound: AlertSound, file: &str, volume: f32) -> Vec<f32> {
    let mut out = match sound {
        // Si el archivo ya no está o no se puede leer, la alerta suena igual.
        AlertSound::File => from_file(file).unwrap_or_else(|| {
            log::warn!("No se pudo leer el sonido de la alerta; suena el de serie");
            synth(AlertSound::Chime)
        }),
        sound => synth(sound),
    };
    out.iter_mut().for_each(|s| *s *= volume);
    out
}

/// Un archivo, listo para `start`.
#[cfg(windows)]
pub fn load(path: &str, volume: f32) -> Option<Vec<f32>> {
    let mut out = from_file(path)?;
    out.iter_mut().for_each(|s| *s *= volume);
    Some(out)
}

/// Lo que se oye con una alerta: su sonido y, después, lo que se lee.
pub struct Cue {
    pub sound: AlertSound,
    pub file: String,
    pub volume: f32,
    /// Vacío, no se lee nada.
    pub speech: String,
    pub voice: String,
    pub voice_rate: f32,
}

impl Cue {
    fn samples(&self) -> Vec<f32> {
        let mut out = if self.sound == AlertSound::None { Vec::new() } else { samples(self.sound, &self.file, self.volume) };
        if !self.speech.is_empty()
            && let Some(voice) = speak(&self.speech, &self.voice, self.voice_rate)
        {
            if !out.is_empty() {
                out.resize(out.len() + SAMPLE_RATE as usize / 5 * CHANNELS, 0.0);
            }
            out.extend(voice.into_iter().map(|s| s * self.volume));
        }
        out
    }

    /// Suena en el equipo y, con `mixer`, también en lo que se emite y se graba.
    /// Vuelve en cuanto empieza, con lo que va a durar; prepararlo lleva un rato.
    pub fn play(self, mixer: Option<Arc<Mixer>>) -> Duration {
        // Los tests no abren la salida de audio.
        if cfg!(test) || self.volume <= 0.0 {
            return Duration::ZERO;
        }
        start(Arc::new(self.samples()), mixer)
    }
}

/// Como `Cue::play`, con el sonido ya preparado.
pub fn start(samples: Arc<Vec<f32>>, mixer: Option<Arc<Mixer>>) -> Duration {
    if cfg!(test) || samples.is_empty() {
        return Duration::ZERO;
    }
    {
        let run = |name: &str, work: Box<dyn FnOnce() + Send>| {
            if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(work) {
                log::warn!("No se pudo reproducir el sonido de la alerta: {e}");
            }
        };
        #[cfg(windows)]
        {
            let samples = samples.clone();
            run("alert-sound", Box::new(move || platform::sound::play_wav(&wav(&samples))));
        }
        let length = Duration::from_secs_f32((samples.len() / CHANNELS) as f32 / SAMPLE_RATE as f32);
        if let Some(mixer) = mixer {
            run("alert-mix", Box::new(move || feed(&mixer, &samples)));
        }
        length
    }
}

/// `text` leído en voz alta, con el mismo formato y un volumen parejo.
#[cfg(windows)]
fn speak(text: &str, voice: &str, rate: f32) -> Option<Vec<f32>> {
    let wav = platform::speech::synthesize(text, voice, rate.into())
        .map_err(|e| log::warn!("No se pudo leer la alerta en voz alta: {e}"))
        .ok()?;
    let mono = read_wav(&wav)?;
    let peak = mono.iter().fold(0f32, |peak, s| peak.max(s.abs()));
    (peak > 0.001).then(|| mono.into_iter().flat_map(|s| [s * 0.8 / peak; CHANNELS]).collect())
}

#[cfg(not(windows))]
fn speak(_: &str, _: &str, _: f32) -> Option<Vec<f32>> {
    None
}

/// Un WAV PCM de 16 bits, en mono y a `SAMPLE_RATE`.
#[cfg(windows)]
fn read_wav(wav: &[u8]) -> Option<Vec<f32>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(wav.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(wav.get(at..at + 4)?.try_into().ok()?));
    if wav.get(..4)? != b"RIFF" || wav.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut format) = (12, None);
    let (channels, rate, data) = loop {
        let (id, size) = (wav.get(at..at + 4)?, u32_at(at + 4)? as usize);
        let body = at + 8;
        match id {
            b"fmt " => format = Some((u16_at(body)?, u16_at(body + 2)?, u32_at(body + 4)?, u16_at(body + 14)?)),
            b"data" => {
                let (kind, channels, rate, bits) = format?;
                if kind != 1 || bits != 16 || channels == 0 || rate == 0 {
                    return None;
                }
                break (channels as usize, rate, wav.get(body..body.saturating_add(size).min(wav.len()))?);
            }
            _ => {}
        }
        at = body.checked_add(size)?.checked_add(size % 2)?;
    };
    let mono: Vec<f32> = data
        .chunks_exact(channels * 2)
        .map(|frame| {
            let sum: f32 = frame.chunks_exact(2).map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0).sum();
            sum / channels as f32
        })
        .collect();
    let step = f64::from(rate) / f64::from(SAMPLE_RATE);
    let frames = (mono.len() as f64 / step) as usize;
    Some(
        (0..frames)
            .map(|i| {
                let position = i as f64 * step;
                let (index, between) = (position as usize, position.fract() as f32);
                let here = mono[index.min(mono.len() - 1)];
                let next = mono.get(index + 1).copied().unwrap_or(here);
                here + (next - here) * between
            })
            .collect(),
    )
}

/// Entrega el sonido a la mezcla al ritmo al que se consume.
fn feed(mixer: &Mixer, samples: &[f32]) {
    let input = Arc::new(AudioInput::default());
    mixer.add_input(&input);
    let start = Instant::now();
    let chunk_len = (u128::from(SAMPLE_RATE) * CHUNK.as_millis() / 1000) as usize * CHANNELS;
    for (i, chunk) in samples.chunks(chunk_len).enumerate() {
        let due = start + (CHUNK * i as u32).saturating_sub(AHEAD);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        input.push_interleaved(chunk, CHANNELS, None);
    }
    // Al soltar la entrada se quita de la mezcla: antes tiene que sonar el final.
    std::thread::sleep(AHEAD * 3);
}

/// Suena sólo en este equipo, y vuelve al acabar.
pub fn play_here(samples: &[f32]) {
    #[cfg(windows)]
    if !cfg!(test) {
        platform::sound::play_wav(&wav(samples));
    }
    #[cfg(not(windows))]
    let _ = samples;
}

/// Archivo WAV PCM de 16 bits en memoria.
#[cfg(windows)]
pub(super) fn wav(samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let channels = CHANNELS as u16;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend(b"RIFF");
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(channels.to_le_bytes());
    out.extend(SAMPLE_RATE.to_le_bytes());
    out.extend((SAMPLE_RATE * u32::from(channels) * 2).to_le_bytes());
    out.extend((channels * 2).to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    for sample in samples {
        out.extend(((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0f32, |peak, s| peak.max(s.abs()))
    }

    #[test]
    fn sounds_are_clean() {
        for sound in AlertSound::ALL {
            if matches!(sound, AlertSound::None | AlertSound::File) {
                assert!(synth(sound).is_empty());
                continue;
            }
            let samples = synth(sound);
            assert!((0.1..=1.0).contains(&peak(&samples)), "{sound:?}: pico {}", peak(&samples));
            assert!(samples[0].abs() < 0.001 && samples[samples.len() - 1].abs() < 0.001, "{sound:?}: empieza y acaba en silencio");
        }
        let half = super::samples(AlertSound::Coin, "", 0.5);
        assert!((peak(&half) * 2.0 - peak(&synth(AlertSound::Coin))).abs() < 0.001);
    }

    /// La mezcla no abre ningún dispositivo: el sonido se oye en el directo.
    #[test]
    fn sound_reaches_the_mix() {
        let mixer = Mixer::start();
        mixer.take_master_peak();
        feed(&mixer, &synth(AlertSound::Coin));
        let (left, right) = mixer.take_master_peak();
        assert!(left > 0.1 && right > 0.1, "{left} {right}");
    }

    /// La voz se genera en memoria: no se abre ningún dispositivo.
    #[cfg(windows)]
    #[test]
    fn alerts_are_read_aloud() {
        assert!(read_wav(b"RIFF").is_none() && read_wav(&[0; 64]).is_none());
        let tone = synth(AlertSound::Pop);
        assert_eq!(read_wav(&wav(&tone)).unwrap().len(), tone.len() / CHANNELS);
        if platform::speech::voices().is_empty() {
            return;
        }
        let cue = |speech: &str, rate| Cue {
            sound: AlertSound::Pop,
            file: String::new(),
            volume: 0.5,
            speech: speech.into(),
            voice: "no existe".into(),
            voice_rate: rate,
        };
        let seconds = |samples: &[f32]| samples.len() as f32 / CHANNELS as f32 / SAMPLE_RATE as f32;
        let quiet = cue("", 1.0).samples();
        assert_eq!(quiet.len(), tone.len());
        let read = cue("Lucía es un PT. ¡Buen clutch!", 1.0).samples();
        let spoken = &read[tone.len()..];
        assert!((1.0..8.0).contains(&seconds(spoken)), "{} s", seconds(spoken));
        assert!((0.3..=0.41).contains(&peak(spoken)), "{}", peak(spoken));
        let fast = cue("Lucía es un PT. ¡Buen clutch!", 1.5).samples();
        assert!(fast.len() < read.len());
    }

    #[cfg(windows)]
    #[test]
    fn own_sound_is_read_from_a_file() {
        let path = std::env::temp_dir().join(format!("nexara-alerta-{}.wav", std::process::id()));
        let original = synth(AlertSound::Pop);
        std::fs::write(&path, wav(&original)).unwrap();
        let read = super::samples(AlertSound::File, path.to_str().unwrap(), 1.0);
        std::fs::remove_file(&path).unwrap();
        assert!(read.len().abs_diff(original.len()) < 4800, "{} de {}", read.len(), original.len());
        assert!((peak(&read) - peak(&original)).abs() < 0.05);
        // Sin el archivo, el de serie.
        assert_eq!(super::samples(AlertSound::File, "Z:\\no-existe.wav", 1.0).len(), synth(AlertSound::Chime).len());
    }
}
