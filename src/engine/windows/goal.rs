//! Fuente «Meta»: el fondo y los textos se dibujan al cambiar; lo que avanza es
//! una capa suelta entre los dos.

use super::chat::Card;
use super::chat_feed::Logos;
use super::now_playing::{fitted, font, raster};
use super::{Compositor, Content, FULL_REGION, Fx, Layer, Raster, Shape};
use crate::config::{GoalLook, GoalStyle, GoalTitle, Platform, Source};
use platform::text::Rect;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Lo que tarda la barra en llegar a su sitio.
const MOVE: Duration = Duration::from_millis(900);

/// El color de cada marca, para su barra.
fn brand(platform: Platform, other: u32) -> u32 {
    match platform {
        Platform::Twitch => 0x9146FF,
        Platform::YouTube => 0xFF0033,
        Platform::Kick => 0x53FC18,
        _ => other,
    }
}

/// Una fuente «Meta» dibujada.
pub(super) struct Bar {
    style: GoalStyle,
    width: f32,
    base: Arc<Raster>,
    texts: Arc<Raster>,
    track: Rect,
    /// Desde dónde, hasta dónde y desde cuándo.
    from: f32,
    to: f32,
    since: Instant,
    /// Lo último compuesto, en píxeles.
    drawn: u32,
}

impl Bar {
    fn part(&self, clock: Instant) -> f32 {
        let t = (clock.saturating_duration_since(self.since).as_secs_f32() / MOVE.as_secs_f32()).min(1.0);
        self.from + (self.to - self.from) * (1.0 - (1.0 - t).powi(3))
    }

    fn pixels(&self, clock: Instant) -> u32 {
        (self.part(clock) * self.track.w * 2.0) as u32
    }
}

impl Compositor {
    /// ¿Se está moviendo alguna barra? Entonces hay que componer otra vez.
    pub fn goals_moving(&self) -> bool {
        self.goals.values().any(|bar| bar.pixels(self.clock) != bar.drawn)
    }

    pub(super) fn compose_goal(&mut self, source: &Source, style: &GoalStyle, layers: &mut Vec<Layer>) {
        self.note_size(source.id, (source.w, source.h));
        let (clock, width) = (self.clock, source.w.max(style.size * 4.0).round());
        let old = self.goals.get(&source.id);
        if old.is_none_or(|bar| bar.style != *style || bar.width != width) {
            let (base, texts, track) = match draw(style, width) {
                Ok(drawn) => drawn,
                Err(e) => {
                    log::warn!("No se puede dibujar la meta: {e}");
                    return;
                }
            };
            let to = style.part();
            let (from, since) = match old {
                Some(bar) if bar.to == to => (bar.from, bar.since),
                Some(bar) => (bar.part(clock), clock),
                None => (to, clock),
            };
            self.goals.insert(source.id, Bar { style: style.clone(), width, base, texts, track, from, to, since, drawn: 0 });
        }
        let Some(bar) = self.goals.get_mut(&source.id) else { return };
        bar.drawn = bar.pixels(clock);
        let (iw, ih) = (bar.base.width as f32, bar.base.height as f32);
        let fit = (source.w / iw).min(source.h / ih);
        let (w, h) = (iw * fit, ih * fit);
        let (x, y) = (source.x + (source.w - w) / 2.0, source.y + (source.h - h) / 2.0);
        let layer = |content, (x, y, w, h), fx| Layer { content, x, y, w, h, opacity: source.opacity, region: FULL_REGION, fx };
        layers.push(layer(Content::Raster(bar.base.clone()), (x, y, w, h), Fx::default()));
        let part = bar.part(clock);
        if part > 0.0 {
            let tall = bar.track.h * fit;
            // Nunca más corta que redonda: con menos no se ve una barra.
            let wide = (bar.track.w * part * fit).max(tall.min(bar.track.w * fit));
            let radius = if style.look == GoalLook::Bar { style.radius * fit } else { tall };
            let shape = Shape { w: wide, h: tall, radius: radius.min(tall / 2.0), border: 0.0, border_rgb: 0 };
            let at = (x + bar.track.x * fit, y + bar.track.y * fit, wide, tall);
            layers.push(layer(Content::Color(style.accent), at, Fx { shape: Some(shape), ..Fx::default() }));
        }
        layers.push(layer(Content::Raster(bar.texts.clone()), (x, y, w, h), Fx::default()));
    }
}

