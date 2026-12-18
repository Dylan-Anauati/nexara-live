//! Fuente «Canción»: la tarjeta de lo que suena.
//!
//! La tarjeta se dibuja una vez por canción; la barra, las rayas y un título que
//! no cabe son capas sueltas encima, así que moverlas no cuesta nada.

use super::chat::{Block, CHAT_ENTRANCE, CHAT_EXIT, Card, ChatPose, block};
use super::{Compositor, Content, FULL_REGION, Fx, Layer, Raster, Shape};
use crate::config::{CountdownFont, SongLook, SongStyle, Source, song_anchor};
use crate::engine::now_playing::{BLUR, Song, shrink};
use platform::text::{Font, Rect};
use platform::wic::Image;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Veces por segundo que cambian las rayas.
const BAR_STEPS: f32 = 12.0;
const BARS: usize = 4;
/// Lo que espera un título largo antes de correr, y al volver al principio.
const HOLD: f32 = 3.0;
/// El ancho máximo de una imagen de texto.
const MAX_STRIP: f32 = 12_000.0;

/// Lo que se ve en un fotograma: si no cambia, no hace falta componer otra vez.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    /// La canción y si ya tiene carátula.
    song: Option<(u64, bool)>,
    opacity: u32,
    drop: i32,
    bars: u32,
    played: u32,
    scroll: i32,
}

/// Una fuente «Canción»: qué enseña y desde cuándo.
pub(super) struct Player {
    style: SongStyle,
    current: Option<Song>,
    /// Cuándo empieza a entrar (cuando la anterior se ha ido).
    since: Instant,
    /// La que se va, desde cuándo y desde dónde.
    leaving: Option<(Song, Instant, ChatPose)>,
    /// Lo último compuesto.
    drawn: Look,
    card: Option<Drawn>,
}

/// La tarjeta ya dibujada y las zonas de lo que se mueve.
struct Drawn {
    song: Song,
    width: f32,
    card: Arc<Raster>,
    accent: u32,
    /// El hueco de la barra de progreso.
    track: Option<Rect>,
    bars: Option<Rect>,
    strip: Option<Strip>,
}

/// Un título que no cabe: pasa de lado por `window`, y vuelve a empezar cada
/// `period` píxeles.
struct Strip {
    raster: Arc<Raster>,
    window: Rect,
    period: f32,
    speed: f32,
}

impl Strip {
    fn offset(&self, elapsed: f32) -> f32 {
        let travel = self.period / self.speed;
        let t = elapsed.max(0.0) % (HOLD + travel);
        ((t - HOLD).max(0.0) * self.speed).min(self.period)
    }
}

impl Player {
    fn new(style: &SongStyle, clock: Instant) -> Self {
        Self { style: style.clone(), current: None, since: clock, leaving: None, drawn: Look::default(), card: None }
    }

    /// La que toca enseñar. Sin emitir siempre hay una, para poder colocarla.
    fn wanted(&self, songs: &[Song], live: bool, clock: Instant) -> Option<Song> {
        let app = crate::engine::now_playing::app_label(&self.style.app);
        let song = songs.iter().find(|s| self.style.app.is_empty() || s.app.eq_ignore_ascii_case(&app));
        if !live {
            return song.cloned().or_else(|| match &self.current {
                Some(sample) if sample.key == 0 => Some(sample.clone()),
                _ => Some(Song::sample(clock)),
            });
        }
        let stays = Duration::from_secs(u64::from(self.style.seconds)) + CHAT_ENTRANCE;
        song.filter(|s| self.style.seconds == 0 || clock.saturating_duration_since(s.seen) < stays).cloned()
    }

    fn entrance(&self, clock: Instant) -> ChatPose {
        if clock < self.since {
            return ChatPose { drop: 1.0, opacity: 0.0 };
        }
        ChatPose::entering(clock.duration_since(self.since))
    }

