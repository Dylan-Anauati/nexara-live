//! "Twitch alerts" source: subscriptions and gifts.
//!
//! Its layers stay out of the canvas's shared output: `compose_at` sets them
//! apart and the render loop puts them on top of a copy of the frame that only
//! the Twitch encoders get (and the preview, where the interface marks them).

use super::chat::{
    CHAT_BACKGROUND, CHAT_ENTRANCE, CHAT_EXIT, CHAT_RADIUS, Card, ChatPose, block, chat_initial,
    chat_lines, rich_text, ui_font,
};
use super::{Compositor, Content, FULL_REGION, Fx, Layer, Raster, Shape, TwitchLayers};
use crate::config::{AlertShape, CountdownFont, Source, TwitchAlert, TwitchAlertStyle};
use platform::text::{Font, Rect};
use platform::wic::Image;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// The alert on view and its animation (the same as the chat highlight's).
#[derive(Default)]
pub(super) struct Shown {
    current: Option<Arc<TwitchAlert>>,
    /// When it starts coming in (once the previous one has gone away).
    since: Option<Instant>,
    /// The one going away, since when and from where.
    leaving: Option<(Arc<TwitchAlert>, Instant, ChatPose)>,
    /// The rested state (fully in or fully out) is still to be composed.
    pub(super) settling: bool,
}

impl Shown {
    fn entrance(&self, clock: Instant) -> ChatPose {
        self.since.map_or(ChatPose::RESTED, |since| {
            ChatPose::entering(clock.saturating_duration_since(since))
        })
    }

    /// The one to paint and where: the one going away or, once it leaves the
    /// spot, the current one.
    fn shown(&self, clock: Instant) -> Option<(Arc<TwitchAlert>, ChatPose)> {
        if let Some((alert, since, from)) = &self.leaving
            && let Some(pose) = from.leaving(clock.saturating_duration_since(*since))
        {
            return Some((alert.clone(), pose));
        }
        self.current
            .as_ref()
            .map(|alert| (alert.clone(), self.entrance(clock)))
    }

    pub(super) fn animating(&self, clock: Instant) -> bool {
        match &self.current {
            Some(_) => self
                .since
                .is_some_and(|since| clock < since + CHAT_ENTRANCE),
            None => self
                .leaving
                .as_ref()
                .is_some_and(|(_, since, _)| clock < *since + CHAT_EXIT),
        }
    }

    fn set(&mut self, alert: Option<Arc<TwitchAlert>>, clock: Instant) {
        if self.current == alert {
            return;
        }
        // The same alert with its picture downloaded does not come in again.
        let same = matches!((&self.current, &alert), (Some(old), Some(new)) if old.key == new.key);
        if !same {
            let pose = self.entrance(clock);
            if let Some(old) = self.current.take().filter(|_| pose.opacity > 0.0) {
                self.leaving = Some((old, clock, pose));
            }
            let free = self
                .leaving
                .as_ref()
                .map_or(clock, |(_, since, _)| clock.max(*since + CHAT_EXIT));
            self.since = alert.is_some().then_some(free);
            self.settling = true;
        }
        self.current = alert;
    }
}

/// An alert card already drawn for a source: alert, wrap width and image.
pub(super) struct AlertCard {
    alert: Arc<TwitchAlert>,
    wrap: f32,
    raster: Option<Arc<Raster>>,
    gif: Option<Gif>,
}

type Frames = Vec<(Arc<Raster>, Duration)>;

/// The moving picture of an alert, over its card.
#[derive(Clone)]
struct Gif {
    /// Decoded apart: a long one would stop the whole broadcast for a moment.
    frames: Arc<OnceLock<Frames>>,
    /// Where it goes in the card.
    at: Rect,
    since: Instant,
    /// The frame last composed, if it was ready.
    shown: Option<usize>,
}

