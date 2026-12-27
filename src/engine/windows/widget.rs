//! Fuente «Animación» (ver `crate::widgets`). Lo quieto se dibuja al cambiar; lo
//! que se mueve son capas sueltas, salvo la ruleta, que se gira en la CPU sólo
//! mientras da vueltas.

use super::chat::{Block, Card, block, wrap_lines};
use super::chat_feed::Logos;
use super::now_playing::{fitted, font, raster};
use super::{Compositor, Content, FULL_REGION, Fx, Layer, Raster, Shape};
use crate::config::Source;
use crate::widgets::{CAPTION_STAYS, Live, SPIN, SPIN_RESULT, WidgetKind, WidgetStyle, sample};
use platform::text::Rect;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Lo que tarda una barra en llegar a su sitio.
const MOVE: Duration = Duration::from_millis(700);
/// Vueltas completas antes de pararse.
const TURNS: f32 = 6.0;
/// La ruleta no se dibuja mayor: girarla cuesta según su tamaño.
const MAX_WHEEL: f32 = 620.0;
const MAX_STRIP: f32 = 12_000.0;
/// Lo que se ve un GIF, por lo menos, y una imagen quieta.
const REACTION: Duration = Duration::from_secs(5);
const COLORS: [u32; 8] = [0x378ADD, 0x1D9E75, 0xE5484D, 0xF5A524, 0x8E4EC6, 0x0E7C86, 0xD6409F, 0x4B5CC4];

struct Bar {
    at: Rect,
    strong: bool,
    from: f32,
    to: f32,
}

enum Drawn {
    /// Fondo, barras y textos.
    Panel { base: Arc<Raster>, texts: Arc<Raster>, bars: Vec<Bar>, since: Instant },
    Wheel { disc: Raster, pointer: Arc<Raster>, label: Option<Arc<Raster>>, turned: Option<(f32, Arc<Raster>)> },
    /// Una tira que sube.
    Strip(Arc<Raster>),
    Frames(Vec<(Arc<Raster>, Duration)>),
}

/// Una animación dibujada.
pub(super) struct Shown {
    style: WidgetStyle,
    size: (f32, f32),
    born: Instant,
    drawn: Option<Drawn>,
    /// Lo último compuesto: si no cambia, no hace falta componer otra vez.
    look: u64,
}

/// ¿Está a la vista? La ruleta y los subtítulos se van solos.
fn visible(style: &WidgetStyle, live: bool, clock: Instant) -> bool {
    let age = || style.live.since.map_or(Duration::MAX, |since| clock.saturating_duration_since(since));
    match style.kind {
        _ if !live => true,
        WidgetKind::Wheel => !style.hide || (style.live.on && age() < SPIN + SPIN_RESULT),
        WidgetKind::Vote => style.live.on,
        WidgetKind::Captions => style.live.on && age() < CAPTION_STAYS,
        WidgetKind::Reaction => style.live.on && age() < reaction_time(&style.live),
        _ => style.live.on,
    }
}

/// Un GIF corto se repite; uno largo se ve entero.
fn reaction_time(live: &Live) -> Duration {
    live.image.as_ref().map_or(Duration::ZERO, |p| p.0.iter().map(|f| f.stays).sum::<Duration>().clamp(REACTION, REACTION * 3))
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(4)
}

/// Cuánto ha girado, en vueltas: 0 es la primera opción empezando arriba.
fn turn(style: &WidgetStyle, clock: Instant) -> f32 {
    let Some(since) = style.live.since else { return 0.0 };
    let count = style.live.rows.len().max(1) as f32;
    // La flecha está arriba: el centro de la opción tiene que quedar ahí.
    let end = TURNS - (style.live.pick as f32 + 0.5) / count;
    end * ease(clock.saturating_duration_since(since).as_secs_f32() / SPIN.as_secs_f32())
}

impl Shown {
    fn look(&self, live: bool, clock: Instant) -> u64 {
        if !visible(&self.style, live, clock) {
            return 0;
        }
        1 + match &self.drawn {
            Some(Drawn::Panel { bars, since, .. }) => {
                let t = ease(clock.saturating_duration_since(*since).as_secs_f32() / MOVE.as_secs_f32());
                bars.iter().map(|b| ((b.from + (b.to - b.from) * t) * b.at.w * 2.0) as u64).fold(0, |a, b| a * 7919 + b)
            }
            Some(Drawn::Wheel { .. }) => {
                let done = self.style.live.since.is_some_and(|s| clock.saturating_duration_since(s) >= SPIN);
                (turn(&self.style, clock) * 2000.0) as u64 * 2 + u64::from(done)
            }
            Some(Drawn::Strip(strip)) => scroll(&self.style, strip, self.size, clock.saturating_duration_since(self.born)) as u64,
            Some(Drawn::Frames(frames)) => frame_at(frames, &self.style, clock) as u64,
            None => 0,
        }
    }
}

