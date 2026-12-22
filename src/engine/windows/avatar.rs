//! Fuente «PNGtuber»: cambia de imagen según suene el micrófono, parpadea sola
//! y da un saltito al empezar a hablar.

use super::{Compositor, Content, FULL_REGION, Fx, Layer};
use crate::config::{AvatarStyle, Source, SourceKind};
use std::time::{Duration, Instant};

/// Tras callarse, la boca sigue abierta un momento: entre sílabas no se cierra.
const HOLD: Duration = Duration::from_millis(180);
/// Lo que dura un parpadeo.
const BLINK: Duration = Duration::from_millis(140);
/// Lo que dura el saltito.
const BOUNCE: Duration = Duration::from_millis(220);
/// Cuánto sube, en parte de su alto.
const BOUNCE_HEIGHT: f32 = 0.05;
/// Imágenes de un PNGtuber con su sitio en la caché: las cuatro normales y dos
/// por cada expresión (ver `retain_sources`).
pub(super) const SLOTS: u64 = 255;

/// Estado de una fuente «PNGtuber».
pub(super) struct Avatar {
    talking: bool,
    /// Cuándo sonó la voz por última vez.
    loud_at: Option<Instant>,
    /// Cuándo empezó a hablar (para el saltito).
    started: Option<Instant>,
    /// Lo último dibujado: (hablando, parpadeando, altura del salto en milésimas).
    drawn: (bool, bool, u32),
}

/// Cada cuánto parpadea, como mucho: un parpadeo en cada tramo, en un momento
/// distinto de cada uno.
const BLINK_EVERY: u64 = 4500;

/// Un número que parece al azar pero sólo depende de `a` y `b`.
fn mix(a: u64, b: u64) -> u64 {
    let mut x = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_add(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 31;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 29)
}

/// El reloj común de los parpadeos: el mismo para los dos lienzos.
fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(|| Instant::now() - Duration::from_secs(3600))
}

/// Si el personaje `id` tiene los ojos cerrados en `clock`. Sólo depende de
/// la hora: el lienzo vertical y el horizontal parpadean a la vez.
fn eyes_closed(clock: Instant, id: u64) -> bool {
    let ms = clock.saturating_duration_since(epoch()).as_millis() as u64;
    let (slot, at) = (ms / BLINK_EVERY, ms % BLINK_EVERY);
    // Nunca pegado al final del tramo: así no se juntan dos parpadeos.
    let start = 500 + mix(id, slot) % (BLINK_EVERY - 1000);
    (start..start + BLINK.as_millis() as u64).contains(&at)
}

impl Avatar {
    fn new() -> Self {
        Self { talking: false, loud_at: None, started: None, drawn: (false, false, 0) }
    }

    /// Con el nivel del micrófono de este instante.
    fn hear(&mut self, level: f32, threshold: f32, clock: Instant) {
        if level >= threshold {
            if !self.talking {
                self.started = Some(clock);
            }
            self.talking = true;
            self.loud_at = Some(clock);
        } else if self.loud_at.is_none_or(|at| clock.saturating_duration_since(at) >= HOLD) {
            self.talking = false;
        }
    }

    fn blinking(&self, style: &AvatarStyle, clock: Instant, id: u64) -> bool {
        let can = if self.talking { !style.blink_talking.is_empty() } else { !style.blink.is_empty() };
        can && eyes_closed(clock, id)
    }

    /// Altura del salto (0-1) en este instante.
    fn bounce(&self, style: &AvatarStyle, clock: Instant) -> f32 {
        let Some(started) = self.started.filter(|_| style.bounce) else { return 0.0 };
        let t = clock.saturating_duration_since(started).as_secs_f32() / BOUNCE.as_secs_f32();
        if t >= 1.0 { 0.0 } else { (t * std::f32::consts::PI).sin() }
    }
}

impl Compositor {
    /// Da a los PNGtuber el nivel del micrófono; dice si hay que componer otra vez.
    pub fn update_voice(&mut self, level: f32, expression: Option<u64>) -> bool {
        let clock = self.clock;
        let before = std::mem::replace(&mut self.expression, expression);
        let mut render = before != expression
            && self.avatars.values().any(|(_, style)| style.look(expression).is_some() || style.look(before).is_some());
        for (id, (avatar, style)) in self.avatars.iter_mut() {
            avatar.hear(level, style.threshold(), clock);
            let now = (avatar.talking, avatar.blinking(style, clock, *id), (avatar.bounce(style, clock) * 1000.0) as u32);
            render |= now != avatar.drawn;
        }
        render
    }

