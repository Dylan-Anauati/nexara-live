//! La música que suena en el equipo, para la fuente «Canción». La cuenta
//! Windows: ni cuenta de Spotify ni otro programa.

use parking_lot::Mutex;
use platform::now_playing::{Reader, Session};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Cada cuánto se pregunta.
const POLL: Duration = Duration::from_millis(800);
/// Veces seguidas sin sonar para darla por parada: entre dos canciones, los
/// programas se quedan un momento en pausa.
const MISSES: u32 = 3;
/// Lado de la carátula guardada, en píxeles.
const COVER: usize = 512;
/// Lado de su copia borrosa.
pub const BLUR: usize = 16;

#[derive(Debug, PartialEq)]
pub struct Cover {
    pub side: usize,
    /// BGRA.
    pub data: Vec<u8>,
    /// De `BLUR`×`BLUR`: estirada, hace de fondo borroso.
    pub blur: Vec<u8>,
    /// Su color más vivo, aclarado si hace falta para que se vea.
    pub accent: u32,
}

/// Una canción que suena.
#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    /// La identifica: al llegar su carátula sigue siendo la misma.
    pub key: u64,
    /// «Spotify», «Brave»…
    pub app: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Cover>>,
    /// Desde cuándo se enseña.
    pub seen: Instant,
    /// Cuándo habría empezado para ir por donde va, y lo que dura.
    pub progress: Option<(Instant, Duration)>,
}

impl Song {
    /// De 0 a 1.
    pub fn played(&self, now: Instant) -> Option<f32> {
        let (start, length) = self.progress?;
        Some((now.saturating_duration_since(start).as_secs_f32() / length.as_secs_f32().max(0.001)).min(1.0))
    }

    /// La que se enseña sin emitir si no suena nada, para poder colocarla.
    pub fn sample(now: Instant) -> Self {
        let length = Duration::from_secs(210);
        Self {
            key: 0,
            app: String::new(),
            title: crate::i18n::tr("Título de la canción", "Song title").into(),
            artist: crate::i18n::tr("Artista", "Artist").into(),
            cover: None,
            seen: now,
            progress: now.checked_sub(length / 3).map(|start| (start, length)),
        }
    }
}

/// El nombre de un programa por el id que le da Windows o por su archivo.
pub fn app_label(id: &str) -> String {
    let lower = id.to_lowercase();
    for (part, name) in [
        ("spotify", "Spotify"),
        ("brave", "Brave"),
        ("msedge", "Edge"),
        ("chrome", "Chrome"),
        ("firefox", "Firefox"),
        ("308046b0af4a39cb", "Firefox"),
        ("opera", "Opera"),
        ("zunemusic", "Windows Media"),
        ("applemusic", "Apple Music"),
    ] {
        if lower.contains(part) {
            return name.into();
        }
    }
    let name = id.rsplit(['!', '\\', '/']).next().unwrap_or(id);
    if lower.ends_with(".exe") { name[..name.len() - 4].into() } else { name.into() }
}

/// Lo que se sabe de un programa en una consulta.
struct Heard {
    app: String,
    title: String,
    artist: String,
    progress: Option<(Duration, Duration)>,
}

struct Tracked {
    song: Song,
    misses: u32,
    /// Consultas en las que ha sonado.
    polls: u32,
    cover_bytes: Option<Vec<u8>>,
}