/// Píxeles de la tira que ya pasaron; al acabar vuelve a empezar.
fn scroll(style: &WidgetStyle, strip: &Raster, size: (f32, f32), elapsed: Duration) -> f32 {
    let travel = strip.height as f32 + size.1;
    let secs = style.secs.max(1) as f32;
    (elapsed.as_secs_f32() % (secs + 1.5) / secs).min(1.0) * travel
}

fn frame_at(frames: &[(Arc<Raster>, Duration)], style: &WidgetStyle, clock: Instant) -> usize {
    style.live.since.map_or(0, |since| frame_after(frames, clock.saturating_duration_since(since)))
}

/// El fotograma de un GIF que se repite, cuando lleva `elapsed` en marcha.
pub(super) fn frame_after(frames: &[(Arc<Raster>, Duration)], elapsed: Duration) -> usize {
    let total: Duration = frames.iter().map(|f| f.1).sum();
    if total.is_zero() {
        return 0;
    }
    let mut left = Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64);
    for (i, (_, stays)) in frames.iter().enumerate() {
        if left < *stays {
            return i;
        }
        left -= *stays;
    }
    0
}

impl Compositor {
    /// ¿Se mueve alguna animación? Entonces hay que componer otra vez.
    pub fn widgets_moving(&self) -> bool {
        self.widgets.values().any(|w| w.look(self.feed_live, self.clock) != w.look)
    }

    pub(super) fn compose_widget(&mut self, source: &Source, style: &WidgetStyle, layers: &mut Vec<Layer>) {
        self.note_size(source.id, (source.w, source.h));
        let (clock, live) = (self.clock, self.feed_live);
        let mut style = style.clone();
        // Sin emitir se enseña un ejemplo: si no, no se podría colocar.
        let empty = style.live.rows.is_empty() && style.live.since.is_none();
        if !live && (empty || !style.live.on) && style.kind != WidgetKind::Wheel {
            style.live = sample(&style);
        }
        let size = (source.w.max(40.0).round(), source.h.max(20.0).round());
        let old = self.widgets.remove(&source.id);
        let same = old.as_ref().is_some_and(|w| w.size == size && same_drawing(&w.style, &style));
        let mut shown = match old {
            Some(old) if same => Shown { style, ..old },
            old => {
                let born = old.as_ref().map_or(clock, |w| w.born);
                let mut drawn = match draw(&style, size, clock) {
                    Ok(drawn) => Some(drawn),
                    Err(e) => {
                        log::warn!("No se puede dibujar «{}»: {e}", style.kind.label());
                        None
                    }
                };
                // Las barras salen de donde estaban.
                if let (Some(Drawn::Panel { bars, .. }), Some(Drawn::Panel { bars: before, since, .. })) =
                    (&mut drawn, old.as_ref().and_then(|w| w.drawn.as_ref()))
                {
                    let t = ease(clock.saturating_duration_since(*since).as_secs_f32() / MOVE.as_secs_f32());
                    bars.iter_mut().zip(before).for_each(|(b, old)| b.from = old.from + (old.to - old.from) * t);
                }
                Shown { style, size, born, drawn, look: 0 }
            }
        };
        shown.look = shown.look(live, clock);
        if visible(&shown.style, live, clock) {
            place(&mut shown, source, clock, layers);
        }
        self.widgets.insert(source.id, shown);
    }
}

/// ¿Da el mismo dibujo? Lo que sólo cambia el movimiento no obliga a repetirlo.
fn same_drawing(a: &WidgetStyle, b: &WidgetStyle) -> bool {
    let still = |s: &WidgetStyle| {
        let mut s = s.clone();
        s.live.since = None;
        if s.kind != WidgetKind::Wheel {
            s.live.on = false;
        }
        s.hide = false;
        s.secs = 0;
        s
    };
    still(a) == still(b)
}