impl Gif {
    fn open(bytes: Arc<[u8]>, at: Rect, rounding: f32, since: Instant) -> Self {
        let frames: Arc<OnceLock<Frames>> = Arc::default();
        let slot = frames.clone();
        let side = at.w.max(1.0) as u32;
        let decode = move || {
            let picture = crate::widgets::read_picture(&bytes).unwrap_or_else(|e| {
                log::warn!("Could not read the alert's GIF: {e}");
                crate::widgets::Picture(Arc::default())
            });
            let _ = slot.set(picture.0.iter().filter_map(|f| Some((fitted(f, side, rounding)?, f.stays))).collect());
        };
        if let Err(e) = std::thread::Builder::new().name("gif-alerta".into()).spawn(decode) {
            log::warn!("Could not read the alert's GIF: {e}");
        }
        Self { frames, at, since, shown: None }
    }

    fn now(&self, clock: Instant) -> Option<usize> {
        let frames = self.frames.get().filter(|f| !f.is_empty())?;
        Some(super::widget::frame_after(frames, clock.saturating_duration_since(self.since)))
    }
}

/// A frame covering a square of `side` pixels, with its corners rounded.
fn fitted(frame: &crate::widgets::Frame, side: u32, rounding: f32) -> Option<Arc<Raster>> {
    // The order of the colors doesn't matter to cut and resize.
    let image = image::RgbaImage::from_raw(frame.width, frame.height, frame.data.clone())?;
    let short = frame.width.min(frame.height).max(1);
    let (x, y) = ((frame.width - short) / 2, (frame.height - short) / 2);
    let square = image::imageops::crop_imm(&image, x, y, short, short).to_image();
    let mut square = image::imageops::resize(&square, side, side, image::imageops::FilterType::Triangle);
    let (half, radius) = (side as f32 / 2.0, rounding.clamp(0.0, side as f32 / 2.0));
    for (x, y, pixel) in square.enumerate_pixels_mut() {
        let past = |c: u32| ((c as f32 + 0.5 - half).abs() - (half - radius)).max(0.0);
        let inside = (radius + 0.5 - past(x).hypot(past(y))).clamp(0.0, 1.0);
        if inside < 1.0 {
            pixel.0 = pixel.0.map(|c| (f32::from(c) * inside) as u8);
        }
    }
    Some(Arc::new(Raster { width: side as usize, height: side as usize, data: square.into_raw() }))
}

impl Compositor {
    /// Shows (or removes) an alert in the "Twitch alerts" sources.
    pub fn set_twitch_alert(&mut self, alert: Option<Arc<TwitchAlert>>) {
        self.alert.set(alert, self.clock);
    }

    /// The Twitch layers of the last compose (and forgets them).
    pub fn take_twitch_layers(&mut self) -> Option<TwitchLayers> {
        let layers = std::mem::take(&mut self.twitch_layers);
        let preview_only = std::mem::take(&mut self.twitch_preview_only);
        (!layers.is_empty()).then_some(TwitchLayers {
            layers,
            preview_only,
        })
    }

    /// The GIF of an alert moves on to another frame: compose again.
    pub fn alert_gif_moving(&self) -> bool {
        self.alerts.values().filter_map(|card| card.gif.as_ref()).any(|gif| gif.now(self.clock) != gif.shown)
    }

    /// There is an alert to paint (or going away).
    pub fn shows_twitch_alert(&self) -> bool {
        self.alert.shown(self.clock).is_some_and(|(alert, _)| alert.test || !alert.everywhere)
    }