    pub(super) fn compose_avatar(&mut self, source: &Source, style: &AvatarStyle, layers: &mut Vec<Layer>) {
        let clock = self.clock;
        let id = source.id;
        let entry = self.avatars.entry(id).or_insert_with(|| (Avatar::new(), style.clone()));
        entry.1.clone_from(style);
        let avatar = &mut entry.0;
        let blinking = avatar.blinking(style, clock, id);
        let jump = avatar.bounce(style, clock);
        avatar.drawn = (avatar.talking, blinking, (jump * 1000.0) as u32);
        let path = style.image_with(avatar.talking, blinking, self.expression).to_owned();
        if path.is_empty() {
            self.note_size(id, (source.w, source.h));
            return;
        }
        // Cada imagen con su sitio en la caché: cambiar de una a otra no la vuelve a leer.
        let all = [&style.idle, &style.talking, &style.blink, &style.blink_talking]
            .into_iter()
            .chain(style.looks.iter().flat_map(|l| [&l.idle, &l.talking]));
        let slot = all.take(SLOTS as usize).position(|p| *p == path).unwrap_or(0) as u64;
        let key = id ^ (slot + 1) << 56;
        let kind = SourceKind::Image { path: path.clone() };
        let Some(image) = self.file_image(key, &kind, &path) else { return };
        self.seen_loaded_seq = self.cache.borrow().loaded_seq;
        let (iw, ih) = (image.width as f32, image.height as f32);
        // El tamaño de la de callado manda: todas deberían medir igual.
        self.note_size(id, (iw, ih));
        let fit = (source.w / iw).min(source.h / ih);
        let (w, h) = (iw * fit, ih * fit);
        let (x, y) = (source.x + (source.w - w) / 2.0, source.y + source.h - h);
        let y = y - jump * BOUNCE_HEIGHT * h;
        layers.push(Layer { content: Content::Raster(image), x, y, w, h, opacity: source.opacity, region: FULL_REGION, fx: Fx::default() });
    }