fn place(shown: &mut Shown, source: &Source, clock: Instant, layers: &mut Vec<Layer>) {
    let style = &shown.style;
    let layer = |content, (x, y, w, h): (f32, f32, f32, f32), opacity: f32, region, fx| Layer {
        content,
        x,
        y,
        w,
        h,
        opacity: source.opacity * opacity,
        region,
        fx,
    };
    match &mut shown.drawn {
        None => {}
        Some(Drawn::Panel { base, texts, bars, since }) => {
            let (iw, ih) = (base.width as f32, base.height as f32);
            let fit = (source.w / iw).min(source.h / ih).min(1.0);
            let (w, h) = (iw * fit, ih * fit);
            // Los subtítulos crecen hacia arriba; lo demás, desde arriba.
            let drop = if style.kind == WidgetKind::Captions { source.h - h } else { 0.0 };
            let (x, y) = (source.x + (source.w - w) / 2.0, source.y + drop);
            layers.push(layer(Content::Raster(base.clone()), (x, y, w, h), 1.0, FULL_REGION, Fx::default()));
            let t = ease(clock.saturating_duration_since(*since).as_secs_f32() / MOVE.as_secs_f32());
            for bar in bars.iter() {
                let part = bar.from + (bar.to - bar.from) * t;
                if part <= 0.0 {
                    continue;
                }
                let tall = bar.at.h * fit;
                let wide = (bar.at.w * part * fit).max(tall.min(bar.at.w * fit));
                let radius = (style.radius * 0.5 * fit).min(tall / 2.0);
                let shape = Shape { w: wide, h: tall, radius, border: 0.0, border_rgb: 0 };
                let at = (x + bar.at.x * fit, y + bar.at.y * fit, wide, tall);
                let strength = if bar.strong { 0.95 } else { 0.5 };
                layers.push(layer(Content::Color(style.accent), at, strength, FULL_REGION, Fx { shape: Some(shape), ..Fx::default() }));
            }
            layers.push(layer(Content::Raster(texts.clone()), (x, y, w, h), 1.0, FULL_REGION, Fx::default()));
        }
        Some(Drawn::Wheel { disc, pointer, label, turned }) => {
            let angle = turn(style, clock);
            let fresh = turned.as_ref().is_some_and(|(at, _)| (at - angle).abs() < 0.0001);
            if !fresh {
                *turned = Some((angle, Arc::new(rotate(disc, angle))));
            }
            let Some((_, wheel)) = turned else { return };
            let side = source.w.min(source.h - style.size * 2.4).max(20.0);
            let (x, y) = (source.x + (source.w - side) / 2.0, source.y + style.size * 0.5);
            layers.push(layer(Content::Raster(wheel.clone()), (x, y, side, side), 1.0, FULL_REGION, Fx::default()));
            let mark = style.size * 1.3;
            let at = (source.x + (source.w - mark) / 2.0, source.y, mark, mark);
            layers.push(layer(Content::Raster(pointer.clone()), at, 1.0, FULL_REGION, Fx::default()));
            let done = style.live.since.is_some_and(|s| clock.saturating_duration_since(s) >= SPIN);
            if let Some(label) = label.as_ref().filter(|_| done) {
                let (lw, lh) = (label.width as f32, label.height as f32);
                let fit = (source.w / lw).min(1.0);
                let at = (source.x + (source.w - lw * fit) / 2.0, source.y + source.h - lh * fit, lw * fit, lh * fit);
                layers.push(layer(Content::Raster(label.clone()), at, 1.0, FULL_REGION, Fx::default()));
            }
        }
        Some(Drawn::Strip(strip)) => {
            if style.bg_opacity > 0.0 {
                let at = (source.x, source.y, source.w, source.h);
                layers.push(layer(Content::Color(style.bg_rgb), at, style.bg_opacity, FULL_REGION, Fx::default()));
            }
            let total = strip.height as f32;
            // La parte de la tira que pasa por la caja.
            let gone = scroll(style, strip, shown.size, clock.saturating_duration_since(shown.born));
            let (top, bottom) = ((gone - source.h).max(0.0), gone.min(total));
            if bottom - top >= 1.0 {
                let y = source.y + source.h - gone + top;
                let region = [0.0, top / total, 1.0, bottom / total];
                layers.push(layer(Content::Raster(strip.clone()), (source.x, y, source.w, bottom - top), 1.0, region, Fx::default()));
            }
        }
        Some(Drawn::Frames(frames)) => {
            let Some((image, _)) = frames.get(frame_at(frames, style, clock)) else { return };
            let (iw, ih) = (image.width as f32, image.height as f32);
            let fit = (source.w / iw).min(source.h / ih);
            let (w, h) = (iw * fit, ih * fit);
            let at = (source.x + (source.w - w) / 2.0, source.y + (source.h - h) / 2.0, w, h);
            let age = style.live.since.map_or(1.0, |s| clock.saturating_duration_since(s).as_secs_f32() * 5.0);
            layers.push(layer(Content::Raster(image.clone()), at, age.min(1.0), FULL_REGION, Fx::default()));
        }
    }
}