    fn advance(&mut self, songs: &[Song], live: bool, clock: Instant) {
        let wanted = self.wanted(songs, live, clock);
        let (old, new) = (self.current.as_ref().map(|s| s.key), wanted.as_ref().map(|s| s.key));
        if old != new {
            let pose = self.entrance(clock);
            self.leaving = match self.current.take() {
                // La de muestra no sale en el directo, ni yéndose.
                Some(song) if song.key != 0 && pose.opacity > 0.0 => Some((song, clock, pose)),
                _ => self.leaving.take().filter(|_| old != Some(0)),
            };
            let free = self.leaving.as_ref().map(|(_, since, _)| *since + CHAT_EXIT);
            // Cuenta desde que empezó la canción: volver a una escena no la
            // hace entrar otra vez.
            self.since = wanted.as_ref().map_or(clock, |s| free.map_or(s.seen, |free| free.max(s.seen)));
            if new == Some(0) {
                self.since = clock.checked_sub(CHAT_ENTRANCE).unwrap_or(clock);
            }
        }
        if self.leaving.as_ref().is_some_and(|(_, since, _)| clock >= *since + CHAT_EXIT) {
            self.leaving = None;
        }
        self.current = wanted;
    }

    fn shown(&self, clock: Instant) -> Option<(&Song, ChatPose)> {
        if let Some((song, since, from)) = &self.leaving
            && let Some(pose) = from.leaving(clock.saturating_duration_since(*since))
        {
            return Some((song, pose));
        }
        self.current.as_ref().map(|song| (song, self.entrance(clock)))
    }

    fn look(&self, clock: Instant) -> Look {
        let Some((song, pose)) = self.shown(clock) else { return Look::default() };
        let mut look = Look {
            song: Some((song.key, song.cover.is_some())),
            opacity: (pose.opacity * 255.0) as u32,
            drop: (pose.drop * 500.0) as i32,
            ..Look::default()
        };
        let elapsed = clock.saturating_duration_since(song.seen).as_secs_f32();
        if let Some(card) = self.card.as_ref().filter(|c| c.song.key == song.key) {
            if card.bars.is_some() {
                look.bars = (elapsed * BAR_STEPS) as u32;
            }
            if let Some(track) = card.track {
                look.played = (song.played(clock).unwrap_or(0.0) * track.w * 2.0) as u32;
            }
            if let Some(strip) = &card.strip {
                look.scroll = strip.offset(elapsed) as i32;
            }
        }
        look
    }
}

impl Compositor {
    /// Da a las fuentes «Canción» lo que suena; dice si hay que componer otra vez.
    pub fn update_songs(&mut self, songs: &Arc<Vec<Song>>, live: bool) -> bool {
        self.songs = songs.clone();
        let clock = self.clock;
        let mut render = false;
        for player in self.players.values_mut() {
            player.advance(songs, live, clock);
            render |= player.look(clock) != player.drawn;
        }
        render
    }

