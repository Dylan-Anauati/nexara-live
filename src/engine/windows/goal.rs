//! Fuente «Meta»: el fondo y los textos se dibujan al cambiar; lo que avanza es
//! una capa suelta entre los dos.

use super::chat::Card;
use super::now_playing::{fitted, font, raster};
use super::{Compositor, Content, FULL_REGION, Fx, Layer, Raster, Shape};
use crate::config::{GoalLook, GoalStyle, Source};
use platform::text::Rect;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Lo que tarda la barra en llegar a su sitio.
const MOVE: Duration = Duration::from_millis(900);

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

/// El fondo, los textos y el hueco de la barra.
fn draw(style: &GoalStyle, w: f32) -> Result<(Arc<Raster>, Arc<Raster>, Rect), String> {
    let s = style.size;
    let h = style.box_size().1;
    let (title, count) = style.texts();
    let pad = (s * 0.6).round();
    let room = w - pad * 2.0;
    let count = fitted(&count, &font(style.font, s * 0.86, 700), style.rgb, room * 0.6).ok_or("sin cuenta")?;
    let title = fitted(&title, &font(style.font, s, 700), style.rgb, (room - count.w - s * 0.5).max(s));
    let radius = style.radius.min(h / 2.0);
    let (track, middle) = match style.look {
        GoalLook::Card => {
            let tall = (s * 0.42).round().max(3.0);
            let track = Rect::new(pad, h - (s * 0.55).round() - tall, room, tall);
            (track, (s * 0.35 + track.y) / 2.0)
        }
        GoalLook::Bar => (Rect::new(0.0, 0.0, w, h), h / 2.0),
    };
    let mut fills = vec![(Rect::new(0.0, 0.0, w, h), style.bg_rgb, style.bg_opacity, radius)];
    if style.look == GoalLook::Card {
        fills.push((track, style.rgb, 0.2, track.h / 2.0));
    }
    let card = |fills, texts, shadow| Card { size: (w, h), fills, backdrop: None, images: Vec::new(), texts, shadow };
    let base = card(fills, Vec::new(), 0.0).draw()?;
    let right = w - pad - count.w;
    let top = |tall: f32| (middle - tall / 2.0).round();
    let (title_y, count_y) = (title.as_ref().map_or(0.0, |t| top(t.h)), top(count.h));
    let mut texts = vec![(count, right.round(), count_y)];
    texts.extend(title.map(|title| (title, pad, title_y)));
    let shadow = if style.look == GoalLook::Bar || style.bg_opacity < 0.3 { (s * 0.12).max(2.0) } else { 0.0 };
    Ok((raster(base), raster(card(Vec::new(), texts, shadow).draw()?), track))
}

#[cfg(test)]
mod tests {
    use super::super::MetalResources;
    use super::*;
    use crate::config::{Scene, SourceKind};

    #[test]
    fn the_bar_moves_to_its_place_and_stops() {
        let mut comp = Compositor::new(MetalResources::prepare().unwrap());
        comp.set_canvas(1920, 1080);
        let start = Instant::now() + Duration::from_secs(1000);
        for look in GoalLook::ALL {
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