/// Dónde empiezan el título y la cuenta, con lo que mide cada uno (0, si no está).
fn places(side: GoalTitle, (from, to): (f32, f32), title: f32, count: f32, gap: f32) -> (f32, f32) {
    match side {
        GoalTitle::Left => (from, to - count),
        GoalTitle::Right => (to - title, from),
        GoalTitle::Center | GoalTitle::Hidden => {
            let gap = if title > 0.0 && count > 0.0 { gap } else { 0.0 };
            let start = (from + to - title - gap - count) / 2.0;
            (start, start + title + gap)
        }
    }
}

/// El fondo, los textos y el hueco de la barra.
fn draw(style: &GoalStyle, w: f32) -> Result<(Arc<Raster>, Arc<Raster>, Rect), String> {
    let s = style.size;
    let h = style.box_size().1;
    let (title, count) = style.texts();
    let pad = (s * 0.6).round();
    let room = w - pad * 2.0;
    let only_each = style.only_each();
    let head = s * style.head();
    let count = match only_each {
        true => None,
        false => Some(fitted(&count, &font(style.font, s * 0.86, 700), style.rgb, room * 0.6).ok_or("sin cuenta")?),
    };
    let taken = count.as_ref().map_or(0.0, |count| count.w + s * 0.5);
    let title = match style.title {
        GoalTitle::Hidden => None,
        _ => fitted(&title, &font(style.font, s, 700), style.rgb, (room - taken).max(s)),
    };
    let wide = |block: Option<f32>| block.unwrap_or(0.0);
    let (title_x, count_x) = places(style.title, (pad, w - pad), wide(title.as_ref().map(|b| b.w)), wide(count.as_ref().map(|b| b.w)), s * 0.5);
    let radius = style.radius.min(h / 2.0);
    let (track, middle) = match style.look {
        GoalLook::Each if only_each => (Rect::new(pad, 0.0, 0.0, 0.0), (s * 0.35 + head) / 2.0),
        GoalLook::Card | GoalLook::Platforms | GoalLook::Each => {
            let tall = (s * 0.42).round().max(3.0);
            // Con filas debajo, la barra del total se queda donde en la tarjeta.
            let track = Rect::new(pad, head.round() - (s * 0.55).round() - tall, room, tall);
            (track, (s * 0.35 + track.y) / 2.0)
        }
        GoalLook::Bar => (Rect::new(0.0, 0.0, w, h), h / 2.0),
    };
    let mut fills = vec![(Rect::new(0.0, 0.0, w, h), style.bg_rgb, style.bg_opacity, radius)];
    if style.look != GoalLook::Bar && !only_each {
        fills.push((track, style.rgb, 0.2, track.h / 2.0));
    }
    let mut images = Vec::new();
    let mut texts = Vec::new();
    let rows = style.rows();
    let small = font(style.font, s * 0.76, 700);
    let labels: Vec<_> = rows.iter().map(|(_, now, goal)| fitted(&format!("{now:.0} / {goal:.0}"), &small, style.rgb, room * 0.5)).collect();
    let column = labels.iter().flatten().map(|label| label.w).fold(0.0, f32::max);
    let mut logos = Logos::default();
    for (ix, ((platform, now, goal), label)) in rows.into_iter().zip(labels).enumerate() {
        let middle = head + (ix as f32 + 0.5) * s * 1.5;
        let logo = (s * 1.05).round();
        if let Some(image) = logos.get(platform) {
            images.push((image, Rect::new(pad, (middle - logo / 2.0).round(), logo, logo), 0.0));
        }
        let (x, tall) = (pad + logo + (s * 0.5).round(), (s * 0.3).round().max(3.0));
        let wide = (w - pad - column - s * 0.6 - x).max(tall).round();
        let y = (middle - tall / 2.0).round();
        fills.push((Rect::new(x, y, wide, tall), style.rgb, 0.2, tall / 2.0));
        let part = (now / goal).clamp(0.0, 1.0) as f32;
        if part > 0.0 {
            fills.push((Rect::new(x, y, (wide * part).max(tall), tall), brand(platform, style.accent), 1.0, tall / 2.0));
        }
        texts.extend(label.map(|label| {
            let at = ((w - pad - label.w).round(), (middle - label.h / 2.0).round());
            (label, at.0, at.1)
        }));
    }
    let card = |fills, images, texts, shadow| Card { size: (w, h), fills, backdrop: None, images, texts, shadow };
    let base = card(fills, images, Vec::new(), 0.0).draw()?;
    let top = |tall: f32| (middle - tall / 2.0).round();
    texts.extend(count.map(|count| {
        let y = top(count.h);
        (count, count_x.round(), y)
    }));
    texts.extend(title.map(|title| {
        let y = top(title.h);
        (title, title_x.round(), y)
    }));
    let shadow = if style.look == GoalLook::Bar || style.bg_opacity < 0.3 { (s * 0.12).max(2.0) } else { 0.0 };
    Ok((raster(base), raster(card(Vec::new(), Vec::new(), texts, shadow).draw()?), track))
}