/// Al día con lo que suena ahora. La que ya sonaba conserva su sitio: otro
/// programa que empieza no la quita.
fn follow(tracked: &mut Vec<Tracked>, heard: Vec<Heard>, now: Instant, next_key: &mut u64) {
    for t in tracked.iter_mut() {
        t.misses += 1;
    }
    for h in heard {
        let progress = h.progress.and_then(|(at, length)| Some((now.checked_sub(at)?, length)));
        let known = tracked.iter_mut().find(|t| t.song.app == h.app);
        if let Some(t) = known {
            // Dos pestañas del mismo navegador: vale la primera.
            if t.misses == 0 {
                continue;
            }
            t.misses = 0;
            if t.song.title == h.title && t.song.artist == h.artist {
                t.polls += 1;
                // Sólo si ha saltado: si no, cambiaría en cada consulta.
                let same = match (t.song.progress, progress) {
                    (Some((a, la)), Some((b, lb))) => {
                        la == lb && a.max(b).duration_since(a.min(b)) < Duration::from_millis(1500)
                    }
                    (a, b) => a.is_none() && b.is_none(),
                };
                if !same {
                    t.song.progress = progress;
                }
                continue;
            }
            *next_key += 1;
            *t = new_song(*next_key, h, progress, now);
        } else {
            *next_key += 1;
            tracked.push(new_song(*next_key, h, progress, now));
        }
    }
    tracked.retain(|t| t.misses < MISSES);
}

fn new_song(key: u64, h: Heard, progress: Option<(Instant, Duration)>, now: Instant) -> Tracked {
    let song = Song { key, app: h.app, title: h.title, artist: h.artist, cover: None, seen: now, progress };
    Tracked { song, misses: 0, polls: 0, cover_bytes: None }
}

#[derive(Default)]
pub struct NowPlaying {
    songs: Mutex<Arc<Vec<Song>>>,
    apps: Mutex<Vec<String>>,
    wanted: AtomicBool,
    running: AtomicBool,
}

impl NowPlaying {
    pub fn songs(&self) -> Arc<Vec<Song>> {
        self.songs.lock().clone()
    }

    /// Los programas que tienen algo sonando o en pausa.
    pub fn apps(&self) -> Vec<String> {
        self.apps.lock().clone()
    }