    pub(super) fn compose_song(&mut self, source: &Source, style: &SongStyle, layers: &mut Vec<Layer>) {
        let (songs, live, clock, canvas) = (self.songs.clone(), self.feed_live, self.clock, self.canvas);
        self.note_size(source.id, (source.w, source.h));
        let player = self.players.entry(source.id).or_insert_with(|| Player::new(style, clock));
        if player.style != *style {
            player.style = style.clone();
            player.card = None;
        }
        player.advance(&songs, live, clock);
        let shown = player.shown(clock).map(|(song, pose)| (song.clone(), pose));
        let Some((song, pose)) = shown else {
            player.card = None;
            player.drawn = Look::default();
            return;
        };
        let width = source.w.max(120.0);
        let fresh = |c: &&Drawn| c.width == width && same_card(&c.song, &song);
        if player.card.as_ref().filter(fresh).is_none() {
            player.card = match draw(&song, style, width) {
                Ok(card) => Some(card),
                Err(e) => {
                    log::warn!("No se puede dibujar la canción: {e}");
                    None
                }
            };
        }
        player.drawn = player.look(clock);
        let Some(card) = &player.card else { return };
        let (iw, ih) = (card.card.width as f32, card.card.height as f32);
        // Pegada al lado del lienzo en el que está su caja: un título corto no
        // la deja flotando en medio.
        let fit = (source.w / iw).min(source.h / ih).min(1.0);
        let (w, h) = (iw * fit, ih * fit);
        let (from_x, from_y) = style.entrance.offset();
        let travel = pose.drop * (h * 0.5).clamp(16.0, 80.0);
        let x = source.x + (source.w - w) * song_anchor(source.x + source.w / 2.0, canvas.0 as f32) + from_x * travel;
        let y = source.y + (source.h - h) * song_anchor(source.y + source.h / 2.0, canvas.1 as f32) + from_y * travel;
        let opacity = source.opacity * pose.opacity;
        let place = |rect: Rect| (x + rect.x * fit, y + rect.y * fit, rect.w * fit, rect.h * fit);
        let layer = |content, (x, y, w, h), region, fx| Layer { content, x, y, w, h, opacity, region, fx };
        let size = style.size * fit;
        let shape = |w: f32, h: f32, radius: f32| Shape { w, h, radius: radius.min(h / 2.0), border: 0.0, border_rgb: 0 };
        if style.bg_opacity > 0.05 {
            let blur = (size * 0.7).clamp(6.0, 48.0);
            let around = (x - blur * 1.5, y - blur * 1.05, w + blur * 3.0, h + blur * 3.0);
            let shadow = Fx { shape: Some(shape(w, h, style.radius * fit)), shadow: Some((blur, 0.4 * style.bg_opacity)), ..Fx::default() };
            layers.push(layer(Content::Color(0), around, FULL_REGION, shadow));
        }
        layers.push(layer(Content::Raster(card.card.clone()), (x, y, w, h), FULL_REGION, Fx::default()));
        let elapsed = clock.saturating_duration_since(song.seen).as_secs_f32();
        if let Some(strip) = &card.strip {
            let total = strip.raster.width as f32;
            let from = strip.offset(elapsed);
            let region = [from / total, 0.0, ((from + strip.window.w) / total).min(1.0), 1.0];
            layers.push(layer(Content::Raster(strip.raster.clone()), place(strip.window), region, Fx::default()));
        }
        if let Some(track) = card.track {
            let done = Rect::new(track.x, track.y, track.w * song.played(clock).unwrap_or(0.0), track.h);
            if done.w >= 1.0 {
                let at = place(done);
                let round = Fx { shape: Some(shape(at.2, at.3, at.3 / 2.0)), ..Fx::default() };
                layers.push(layer(Content::Color(card.accent), at, FULL_REGION, round));
            }
        }
        if let Some(area) = card.bars {
            let step = (elapsed * BAR_STEPS) as u32;
            let wide = area.w / (BARS as f32 * 1.6 - 0.6);
            for i in 0..BARS {
                let tall = (area.h * bar_height(i, step)).max(wide);
                let bar = Rect::new(area.x + i as f32 * wide * 1.6, area.y + area.h - tall, wide, tall);
                layers.push(layer(Content::Color(card.accent), place(bar), FULL_REGION, Fx::default()));
            }
        }
    }
}

/// Dan la misma tarjeta: el tiempo va aparte.
fn same_card(a: &Song, b: &Song) -> bool {
    a.key == b.key && a.title == b.title && a.cover == b.cover && a.progress.is_some() == b.progress.is_some()
}

/// De 0 a 1. No siguen el sonido: sólo se mueven con gracia.
fn bar_height(bar: usize, step: u32) -> f32 {
    let t = step as f32 / BAR_STEPS;
    let i = bar as f32;
    let wave = (t * (5.1 + i * 1.3) + i * 2.1).sin() * 0.6 + (t * (8.7 - i * 0.9) + i).sin() * 0.4;
    0.2 + 0.8 * (wave * 0.5 + 0.5)
}

