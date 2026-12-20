//! Subtítulos hechos en este equipo con whisper.cpp: lo que se dice por el
//! micrófono no sale de aquí. El modelo se descarga una vez, al pedirlo.

use crate::config::Config;
use crate::engine::audio::SAMPLE_RATE;
use crate::i18n::tr;
use crate::twitch::http;
use anyhow::{Context as _, Result, ensure};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    #[default]
    Fast,
    Accurate,
}

impl Model {
    pub const ALL: [Self; 2] = [Self::Fast, Self::Accurate];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => tr("Rápido", "Fast"),
            Self::Accurate => tr("Más preciso", "More accurate"),
        }
    }

    /// Nombre, tamaño y SHA-256. La versión del repositorio va fijada.
    fn file(self) -> (&'static str, usize, &'static str) {
        match self {
            Self::Fast => ("ggml-base-q5_1.bin", 59_707_625, "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898"),
            Self::Accurate => ("ggml-small-q5_1.bin", 190_085_487, "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb"),
        }
    }

    pub fn megabytes(self) -> usize {
        self.file().1 / 1_000_000
    }

    pub fn path(self) -> PathBuf {
        Config::path().with_file_name("modelos").join(self.file().0)
    }

    pub fn is_here(self) -> bool {
        std::fs::metadata(self.path()).is_ok_and(|m| m.len() == self.file().1 as u64)
    }

    fn check(self, data: &[u8]) -> Result<()> {
        let sum: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
        ensure!(sum == self.file().2, tr("El archivo de los subtítulos está dañado. Descárgalo otra vez.", "The captions file is damaged. Download it again."));
        Ok(())
    }

    /// Lo descarga y lo comprueba. `progress`: de 0 a 1.
    pub fn download(self, progress: &mut dyn FnMut(f32)) -> Result<()> {
        let (name, size, _) = self.file();
        let url = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{name}");
        let data = http::download_to_check(&url, size + 1024, &mut |got, _| progress(got as f32 / size as f32))?;
        self.check(&data)?;
        let path = self.path();
        std::fs::create_dir_all(path.parent().context("sin carpeta")?)?;
        let temp = path.with_extension("a-medias");
        std::fs::write(&temp, &data)?;
        std::fs::rename(temp, path)?;
        Ok(())
    }

    fn open(self) -> Result<whisper::Whisper> {
        let data = std::fs::read(self.path())?;
        if let Err(e) = self.check(&data) {
            // Dañado no sirve: que se pueda volver a pedir.
            let _ = std::fs::remove_file(self.path());
            return Err(e);
        }
        whisper::Whisper::open(&data).context(tr("Este procesador no puede hacer subtítulos", "This processor can't make captions"))
    }
}

pub fn supported() -> bool {
    whisper::supported()
}

/// De 48 kHz a 16 kHz, quitando antes lo que no cabe.
struct Resampler {
    taps: Vec<f32>,
    tail: Vec<f32>,
    skip: usize,
}

const DOWN: usize = SAMPLE_RATE as usize / whisper::RATE;

impl Resampler {
    fn new() -> Self {
        const HALF: i32 = 24;
        let cut = 0.9 / DOWN as f32;
        let mut taps: Vec<f32> = (-HALF..=HALF)
            .map(|i| {
                let x = i as f32 * std::f32::consts::PI;
                let sinc = if i == 0 { cut } else { (x * cut).sin() / x };
                sinc * (0.54 + 0.46 * (x / HALF as f32).cos())
            })
            .collect();
        let sum: f32 = taps.iter().sum();
        taps.iter_mut().for_each(|t| *t /= sum);
        Self { tail: vec![0.0; taps.len() - 1], taps, skip: 0 }
    }

    fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        self.tail.extend_from_slice(samples);
        let mut at = self.skip;
        while at + self.taps.len() <= self.tail.len() {
            out.push(self.tail[at..].iter().zip(&self.taps).map(|(s, t)| s * t).sum());
            at += DOWN;
        }
        let keep = at.min(self.tail.len());
        self.tail.drain(..keep);
        self.skip = at - keep;
    }
}