fn draw(style: &WidgetStyle, size: (f32, f32), clock: Instant) -> Result<Drawn, String> {
    match style.kind {
        WidgetKind::Wheel => wheel(style, size),
        WidgetKind::Credits => credits(style, size.0).map(Drawn::Strip),
        WidgetKind::Captions => captions(style, size.0, clock),
        WidgetKind::Viewers => viewers(style, clock),
        WidgetKind::Reaction => match &style.live.image {
            Some(picture) => Ok(Drawn::Frames(
                picture
                    .0
                    .iter()
                    .map(|f| (Arc::new(Raster { width: f.width as usize, height: f.height as usize, data: f.data.clone() }), f.stays))
                    .collect(),
            )),
            // El hueco donde saldrá.
            None => notice(style, size),
        },
        _ => panel(style, size.0, clock),
    }
}

fn notice(style: &WidgetStyle, (w, h): (f32, f32)) -> Result<Drawn, String> {
    let text = fitted(style.kind.label(), &font(style.font, style.size, 600), style.rgb, w * 0.9).ok_or("sin texto")?;
    let at = (((w - text.w) / 2.0).round(), ((h - text.h) / 2.0).round());
    let fills = vec![(Rect::new(0.0, 0.0, w, h), style.bg_rgb, 0.5, style.radius)];
    let card = Card { size: (w, h), fills, backdrop: None, images: Vec::new(), texts: vec![(text, at.0, at.1)], shadow: 0.0 };
    Ok(Drawn::Frames(vec![(raster(card.draw()?), Duration::ZERO)]))
}

/// El título y una fila por cada cosa, con su barra detrás.
fn panel(style: &WidgetStyle, w: f32, clock: Instant) -> Result<Drawn, String> {
    let s = style.size;
    let pad = (s * 0.6).round();
    let room = (w - pad * 2.0).max(s * 2.0);
    let (tall, gap) = ((s * 1.4).round(), (s * 0.25).round());
    let title = fitted(&style.live.title, &font(style.font, s * 0.9, 700), style.accent_or_text(), room);
    let mut y = pad;
    let mut texts: Vec<(Block, f32, f32)> = Vec::new();
    if let Some(title) = title {
        let h = title.h.ceil();
        texts.push((title, pad, y.round()));
        y += h + (s * 0.3).round();
    }
    let (mut bars, mut slots) = (Vec::new(), Vec::new());
    for row in &style.live.rows {
        let at = Rect::new(pad, y.round(), room, tall);
        let inset = (s * 0.4).round();
        let value = fitted(&row.value, &font(style.font, s * 0.8, 700), style.rgb, room * 0.5);
        let taken = value.as_ref().map_or(0.0, |v| v.w + inset);
        let weight = if row.strong { 700 } else { 600 };
        let name = fitted(&row.name, &font(style.font, s * 0.8, weight), style.rgb, (room - inset * 2.0 - taken).max(s));
        let middle = |b: &Block| (y + (tall - b.h) / 2.0).round();
        if let Some(value) = value {
            let top = middle(&value);
            let left = (pad + room - inset - value.w).round();
            texts.push((value, left, top));
        }
        if let Some(name) = name {
            let top = middle(&name);
            texts.push((name, pad + inset, top));
        }
        slots.push((Rect::new(at.x, at.y, at.w, at.h), style.rgb, 0.1, (style.radius * 0.5).min(tall / 2.0)));
        bars.push(Bar { at, strong: row.strong, from: row.part, to: row.part });
        y += tall + gap;
    }
    let h = (y - if style.live.rows.is_empty() { 0.0 } else { gap } + pad).ceil();
    let mut fills = vec![(Rect::new(0.0, 0.0, w, h), style.bg_rgb, style.bg_opacity, style.radius.min(h / 2.0))];
    fills.extend(slots);
    let card = |fills, texts, shadow| Card { size: (w, h), fills, backdrop: None, images: Vec::new(), texts, shadow };
    let shadow = if style.bg_opacity < 0.3 { (s * 0.12).max(2.0) } else { 0.0 };
    Ok(Drawn::Panel { base: raster(card(fills, Vec::new(), 0.0).draw()?), texts: raster(card(Vec::new(), texts, shadow).draw()?), bars, since: clock })
}

impl WidgetStyle {
    /// El título de una votación es una pregunta: se lee mejor en blanco.
    fn accent_or_text(&self) -> u32 {
        if self.kind == WidgetKind::Vote { self.rgb } else { self.accent }
    }
}