    pub(super) fn compose_twitch_alerts(&mut self, source: &Source, style: &TwitchAlertStyle, shared: &mut Vec<Layer>) {
        let shown = self
            .alert
            .shown(self.clock)
            .filter(|(alert, _)| alert.shows_in(style));
        let Some((alert, pose)) = shown else {
            // It is gone (or there was none): its card is not needed.
            self.alerts.remove(&source.id);
            return;
        };
        let wrap = source.w.max(160.0);
        let cached = self
            .alerts
            .get(&source.id)
            .filter(|card| card.alert == alert && card.wrap == wrap)
            .map(|card| card.raster.clone());
        let raster = match cached {
            Some(raster) => raster,
            None => {
                let drawing = Instant::now();
                let moving = alert.avatar.clone().filter(|bytes| bytes.starts_with(b"GIF8"));
                let (card, at, rounding) = alert_parts(&alert, style, wrap, moving.is_some())
                    .map_or((None, Rect::new(0.0, 0.0, 0.0, 0.0), 0.0), |(card, at, rounding)| (Some(card), at, rounding));
                // The same one with its name changed goes on where it was.
                let before = self.alerts.remove(&source.id).filter(|card| card.alert.avatar == alert.avatar);
                let gif = moving.map(|bytes| match before.and_then(|card| card.gif).filter(|gif| gif.at.w == at.w) {
                    Some(gif) => Gif { at: at.clone(), ..gif },
                    None => Gif::open(bytes, at.clone(), rounding, self.clock),
                });
                let raster = card.and_then(|card| match card.draw() {
                    Ok(image) => Some(Arc::new(Raster {
                        width: image.width as usize,
                        height: image.height as usize,
                        data: image.data,
                    })),
                    Err(e) => {
                        log::warn!("Could not draw the Twitch alert: {e}");
                        None
                    }
                });
                self.alerts.insert(
                    source.id,
                    AlertCard {
                        alert: alert.clone(),
                        wrap,
                        raster: raster.clone(),
                        gif,
                    },
                );
                // Drawing time is not taken from its entrance, so it does not start with a jump.
                if let Some(since) = &mut self.alert.since {
                    *since += drawing.elapsed();
                }
                raster
            }
        };
        let Some(raster) = raster else { return };
        let (iw, ih) = (raster.width as f32, raster.height as f32);
        if iw < 1.0 || ih < 1.0 {
            return;
        }
        self.note_size(source.id, (iw, ih));
        // Centered in its rectangle; scaled down if it does not fit.
        let fit = (source.w / iw).min(source.h / ih).min(1.0);
        let (w, h) = (iw * fit, ih * fit);
        let (from_x, from_y) = style.entrance.offset();
        let travel = pose.drop * (h * 0.4).clamp(16.0, 64.0);
        let x = source.x + (source.w - w) / 2.0 + from_x * travel;
        let y = source.y + (source.h - h) / 2.0 + from_y * travel;
        let opacity = source.opacity * pose.opacity;
        let size = style.size.clamp(8.0, 400.0) * fit;
        let blur = (size * 0.6).clamp(6.0, 48.0);
        // Las de todas las plataformas van en la salida común; una prueba, nunca.
        let aside = alert.test || !alert.everywhere;
        let layers = if aside { &mut self.twitch_layers } else { shared };
        layers.push(Layer {
            content: Content::Color(0),
            x: x - blur * 1.5,
            y: y - blur * 1.5 + blur * 0.45,
            w: w + blur * 3.0,
            h: h + blur * 3.0,
            opacity: opacity * style.bg_opacity.clamp(0.0, 1.0),
            region: FULL_REGION,
            fx: Fx {
                shape: Some(Shape {
                    w,
                    h,
                    radius: style.radius.map_or(size * CHAT_RADIUS, |r| (r * fit).min(h / 2.0)),
                    border: 0.0,
                    border_rgb: 0,
                }),
                shadow: Some((blur, 0.45)),
                person: None,
                grade: None,
            },
        });
        layers.push(Layer {
            content: Content::Raster(raster),
            x,
            y,
            w,
            h,
            opacity,
            region: FULL_REGION,
            fx: Fx::default(),
        });
        let clock = self.clock;
        if let Some(gif) = self.alerts.get_mut(&source.id).and_then(|card| card.gif.as_mut()) {
            gif.shown = gif.now(clock);
            if let Some((frame, _)) = gif.shown.and_then(|i| gif.frames.get()?.get(i)) {
                layers.push(Layer {
                    content: Content::Raster(frame.clone()),
                    x: x + gif.at.x * fit,
                    y: y + gif.at.y * fit,
                    w: gif.at.w * fit,
                    h: gif.at.h * fit,
                    opacity,
                    region: FULL_REGION,
                    fx: Fx::default(),
                });
            }
        }
        self.twitch_preview_only |= alert.test;
    }
}

/// The card as a picture (width, height, premultiplied BGRA), for the preview in
/// the settings.
pub fn alert_image(
    alert: &TwitchAlert,
    style: &TwitchAlertStyle,
    max_width: f32,
) -> Option<(u32, u32, Vec<u8>)> {
    let image = alert_card(alert, style, max_width)?.draw().ok()?;
    Some((image.width, image.height, image.data))
}