/// 20 ms.
const FRAME: usize = whisper::RATE / 50;
/// Silencio con el que se acaba una frase.
const PAUSE: usize = 32;
/// Una frase más larga se parte.
const LONGEST: usize = 50 * 8;
/// Lo que se guarda de antes de empezar a hablar, para no comerse la primera letra.
const LEAD: usize = 12;
/// Voz que hace falta para que sea una frase.
const SHORTEST: usize = 10;

#[derive(Debug, PartialEq)]
enum Cut {
    /// Sigue hablando.
    Going,
    /// La frase ha terminado: estas son sus muestras.
    Done(Vec<f32>),
}

/// Separa lo que se dice en frases por sus silencios.
#[derive(Default)]
struct Phrases {
    audio: Vec<f32>,
    /// Un nivel por cada tramo entero de `audio`.
    levels: Vec<f32>,
    voiced: usize,
    quiet: usize,
    /// El ruido de fondo; `None` antes del primer tramo.
    noise: Option<f32>,
}

impl Phrases {
    fn push(&mut self, samples: &[f32]) -> Cut {
        self.audio.extend_from_slice(samples);
        while (self.levels.len() + 1) * FRAME <= self.audio.len() {
            let at = self.levels.len() * FRAME;
            let frame = &self.audio[at..at + FRAME];
            let level = (frame.iter().map(|s| s * s).sum::<f32>() / FRAME as f32).sqrt();
            self.levels.push(level);
            // El ruido de fondo baja enseguida y sube muy despacio: hablar
            // seguido no puede acabar pareciendo ruido.
            let noise = self.noise.unwrap_or(level.min(0.003));
            let noise = if level < noise { level } else { noise + (level - noise) * 0.0002 };
            self.noise = Some(noise);
            if level > (noise * 3.0).max(0.006) {
                self.voiced += 1;
                self.quiet = 0;
            } else {
                self.quiet += 1;
            }
            if self.voiced == 0 && self.levels.len() > LEAD {
                self.forget(1);
            }
            if self.voiced > 0 && self.quiet >= PAUSE {
                let long_enough = self.voiced >= SHORTEST;
                let phrase = self.take(self.levels.len());
                if long_enough {
                    return Cut::Done(phrase);
                }
            } else if self.voiced > 0 && self.levels.len() >= LONGEST {
                // Por el hueco más callado de los últimos 2 s.
                let from = self.levels.len() - 100;
                let at = (from..self.levels.len()).min_by(|a, b| self.levels[*a].total_cmp(&self.levels[*b])).unwrap_or(from);
                return Cut::Done(self.take(at + 1));
            }
        }
        Cut::Going
    }

    fn forget(&mut self, frames: usize) {
        self.audio.drain(..frames * FRAME);
        self.levels.drain(..frames);
    }

    /// Saca los primeros `frames`; lo demás empieza la frase siguiente.
    fn take(&mut self, frames: usize) -> Vec<f32> {
        let phrase = self.audio[..frames * FRAME].to_vec();
        self.forget(frames);
        self.quiet = 0;
        self.voiced = self.levels.iter().filter(|l| **l > (self.noise.unwrap_or_default() * 3.0).max(0.006)).count();
        phrase
    }
}

/// Con muy poco audio, whisper a veces repite lo mismo sin parar.
fn looped(text: &str) -> bool {
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    let distinct = words.iter().collect::<std::collections::HashSet<_>>().len();
    words.len() >= 9 && distinct * 3 <= words.len()
}

/// Lo que whisper se inventa cuando no se entiende nada, aprendido de vídeos.
fn invented(text: &str) -> bool {
    let low = text.to_lowercase();
    let plain = low.trim_matches(|c: char| !c.is_alphanumeric());
    plain.chars().count() < 2
        || (text.starts_with(['[', '(', '*', '♪']) && text.ends_with([']', ')', '*', '♪']))
        || ["amara.org", "subtítulos por", "subtítulos realizados", "subtitles by", "suscríbete al canal", "gracias por ver el video", "gracias por ver el vídeo", "thanks for watching"]
            .iter()
            .any(|known| low.contains(known))
}