/// En una línea: el logo y los espectadores de cada plataforma y, tras una raya, la suma.
fn viewers(style: &WidgetStyle, clock: Instant) -> Result<Drawn, String> {
    let s = style.size;
    let (pad, near, far) = ((s * 0.7).round(), (s * 0.35).round(), (s * 0.9).round());
    let (h, logo) = ((s * 1.9).round(), (s * 1.15).round());
    let middle = |tall: f32| ((h - tall) / 2.0).round();
    let face = font(style.font, s, 700);
    let mut logos = Logos::default();
    let (mut x, mut fills, mut images, mut texts) = (pad, Vec::new(), Vec::new(), Vec::new());
    for (i, row) in style.live.rows.iter().enumerate() {
        if i > 0 {
            x += far;
        }
        if let Some(platform) = row.platform {
            if let Some(image) = logos.get(platform) {
                images.push((image, Rect::new(x, middle(logo), logo, logo), 0.0));
            }
            x += logo + near;
        } else if i > 0 {
            let line = (s * 0.07).round().max(1.0);
            fills.push((Rect::new((x - far / 2.0).round(), middle(s), line, s), style.rgb, 0.3, 0.0));
        }
        for (text, rgb) in [(&row.name, style.accent), (&row.value, style.rgb)] {
            let Some(text) = fitted(text, &face, rgb, s * 12.0) else { continue };
            let (wide, top) = (text.w.ceil(), middle(text.h));
            texts.push((text, x, top));
            x += wide + near;
        }
        x -= near;
    }
    let size = ((x + pad).ceil(), h);
    fills.insert(0, (Rect::new(0.0, 0.0, size.0, h), style.bg_rgb, style.bg_opacity, style.radius.min(h / 2.0)));
    let card = |fills, images, texts, shadow| Card { size, fills, backdrop: None, images, texts, shadow };
    let shadow = if style.bg_opacity < 0.3 { (s * 0.12).max(2.0) } else { 0.0 };
    Ok(Drawn::Panel {
        base: raster(card(fills, images, Vec::new(), shadow).draw()?),
        texts: raster(card(Vec::new(), Vec::new(), texts, shadow).draw()?),
        bars: Vec::new(),
        since: clock,
    })
}

/// Las dos últimas líneas de lo que se dice, centradas.
fn captions(style: &WidgetStyle, w: f32, clock: Instant) -> Result<Drawn, String> {
    let s = style.size;
    let face = font(style.font, s, 600);
    let pad = (s * 0.5).round();
    let measure = |text: &str| block(text, &face, style.rgb).map_or(0.0, |b| b.w);
    let lines = wrap_lines(&style.live.title, (w - pad * 2.0).max(s * 2.0), measure);
    let lines: Vec<Block> = lines.iter().rev().take(2).rev().filter_map(|l| block(l, &face, style.rgb)).collect();
    let wide = lines.iter().map(|l| l.w).fold(1.0, f32::max) + pad * 2.0;
    let (mut y, mut texts) = ((pad * 0.6).round(), Vec::new());
    for line in lines {
        let (left, h) = (((wide - line.w) / 2.0).round(), line.h.ceil());
        texts.push((line, left, y));
        y += h;
    }
    let size = (wide.ceil(), (y + pad * 0.6).ceil());
    let fills = vec![(Rect::new(0.0, 0.0, size.0, size.1), style.bg_rgb, style.bg_opacity, style.radius.min(size.1 / 2.0))];
    let card = |fills, texts, shadow| Card { size, fills, backdrop: None, images: Vec::new(), texts, shadow };
    let shadow = if style.bg_opacity < 0.3 { (s * 0.14).max(2.0) } else { 0.0 };
    Ok(Drawn::Panel {
        base: raster(card(fills, Vec::new(), 0.0).draw()?),
        texts: raster(card(Vec::new(), texts, shadow).draw()?),
        bars: Vec::new(),
        since: clock,
    })
}

fn credits(style: &WidgetStyle, w: f32) -> Result<Arc<Raster>, String> {
    let s = style.size;
    let (mut y, mut texts) = (s, Vec::new());
    let mut add = |text: &str, size: f32, weight: i32, rgb: u32, before: f32| {
        let Some(line) = fitted(text, &font(style.font, size, weight), rgb, w * 0.96) else { return };
        let h = line.h.ceil();
        if y + before + h + s * 4.0 > MAX_STRIP {
            return;
        }
        y += before;
        let left = ((w - line.w) / 2.0).round();
        texts.push((line, left, y.round()));
        y += h;
    };
    add(&style.live.title, s * 1.5, 800, style.rgb, 0.0);
    for row in &style.live.rows {
        if row.strong {
            add(&row.name, s * 0.8, 700, style.accent, s * 1.2);
        } else {
            add(&row.name, s, 600, style.rgb, s * 0.15);
        }
    }
    for line in style.text.lines() {
        add(line.trim(), s * 1.4, 800, style.rgb, s * 1.6);
    }
    let size = (w, (y + s).ceil());
    let shadow = if style.bg_opacity < 0.3 { (s * 0.12).max(2.0) } else { 0.0 };
    // El primer relleno es el fondo: aquí no hay ninguno.
    let fills = vec![(Rect::new(0.0, 0.0, size.0, size.1), 0, 0.0, 0.0)];
    Ok(raster(Card { size, fills, backdrop: None, images: Vec::new(), texts, shadow }.draw()?))
}