pub(super) fn font(design: CountdownFont, size: f32, weight: i32) -> Font {
    let family = match design {
        CountdownFont::System => "Segoe UI",
        CountdownFont::Rounded => "Segoe UI Variable Display",
        CountdownFont::Serif => "Cambria",
        CountdownFont::Mono => "Consolas",
        CountdownFont::Technical => "Bahnschrift",
    };
    Font { family: family.into(), weight, size }
}

/// `text`, acortado con «…» si no cabe.
pub(super) fn fitted(text: &str, font: &Font, rgb: u32, max: f32) -> Option<Block> {
    let whole = block(text, font, rgb)?;
    if whole.w <= max {
        return Some(whole);
    }
    let chars: Vec<char> = text.chars().collect();
    let short = |n: usize| format!("{}…", chars[..n].iter().collect::<String>().trim_end());
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let middle = (low + high).div_ceil(2);
        if block(&short(middle), font, rgb).is_some_and(|b| b.w <= max) { low = middle } else { high = middle - 1 }
    }
    block(&short(low), font, rgb)
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |rgb, shift| {
        let (a, b) = ((a >> shift & 0xFF) as f32, (b >> shift & 0xFF) as f32);
        rgb | ((a + (b - a) * t).round() as u32) << shift
    })
}

pub(super) fn raster(image: Image) -> Arc<Raster> {
    Arc::new(Raster { width: image.width as usize, height: image.height as usize, data: image.data })
}