/// Font of the alert: the closest Windows family to the chosen design.
fn alert_font(font: CountdownFont, size: f32, weight: i32) -> Font {
    let family = match font {
        CountdownFont::System | CountdownFont::Rounded => "Segoe UI",
        CountdownFont::Serif => "Cambria",
        CountdownFont::Mono => "Consolas",
        CountdownFont::Technical => "Bahnschrift",
    };
    Font {
        family: family.into(),
        weight,
        size,
    }
}

/// The part of `image` that covers a card of `size` (its right side and middle),
/// faint under the text, which ends at `text_end` (0 to 1 of the width).
fn backdrop(image: &Image, size: (f32, f32), text_end: f32) -> Option<Image> {
    let (iw, ih) = (image.width as f32, image.height as f32);
    if iw < 1.0 || ih < 1.0 || size.0 < 1.0 || size.1 < 1.0 {
        return None;
    }
    let scale = (size.0 / iw).max(size.1 / ih);
    let width = ((size.0 / scale).round() as usize).clamp(1, image.width as usize);
    let height = ((size.1 / scale).round() as usize).clamp(1, image.height as usize);
    let left = image.width as usize - width;
    let top = (image.height as usize - height) / 2;
    let mut data = Vec::with_capacity(width * height * 4);
    for y in top..top + height {
        let start = (y * image.width as usize + left) * 4;
        for (x, pixel) in image.data.get(start..start + width * 4)?.chunks_exact(4).enumerate() {
            let t = ((x as f32 / width as f32 - text_end) / (1.0 - text_end).max(0.01) * 2.0 + 0.4).clamp(0.0, 1.0);
            let shown = 0.12 + 0.83 * t * t * (3.0 - 2.0 * t);
            data.extend(pixel.iter().map(|&c| (f32::from(c) * shown) as u8));
        }
    }
    Some(Image {
        width: width as u32,
        height: height as u32,
        data,
    })
}

/// The alert card: the author's picture (or a circle of their color with their
/// initial), their name and what they did, and below it their message in lines
/// of at most `max_width` pixels.
fn alert_card(alert: &TwitchAlert, style: &TwitchAlertStyle, max_width: f32) -> Option<Card> {
    alert_parts(alert, style, max_width, false).map(|(card, ..)| card)
}