    /// Los PNGtuber que ya no están en ninguna escena visible.
    pub(super) fn forget_avatar(&mut self, id: u64) {
        self.avatars.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::super::MetalResources;
    use super::*;
    use crate::config::Scene;

    /// Compone hasta que las imágenes terminan de cargarse.
    fn compose(comp: &mut Compositor, scene: &Scene) -> Vec<Layer> {
        for _ in 0..200 {
            let layers = comp.compose_at(scene, 0, |_| None);
            if !layers.is_empty() {
                return layers;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("la imagen no llegó");
    }

    fn color(layers: &[Layer]) -> [u8; 4] {
        let Content::Raster(raster) = &layers[0].content else { panic!("no es una imagen") };
        raster.data[..4].try_into().unwrap()
    }

    #[test]
    fn it_draws_the_talking_image_while_the_microphone_sounds() {
        let dir = tempfile::tempdir().unwrap();
        let png = |name: &str, bgra: [u8; 4]| {
            let path = dir.path().join(name).to_string_lossy().to_string();
            platform::wic::write_png(&path, 40, 80, &bgra.repeat(40 * 80)).unwrap();
            path
        };
        let style = AvatarStyle {
            idle: png("callado.png", [255, 0, 0, 255]),
            talking: png("hablando.png", [0, 255, 0, 255]),
            ..AvatarStyle::default()
        };
        let mut comp = Compositor::new(MetalResources::prepare().unwrap());
        comp.set_canvas(1920, 1080);
        let mut scene = Scene::new("Prueba");
        let mut source = Source::new("PNGtuber", SourceKind::Avatar(style), (1920, 1080));
        (source.x, source.y, source.w, source.h) = (100.0, 100.0, 400.0, 400.0);
        scene.sources.push(source);
        let t0 = Instant::now() + Duration::from_secs(1000);
        comp.set_clock(t0);
        let quiet = compose(&mut comp, &scene);
        assert_eq!(color(&quiet), [255, 0, 0, 255], "callado");
        assert_eq!((quiet[0].w, quiet[0].h), (200.0, 400.0), "cabe entera, sin deformarse");
        assert_eq!((quiet[0].x, quiet[0].y), (200.0, 100.0), "centrada y apoyada abajo");
        assert_eq!(comp.native_sizes[&scene.sources[0].id], (40.0, 80.0));

        assert!(comp.update_voice(0.3, None), "al hablar hay que dibujar otra vez");
        let talking = compose(&mut comp, &scene);
        assert_eq!(color(&talking), [0, 255, 0, 255], "hablando");
        comp.set_clock(t0 + BOUNCE / 2);
        assert!(comp.update_voice(0.3, None), "el salto se mueve");
        let up = compose(&mut comp, &scene);
        assert!(up[0].y < 100.0 - 15.0, "arriba en mitad del salto: {}", up[0].y);

        comp.set_clock(t0 + BOUNCE + HOLD * 2);
        comp.update_voice(0.0, None);
        let back = compose(&mut comp, &scene);
        assert_eq!(color(&back), [255, 0, 0, 255], "y vuelve a callado");
        assert_eq!(back[0].y, 100.0);
        assert!(!comp.update_voice(0.0, None), "quieto, no hay que dibujar nada");
    }

    #[test]
    fn the_mouth_opens_with_the_voice_and_waits_between_syllables() {
        let t0 = Instant::now();
        let style = AvatarStyle { idle: "a.png".into(), talking: "b.png".into(), ..AvatarStyle::default() };
        let mut avatar = Avatar::new();
        avatar.hear(0.001, style.threshold(), t0);
        assert!(!avatar.talking, "el ruido de fondo no la abre");
        avatar.hear(0.2, style.threshold(), t0);
        assert!(avatar.talking);
        avatar.hear(0.0, style.threshold(), t0 + HOLD / 2);
        assert!(avatar.talking, "entre sílabas sigue abierta");
        avatar.hear(0.0, style.threshold(), t0 + HOLD * 2);
        assert!(!avatar.talking);
        assert!(avatar.bounce(&style, t0 + BOUNCE / 2) > 0.9, "a mitad del salto, arriba");
        assert_eq!(avatar.bounce(&style, t0 + BOUNCE * 2), 0.0);
        assert_eq!(avatar.bounce(&AvatarStyle { bounce: false, ..style }, t0 + BOUNCE / 2), 0.0);
    }

    #[test]
    fn an_expression_shows_its_own_images() {
        let dir = tempfile::tempdir().unwrap();
        let png = |name: &str, bgra: [u8; 4]| {
            let path = dir.path().join(name).to_string_lossy().to_string();
            platform::wic::write_png(&path, 40, 80, &bgra.repeat(40 * 80)).unwrap();
            path
        };
        let style = AvatarStyle {
            idle: png("callado.png", [255, 0, 0, 255]),
            looks: vec![crate::config::AvatarLook { expression: 42, idle: png("enfadado.png", [0, 0, 255, 255]), talking: String::new() }],
            ..AvatarStyle::default()
        };
        let mut comp = Compositor::new(MetalResources::prepare().unwrap());
        comp.set_canvas(1920, 1080);
        let mut scene = Scene::new("Prueba");
        scene.sources.push(Source::new("PNGtuber", SourceKind::Avatar(style), (1920, 1080)));
        comp.set_clock(Instant::now() + Duration::from_secs(1000));
        assert_eq!(color(&compose(&mut comp, &scene)), [255, 0, 0, 255]);
        assert!(comp.update_voice(0.0, Some(42)), "cambia de cara: hay que dibujar");
        assert_eq!(color(&compose(&mut comp, &scene)), [0, 0, 255, 255], "enfadado");
        assert!(!comp.update_voice(0.0, Some(42)));
        assert!(comp.update_voice(0.0, None), "se quita: hay que dibujar");
        assert_eq!(color(&compose(&mut comp, &scene)), [255, 0, 0, 255], "y vuelve");
        assert!(!comp.update_voice(0.0, Some(99)), "una expresión que no tiene: nada que dibujar");
    }

    #[test]
    fn it_blinks_only_with_a_blink_image_and_the_same_in_both_canvases() {
        let avatar = Avatar::new();
        let none = AvatarStyle { idle: "a.png".into(), ..AvatarStyle::default() };
        let with = AvatarStyle { blink: "c.png".into(), ..none.clone() };
        let t0 = epoch() + Duration::from_secs(100);
        // En un minuto: unos cuantos parpadeos cortos, ni uno con la imagen que falta.
        let mut closed = 0;
        let mut blinks = 0;
        let mut was = false;
        for ms in (0..60_000).step_by(10) {
            let at = t0 + Duration::from_millis(ms);
            assert!(!avatar.blinking(&none, at, 7));
            let now = avatar.blinking(&with, at, 7);
            closed += now as u32;
            blinks += (now && !was) as u32;
            was = now;
        }
        assert!((12..=14).contains(&blinks), "uno cada 4,5 s: {blinks}");
        assert!(closed * 10 <= blinks * 150, "cada uno, un instante");
        // Otro personaje parpadea en otros momentos; el mismo, igual en cualquier lienzo.
        let differ = (0..60_000).step_by(10).any(|ms| {
            let at = t0 + Duration::from_millis(ms);
            eyes_closed(at, 7) != eyes_closed(at, 8)
        });
        assert!(differ);
        let (a, b) = (Avatar::new(), Avatar::new());
        assert!((0..60_000).step_by(10).all(|ms| {
            let at = t0 + Duration::from_millis(ms);
            a.blinking(&with, at, 7) == b.blinking(&with, at, 7)
        }));
    }
}