fn text_raster(text: Block, pad: f32, fill: Option<(u32, f32, f32)>) -> Result<Raster, String> {
    let size = ((text.w + pad * 2.0).ceil(), (text.h + pad).ceil());
    let (rgb, alpha, radius) = fill.unwrap_or((0, 0.0, 0.0));
    let fills = vec![(Rect::new(0.0, 0.0, size.0, size.1), rgb, alpha, radius.min(size.1 / 2.0))];
    let image = Card { size, fills, backdrop: None, images: Vec::new(), texts: vec![(text, pad, pad / 2.0)], shadow: 0.0 }.draw()?;
    Ok(Raster { width: image.width as usize, height: image.height as usize, data: image.data })
}

fn wheel(style: &WidgetStyle, (w, h): (f32, f32)) -> Result<Drawn, String> {
    let s = style.size;
    let side = w.min(h - s * 2.4).clamp(40.0, MAX_WHEEL).round();
    let count = style.live.rows.len();
    if count == 0 {
        return Err("sin opciones".into());
    }
    let radius = side / 2.0;
    let share = TAU / count as f32;
    // El texto cabe en su porción: con muchas opciones, más pequeño.
    let size = (radius * share * 0.5).min(radius * 0.15).clamp(8.0, 60.0);
    // Y, si algún nombre es largo, también, antes que cortarlo.
    let longest = style.live.rows.iter().map(|r| r.name.chars().count()).max().unwrap_or(1).max(1) as f32;
    let size = size.min((radius * 0.76 / (longest * 0.6)).max(size * 0.55)).max(8.0);
    let mut labels = Vec::new();
    for row in &style.live.rows {
        labels.push(match fitted(&row.name, &font(style.font, size, 700), 0xFFFFFF, radius * 0.76) {
            Some(text) => Some(text_raster(text, 2.0, None)?),
            None => None,
        });
    }
    let n = side as usize;
    let mut data = vec![0u8; n * n * 4];
    for (i, pixel) in data.chunks_exact_mut(4).enumerate() {
        let (px, py) = ((i % n) as f32 + 0.5 - radius, (i / n) as f32 + 0.5 - radius);
        let far = px.hypot(py);
        let edge = (radius - far).clamp(0.0, 1.0);
        if edge <= 0.0 {
            continue;
        }
        // 0 arriba, en el sentido de las agujas del reloj.
        let angle = px.atan2(-py).rem_euclid(TAU);
        let slice = ((angle / share) as usize).min(count - 1);
        let color = if slice == count - 1 && count % COLORS.len() == 1 && count > 1 { COLORS[3] } else { COLORS[slice % COLORS.len()] };
        let mut rgb = [16, 8, 0].map(|shift| (color >> shift & 0xFF) as f32);
        // Borde claro y una línea fina entre porciones.
        let off = (angle - slice as f32 * share).min((slice + 1) as f32 * share - angle) * far;
        let line = if count > 1 { (1.5 - off).clamp(0.0, 1.0) * 0.8 } else { 0.0 };
        let rim = (far - (radius - 6.0)).clamp(0.0, 1.0);
        let light = line.max(rim);
        rgb.iter_mut().for_each(|c| *c += (255.0 - *c) * light);
        // El nombre va del centro hacia fuera, por el medio de su porción.
        if let Some(label) = &labels[slice] {
            let middle = (slice as f32 + 0.5) * share;
            let (sin, cos) = middle.sin_cos();
            let along = px * sin - py * cos;
            let across = px * cos + py * sin;
            let u = along - (radius * 0.92 - label.width as f32);
            let v = across + label.height as f32 / 2.0;
            if along > 0.0 {
                let [.., a] = texel(label, u, v);
                rgb.iter_mut().for_each(|c| *c += (255.0 - *c) * (a / 255.0));
            }
        }
        // El eje.
        let hub = (radius * 0.12 - far).clamp(0.0, 1.0);
        rgb.iter_mut().for_each(|c| *c += (250.0 - *c) * hub);
        for (out, c) in pixel.iter_mut().zip([rgb[2], rgb[1], rgb[0], 255.0]) {
            *out = (c * edge) as u8;
        }
    }
    let label = fitted(&style.live.rows[style.live.pick.min(count - 1)].name, &font(style.font, s, 700), style.rgb, w * 0.9)
        .map(|text| text_raster(text, (s * 0.5).round(), Some((style.bg_rgb, style.bg_opacity, style.radius))))
        .transpose()?
        .map(Arc::new);
    Ok(Drawn::Wheel { disc: Raster { width: n, height: n, data }, pointer: Arc::new(pointer((s * 1.3).round().max(8.0) as usize)), label, turned: None })
}