/// The card, where its picture goes and its rounding. With `empty`, the
/// picture is left out: something goes on top.
fn alert_parts(alert: &TwitchAlert, style: &TwitchAlertStyle, max_width: f32, empty: bool) -> Option<(Card, Rect, f32)> {
    let size = style.size.clamp(8.0, 400.0);
    let (pad_x, pad_y) = ((size * 0.7).round(), (size * 0.6).round());
    let scale = if alert.everywhere { style.picture_scale.clamp(0.5, 3.0) } else { 1.0 };
    let avatar = (size * 1.9 * scale).round();
    let (beside, below) = ((size * 0.45).round(), (size * 0.4).round());
    let name_font = alert_font(style.font, size, 700);
    let title_font = alert_font(style.font, size * 0.62, 600);
    let text_size = size * 0.72;
    let text_font = alert_font(style.font, text_size, 500);
    let initial_font = ui_font(700, size * 0.95);
    let tactical = alert.everywhere && style.shape == AlertShape::Tactical;
    let name = if tactical {
        block(&alert.name.trim().to_uppercase(), &name_font, style.rgb)?
    } else {
        block(alert.name.trim(), &name_font, style.rgb)?
    };
    let icon = if alert.everywhere { alert.icon.trim() } else { alert.event.icon() };
    let title_rgb = if alert.everywhere { alert.color } else { style.rgb };
    let title = block(
        format!("{icon} {}", alert.title.trim()).trim(),
        &title_font,
        title_rgb,
    );
    let (name_w, name_h) = (name.w.ceil(), name.h.ceil());
    let (title_w, title_h) = title
        .as_ref()
        .map_or((0.0, 0.0), |title| (title.w.ceil(), title.h.ceil()));
    let header_h = avatar.max(name_h + title_h);
    let header_w = avatar + beside + name_w.max(title_w);
    let (text, emotes) = if style.message {
        rich_text(&alert.text, &alert.emotes)
    } else {
        Default::default()
    };
    let inner = (max_width - pad_x * 2.0).max(size * 4.0);
    let lines = chat_lines(&text, text_size, inner, 0.0, |text| {
        block(text, &text_font, style.rgb)
    });
    let lines_w = lines.iter().map(|line| line.width).fold(0.0, f32::max);
    let lines_h: f32 = lines.iter().map(|line| line.height).sum();
    let spacing = if lines.is_empty() { 0.0 } else { below };
    let picture = alert
        .background
        .as_deref()
        .and_then(|bytes| platform::wic::decode(bytes).ok());
    // The background picture gets its own room, to the right of the text.
    let text_end = pad_x + header_w.max(lines_w);
    let room = if picture.is_some() { (size * 4.0).round() } else { 0.0 };
    let (w, h) = (
        (text_end + pad_x + room).ceil(),
        (header_h + spacing + lines_h + pad_y * 2.0).ceil(),
    );
    let alpha = style.bg_opacity.clamp(0.0, 1.0);
    let mut card = Card {
        size: (w, h),
        fills: vec![(
            Rect::new(0.0, 0.0, w, h),
            style.bg_rgb,
            alpha,
            style.radius.unwrap_or(size * CHAT_RADIUS).min(h / 2.0),
        )],
        backdrop: picture
            .and_then(|image| backdrop(&image, (w, h), text_end / w))
            .map(|image| (image, style.radius.unwrap_or(size * CHAT_RADIUS).min(h / 2.0))),
        images: Vec::new(),
        texts: Vec::new(),
        shadow: 0.0,
    };
    let circle_top = pad_y + ((header_h - avatar) / 2.0).round();
    let circle = Rect::new(pad_x, circle_top, avatar, avatar);
    let rounding = if tactical { (size * 0.1).round() } else { avatar / 2.0 };
    if tactical {
        // A stripe of the alert's color on the left and marks on the right corners.
        let (thin, long) = ((size * 0.07).max(2.0).round(), (size * 0.4).round());
        let gap = (size * 0.2).round();
        let right = w - gap;
        card.fills.extend(
            [
                Rect::new(0.0, 0.0, (size * 0.18).round(), h),
                Rect::new(right - long, gap, long, thin),
                Rect::new(right - thin, gap, thin, long),
                Rect::new(right - long, h - gap - thin, long, thin),
                Rect::new(right - thin, h - gap - long, thin, long),
            ]
            .map(|rect| (rect, alert.color, 1.0, 0.0)),
        );
    }
    card.fills.push((circle.clone(), alert.color, 1.0, rounding));
    let spot = circle.clone();
    let picture = alert
        .avatar
        .as_deref()
        .and_then(|bytes| platform::wic::decode(bytes).ok());
    if let Some(image) = picture.filter(|_| !empty) {
        card.images.push((image, circle, rounding));
    } else if !empty
        && let Some(letter) = chat_initial(&alert.name).and_then(|c| block(&c, &initial_font, CHAT_BACKGROUND))
    {
        let x = pad_x + ((avatar - letter.w) / 2.0).round();
        let y = circle_top + ((avatar - letter.h) / 2.0).round();
        card.texts.push((letter, x, y));
    }
    // Name and title, together and centered beside the circle.
    let left = pad_x + avatar + beside;
    let top = pad_y + ((header_h - name_h - title_h) / 2.0).round();
    card.texts.push((name, left, top));
    if let Some(title) = title {
        card.texts.push((title, left, top + name_h));
    }
    card.add_lines(lines, emotes, pad_x, pad_y + header_h + spacing);
    Some((card, spot, rounding))
}

#[cfg(test)]
mod tests {
    use super::super::{MetalResources, Target};
    use super::*;
    use crate::config::{Scene, SourceKind};
    use std::time::Duration;

    fn alert(key: u64) -> Arc<TwitchAlert> {
        Arc::new(TwitchAlert {
            key,
            name: "midudev".into(),
            color: 0xFF4500,
            title: "Suscripción de nivel 1 · 5 meses".into(),
            text: "¡Gracias por los directos!".into(),
            ..Default::default()
        })
    }