#[cfg(test)]
mod tests {
    use super::super::MetalResources;
    use super::*;
    use crate::config::{Scene, SourceKind};

    #[test]
    fn the_title_goes_where_it_is_asked() {
        let at = |side, title, count| places(side, (10.0, 210.0), title, count, 10.0);
        assert_eq!(at(GoalTitle::Left, 60.0, 30.0), (10.0, 180.0));
        assert_eq!(at(GoalTitle::Right, 60.0, 30.0), (150.0, 10.0));
        assert_eq!(at(GoalTitle::Center, 60.0, 30.0), (60.0, 130.0), "juntos y en el centro");
        assert_eq!(at(GoalTitle::Center, 60.0, 0.0).0, 80.0, "sin cuenta, el título solo");
        assert_eq!(at(GoalTitle::Hidden, 0.0, 30.0).1, 95.0, "sin título, la cuenta sola");
        for title in GoalTitle::ALL {
            for look in [GoalLook::Card, GoalLook::Bar] {
                draw(&GoalStyle { look, title, ..GoalStyle::default() }, 540.0).unwrap();
            }
        }
    }

    #[test]
    fn the_bar_moves_to_its_place_and_stops() {
        let mut comp = Compositor::new(MetalResources::prepare().unwrap());
        comp.set_canvas(1920, 1080);
        let start = Instant::now() + Duration::from_secs(1000);
        for look in [GoalLook::Card, GoalLook::Bar, GoalLook::Platforms] {
            comp.goals.clear();
            let style = GoalStyle { look, goal: 50.0, now: 10.0, ..GoalStyle::default() };
            let mut scene = Scene::new("Prueba");
            scene.sources.push(Source::new("Meta", SourceKind::Goal(style.clone()), (1920, 1080)));
            let filled = |layers: &[Layer]| layers[1].w;
            comp.set_clock(start);
            let layers = comp.compose_at(&scene, 0, |_| None);
            assert_eq!(layers.len(), 3, "fondo, barra y textos");
            let first = filled(&layers);
            assert!(!comp.goals_moving(), "recién puesta está en su sitio");
            let kind = SourceKind::Goal(GoalStyle { now: 60.0, ..style });
            scene.sources[0].kind = kind;
            assert_eq!(filled(&comp.compose_at(&scene, 0, |_| None)), first, "sale de donde estaba");
            comp.set_clock(start + MOVE / 2);
            assert!(comp.goals_moving());
            let half = filled(&comp.compose_at(&scene, 0, |_| None));
            comp.set_clock(start + MOVE * 2);
            assert!(comp.goals_moving());
            let full = filled(&comp.compose_at(&scene, 0, |_| None));
            assert!(first < half && half < full, "{first} {half} {full}");
            assert!((full - comp.goals[&scene.sources[0].id].track.w).abs() < 1.0, "pasada la meta, llena");
            comp.set_clock(start + MOVE * 3);
            assert!(!comp.goals_moving());
        }
    }
}