/// La flecha que señala la opción: un triángulo blanco hacia abajo, con borde.
fn pointer(n: usize) -> Raster {
    let size = n as f32;
    let data = (0..n * n)
        .flat_map(|i| {
            let (x, y) = ((i % n) as f32 + 0.5, (i / n) as f32 + 0.5);
            let inside = |inset: f32| {
                let half = (size / 2.0 - inset * 1.6) * (1.0 - (y - inset) / (size - inset * 3.0));
                (half - (x - size / 2.0).abs()).min(y - inset).clamp(0.0, 1.0)
            };
            let (edge, fill) = (inside(0.0), inside(size * 0.08));
            let c = (20.0 + 235.0 * fill) * edge;
            [c as u8, c as u8, c as u8, (edge * 255.0) as u8]
        })
        .collect();
    Raster { width: n, height: n, data }
}

/// El color en (u, v), suavizado; fuera, transparente.
fn texel(image: &Raster, u: f32, v: f32) -> [f32; 4] {
    let (u, v) = (u - 0.5, v - 0.5);
    let (x, y) = (u.floor(), v.floor());
    let (fx, fy) = (u - x, v - y);
    let at = |x: f32, y: f32| -> [f32; 4] {
        if x < 0.0 || y < 0.0 || x >= image.width as f32 || y >= image.height as f32 {
            return [0.0; 4];
        }
        let i = (y as usize * image.width + x as usize) * 4;
        [0, 1, 2, 3].map(|c| f32::from(image.data[i + c]))
    };
    let (a, b, c, d) = (at(x, y), at(x + 1.0, y), at(x, y + 1.0), at(x + 1.0, y + 1.0));
    [0, 1, 2, 3].map(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}

/// `disc` girado `turns` vueltas en el sentido de las agujas del reloj.
fn rotate(disc: &Raster, turns: f32) -> Raster {
    let n = disc.width;
    let middle = n as f32 / 2.0;
    let (sin, cos) = (turns.fract() * TAU).sin_cos();
    let mut data = vec![0u8; n * n * 4];
    for (i, pixel) in data.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i % n) as f32 + 0.5 - middle, (i / n) as f32 + 0.5 - middle);
        if x * x + y * y > middle * middle {
            continue;
        }
        let color = texel(disc, x * cos + y * sin + middle, y * cos - x * sin + middle);
        pixel.iter_mut().zip(color).for_each(|(p, c)| *p = c as u8);
    }
    Raster { width: n, height: n, data }
}

#[cfg(test)]
mod tests {
    use super::super::MetalResources;
    use super::*;
    use crate::config::{Scene, SourceKind};
    use crate::widgets::{Boss, Spin, Stage};

    fn scene(style: WidgetStyle) -> Scene {
        let mut scene = Scene::new("Prueba");
        scene.sources.push(Source::new("Animación", SourceKind::Widget(style), (1920, 1080)));
        scene
    }

    fn compositor() -> (Compositor, Instant) {
        let mut comp = Compositor::new(MetalResources::prepare().unwrap());
        comp.set_canvas(1920, 1080);
        let start = Instant::now() + Duration::from_secs(1000);
        comp.set_clock(start);
        (comp, start)
    }