    fn scene() -> Scene {
        let mut scene = Scene::new("Prueba");
        scene.sources.push(Source::new(
            "Color",
            SourceKind::Color { rgb: 0x202020 },
            (1920, 1080),
        ));
        let kind = SourceKind::TwitchAlerts(TwitchAlertStyle::default());
        scene
            .sources
            .push(Source::new("Alertas", kind, (1920, 1080)));
        scene
    }

    fn compositor() -> Compositor {
        let mut comp = Compositor::new(MetalResources::prepare().unwrap());
        comp.set_canvas(1920, 1080);
        comp
    }

    fn alert_size(alert: &TwitchAlert, style: &TwitchAlertStyle, max: f32) -> (f32, f32) {
        alert_card(alert, style, max).expect("card").size
    }

    #[test]
    fn alerts_stay_out_of_the_common_frame() {
        let mut comp = compositor();
        let scene = scene();
        let start = Instant::now();
        comp.set_clock(start);
        assert_eq!(
            comp.compose_at(&scene, 0, |_| None).len(),
            1,
            "without an alert, only the color"
        );
        assert!(comp.take_twitch_layers().is_none());

        comp.set_twitch_alert(Some(alert(1)));
        assert!(comp.animating(), "it comes in animated");
        assert!(comp.needs_chat_settle());
        comp.set_clock(start + Duration::from_secs(1));
        let layers = comp.compose_at(&scene, 0, |_| None);
        assert_eq!(layers.len(), 1, "the alert stays out of the common frame");
        let twitch = comp.take_twitch_layers().expect("Twitch layers");
        assert_eq!(twitch.layers.len(), 2, "shadow and card");
        assert!(!twitch.preview_only);
        assert!(comp.take_twitch_layers().is_none(), "taken once");
        assert!(!comp.needs_chat_settle(), "at rest after composing it");

        // Rendered on top of the common output, as in the render loop.
        let out = comp.render(&layers, Target::Program).unwrap();
        let mut variant = vec![comp.full_layer(out, 1.0)];
        variant.extend(twitch.layers);
        assert!(comp.render(&variant, Target::Program).is_some());

        // Removed, it goes away animated and is no longer painted.
        comp.set_twitch_alert(None);
        assert!(comp.shows_twitch_alert());
        comp.set_clock(start + Duration::from_secs(3));
        comp.compose_at(&scene, 0, |_| None);
        assert!(comp.take_twitch_layers().is_none());
        assert!(!comp.shows_twitch_alert());
        assert!(comp.alerts.is_empty(), "its card is dropped");
    }

    #[test]
    fn test_alerts_are_preview_only_and_ignore_the_filters() {
        let mut comp = compositor();
        let mut scene = scene();
        let SourceKind::TwitchAlerts(style) = &mut scene.sources[1].kind else {
            unreachable!()
        };
        style.subscriptions = false;
        let start = Instant::now();
        comp.set_clock(start);
        comp.set_twitch_alert(Some(alert(1)));
        comp.set_clock(start + Duration::from_secs(1));
        comp.compose_at(&scene, 0, |_| None);
        assert!(
            comp.take_twitch_layers().is_none(),
            "this source does not show subscriptions"
        );

        comp.set_twitch_alert(Some(Arc::new(TwitchAlert {
            test: true,
            ..(*alert(2)).clone()
        })));
        comp.set_clock(start + Duration::from_secs(2));
        comp.compose_at(&scene, 0, |_| None);
        assert!(
            comp.take_twitch_layers()
                .expect("the test one is seen")
                .preview_only
        );
    }