/// La tarjeta de `song`, de como mucho `max` de ancho.
fn draw(song: &Song, style: &SongStyle, max: f32) -> Result<Drawn, String> {
    let s = style.size;
    let (title, artist) = style.texts(&song.title, &song.artist);
    let title: String = title.chars().take(200).collect();
    let accent = song.cover.as_ref().filter(|_| style.cover_accent).map_or(style.accent, |c| c.accent);
    let tactical = style.look == SongLook::Tactical;
    let (slim, poster) = (style.look == SongLook::Slim, style.look == SongLook::Poster);
    let soft = mix(style.rgb, style.bg_rgb, 0.28);
    let title_font = font(style.font, s, 700);
    let artist_font = font(style.font, s * 0.74, 500);
    let label_font = font(style.font, s * 0.54, 700);
    let upper = |text: &str| if tactical { text.to_uppercase() } else { text.to_string() };
    let artist = if style.artist { artist } else { String::new() };
    let title = match (slim, artist.is_empty()) {
        (true, false) => upper(&format!("{title}  ·  {artist}")),
        _ => upper(&title),
    };

    let (pad_x, pad_y) = if slim { ((s * 0.5).round(), (s * 0.4).round()) } else { ((s * 0.6).round(), (s * 0.55).round()) };
    let stripe = if tactical { (s * 0.18).round() } else { 0.0 };
    let gap = (s * 0.6).round();
    let title_block = block(&title, &title_font, style.rgb).ok_or("sin título")?;
    let bars_size = if style.bars { ((s * 0.78).round(), (s * if slim { 0.7 } else { 0.5 }).round()) } else { (0.0, 0.0) };
    let label = if slim { None } else { fitted(&style.label.trim().to_uppercase(), &label_font, accent, max * 0.7) };
    let head_h = label.as_ref().map_or(0.0, |l| l.h.ceil()).max(if slim { 0.0 } else { bars_size.1 });
    let artist_text = if slim { String::new() } else { artist };
    let artist_h = block(&artist_text, &artist_font, soft).map_or(0.0, |b| b.h.ceil());
    let track = style.progress && song.progress.is_some();
    let (track_gap, track_h) = if track && !slim { ((s * 0.28).round(), (s * 0.16).round().max(2.0)) } else { (0.0, 0.0) };
    let title_h = title_block.h.ceil();
    let text_h = head_h + title_h + artist_h + track_gap + track_h;

    let most = max - pad_x * 2.0 - stripe;
    let side = match style.look {
        _ if !style.cover => 0.0,
        SongLook::Slim => (s * 1.6).round(),
        SongLook::Poster => (s * 9.5).round().min(most),
        _ => text_h,
    };
    // A la izquierda de los textos, o encima.
    let beside = if poster || side == 0.0 { 0.0 } else { side + gap };
    let tail = if slim && style.bars { bars_size.0 + gap } else { 0.0 };
    let room = if poster && side > 0.0 { side } else { (most - beside - tail).max(s * 3.0) };
    let artist_block = fitted(&artist_text, &artist_font, soft, room);
    let head_w = label.as_ref().map_or(0.0, |l| l.w.ceil() + if style.bars { gap } else { 0.0 }) + if slim { 0.0 } else { bars_size.0 };
    let text_w = title_block.w.ceil().max(artist_block.as_ref().map_or(0.0, |b| b.w.ceil())).max(head_w).max(s * 6.0).min(room);
    let text_w = if poster && side > 0.0 { side } else { text_w };

    let above = if poster && side > 0.0 { side + (s * 0.5).round() } else { 0.0 };
    let inner_h = if poster { above + text_h } else { text_h.max(side) };
    let (w, h) = ((stripe + pad_x * 2.0 + beside + text_w + tail).ceil(), (pad_y * 2.0 + inner_h).ceil());
    let radius = style.radius.min(h / 2.0);
    let alpha = style.bg_opacity.clamp(0.0, 1.0);
    let mut card = Card {
        size: (w, h),
        fills: vec![(Rect::new(0.0, 0.0, w, h), style.bg_rgb, alpha, radius)],
        backdrop: None,
        images: Vec::new(),
        texts: Vec::new(),
        shadow: if alpha < 0.3 { (s * 0.16).max(2.0) } else { 0.0 },
    };
    if let Some(cover) = song.cover.as_ref().filter(|_| style.cover_background) {
        // Oscurecida hacia el color de fondo, para que se lea encima.
        let tint = [style.bg_rgb & 0xFF, style.bg_rgb >> 8 & 0xFF, style.bg_rgb >> 16 & 0xFF];
        let data = cover.blur.chunks_exact(4).flat_map(|p| {
            let c = |i: usize| ((f32::from(p[i]) * 0.5 + tint[i] as f32 * 0.5) * alpha) as u8;
            [c(0), c(1), c(2), (alpha * 255.0) as u8]
        });
        let image = Image { width: BLUR as u32, height: BLUR as u32, data: data.collect() };
        // En su lugar, no encima: si no, el fondo se sumaría dos veces.
        card.fills[0].2 = 0.0;
        card.backdrop = Some((image, radius));
    }
    if tactical {
        let (thin, long) = ((s * 0.07).max(2.0).round(), (s * 0.4).round());
        let inset = (s * 0.2).round();
        let right = w - inset;
        card.fills.extend(
            [
                Rect::new(0.0, 0.0, stripe, h),
                Rect::new(right - long, inset, long, thin),
                Rect::new(right - thin, inset, thin, long),
                Rect::new(right - long, h - inset - thin, long, thin),
                Rect::new(right - thin, h - inset - long, thin, long),
            ]
            .map(|rect| (rect, accent, 1.0, 0.0)),
        );
    }
    let left = stripe + pad_x;
    if side > 0.0 {
        let area = Rect::new(left, if poster { pad_y } else { ((h - side) / 2.0).round() }, side, side);
        let rounding = if tactical { (s * 0.1).round() } else if slim { side / 2.0 } else { (radius * 0.6).min(side * 0.12) };
        match &song.cover {
            Some(cover) => {
                let to = (side as usize).clamp(1, cover.side);
                let image = Image { width: to as u32, height: to as u32, data: shrink(&cover.data, cover.side, to) };
                card.images.push((image, area, rounding));
            }
            None => {
                card.fills.push((area, accent, 0.22, rounding));
                if let Some(note) = block("♪", &font(CountdownFont::System, side * 0.5, 700), accent) {
                    let at = (area.x + (side - note.w) / 2.0, area.y + (side - note.h) / 2.0);
                    card.texts.push((note, at.0.round(), at.1.round()));
                }
            }
        }
    }
    let x = left + beside;
    let mut y = if poster { pad_y + above } else { ((h - text_h) / 2.0).round() };
    let bars = style.bars.then(|| {
        let (bw, bh) = bars_size;
        if slim {
            Rect::new(w - pad_x - bw, ((h - bh) / 2.0).round(), bw, bh)
        } else {
            let at = label.as_ref().map_or(x, |l| x + l.w.ceil() + (s * 0.35).round());
            Rect::new(at, y + ((head_h - bh) / 2.0).round(), bw, bh)
        }
    });
    if let Some(label) = label {
        let at = y + ((head_h - label.h) / 2.0).round();
        card.texts.push((label, x, at));
    }
    y += head_h;
    let mut strip = None;
    if title_block.w <= text_w {
        card.texts.push((title_block, x, y));
    } else {
        let period = (title_block.w + s * 2.0).ceil();
        let total = (period + title_block.w).ceil();
        if total <= MAX_STRIP {
            let again = block(&title, &title_font, style.rgb).ok_or("sin título")?;
            let texts = Card {
                size: (total, title_h),
                fills: Vec::new(),
                backdrop: None,
                images: Vec::new(),
                texts: vec![(title_block, 0.0, 0.0), (again, period, 0.0)],
                shadow: 0.0,
            };
            let window = Rect::new(x, y, text_w, title_h);
            strip = Some(Strip { raster: raster(texts.draw()?), window, period, speed: s * 1.5 });
        } else if let Some(short) = fitted(&title, &title_font, style.rgb, text_w) {
            card.texts.push((short, x, y));
        }
    }
    y += title_h;
    if let Some(artist) = artist_block {
        card.texts.push((artist, x, y));
    }
    y += artist_h + track_gap;
    let track = (track && !slim).then(|| Rect::new(x, y, text_w, track_h));
    if let Some(rect) = track {
        card.fills.push((rect, style.rgb, 0.2, track_h / 2.0));
    }
    Ok(Drawn { song: song.clone(), width: max, card: raster(card.draw()?), accent, track, bars, strip })
}