    #[test]
    fn every_widget_can_be_placed_before_going_live() {
        let (mut comp, _) = compositor();
        for kind in WidgetKind::ALL {
            let mut style = WidgetStyle::new(kind);
            style.live = Stage::default().live(&style, &Boss::default());
            let layers = comp.compose_at(&scene(style), 0, |_| None);
            // Los créditos entran desde abajo: al empezar todavía no se ven.
            assert!(kind == WidgetKind::Credits || !layers.is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn the_wheel_stops_at_its_option_and_goes_away() {
        let (mut comp, start) = compositor();
        comp.feed_live = true;
        for pick in 0..5u64 {
            let mut style = WidgetStyle { text: "uno\ndos\ntres\ncuatro\ncinco".into(), ..WidgetStyle::new(WidgetKind::Wheel) };
            let stage = Stage { spin: Some(Spin { since: start, roll: pick }), ..Stage::default() };
            style.live = stage.live(&style, &Boss::default());
            // La opción que queda bajo la flecha al terminar.
            let end = turn(&style, start + SPIN);
            assert_eq!(((-end).rem_euclid(1.0) * 5.0) as u64, pick);
            let scene = scene(style);
            comp.set_clock(start + SPIN / 3);
            assert_eq!(comp.compose_at(&scene, 0, |_| None).len(), 2, "aún sin resultado");
            comp.set_clock(start + SPIN / 2);
            assert!(comp.widgets_moving());
            comp.set_clock(start + SPIN + Duration::from_millis(10));
            assert_eq!(comp.compose_at(&scene, 0, |_| None).len(), 3, "con su resultado");
            comp.set_clock(start + SPIN + Duration::from_secs(1));
            assert!(!comp.widgets_moving(), "parada no gasta");
            comp.set_clock(start + SPIN + SPIN_RESULT);
            assert!(comp.widgets_moving());
            assert!(comp.compose_at(&scene, 0, |_| None).is_empty());
            comp.widgets.clear();
        }
    }

    #[test]
    fn rotating_moves_the_top_to_the_right() {
        let n = 41;
        let mut disc = Raster { width: n, height: n, data: vec![0; n * n * 4] };
        for y in 4..9 {
            for x in 18..23 {
                disc.data[(y * n + x) * 4 + 3] = 255;
            }
        }
        let turned = rotate(&disc, 0.25);
        let alpha = |x: usize, y: usize| turned.data[(y * n + x) * 4 + 3];
        assert!(alpha(34, 20) > 240 && alpha(20, 6) < 10);
    }

    #[test]
    fn credits_climb_and_captions_leave() {
        let (mut comp, start) = compositor();
        comp.feed_live = true;
        let mut style = WidgetStyle::new(WidgetKind::Credits);
        style.live = sample(&style);
        let credits = scene(style.clone());
        assert!(comp.compose_at(&credits, 0, |_| None).is_empty(), "entran desde abajo");
        let mut top = f32::MAX;
        for secs in [4, 8] {
            comp.set_clock(start + Duration::from_secs(secs));
            assert!(comp.widgets_moving());
            let layers = comp.compose_at(&credits, 0, |_| None);
            assert!(layers[0].y < top);
            top = layers[0].y;
        }
        comp.widgets.clear();
        let mut style = WidgetStyle::new(WidgetKind::Captions);
        let stage = Stage { caption: Some(("hola ".repeat(60), start)), ..Stage::default() };
        style.live = stage.live(&style, &Boss::default());
        let captions = scene(style);
        comp.set_clock(start);
        let layers = comp.compose_at(&captions, 0, |_| None);
        assert!(layers[0].h <= captions.sources[0].h, "dos líneas como mucho");
        comp.set_clock(start + CAPTION_STAYS);
        assert!(comp.compose_at(&captions, 0, |_| None).is_empty());
    }

    /// Deja las animaciones en PNG, para mirarlas: `WIDGET_DIR`.
    #[test]
    #[ignore = "escribe imágenes"]
    fn paint_them_all() {
        let dir = std::env::var("WIDGET_DIR").unwrap();
        let (mut comp, start) = compositor();
        for kind in WidgetKind::ALL {
            let mut style = WidgetStyle::new(kind);
            if kind == WidgetKind::Wheel {
                style.text = "Cambiar de arma\nSin hablar\nBailar\n10 flexiones\nOtra ronda\nElegir mapa".into();
            }
            let stage = Stage { spin: Some(Spin { since: start, roll: 3 }), ..Stage::default() };
            style.live = stage.live(&style, &Boss { name: "Valentina".into(), life: 320, full: 500 });
            let scene = scene(style);
            comp.set_clock(start);
            comp.compose_at(&scene, 0, |_| None);
            comp.set_clock(start + Duration::from_secs(14));
            let mut layers = comp.compose_at(&scene, 0, |_| None);
            let back = Layer { content: Content::Color(0x30404A), x: 0.0, y: 0.0, w: 1920.0, h: 1080.0, opacity: 1.0, region: FULL_REGION, fx: Fx::default() };
            layers.insert(0, back);
            let (w, h) = (1920, 1080);
            let mut data = vec![0; w * h * 3];
            super::super::draw(&mut data, w, h, (1920.0, 1080.0), &layers, 1.0, true);
            let bgra: Vec<u8> = data.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            platform::wic::write_png(&format!("{dir}/{kind:?}.png"), w as u32, h as u32, &bgra).unwrap();
        }
    }
}