    #[test]
    fn a_gif_moves_over_its_card() {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            let picture = image::RgbaImage::from_pixel(40, 20, image::Rgba(color));
            let delay = image::Delay::from_numer_denom_ms(100, 1);
            encoder.encode_frame(image::Frame::from_parts(picture, 0, 0, delay)).unwrap();
        }
        drop(encoder);
        let mut comp = compositor();
        let style = TwitchAlertStyle::everywhere();
        let source = Source::new("Alertas", SourceKind::TwitchAlerts(style.clone()), (640, 360));
        let start = Instant::now();
        comp.set_clock(start);
        let alert = TwitchAlert { everywhere: true, avatar: Some(bytes.into()), ..(*alert(1)).clone() };
        comp.set_twitch_alert(Some(Arc::new(alert)));
        let compose = |comp: &mut Compositor, ms| {
            comp.set_clock(start + Duration::from_millis(ms));
            let mut layers = Vec::new();
            comp.compose_twitch_alerts(&source, &style, &mut layers);
            layers
        };
        compose(&mut comp, 1000);
        let gif = comp.alerts[&source.id].gif.clone().expect("gif");
        let waiting = Instant::now();
        while gif.frames.get().is_none() {
            assert!(waiting.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(gif.shown.is_some() || comp.alert_gif_moving(), "now it is ready");
        // The middle of the picture: blue in BGRA is the first byte.
        let middle = |layers: &[Layer]| {
            assert_eq!(layers.len(), 3, "shadow, card and picture");
            let Content::Raster(r) = &layers[2].content else { panic!() };
            assert_eq!(r.data[3], 0, "round");
            r.data[(r.height / 2 * r.width + r.width / 2) * 4]
        };
        assert!(middle(&compose(&mut comp, 1050)) < 5, "red");
        assert!(!comp.alert_gif_moving());
        comp.set_clock(start + Duration::from_millis(1150));
        assert!(comp.alert_gif_moving());
        assert!(middle(&compose(&mut comp, 1150)) > 250, "blue");
        comp.set_twitch_alert(None);
        compose(&mut comp, 5000);
        assert!(!comp.alert_gif_moving(), "gone, nothing moves");
    }

    #[test]
    fn card_grows_with_the_message() {
        let style = TwitchAlertStyle::default();
        let (w, h) = alert_size(&alert(1), &style, 800.0);
        assert!(w > 200.0 && w <= 800.0, "{w}");
        let quiet = TwitchAlertStyle {
            message: false,
            ..style.clone()
        };
        let (_, short) = alert_size(&alert(1), &quiet, 800.0);
        assert!(short < h, "shorter without a message: {short} vs {h}");
        let long = TwitchAlert {
            text: "Un mensaje muy largo que no cabe en una sola línea de la tarjeta de la alerta"
                .repeat(2),
            ..(*alert(1)).clone()
        };
        let (lw, lh) = alert_size(&long, &style, 800.0);
        assert!(lw <= 800.0 && lh > h, "split into lines: {lw}x{lh}");
    }

    #[test]
    fn backdrop_covers_the_card_and_fades_under_the_text() {
        let image = Image { width: 40, height: 40, data: vec![200; 40 * 40 * 4] };
        let cut = backdrop(&image, (400.0, 100.0), 0.6).unwrap();
        assert_eq!((cut.width, cut.height, cut.data.len()), (40, 10, 40 * 10 * 4));
        assert!(cut.data[0] < 40 && cut.data[39 * 4] > 150, "{} {}", cut.data[0], cut.data[39 * 4]);
        assert!(backdrop(&Image { width: 0, height: 0, data: Vec::new() }, (10.0, 10.0), 0.6).is_none());
    }

    /// Las de todas las plataformas salen en la salida común; sus pruebas, no.
    #[test]
    fn alerts_for_every_platform_go_to_the_shared_output() {
        let mut comp = compositor();
        let source = Source::new(
            "Alertas",
            SourceKind::TwitchAlerts(TwitchAlertStyle::everywhere()),
            (640, 360),
        );
        let style = TwitchAlertStyle::everywhere();
        let mut clock = Instant::now();
        for (key, test, everywhere, shared) in [
            (1, false, true, 2),
            (2, true, false, 0),
            (3, false, false, 0),
        ] {
            let alert = TwitchAlert { test, everywhere, ..(*alert(key)).clone() };
            comp.set_clock(clock);
            comp.set_twitch_alert(Some(Arc::new(alert)));
            clock += std::time::Duration::from_secs(3);
            comp.set_clock(clock);
            let mut layers = Vec::new();
            comp.compose_twitch_alerts(&source, &style, &mut layers);
            assert_eq!(layers.len(), shared, "alerta {key}");
            assert_eq!(comp.take_twitch_layers().is_some(), test, "alerta {key}");
        }
    }
}