#[cfg(test)]
mod tests {
    use super::super::{MetalResources, Target};
    use super::*;
    use crate::config::{Scene, SourceKind};

    fn song(key: u64, title: &str, clock: Instant) -> Song {
        Song { key, app: "Spotify".into(), title: title.into(), seen: clock, ..Song::sample(clock) }
    }

    fn scene(style: SongStyle) -> Scene {
        let mut scene = Scene::new("Prueba");
        scene.sources.push(Source::new("Canción", SourceKind::NowPlaying(style), (1920, 1080)));
        scene
    }

    fn compositor() -> Compositor {
        let mut comp = Compositor::new(MetalResources::prepare().unwrap());
        comp.set_canvas(1920, 1080);
        comp
    }

    #[test]
    fn a_song_comes_in_stays_and_goes_away() {
        let mut comp = compositor();
        let style = SongStyle { seconds: 5, bars: false, progress: false, ..SongStyle::default() };
        let scene = scene(style);
        let start = Instant::now() + Duration::from_secs(1000);
        let at = |comp: &mut Compositor, songs: &[Song], ms: u64, live: bool| {
            comp.set_clock(start + Duration::from_millis(ms));
            let messages = comp.feed_messages.clone();
            comp.update_feeds(&messages, live);
            let changed = comp.update_songs(&Arc::new(songs.to_vec()), live);
            (changed, comp.compose_at(&scene, 0, |_| None).len())
        };
        // En directo y sin música, nada. Sin emitir, la de muestra.
        assert_eq!(at(&mut comp, &[], 0, true).1, 0);
        assert_eq!(at(&mut comp, &[], 10, false).1, 2, "sombra y tarjeta");
        assert_eq!(at(&mut comp, &[], 20, true), (true, 0), "la de muestra no sale en directo");
        let one = [song(1, "Una", start + Duration::from_millis(100))];
        assert_eq!(at(&mut comp, &one, 300, true), (true, 2));
        assert!(at(&mut comp, &one, 2000, true).0, "el fotograma del final de la entrada");
        assert!(!at(&mut comp, &one, 2100, true).0, "quieta no se compone otra vez");
        at(&mut comp, &one, 5900, true);
        assert_eq!(at(&mut comp, &one, 6050, true), (true, 2), "se va");
        assert_eq!(at(&mut comp, &one, 6400, true), (true, 0));
        assert!(!at(&mut comp, &one, 6500, true).0);
        // Otro programa, si la fuente es de uno solo, no cuenta.
        let two = [song(2, "Dos", start + Duration::from_millis(7000))];
        assert_eq!(at(&mut comp, &two, 8000, true).1, 2);
        let SourceKind::NowPlaying(only) = &scene.sources[0].kind else { unreachable!() };
        let player = Player::new(&SongStyle { app: "Brave.exe".into(), ..only.clone() }, start);
        assert!(player.wanted(&two, true, start).is_none());
    }