/// Escucha mientras exista.
pub struct Listener {
    stop: Arc<AtomicBool>,
    pub model: Model,
    pub language: String,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Lo que se va diciendo, o por qué no se puede saber.
pub type Heard = Result<String, String>;

impl Listener {
    /// `mic`: bloques mono a 48 kHz.
    pub fn start(mic: Receiver<Vec<f32>>, model: Model, language: String, heard: async_channel::Sender<Heard>) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, spoken) = (stop.clone(), language.clone());
        std::thread::Builder::new().name("nexara-subtitulos".into()).spawn(move || {
            // Si el equipo va justo, primero el juego.
            platform::process::set_thread_qos(platform::process::ThreadQos::Utility);
            let mut whisper = match model.open() {
                Ok(whisper) => whisper,
                Err(e) => {
                    let _ = heard.send_blocking(Err(format!("{e:#}")));
                    return;
                }
            };
            listen(&mic, &stopped, &mut |audio| whisper.listen(audio, &spoken, 2), &heard);
        })?;
        Ok(Self { stop, model, language })
    }
}

fn listen(
    mic: &Receiver<Vec<f32>>,
    stop: &AtomicBool,
    write: &mut dyn FnMut(&[f32]) -> Option<(String, f32)>,
    heard: &async_channel::Sender<Heard>,
) {
    let (mut resampler, mut phrases) = (Resampler::new(), Phrases::default());
    // Cuándo se puede mirar otra vez una frase a medias.
    let mut next = Instant::now();
    let mut seen = 0;
    while !stop.load(Ordering::Relaxed) {
        let block = match mic.recv_timeout(Duration::from_millis(300)) {
            Ok(block) => block,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut audio = Vec::with_capacity(block.len() / DOWN + 1);
        resampler.push(&block, &mut audio);
        // Lo que se acumuló mientras se escribía la frase anterior.
        while let Ok(block) = mic.try_recv() {
            resampler.push(&block, &mut audio);
        }
        let mut tell = |audio: &[f32]| {
            let started = Instant::now();
            if let Some((text, silence)) = write(audio)
                && silence < 0.6
                && !invented(&text)
                && !looped(&text)
            {
                let _ = heard.try_send(Ok(text));
            }
            started.elapsed()
        };
        match phrases.push(&audio) {
            Cut::Done(phrase) => {
                tell(&phrase);
                seen = 0;
                next = Instant::now() + Duration::from_millis(700);
            }
            // A medias, cada poco: que se lea mientras se habla. Nunca ocupa más
            // de un tercio del tiempo.
            Cut::Going if phrases.voiced >= (seen + 20).max(40) && Instant::now() >= next => {
                seen = phrases.voiced;
                let took = tell(&phrases.audio);
                next = Instant::now() + (took * 2).max(Duration::from_millis(700));
            }
            Cut::Going => {}
        }
        if phrases.voiced < seen {
            seen = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, secs: f32, level: f32) -> Vec<f32> {
        (0..(SAMPLE_RATE as f32 * secs) as usize)
            .map(|i| (i as f32 * freq * std::f32::consts::TAU / SAMPLE_RATE as f32).sin() * level)
            .collect()
    }

    #[test]
    fn resampling_keeps_the_voice_and_drops_the_rest() {
        let pass = |freq: f32| {
            let (mut resampler, mut out) = (Resampler::new(), Vec::new());
            tone(freq, 0.5, 0.5).chunks(1024).for_each(|b| resampler.push(b, &mut out));
            assert!((out.len() as i32 - 8000).abs() < 20, "{}", out.len());
            out[1000..7000].iter().fold(0f32, |m, s| m.max(s.abs()))
        };
        assert!((pass(1000.0) - 0.5).abs() < 0.02);
        assert!(pass(12_000.0) < 0.01, "volvería como un tono que no existe");
    }

    #[test]
    fn phrases_are_split_by_their_silences() {
        let mut phrases = Phrases::default();
        let mut said = Vec::new();
        let noise = |n: usize, level: f32| (0..n).map(|i| if i % 2 == 0 { level } else { -level }).collect::<Vec<_>>();
        let mut push = |audio: Vec<f32>| {
            for block in audio.chunks(341) {
                if let Cut::Done(phrase) = phrases.push(block) {
                    said.push(phrase.len() as f32 / whisper::RATE as f32);
                }
            }
        };
        push(noise(whisper::RATE * 2, 0.001));
        push(noise(whisper::RATE * 2, 0.1));
        push(noise(whisper::RATE, 0.001));
        push(noise(FRAME * 3, 0.3));
        push(noise(whisper::RATE, 0.001));
        push(noise(whisper::RATE * 11, 0.1));
        push(noise(whisper::RATE, 0.001));
        assert_eq!(said.len(), 3, "dos segundos, nada por un clic y once partidos: {said:?}");
        assert!((2.4..3.2).contains(&said[0]), "{said:?}");
        assert!(said[1] <= 8.1 && said[2] > 2.0, "{said:?}");
    }

    #[test]
    fn inventions_are_not_shown() {
        assert!(looped(&"Buen noches. ".repeat(20)));
        assert!(!looped("No, no, no, no, no, que viene por la ventana") && !looped("Ja ja ja ja"));
        for text in ["", ".", " ¡!", "[Música]", "(aplausos)", "Subtítulos por la comunidad de Amara.org", "♪ ♪"] {
            assert!(invented(text), "{text}");
        }
        for text in ["Sí", "Vamos a (casi) ganar esta", "Gracias por la raid"] {
            assert!(!invented(text), "{text}");
        }
    }

    /// Con una voz de verdad: `VOICE`, mono de 16 kHz en f32, y `MODELS`, la carpeta
    /// con `modelos`. Enseña lo que va saliendo.
    #[test]
    #[ignore = "pide un modelo y una grabación"]
    fn captions_a_real_voice() {
        crate::config::use_test_dir(std::env::var("MODELS").unwrap().into());
        let bytes = std::fs::read(std::env::var("VOICE").unwrap()).unwrap();
        let voice: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        let (tx, mic) = crossbeam_channel::unbounded();
        let (heard, said) = async_channel::unbounded();
        let _listener = Listener::start(mic, Model::Fast, "es".into(), heard).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let start = Instant::now();
        let mut last = String::new();
        for block in voice.chunks(320).chain(vec![0.0; 32_000].chunks(320)) {
            // Al ritmo del habla.
            tx.send(block.iter().flat_map(|s| [*s; 3]).collect()).unwrap();
            std::thread::sleep(Duration::from_millis(20));
            while let Ok(text) = said.try_recv() {
                last = text.unwrap();
                println!("{:.1} s: {last}", start.elapsed().as_secs_f32());
            }
        }
        assert!(last.split_whitespace().count() > 3, "{last}");
    }

    #[test]
    fn writes_while_someone_talks_and_stops_when_told() {
        let (tx, mic) = crossbeam_channel::unbounded();
        let (heard, said) = async_channel::unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut n = 0;
            listen(&mic, &stopped, &mut |_| { n += 1; Some((format!("frase {n}"), 0.0)) }, &heard);
        });
        for block in tone(300.0, 1.5, 0.2).chunks(1024).chain(vec![0.0; 48_000].chunks(1024)) {
            tx.send(block.to_vec()).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let first = loop {
            match said.try_recv() {
                Ok(first) => break first,
                Err(_) => assert!(Instant::now() < deadline, "no escribió nada"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(first, Ok("frase 1".into()));
        stop.store(true, Ordering::Relaxed);
        thread.join().unwrap();
    }

    /// Descarga el modelo rápido de verdad.
    #[test]
    #[ignore = "usa la red (60 MB)"]
    fn downloads_the_fast_model() {
        let dir = std::env::temp_dir().join(format!("nexara-modelo-{}", std::process::id()));
        crate::config::use_test_dir(dir.clone());
        let mut last = 0.0;
        Model::Fast.download(&mut |p| last = p).unwrap();
        assert!(Model::Fast.is_here() && last > 0.99);
        assert!(Model::Fast.open().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