    /// Sólo se pregunta mientras alguna escena tenga la fuente.
    pub fn want(self: &Arc<Self>, on: bool) {
        self.wanted.store(on, Ordering::SeqCst);
        // Las pruebas no dependen de lo que suene en el equipo.
        if !on || cfg!(test) || self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        let spawned = std::thread::Builder::new().name("now-playing".into()).spawn(move || {
            loop {
                this.watch();
                this.running.store(false, Ordering::SeqCst);
                // Por si se volvió a pedir justo al acabar.
                if !this.wanted.load(Ordering::SeqCst) || this.running.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
        });
        if let Err(e) = spawned {
            self.running.store(false, Ordering::SeqCst);
            log::warn!("No se puede seguir la música que suena: {e}");
        }
    }

    fn watch(&self) {
        let (mut tracked, mut key, mut reader, mut failing) = (Vec::<Tracked>::new(), 0, None, false);
        while self.wanted.load(Ordering::SeqCst) {
            if reader.is_none() {
                reader = Reader::new().inspect_err(|e| warn_once(&mut failing, e)).ok();
            }
            let sessions = reader.as_ref().map(Reader::sessions);
            let sessions = match sessions {
                Some(Ok(sessions)) => {
                    failing = false;
                    sessions
                }
                Some(Err(e)) => {
                    warn_once(&mut failing, &e);
                    reader = None;
                    Vec::new()
                }
                None => Vec::new(),
            };
            self.update(&mut tracked, &sessions, &mut key);
            std::thread::sleep(if failing { POLL * 8 } else { POLL });
        }
        *self.songs.lock() = Arc::default();
    }

    fn update(&self, tracked: &mut Vec<Tracked>, sessions: &[Session], key: &mut u64) {
        let now = Instant::now();
        let mut apps: Vec<String> = sessions.iter().map(|s| app_label(&s.app)).collect();
        apps.dedup();
        *self.apps.lock() = apps;
        let sounding = |s: &&Session| s.playing && !s.title.trim().is_empty();
        let heard = sessions.iter().filter(sounding).map(|s| Heard {
            app: app_label(&s.app),
            title: s.title.trim().into(),
            artist: s.artist.trim().into(),
            progress: s.progress,
        });
        follow(tracked, heard.collect(), now, key);
        for t in tracked.iter_mut().filter(|t| t.misses == 0) {
            // Se anuncia en la segunda consulta, ya con su carátula. Spotify da
            // antes el título que la carátula nueva: se vuelve a mirar.
            if !matches!(t.polls, 1 | 2 | 4) {
                continue;
            }
            if t.polls == 1 {
                t.song.seen = now;
            }
            let session = sessions.iter().filter(sounding).find(|s| app_label(&s.app) == t.song.app);
            if let Some(bytes) = session.and_then(Session::cover).filter(|b| t.cover_bytes.as_ref() != Some(b)) {
                t.song.cover = cover(&bytes).map(Arc::new);
                t.cover_bytes = Some(bytes);
            }
        }
        let songs: Vec<Song> = tracked.iter().filter(|t| t.polls > 0).map(|t| t.song.clone()).collect();
        let mut shown = self.songs.lock();
        if **shown != songs {
            *shown = Arc::new(songs);
        }
    }
}

fn warn_once(failing: &mut bool, e: &str) {
    if !std::mem::replace(failing, true) {
        log::warn!("Windows no dice qué música suena: {e}");
    }
}

pub fn cover(bytes: &[u8]) -> Option<Cover> {
    let image = platform::wic::decode(bytes).ok()?;
    let (w, h) = (image.width as usize, image.height as usize);
    // Las de YouTube son apaisadas: se queda el centro.
    let side = w.min(h);
    if side == 0 {
        return None;
    }
    let (left, top) = ((w - side) / 2, (h - side) / 2);
    let square: Vec<u8> = (top..top + side).flat_map(|y| image.data[(y * w + left) * 4..(y * w + left + side) * 4].iter().copied()).collect();
    let size = side.min(COVER);
    let data = shrink(&square, side, size);
    let mut blur = shrink(&square, side, BLUR.min(side));
    if side < BLUR {
        blur = vec![0; BLUR * BLUR * 4];
    }
    let accent = accent(&shrink(&square, side, 48.min(side)));
    Some(Cover { side: size, data, blur: soften(&blur), accent })
}

/// Un cuadrado BGRA reducido a `to` de lado, con la media de cada zona.
pub fn shrink(data: &[u8], from: usize, to: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(to * to * 4);
    let span = |i: usize| (i * from / to, ((i + 1) * from).div_ceil(to));
    for y in 0..to {
        let (y0, y1) = span(y);
        for x in 0..to {
            let (x0, x1) = span(x);
            let mut sum = [0u32; 4];
            for row in y0..y1 {
                for pixel in data[(row * from + x0) * 4..(row * from + x1) * 4].chunks_exact(4) {
                    sum.iter_mut().zip(pixel).for_each(|(s, &p)| *s += u32::from(p));
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u32;
            out.extend(sum.map(|s| (s / count) as u8));
        }
    }
    out
}

/// Media con los vecinos, dos veces.
fn soften(data: &[u8]) -> Vec<u8> {
    let n = BLUR as isize;
    let mut data = data.to_vec();
    for _ in 0..2 {
        let from = data.clone();
        for (i, value) in data.iter_mut().enumerate() {
            let (pixel, c) = ((i / 4) as isize, i % 4);
            let (x, y) = (pixel % n, pixel / n);
            let sum: u32 = (-1..=1)
                .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
                .map(|(dx, dy)| u32::from(from[((y + dy).clamp(0, n - 1) * n + (x + dx).clamp(0, n - 1)) as usize * 4 + c]))
                .sum();
            *value = (sum / 9) as u8;
        }
    }
    data
}

/// El tono que más pesa, contando más lo vivo.
fn accent(data: &[u8]) -> u32 {
    const TONES: usize = 12;
    let mut tones = [([0f32; 3], 0f32); TONES];
    for p in data.chunks_exact(4) {
        let [b, g, r] = [p[0], p[1], p[2]].map(|c| f32::from(c) / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let chroma = max - min;
        if chroma < 0.08 {
            continue;
        }
        let hue = if max == r {
            ((g - b) / chroma).rem_euclid(6.0)
        } else if max == g {
            (b - r) / chroma + 2.0
        } else {
            (r - g) / chroma + 4.0
        };
        let weight = chroma * chroma * max;
        let (sum, total) = &mut tones[((hue / 6.0 * TONES as f32) as usize).min(TONES - 1)];
        *total += weight;
        sum.iter_mut().zip([r, g, b]).for_each(|(s, c)| *s += c * weight);
    }
    let best = tones.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
    // Una en blanco y negro no tiene.
    if best.1 < data.len() as f32 / 4.0 * 0.0005 {
        return 0xFFFFFF;
    }
    let mut color = best.0.map(|c| c / best.1);
    let brightest = color.iter().copied().fold(0.0, f32::max).max(0.01);
    color = color.map(|c| c / brightest * brightest.max(0.85));
    // Un azul puro es oscuro aunque esté al máximo.
    let light = 0.3 * color[0] + 0.59 * color[1] + 0.11 * color[2];
    let lift = ((0.5 - light) / (1.0 - light)).max(0.0);
    color.iter().fold(0, |rgb, c| (rgb << 8) | ((c + (1.0 - c) * lift) * 255.0).round() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(app: &str, title: &str, at: u64) -> Heard {
        let progress = Some((Duration::from_secs(at), Duration::from_secs(200)));
        Heard { app: app.into(), title: title.into(), artist: "Ana".into(), progress }
    }

    #[test]
    fn a_song_keeps_its_place_until_it_stops() {
        let (mut songs, mut key, start) = (Vec::new(), 0, Instant::now() + Duration::from_secs(1000));
        let at = |s: u64| start + Duration::from_secs(s);
        follow(&mut songs, vec![heard("Spotify", "Una", 10)], at(0), &mut key);
        let first = songs[0].song.clone();
        // Sigue sonando: nada cambia, aunque otro programa empiece.
        follow(&mut songs, vec![heard("Brave", "Vídeo", 0), heard("Spotify", "Una", 11)], at(1), &mut key);
        assert_eq!(songs[0].song, first);
        assert_eq!(songs.len(), 2);
        // Un salto mueve la barra, pero es la misma.
        follow(&mut songs, vec![heard("Spotify", "Una", 90)], at(2), &mut key);
        assert_eq!(songs[0].song.key, first.key);
        assert!((songs[0].song.played(at(2)).unwrap() - 0.45).abs() < 0.001);
        // Un momento de pausa no la quita; más, sí.
        follow(&mut songs, vec![], at(3), &mut key);
        assert_eq!(songs.len(), 2);
        follow(&mut songs, vec![heard("Spotify", "Dos", 0)], at(4), &mut key);
        assert_eq!(songs.iter().map(|t| t.song.title.as_str()).collect::<Vec<_>>(), ["Dos"]);
        assert_ne!(songs[0].song.key, first.key);
        (5..8).for_each(|s| follow(&mut songs, vec![], at(s), &mut key));
        assert!(songs.is_empty());
    }

    #[test]
    fn programs_have_their_usual_name() {
        for (id, name) in [
            ("Spotify.exe", "Spotify"),
            ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"),
            ("308046B0AF4A39CB", "Firefox"),
            ("MSEdge", "Edge"),
            ("foobar2000.exe", "foobar2000"),
            ("Otro.App_x!Lector", "Lector"),
        ] {
            assert_eq!(app_label(id), name);
        }
    }

    #[test]
    fn the_accent_is_the_bright_color_of_the_cover() {
        // Casi todo gris, con una franja roja oscura.
        let mut data = [60u8, 60, 60, 255].repeat(90);
        data.extend([10u8, 10, 120, 255].repeat(10));
        let rgb = accent(&data);
        assert!(rgb >> 16 > 200 && (rgb >> 8) & 0xFF < 180, "{rgb:06X}");
        assert_eq!(accent(&[60u8, 60, 60, 255].repeat(100)), 0xFFFFFF);
        // Reducir conserva la media.
        assert_eq!(shrink(&[0, 0, 0, 0, 200, 200, 200, 200, 0, 0, 0, 0, 200, 200, 200, 200], 2, 1), [100; 4]);
    }
}