    #[test]
    fn every_look_fits_its_box_and_long_titles_scroll() {
        let clock = Instant::now() + Duration::from_secs(1000);
        for look in SongLook::ALL {
            let style = SongStyle::default().with_look(look);
            let (w, h) = style.box_size();
            for title in ["Una", "Un título larguísimo que no cabe de ninguna manera en una sola línea de esta caja tan pequeña"] {
                let card = draw(&song(1, title, clock), &style, w).unwrap();
                let (cw, ch) = (card.card.width as f32, card.card.height as f32);
                assert!(cw <= w + 1.0 && ch <= h + 1.0, "{look:?} {title}: {cw}x{ch} en {w}x{h}");
                assert_eq!(card.strip.is_some(), title.len() > 10, "{look:?} {title}");
                if let Some(strip) = &card.strip {
                    assert_eq!(strip.offset(1.0), 0.0);
                    assert!(strip.offset(HOLD + 1.0) > 0.0);
                }
            }
        }
        // Se compone en la GPU como las demás.
        let mut comp = compositor();
        let scene = scene(SongStyle::default());
        comp.set_clock(clock);
        let layers = comp.compose_at(&scene, 0, |_| None);
        assert!(layers.len() > 3);
        assert!(comp.render(&layers, Target::Program).is_some());
    }

    /// Dibuja los cuatro aspectos sobre gris en `SONG_OUT`, con la carátula
    /// `SONG_COVER`: `cargo test -- --ignored draw_song_looks`.
    #[test]
    #[ignore]
    fn draw_song_looks() {
        let (Ok(out), Ok(cover)) = (std::env::var("SONG_OUT"), std::env::var("SONG_COVER")) else { return };
        let cover = crate::engine::now_playing::cover(&std::fs::read(cover).unwrap()).map(Arc::new);
        let clock = Instant::now() + Duration::from_secs(1000);
        for look in SongLook::ALL {
            for (name, title, cover) in [("corto", "Titi Me Preguntó", &cover), ("largo", "Un título bastante más largo que no cabe en la tarjeta", &None)] {
                let song = Song { artist: "Bad Bunny".into(), cover: cover.clone(), ..song(1, title, clock) };
                let style = SongStyle::default().with_look(look);
                let mut scene = Scene::new("x");
                scene.sources.push(Source::new("fondo", SourceKind::Color { rgb: 0x5A6A58 }, (1920, 1080)));
                scene.sources.push(Source::new("c", SourceKind::NowPlaying(style), (1920, 1080)));
                let mut comp = compositor();
                comp.set_clock(clock + Duration::from_secs(5));
                comp.update_songs(&Arc::new(vec![song]), false);
                let layers = comp.compose_at(&scene, 0, |_| None);
                let frame = comp.render(&layers, Target::Preview(1920, 1080)).unwrap();
                let path = format!("{out}/{look:?}-{name}.png");
                platform::wic::write_png(&path, 1920, 1080, &super::super::to_bgra(&frame).unwrap()).unwrap();
            }
        }
    }
}
