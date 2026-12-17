//! Transiciones hechas con plantillas: de un texto, unas imágenes y unos colores
//! salen las capas, el sonido y el `transicion.json` que lee [`super::animation`].
//!
//! El diseño se guarda dentro del mismo `transicion.json`, con las imágenes
//! originales al lado: así se puede volver a editar.

use super::animation::{self, Animation, Ease, Fit, Key, LayerSpec, Spec};
use super::audio::{CHANNELS, SAMPLE_RATE};
use super::compositor::{Picture, load_picture};
use crate::i18n::tr;
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Alto con el que se guardan.
const HEIGHT: usize = 1080;
const SOUND: &str = "sonido.wav";
/// Duraciones que se pueden elegir (ms).
pub const DURATIONS: (u32, u32) = (800, 4000);
const FONT: &str = "Bahnschrift Condensed";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Template {
    /// Se cierra, recibe un golpe y se rompe en pedazos.
    #[default]
    Break,
    /// Una ola cruza la pantalla.
    Wave,
    /// Dos mitades chocan y se separan.
    Clash,
    /// Bandas inclinadas.
    Bands,
}

impl Template {
    pub const ALL: [Template; 4] = [Template::Break, Template::Wave, Template::Clash, Template::Bands];

    pub fn label(self) -> &'static str {
        match self {
            Template::Break => tr("Se rompe", "Shatter"),
            Template::Wave => tr("Ola", "Wave"),
            Template::Clash => tr("Choque", "Clash"),
            Template::Bands => tr("Bandas", "Bands"),
        }
    }

    /// Lo que dura tal como está pensada, cuándo cambia la escena y cuándo da el golpe (ms).
    fn times(self) -> (f32, f32, f32) {
        match self {
            Template::Break => (1700.0, 820.0, 820.0),
            Template::Wave => (1600.0, 800.0, 800.0),
            Template::Clash => (1700.0, 850.0, 330.0),
            Template::Bands => (1400.0, 700.0, 700.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sound {
    None,
    #[default]
    Air,
    Water,
    Hit,
    File,
}

impl Sound {
    pub const ALL: [Sound; 5] = [Sound::None, Sound::Air, Sound::Water, Sound::Hit, Sound::File];

    pub fn label(self) -> &'static str {
        match self {
            Sound::None => tr("Ninguno", "None"),
            Sound::Air => tr("Barrido de aire", "Air sweep"),
            Sound::Water => tr("Agua", "Water"),
            Sound::Hit => tr("Golpe", "Hit"),
            Sound::File => tr("Un archivo", "A file"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Design {
    pub template: Template,
    pub text: String,
    pub text_rgb: u32,
    pub rgb: u32,
    /// El de la otra mitad, los bordes o la espuma.
    pub rgb2: u32,
    /// Rutas. En el disco, nombres de archivos de su carpeta. Vacías: sin imagen.
    pub image: String,
    pub background: String,
    /// Sólo en el choque: las de la otra mitad.
    pub image2: String,
    pub background2: String,
    /// Alto de la imagen, sobre el de la pantalla.
    pub image_scale: f32,
    /// Centro de la imagen, de izquierda (0) a derecha (1).
    pub image_x: f32,
    /// Tres barras con los colores de Twitch, YouTube y Kick bajo el texto.
    pub platforms: bool,
    pub duration_ms: u32,
    pub sound: Sound,
    pub sound_file: String,
    /// El archivo suena con el golpe, no al empezar.
    pub at_hit: bool,
    pub volume: f32,
}

impl Default for Design {
    fn default() -> Self {
        Self::new(Template::Break)
    }
}

impl Design {
    pub fn new(template: Template) -> Self {
        let (text, rgb, rgb2, sound) = match template {
            Template::Break => (tr("TU TEXTO", "YOUR TEXT"), 0x9E1F2C, 0xFFF4E8, Sound::Hit),
            Template::Wave => (tr("TU TEXTO", "YOUR TEXT"), 0x0E7C8A, 0x62DEE4, Sound::Water),
            Template::Clash => ("VS", 0xC04A52, 0x2CC5D0, Sound::Hit),
            Template::Bands => (tr("tu_nombre", "your_name"), 0x24507A, 0x6FB1DC, Sound::Air),
        };
        Self {
            template,
            text: text.into(),
            text_rgb: 0xFFFFFF,
            rgb,
            rgb2,
            image: String::new(),
            background: String::new(),
            image2: String::new(),
            background2: String::new(),
            image_scale: 1.0,
            image_x: 0.5,
            platforms: template == Template::Bands,
            duration_ms: template.times().0 as u32,
            sound,
            sound_file: String::new(),
            at_hit: matches!(template, Template::Break | Template::Clash),
            volume: 0.5,
        }
    }

    /// El de una transición guardada, con las rutas completas. `None` si no se
    /// hizo con una plantilla.
    pub fn read(name: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct File {
            design: Option<Design>,
        }
        let dir = animation::folder().join(name);
        let data = std::fs::read(dir.join(animation::FILE)).ok()?;
        let mut design = serde_json::from_slice::<File>(&data).ok()?.design?;
        for (_, file) in design.files() {
            // Sólo lo que hay dentro de su carpeta.
            let name = Path::new(file.as_str()).file_name().map(|f| f.to_string_lossy().into_owned());
            *file = name.map_or_else(String::new, |name| dir.join(name).to_string_lossy().into_owned());
        }
        Some(design)
    }

    /// Los archivos que usa y el nombre con el que se guarda cada uno, sin extensión.
    fn files(&mut self) -> [(&'static str, &mut String); 5] {
        [
            ("imagen", &mut self.image),
            ("fondo", &mut self.background),
            ("imagen2", &mut self.image2),
            ("fondo2", &mut self.background2),
            ("golpe", &mut self.sound_file),
        ]
    }
}

// ---------- Dibujo ----------

/// Píxeles con transparencia: BGRA premultiplicado, de arriba abajo.
#[derive(Clone)]
struct Img {
    w: usize,
    h: usize,
    data: Vec<u8>,
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn bgr(rgb: u32) -> [f32; 3] {
    [(rgb & 255) as f32, (rgb >> 8 & 255) as f32, (rgb >> 16 & 255) as f32]
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().unwrap_or_default().to_string_lossy().into_owned()
}

impl Img {
    fn new(w: usize, h: usize) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        Self { w, h, data: vec![0; w * h * 4] }
    }

    /// Cada píxel, con `f(x, y)`: azul, verde y rojo (0-255) y opacidad (0-1).
    fn paint(w: usize, h: usize, f: impl Fn(f32, f32) -> ([f32; 3], f32)) -> Self {
        let mut out = Self::new(w, h);
        for (i, p) in out.data.chunks_exact_mut(4).enumerate() {
            let (color, a) = f((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let a = a.clamp(0.0, 1.0);
            for (out, c) in p.iter_mut().zip(color) {
                *out = (c.clamp(0.0, 255.0) * a).round() as u8;
            }
            p[3] = (a * 255.0).round() as u8;
        }
        out
    }

    fn open(path: &str) -> Result<Self> {
        let name = file_name(path);
        let picture = load_picture(path).with_context(|| trf!("No se puede abrir «{name}»", "Can't open “{name}”"))?;
        let (w, h, data) = picture.pixels();
        let mut image = Self { w, h, data: data.to_vec() };
        // Más no se va a ver, y cuesta.
        while image.w.min(image.h) > HEIGHT * 2 {
            image = image.halved();
        }
        Ok(image)
    }

    fn picture(self) -> Picture {
        Picture::new(self.w, self.h, self.data)
    }

    fn halved(&self) -> Self {
        let mut out = Self::new(self.w / 2, self.h / 2);
        let (w, stride) = (out.w, self.w * 4);
        for (i, p) in out.data.chunks_exact_mut(4).enumerate() {
            let at = (i / w) * 2 * stride + (i % w) * 8;
            for (c, out) in p.iter_mut().enumerate() {
                let sum: u32 = [at, at + 4, at + stride, at + stride + 4]
                    .into_iter()
                    .map(|i| u32::from(self.data.get(i + c).copied().unwrap_or(0)))
                    .sum();
                *out = ((sum + 2) / 4) as u8;
            }
        }
        out
    }

    /// Multiplica la opacidad de cada píxel por `f(x, y)`.
    fn masked(mut self, f: impl Fn(f32, f32) -> f32) -> Self {
        let w = self.w;
        for (i, p) in self.data.chunks_exact_mut(4).enumerate() {
            let a = f((i % w) as f32 + 0.5, (i / w) as f32 + 0.5).clamp(0.0, 1.0);
            if a < 1.0 {
                for c in p {
                    *c = (f32::from(*c) * a).round() as u8;
                }
            }
        }
        self
    }

    /// Lo que no es transparente: x, y, ancho y alto.
    fn bounds(&self) -> Option<(usize, usize, usize, usize)> {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for (i, p) in self.data.chunks_exact(4).enumerate() {
            if p[3] > 2 {
                let (x, y) = (i % self.w, i / self.w);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
        (x0 < x1).then(|| (x0, y0, x1 - x0, y1 - y0))
    }

    fn crop(&self, (x, y, w, h): (usize, usize, usize, usize)) -> Self {
        let mut out = Self::new(w, h);
        for (row, line) in out.data.chunks_exact_mut(w * 4).enumerate() {
            let at = ((y + row) * self.w + x) * 4;
            line.copy_from_slice(&self.data[at..at + w * 4]);
        }
        out
    }

    fn trimmed(self) -> Self {
        match self.bounds() {
            Some(b) if (b.2, b.3) != (self.w, self.h) => self.crop(b),
            _ => self,
        }
    }

    /// Dibuja `src` encima, estirada al rectángulo (x, y, ancho, alto).
    fn draw(&mut self, src: &Img, (x, y, w, h): (f32, f32, f32, f32), opacity: f32) {
        if w < 0.5 || h < 0.5 || opacity <= 0.0 {
            return;
        }
        // Al reducir mucho, dos píxeles vecinos no bastan.
        if src.w as f32 > w * 2.0 && src.h as f32 > h * 2.0 && src.w.min(src.h) > 3 {
            return self.draw(&src.halved(), (x, y, w, h), opacity);
        }
        let range = |from: f32, len: f32, max: usize| {
            ((from - 0.5).ceil().max(0.0) as usize).min(max)..((from + len - 0.5).ceil().max(0.0) as usize).min(max)
        };
        let columns = range(x, w, self.w);
        for py in range(y, h, self.h) {
            let v = ((py as f32 + 0.5 - y) / h * src.h as f32 - 0.5).clamp(0.0, (src.h - 1) as f32);
            let (v0, fv) = (v as usize, v.fract());
            let v1 = (v0 + 1).min(src.h - 1);
            for px in columns.clone() {
                let u = ((px as f32 + 0.5 - x) / w * src.w as f32 - 0.5).clamp(0.0, (src.w - 1) as f32);
                let (u0, fu) = (u as usize, u.fract());
                let u1 = (u0 + 1).min(src.w - 1);
                let at = |u: usize, v: usize, c: usize| f32::from(src.data[(v * src.w + u) * 4 + c]);
                let color: [f32; 4] = std::array::from_fn(|c| {
                    mix(mix(at(u0, v0, c), at(u1, v0, c), fu), mix(at(u0, v1, c), at(u1, v1, c), fu), fv) * opacity
                });
                let keep = 1.0 - color[3] / 255.0;
                let i = (py * self.w + px) * 4;
                for (out, c) in self.data[i..i + 4].iter_mut().zip(color) {
                    *out = (c + f32::from(*out) * keep).round().min(255.0) as u8;
                }
            }
        }
    }

    fn over(&mut self, src: &Img) {
        self.draw(src, (0.0, 0.0, src.w as f32, src.h as f32), 1.0);
    }

    /// Una sombra negra y suave con su forma, dibujada debajo.
    fn with_shadow(self, radius: f32, opacity: f32) -> Self {
        // A un cuarto: está desenfocada y no se nota.
        let mut small = Img::new(self.w / 4, self.h / 4);
        let size = (0.0, 0.0, small.w as f32, small.h as f32);
        small.draw(&self, size, 1.0);
        let r = ((radius / 8.0).round() as usize).max(1);
        let mut alpha: Vec<f32> = small.data.chunks_exact(4).map(|p| f32::from(p[3]) / 255.0).collect();
        for _ in 0..2 {
            for (step, count, jump, lines) in [(1, small.w, small.w, small.h), (small.w, small.h, 1, small.w)] {
                for line in 0..lines {
                    let values: Vec<f32> = (0..count).map(|i| alpha[line * jump + i * step]).collect();
                    for i in 0..count {
                        let near = &values[i.saturating_sub(r)..(i + r + 1).min(count)];
                        alpha[line * jump + i * step] = near.iter().sum::<f32>() / near.len() as f32;
                    }
                }
            }
        }
        for (p, a) in small.data.chunks_exact_mut(4).zip(alpha) {
            p.copy_from_slice(&[0, 0, 0, (a * opacity * 255.0) as u8]);
        }
        let mut out = Img::new(self.w, self.h);
        out.draw(&small, (0.0, 0.0, self.w as f32, self.h as f32), 1.0);
        out.over(&self);
        out
    }
}

/// Ruido suave entre -0,5 y 0,5: `cell` es el tamaño de sus manchas.
fn noise(x: f32, y: f32, cell: f32, seed: u32) -> f32 {
    let (x, y) = (x / cell, y / cell);
    let (x0, y0) = (x.floor(), y.floor());
    let at = |dx: f32, dy: f32| {
        let mut h =
            seed ^ ((x0 + dx) as i32 as u32).wrapping_mul(0x9E37_79B1) ^ ((y0 + dy) as i32 as u32).wrapping_mul(0x85EB_CA77);
        h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
        h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
        (h ^ (h >> 15)) as f32 / u32::MAX as f32 - 0.5
    };
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (ease(x - x0), ease(y - y0));
    mix(mix(at(0.0, 0.0), at(1.0, 0.0), fx), mix(at(0.0, 1.0), at(1.0, 1.0), fx), fy)
}

/// Números al azar, siempre los mismos: la misma plantilla da el mismo dibujo.
struct Dice(u32);

impl Dice {
    fn between(&mut self, from: f32, to: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        mix(from, to, self.0 as f32 / u32::MAX as f32)
    }
}

// ---------- Plantillas ----------

/// Una posición: momento (ms de la plantilla), desplazamiento (fracción de la
/// pantalla), escala desde el centro, opacidad y cómo llega.
type Pose = (f32, f32, f32, f32, f32, Ease);

struct Maker<'a> {
    design: &'a Design,
    w: usize,
    h: usize,
    /// Lo que mide aquí un píxel de los diseños, que están pensados a 1080.
    u: f32,
    base: f32,
    layers: Vec<LayerSpec>,
    pictures: Vec<(String, Picture)>,
}

struct Built {
    spec: Spec,
    pictures: Vec<(String, Picture)>,
    sound: Vec<f32>,
}

impl Maker<'_> {
    fn fw(&self) -> f32 {
        self.w as f32
    }

    fn fh(&self) -> f32 {
        self.h as f32
    }

    fn push(&mut self, name: &str, image: Img, fit: Fit, keys: Vec<Key>) {
        let file = format!("{name}.png");
        self.pictures.push((file.clone(), image.picture()));
        self.layers.push(LayerSpec { images: vec![file], fps: 0.0, repeat: false, fit, keys });
    }

    /// Añade una capa del tamaño de la pantalla, o más ancha y centrada.
    fn add(&mut self, name: &str, image: &Img, poses: &[Pose]) {
        let Some((x, y, w, h)) = image.bounds() else { return };
        // Un margen transparente, para que al moverse el borde no haga escalones.
        let (x0, y0) = (x.saturating_sub(1), y.saturating_sub(1));
        let (x1, y1) = ((x + w + 1).min(image.w), (y + h + 1).min(image.h));
        let left = (image.w as f32 - self.fw()) / 2.0;
        let cx = ((x0 + x1) as f32 / 2.0 - left) / self.fw();
        let cy = (y0 + y1) as f32 / 2.0 / self.fh();
        let size = ((x1 - x0) as f32 / self.fw(), (y1 - y0) as f32 / self.fh());
        let keys = poses
            .iter()
            .map(|&(ms, dx, dy, scale, opacity, ease)| Key {
                t: ms / self.base,
                x: 0.5 + (cx - 0.5) * scale + dx,
                y: 0.5 + (cy - 0.5) * scale + dy,
                w: size.0 * scale,
                h: size.1 * scale,
                opacity,
                ease,
            })
            .collect();
        self.push(name, image.crop((x0, y0, x1 - x0, y1 - y0)), Fit::Cover, keys);
    }

    /// Fogonazo blanco en `hit`.
    fn flash(&mut self, hit: f32, opacity: f32, fade: f32) {
        let key =
            |ms: f32, opacity: f32, ease| Key { t: ms / self.base, x: 0.5, y: 0.5, w: 1.0, h: 1.0, opacity, ease };
        let keys =
            vec![key(hit - 22.0, 0.0, Ease::Linear), key(hit, opacity, Ease::Linear), key(hit + fade, 0.0, Ease::Out)];
        self.push("fogonazo", Img::paint(8, 8, |_, _| ([234.0, 246.0, 255.0], 1.0)), Fit::Stretch, keys);
    }

    /// El fondo, de `w` de ancho: la imagen, que cubre la pantalla y sigue en
    /// espejo por los lados, o el color con una luz detrás de `light`.
    fn backdrop(&self, path: &str, rgb: u32, w: usize, light: f32) -> Result<Img> {
        if !path.is_empty() {
            let art = Img::open(path)?;
            let k = (self.fh() / art.h as f32).max(self.fw() / art.w as f32);
            let (aw, ah) = (art.w as f32 * k, art.h as f32 * k);
            let mut scaled = Img::new(aw.round() as usize, self.h);
            let size = (0.0, (self.fh() - ah) / 2.0, scaled.w as f32, ah);
            scaled.draw(&art, size, 1.0);
            let mut out = Img::new(w, self.h);
            // Si la imagen tiene transparencias, por detrás va el color.
            let [b, g, r] = bgr(rgb).map(|c| (c * 0.3) as u8);
            for p in out.data.chunks_exact_mut(4) {
                p.copy_from_slice(&[b, g, r, 255]);
            }
            let (period, left) = (scaled.w as isize, (w as isize - scaled.w as isize) / 2);
            for y in 0..self.h {
                for x in 0..w {
                    let at = (x as isize - left).rem_euclid(period * 2);
                    let at = if at < period { at } else { period * 2 - 1 - at };
                    let from = (y * scaled.w + at as usize) * 4;
                    let i = (y * w + x) * 4;
                    let keep = 255 - u32::from(scaled.data[from + 3]);
                    for c in 0..4 {
                        let under = u32::from(out.data[i + c]) * keep / 255;
                        out.data[i + c] = (u32::from(scaled.data[from + c]) + under).min(255) as u8;
                    }
                }
            }
            return Ok(out);
        }
        let (color, u) = (bgr(rgb), self.u);
        let left = (w as f32 - self.fw()) / 2.0;
        let center = (left + light * self.fw(), self.fh() * 0.42);
        Ok(Img::paint(w, self.h, |x, y| {
            let far = (((x - center.0) / (1050.0 * u)).powi(2) + ((y - center.1) / (850.0 * u)).powi(2)).sqrt().min(1.0);
            // Rayas muy suaves, para que no sea un color liso.
            let stripes = (((x + y * 0.35) / (90.0 * u)).floor() as i32).rem_euclid(2) as f32 * 0.05;
            let grain = noise(x, y, 2.0, 7) * 0.03;
            (color.map(|c| c * (mix(0.95, 0.16, far) + stripes + grain)), 1.0)
        }))
    }

    /// El texto, de `height` píxeles de diseño de alto como mucho, centrado en (x, y).
    fn write(&self, (x, y): (f32, f32), height: f32, width: f32) -> Result<Img> {
        let mut out = Img::new(self.w, self.h);
        let text = self.design.text.trim();
        if text.is_empty() {
            return Ok(out);
        }
        let font = platform::text::Font { family: FONT.into(), weight: 700, size: height * 1.38 * self.u };
        let card =
            platform::text::render(text, &font, self.design.text_rgb & 0xFF_FFFF, None).map_err(|e| anyhow!("{e:?}"))?;
        let card = Img { w: card.width as usize, h: card.height as usize, data: card.data }.trimmed();
        let k = (width * self.fw() / card.w as f32).min(height * self.u / card.h as f32).min(1.0);
        let (w, h) = (card.w as f32 * k, card.h as f32 * k);
        out.draw(&card, ((x * self.fw() - w / 2.0).round(), (y * self.fh() - h / 2.0).round(), w, h), 1.0);
        Ok(out)
    }

    /// La imagen, apoyada abajo y centrada en `x`. Si es más alta que la
    /// pantalla, lo que sobra se corta por abajo. `None` si no hay.
    fn figure(&self, path: &str, x: f32) -> Result<Option<Img>> {
        if path.is_empty() {
            return Ok(None);
        }
        let image = Img::open(path)?.trimmed();
        let h = self.design.image_scale.clamp(0.1, 2.0) * self.fh();
        let w = h * image.w as f32 / image.h as f32;
        let top = (self.fh() - h).max(26.0 * self.u);
        let mut out = Img::new(self.w, self.h);
        out.draw(&image, (x * self.fw() - w / 2.0, top, w, h), 1.0);
        Ok(Some(out.with_shadow(44.0 * self.u, 0.75)))
    }

    /// Divide la pantalla con una línea inclinada por el centro: 1 a la izquierda.
    fn left_of(&self, slant: f32, shift: f32) -> impl Fn(f32, f32) -> f32 + use<> {
        let (w, h, k) = (self.fw(), self.fh(), slant * self.u);
        let slope = 2.0 * k / h;
        let length = (1.0 + slope * slope).sqrt();
        move |x, y| ((w / 2.0 + k + shift - slope * y) - x) / length + 0.5
    }

    fn shatter(&mut self) -> Result<()> {
        use Ease::*;
        let (design, hit) = (self.design, 820.0);
        let x = design.image_x;
        let background = self.backdrop(&design.background, design.rgb, self.w, 0.6)?;
        let side = self.left_of(170.0, 0.0);
        let closing = |from: f32| {
            [(0.0, from, 0.0, 1.0, 1.0, Linear), (230.0, 0.0, 0.0, 1.0, 1.0, In), (hit, 0.0, 0.0, 1.0, 1.0, Linear)]
        };
        self.add("izquierda", &background.clone().masked(&side), &closing(-0.62));
        // Un píxel de más, para que no quede una rendija.
        self.add("derecha", &background.clone().masked(|x, y| 2.0 - side(x, y)), &closing(0.62));
        let figure = self.figure(&design.image, x)?;
        let text = self.write((0.5, if figure.is_some() { 0.39 } else { 0.5 }), 436.0, 0.925)?;
        self.add(
            "texto",
            &text,
            &[
                (200.0, -0.25, 0.0, 1.0, 0.0, Linear),
                (470.0, 0.0, 0.0, 1.0, 1.0, Out),
                (hit, 0.0, 0.0, 1.0, 1.0, Linear),
            ],
        );
        let mut scene = background;
        scene.over(&text);
        // Con una imagen, el golpe cae a su lado.
        let impact = match &figure {
            Some(figure) => {
                self.add(
                    "figura",
                    figure,
                    &[
                        (230.0, 0.75, 0.0, 1.0, 1.0, Linear),
                        (520.0, 0.012, 0.0, 1.0, 1.0, Out),
                        (690.0, -0.004, 0.0, 1.0, 1.0, Linear),
                        (760.0, 0.02, -0.01, 1.0, 1.0, Both),
                        (hit, 0.0, 0.0, 1.0, 1.0, In),
                    ],
                );
                scene.over(figure);
                ((x - 0.283).clamp(0.08, 0.92) * self.fw(), 0.92 * self.fh())
            }
            None => (0.5 * self.fw(), 0.5 * self.fh()),
        };
        self.shards(scene, impact, hit);
        self.flash(hit, 0.85, 170.0);
        Ok(())
    }

    /// Rompe `scene` en trozos que salen despedidos desde `impact`.
    fn shards(&mut self, mut scene: Img, impact: (f32, f32), hit: f32) {
        use Ease::*;
        const RINGS: [(f32, i32); 9] = [
            (60.0, 5),
            (150.0, 8),
            (270.0, 11),
            (430.0, 14),
            (620.0, 17),
            (850.0, 19),
            (1120.0, 20),
            (1450.0, 18),
            (1800.0, 18),
        ];
        let (w, h, u, fw, fh) = (self.w, self.h, self.u, self.fw(), self.fh());
        let mut dice = Dice(0x5EED_1234);
        let mut seeds: Vec<(f32, f32)> = Vec::new();
        for (ring, (radius, count)) in RINGS.into_iter().enumerate() {
            for i in 0..count {
                let turn = (i as f32 + dice.between(-0.3, 0.3) + ring as f32 * 0.4) / count as f32;
                let angle = std::f32::consts::TAU * turn;
                let r = radius * u * dice.between(0.82, 1.18);
                let (x, y) = (impact.0 + r * angle.cos(), impact.1 + r * angle.sin());
                let margin = 90.0 * u;
                if (-margin..fw + margin).contains(&x) && (-margin..fh + margin).contains(&y) {
                    seeds.push((x, y));
                }
            }
        }
        // De cada píxel, su trozo, el de al lado y lo lejos que está del corte.
        let mut owner = vec![(0u16, 0u16, 0.0f32); w * h];
        for (i, out) in owner.iter_mut().enumerate() {
            let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let (mut best, mut second) = ((f32::MAX, 0), (f32::MAX, 0));
            for (s, &(sx, sy)) in seeds.iter().enumerate() {
                let d = (x - sx).powi(2) + (y - sy).powi(2);
                if d < best.0 {
                    second = best;
                    best = (d, s);
                } else if d < second.0 {
                    second = (d, s);
                }
            }
            let (a, b) = (seeds[best.1], seeds[second.1]);
            let apart = (a.0 - b.0).hypot(a.1 - b.1).max(0.001);
            *out = (best.1 as u16, second.1 as u16, (second.0 - best.0) / (2.0 * apart));
        }
        let crack = bgr(self.design.rgb2);
        let cracks = Img::paint(w, h, |x, y| {
            let (.., edge) = owner[y as usize * w + x as usize];
            let far = (x - impact.0).hypot(y - impact.1) / u;
            (crack, (1.4 * u.max(0.5) + 0.5 - edge).clamp(0.0, 1.0) * (1.15 - far / 1900.0).clamp(0.35, 1.0))
        });
        self.add(
            "grietas",
            &cracks,
            &[
                (hit - 60.0, 0.0, 0.0, 1.0, 0.0, Linear),
                (hit - 30.0, 0.0, 0.0, 1.0, 1.0, Step),
                (hit, 0.0, 0.0, 1.0, 1.0, Linear),
            ],
        );
        scene.over(&cracks);
        let mut boxes = vec![(w, h, 0, 0); seeds.len()];
        for (i, &(a, b, edge)) in owner.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            for s in [Some(a), (edge < 1.0).then_some(b)].into_iter().flatten() {
                let b = &mut boxes[s as usize];
                *b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
            }
        }
        for (s, &(x0, y0, x1, y1)) in boxes.iter().enumerate() {
            if x0 >= x1 {
                continue;
            }
            let mut shard = Img::new(w, h);
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = y * w + x;
                    let (a, b, edge) = owner[i];
                    // Se mete un píxel en el de al lado: juntos, no quedan rendijas.
                    let alpha = if a as usize == s {
                        1.0
                    } else if b as usize == s {
                        (1.0 - edge).max(0.0)
                    } else {
                        0.0
                    };
                    for c in 0..4 {
                        shard.data[i * 4 + c] = (f32::from(scene.data[i * 4 + c]) * alpha).round() as u8;
                    }
                }
            }
            let (cx, cy) = ((x0 + x1) as f32 / 2.0, (y0 + y1) as f32 / 2.0);
            let (dx, dy) = ((cx - impact.0) / u, (cy - impact.1) / u);
            let far = dx.hypot(dy) + 1.0;
            let delay = far / 10.0;
            let speed = dice.between(2100.0, 3600.0) * (1.2 - 0.35 * (far / 1400.0).min(1.0));
            let grow = dice.between(0.5, 1.6);
            let mut poses = vec![(hit, 0.0, 0.0, 1.0, 1.0, Linear), (hit + delay, 0.0, 0.0, 1.0, 1.0, Linear)];
            const STEPS: usize = 8;
            let span = (self.base - hit - delay - 8.0) / 1000.0;
            for step in 1..=STEPS {
                let t = step as f32 / STEPS as f32 * span;
                let scale = 1.0 + grow * t / 0.8;
                let x = dx / far * speed * t;
                let y = dy / far * speed * t * 0.75 + 1900.0 * t * t - 250.0 * t;
                let opacity = if step < STEPS - 2 { 1.0 } else { (STEPS - step) as f32 / 3.0 };
                poses.push((
                    hit + delay + t * 1000.0,
                    // `add` escala desde el centro de la pantalla; cada trozo crece en su sitio.
                    (x * u + (cx - fw / 2.0) * (1.0 - scale)) / fw,
                    (y * u + (cy - fh / 2.0) * (1.0 - scale)) / fh,
                    scale,
                    opacity,
                    Linear,
                ));
            }
            self.add(&format!("trozo{s:03}"), &shard, &poses);
        }
    }

    fn wave(&mut self) -> Result<()> {
        use Ease::*;
        let (design, u, fh) = (self.design, self.u, self.fh());
        let length = (3180.0 * u).round();
        let mut art = self.backdrop(&design.background, design.rgb, length as usize, 0.55)?;
        let figure = self.figure(&design.image, design.image_x)?;
        if let Some(figure) = &figure {
            art.draw(figure, ((length - self.fw()) / 2.0, 0.0, self.fw(), fh), 1.0);
        }
        let detail = move |x: f32, y: f32| {
            noise(x, y, 52.0 * u, 11) * 0.62 + noise(x, y, 22.0 * u, 12) * 0.3 + noise(x, y, 9.0 * u, 13) * 0.08
        };
        let broad = move |x: f32, y: f32| noise(x, y, 30.0 * u, 14);
        // La orilla de la ola en cada altura, desde su borde.
        let shore = move |y: f32, phase: f32| {
            let y = y / u;
            (62.0 * (y / 170.0 + phase).sin() + 34.0 * (y / 71.0 + phase * 2.0).sin() + 0.16 * (540.0 - y)) * u
        };
        let foam_color = bgr(design.rgb2).map(|c| mix(c, 255.0, 0.72));
        for y in 0..self.h {
            for x in 0..art.w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                if fx > 560.0 * u && fx < length - 560.0 * u {
                    continue;
                }
                let (d, b) = (detail(fx, fy), broad(fx, fy));
                let front = length - 250.0 * u + shore(fy, 0.0) + (90.0 * b + 190.0 * d) * u - fx;
                let back = fx - (250.0 * u + shore(fy, 2.0) + (110.0 * b + 200.0 * d) * u);
                let inside = front.min(back);
                let alpha = (inside / (7.0 * u)).clamp(0.0, 1.0);
                let foam = ((-inside.max(0.0) / (46.0 * u)).exp() * (1.0 + 1.3 * d)).clamp(0.0, 1.0) * 0.85;
                let i = (y * art.w + x) * 4;
                for (c, out) in art.data[i..i + 3].iter_mut().enumerate() {
                    *out = (mix(f32::from(*out), foam_color[c], foam) * alpha).round() as u8;
                }
                art.data[i + 3] = (alpha * 255.0).round() as u8;
            }
        }
        let veil_color = bgr(design.rgb2);
        // Salpicaduras que van por delante y por detrás.
        let veil = |front: bool| {
            Img::paint(length as usize, self.h, |x, y| {
                let e = if front { x - (length - 250.0 * u + shore(y, 1.0)) } else { 250.0 * u + shore(y, 3.0) - x };
                let e = e - 150.0 * broad(x, y) * u;
                let near = 1.0 - (e + 50.0 * u).abs() / (190.0 * u);
                if near <= 0.0 {
                    return (veil_color, 0.0);
                }
                (veil_color, near.powf(1.3) * (0.55 + detail(x, y) * 2.9).clamp(0.0, 1.0) * 0.8)
            })
        };
        let (ahead, behind) = (veil(true), veil(false));
        self.add(
            "velo1",
            &ahead,
            &[
                (0.0, -1.24, 0.0, 1.0, 1.0, Linear),
                (640.0, 0.13, 0.0, 1.0, 1.0, Out),
                (960.0, 0.25, 0.0, 1.0, 1.0, Linear),
                (1500.0, 1.46, 0.0, 1.0, 1.0, In),
            ],
        );
        self.add(
            "velo2",
            &behind,
            &[
                (100.0, -1.46, 0.0, 1.0, 1.0, Linear),
                (640.0, -0.25, 0.0, 1.0, 1.0, Out),
                (960.0, -0.13, 0.0, 1.0, 1.0, Linear),
                (1600.0, 1.24, 0.0, 1.0, 1.0, In),
            ],
        );
        self.add(
            "ola",
            &art,
            &[
                (0.0, -1.36, 0.0, 1.0, 1.0, Linear),
                (640.0, -0.035, 0.0, 1.0, 1.0, Out),
                (960.0, 0.035, 0.0, 1.0, 1.0, Linear),
                (1600.0, 1.36, 0.0, 1.0, 1.0, In),
            ],
        );
        // Sin dibujo, el texto es el protagonista.
        let alone = figure.is_none() && design.background.is_empty();
        let (y, height) = if alone { (0.5, 380.0) } else { (0.78, 236.0) };
        let text = self.write((0.5, y), height, 0.9)?.with_shadow(60.0 * u, 0.8);
        self.add(
            "texto",
            &text,
            &[
                (420.0, -0.14, 0.0, 1.0, 0.0, Linear),
                (700.0, -0.02, 0.0, 1.0, 1.0, Out),
                (930.0, 0.02, 0.0, 1.0, 1.0, Linear),
                (1180.0, 0.3, 0.0, 1.0, 0.0, In),
            ],
        );
        Ok(())
    }

    fn clash(&mut self) -> Result<()> {
        use Ease::*;
        let (design, u, hit, apart) = (self.design, self.u, 330.0, 1180.0);
        let shift = design.image_x - 0.5;
        // Al chocar, las dos tiemblan.
        let shake = [
            (hit, 0.0, 0.0),
            (hit + 35.0, 0.0028, 0.004),
            (hit + 75.0, 0.002, -0.004),
            (hit + 115.0, 0.0012, 0.002),
            (hit + 160.0, 0.0, 0.0),
        ];
        for (name, image, background, rgb, left) in [
            ("mitad1", &design.image, &design.background, design.rgb, true),
            ("mitad2", &design.image2, &design.background2, design.rgb2, false),
        ] {
            let dir = if left { -1.0 } else { 1.0 };
            let x = 0.5 + dir * (0.281 + shift);
            let mut half = self.backdrop(background, rgb, self.w, x)?;
            if let Some(figure) = self.figure(image, x)? {
                half.over(&figure);
            }
            let side = self.left_of(210.0, -dir * 2.0 * u);
            let half = half.masked(|x, y| if left { side(x, y) } else { 1.0 - side(x, y) });
            let mut poses = vec![(0.0, dir * 0.72, 0.0, 1.0, 1.0, Linear)];
            poses.extend(
                shake.iter().map(|&(ms, x, y)| (ms, -dir * x, y, 1.0, 1.0, if ms == hit { In } else { Linear })),
            );
            poses.extend([(apart, 0.0, 0.0, 1.0, 1.0, Linear), (1700.0, dir * 0.72, 0.0, 1.0, 1.0, In)]);
            self.add(name, &half, &poses);
        }
        let side = self.left_of(210.0, 0.0);
        let seam = Img::paint(self.w, self.h, |x, y| {
            let d = (side(x, y) - 0.5).abs() / u;
            (bgr(0xFFF3DC), (9.0 - d).clamp(0.0, 1.0).max(0.7 * (-(d / 26.0).powi(2)).exp()))
        });
        self.add(
            "corte",
            &seam,
            &[
                (hit - 30.0, 0.0, 0.0, 1.0, 0.0, Linear),
                (hit, 0.0, 0.0, 1.0, 1.0, Linear),
                (apart, 0.0, 0.0, 1.0, 1.0, Linear),
                (apart + 120.0, 0.0, 0.0, 1.0, 0.0, Linear),
            ],
        );
        let text = self.outlined(&self.write((0.5, 0.52), 240.0, 0.6)?);
        self.add(
            "texto",
            &text,
            &[
                (hit - 20.0, 0.0, 0.0, 2.6, 0.0, Linear),
                (hit + 110.0, 0.0, 0.0, 1.0, 1.0, In),
                (apart - 40.0, 0.0, 0.0, 1.06, 1.0, Linear),
                (apart + 150.0, 0.0, 0.0, 1.5, 0.0, In),
            ],
        );
        self.flash(hit, 0.75, 200.0);
        Ok(())
    }

    /// Con un contorno oscuro, para leerse sobre cualquier fondo.
    fn outlined(&self, text: &Img) -> Img {
        let data = text.data.chunks_exact(4).flat_map(|p| [(u32::from(p[3]) * 14 / 255) as u8, 0, 0, p[3]]).collect();
        let dark = Img { w: text.w, h: text.h, data };
        let mut out = Img::new(text.w, text.h);
        for i in 0..20 {
            let angle = std::f32::consts::TAU * i as f32 / 20.0;
            let r = 11.0 * self.u;
            out.draw(&dark, (r * angle.cos(), r * angle.sin(), text.w as f32, text.h as f32), 1.0);
        }
        out.over(text);
        out
    }

    fn bands(&mut self) -> Result<()> {
        use Ease::*;
        const COUNT: usize = 5;
        let (design, u, fw, fh) = (self.design, self.u, self.fw(), self.fh());
        let wide = (2800.0 * u).round() as usize;
        let left = (wide as f32 - fw) / 2.0;
        let mut background = self.backdrop(&design.background, design.rgb, wide, 0.5)?;
        // Más oscuro detrás del texto.
        for (i, p) in background.data.chunks_exact_mut(4).enumerate() {
            let (x, y) = (((i % wide) as f32 - left) / fw - 0.5, (i / wide) as f32 / fh - 0.5);
            let near = 1.0 - ((x / 0.47).powi(2) + (y / 0.39).powi(2)).sqrt();
            let keep = 1.0 - 0.6 * near.clamp(0.0, 1.0);
            p[..3].iter_mut().for_each(|c| *c = (f32::from(*c) * keep) as u8);
        }
        let k = 190.0 * u;
        let slope = 2.0 * k / fh;
        let step = (fw + 2.0 * k) / COUNT as f32;
        for i in 0..COUNT {
            // Dónde empieza la banda `n` a esta altura.
            let edge = move |n: usize, y: f32| left - k + step * n as f32 + k - slope * y;
            let band = background.clone().masked(|x, y| (x - edge(i, y) + 0.5).min(edge(i + 1, y) + 1.5 - x));
            let late = (COUNT - 1 - i) as f32 * 45.0;
            let out = (1180.0 + late).min(1400.0);
            self.add(
                &format!("banda{i}"),
                &band,
                &[
                    (late, -1.3, 0.0, 1.0, 1.0, Linear),
                    (late + 380.0, 0.0, 0.0, 1.0, 1.0, Out),
                    (800.0 + late, 0.0, 0.0, 1.0, 1.0, Linear),
                    (out, 1.3, 0.0, 1.0, 1.0, In),
                ],
            );
            let rgb = if i == COUNT / 2 { design.rgb } else { design.rgb2 };
            let line = Img::paint(wide, self.h, |x, y| {
                let d = (x - edge(i + 1, y) + 3.0 * u).abs() / (1.0 + slope * slope).sqrt();
                (bgr(rgb), 3.5 * u + 0.5 - d)
            });
            self.add(
                &format!("borde{i}"),
                &line,
                &[
                    (late, -1.3, 0.0, 1.0, 1.0, Linear),
                    (late + 380.0, 0.0, 0.0, 1.0, 1.0, Out),
                    (late + 560.0, 0.0, 0.0, 1.0, 0.0, Linear),
                    (800.0 + late, 0.0, 0.0, 1.0, 0.0, Linear),
                    (820.0 + late, 0.0, 0.0, 1.0, 1.0, Linear),
                    (out, 1.3, 0.0, 1.0, 1.0, In),
                ],
            );
        }
        let coming = [
            (330.0, -0.08, 0.0, 1.0, 0.0, Linear),
            (560.0, 0.0, 0.0, 1.0, 1.0, Out),
            (850.0, 0.01, 0.0, 1.0, 1.0, Linear),
            (1020.0, 0.35, 0.0, 1.0, 0.0, In),
        ];
        let figure = self.figure(&design.image, design.image_x)?;
        if let Some(figure) = &figure {
            self.add("figura", figure, &coming);
        }
        let y = if figure.is_some() { 0.8 } else { 0.48 };
        let mut text = self.write((0.5, y), 215.0, 0.9)?;
        if design.platforms {
            for (i, rgb) in [0x9146FF, 0xFF0033, 0x53FC18].into_iter().enumerate() {
                let bar = Img::paint(4, 4, |_, _| (bgr(rgb), 1.0));
                let x = fw / 2.0 + (i as f32 * 108.0 - 150.0) * u;
                text.draw(&bar, (x, (y + 0.135) * fh, 84.0 * u, 12.0 * u), 1.0);
            }
        }
        let text = if figure.is_some() { text.with_shadow(50.0 * u, 0.85) } else { text };
        self.add("texto", &text, &coming);
        Ok(())
    }
}

fn build(design: &Design, height: usize) -> Result<Built> {
    let (base, cut, _) = design.template.times();
    let mut maker = Maker {
        design,
        w: height * 16 / 9,
        h: height,
        u: height as f32 / 1080.0,
        base,
        layers: Vec::new(),
        pictures: Vec::new(),
    };
    match design.template {
        Template::Break => maker.shatter()?,
        Template::Wave => maker.wave()?,
        Template::Clash => maker.clash()?,
        Template::Bands => maker.bands()?,
    }
    let sound = sound(design)?;
    let spec = Spec {
        duration_ms: design.duration_ms.clamp(DURATIONS.0, DURATIONS.1),
        cut: cut / base,
        sound: if sound.is_empty() { String::new() } else { SOUND.into() },
        volume: design.volume.clamp(0.0, 1.0),
        layers: maker.layers,
    };
    Ok(Built { spec, pictures: maker.pictures, sound })
}

// ---------- Sonido ----------

/// Aire: ruido filtrado cuyo tono sube hasta `peak` y luego baja.
fn whoosh(seconds: f32, peak: f32, low: f32, high: f32, seed: u32) -> Vec<f32> {
    let rate = SAMPLE_RATE as f32;
    let frames = (seconds * rate) as usize;
    let mut out = vec![0.0; frames * CHANNELS];
    let fall = (seconds - peak).max(0.05);
    for channel in 0..CHANNELS {
        let mut dice = Dice(seed * 2 + channel as u32 + 1);
        let (mut l, mut b) = (0.0, 0.0);
        for i in 0..frames {
            let t = i as f32 / rate;
            let (level, pitch) = if t < peak {
                ((t / peak).powf(2.2), t / peak)
            } else {
                ((-(t - peak) * 5.5 / fall).exp(), 1.0 - (t - peak) / fall)
            };
            let g = 2.0 * (std::f32::consts::PI * low * (high / low).powf(pitch.clamp(0.0, 1.0)) / rate).sin();
            l += g * b;
            let h = dice.between(-1.0, 1.0) - l - b / 1.1;
            b += g * h;
            out[i * CHANNELS + channel] = b * level * ((seconds - t) / 0.05).clamp(0.0, 1.0);
        }
    }
    normalized(out)
}

/// Un golpe: un grave que cae, el chasquido y los restos.
fn hit() -> Vec<f32> {
    let rate = SAMPLE_RATE as f32;
    let mut dice = Dice(77);
    let (mut phase, mut low) = (0.0, 0.0);
    let mut out = Vec::new();
    for i in 0..(1.1 * rate) as usize {
        let t = i as f32 / rate;
        phase += std::f32::consts::TAU * (44.0 + 110.0 * (-t * 26.0).exp()) / rate;
        let white = dice.between(-1.0, 1.0);
        low += (white - low) * 0.22;
        let debris = low * (-t * 7.0).exp() * if dice.between(0.0, 1.0) > 0.994 { 2.5 } else { 0.5 };
        let value: f32 = (phase.sin() * 1.2 * (-t * 7.5).exp() + white * 0.8 * (-t * 60.0).exp() + debris).tanh();
        out.extend([value * (t / 0.0015).min(1.0) * ((1.1 - t) / 0.1).min(1.0); CHANNELS]);
    }
    normalized(out)
}

fn normalized(mut samples: Vec<f32>) -> Vec<f32> {
    let peak = samples.iter().fold(0f32, |peak, s| peak.max(s.abs()));
    if peak > 0.001 {
        samples.iter_mut().for_each(|s| *s *= 0.95 / peak);
    }
    samples
}

fn sound(design: &Design) -> Result<Vec<f32>> {
    let (base, cut, beat) = design.template.times();
    let stretch = design.duration_ms.clamp(DURATIONS.0, DURATIONS.1) as f32 / base;
    let mut parts: Vec<(f32, Vec<f32>, f32)> = Vec::new();
    // El aire acompaña a lo que entra y a lo que sale.
    let air = |level: f32| {
        [
            (0.0, whoosh(0.6 * stretch, 0.28 * stretch, 160.0, 1900.0, 51), level),
            (cut + 60.0, whoosh(0.62 * stretch, 0.34 * stretch, 160.0, 2100.0, 57), level),
        ]
    };
    match design.sound {
        Sound::None => return Ok(Vec::new()),
        Sound::Air => parts.extend(air(0.55)),
        Sound::Water => parts.extend([
            (0.0, whoosh(stretch, 0.5 * stretch, 110.0, 620.0, 21), 0.75),
            (cut - 180.0, whoosh(stretch, 0.45 * stretch, 130.0, 760.0, 27), 0.6),
            (150.0, whoosh(1.3 * stretch, 0.6 * stretch, 45.0, 120.0, 33), 0.55),
        ]),
        Sound::Hit => {
            parts.extend(air(0.22));
            parts.push((beat, hit(), 0.95));
        }
        Sound::File => {
            ensure!(!design.sound_file.is_empty(), "{}", tr("Elige el archivo de sonido.", "Choose the sound file."));
            let name = file_name(&design.sound_file);
            let file = super::chime::load(&design.sound_file, 1.0)
                .with_context(|| trf!("No se puede abrir el sonido «{name}»", "Can't open the sound “{name}”"))?;
            if design.at_hit {
                parts.extend(air(0.22));
            }
            parts.push((if design.at_hit { beat } else { 0.0 }, normalized(file), 0.95));
        }
    }
    let mut out: Vec<f32> = Vec::new();
    for (ms, samples, level) in parts {
        let at = (ms.max(0.0) * stretch / 1000.0 * SAMPLE_RATE as f32) as usize * CHANNELS;
        if out.len() < at + samples.len() {
            out.resize(at + samples.len(), 0.0);
        }
        out[at..].iter_mut().zip(samples).for_each(|(out, s)| *out += s * level);
    }
    let peak = out.iter().fold(0f32, |peak, s| peak.max(s.abs()));
    if peak > 0.95 {
        out.iter_mut().for_each(|s| *s *= 0.95 / peak);
    }
    Ok(out)
}

// ---------- Vista previa ----------

/// Un pase de la transición, en pequeño.
pub struct Preview {
    pub size: (u32, u32),
    pub frame_ms: u32,
    /// BGRA opaco.
    pub frames: Vec<Vec<u8>>,
    /// Con su volumen.
    pub sound: Vec<f32>,
}

const PREVIEW: (usize, usize) = (480, 270);
const PREVIEW_MS: u32 = 40;
/// Al acabar, un respiro en la escena nueva y otro en la de antes.
const REST: (usize, usize) = (12, 8);

/// La vista previa de un diseño sin guardar.
pub fn preview(design: &Design) -> Result<Preview> {
    let mut built = build(design, PREVIEW.1)?;
    let volume = design.volume.clamp(0.0, 1.0);
    built.sound.iter_mut().for_each(|s| *s *= volume);
    let pictures = built.pictures;
    let animation = Animation::assemble("", built.spec, None, |file| {
        pictures.iter().find(|(name, _)| name == file).map(|(_, p)| p.clone()).context("falta una capa")
    })?;
    Ok(play(&animation, built.sound))
}

/// La vista previa de una ya guardada, aunque no sea de una plantilla. La
/// carpeta se pide antes: ver [`animation::folder`].
pub fn preview_saved(folder: &Path, name: &str) -> Result<Preview> {
    let animation = Animation::load(folder, name)?;
    let sound = animation.sound.as_ref().map(|s| s.to_vec()).unwrap_or_default();
    Ok(play(&animation, sound))
}

fn play(animation: &Animation, sound: Vec<f32>) -> Preview {
    let (w, h) = PREVIEW;
    let label = |text: &str, rgb: u32| {
        let mut out = Img::paint(w, h, |_, _| (bgr(rgb), 1.0));
        let font = platform::text::Font { family: "Segoe UI".into(), weight: 600, size: 20.0 };
        if let Ok(card) = platform::text::render(text, &font, 0xB8C0CC, None) {
            let card = Img { w: card.width as usize, h: card.height as usize, data: card.data };
            let size = (card.w as f32, card.h as f32);
            let at = (((w as f32 - size.0) / 2.0).round(), ((h as f32 - size.1) / 2.0).round());
            out.draw(&card, (at.0, at.1, size.0, size.1), 1.0);
        }
        out
    };
    let before = label(tr("Escena que sale", "Scene going out"), 0x23272F);
    let after = label(tr("Escena que entra", "Scene coming in"), 0x3B4454);
    let count = (animation.duration.as_millis() as u32).div_ceil(PREVIEW_MS);
    // Cada capa se reduce una vez, no en cada fotograma.
    let mut small: std::collections::HashMap<*const u8, Img> = std::collections::HashMap::new();
    let mut frames = Vec::new();
    for i in 0..count {
        let t = i as f32 / count as f32;
        let mut frame = if t < animation.cut { before.clone() } else { after.clone() };
        for shown in animation.at(t, (w as f32, h as f32)) {
            let (iw, ih, data) = shown.image.pixels();
            let (_, _, rw, rh) = shown.rect;
            let image = small.entry(data.as_ptr()).or_insert_with(|| {
                let mut image = Img { w: iw, h: ih, data: data.to_vec() };
                while image.w as f32 > rw * 2.0 && image.h as f32 > rh * 2.0 && image.w.min(image.h) > 3 {
                    image = image.halved();
                }
                image
            });
            frame.draw(image, shown.rect, shown.opacity);
        }
        frames.push(frame.data);
    }
    frames.extend(std::iter::repeat_n(after.data, REST.0));
    frames.extend(std::iter::repeat_n(before.data, REST.1));
    Preview { size: (w as u32, h as u32), frame_ms: PREVIEW_MS, frames, sound }
}

// ---------- Guardar ----------

fn same(a: &str, b: &str) -> bool {
    // Windows no distingue mayúsculas en las carpetas.
    a.to_lowercase() == b.to_lowercase()
}

/// El nombre, listo para ser el de una carpeta.
pub fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    ensure!(!name.is_empty(), "{}", tr("Ponle un nombre.", "Give it a name."));
    ensure!(name.chars().count() <= 40, "{}", tr("El nombre es demasiado largo.", "The name is too long."));
    let stem = name.split('.').next().unwrap_or_default().to_lowercase();
    let reserved = ["con", "prn", "aux", "nul"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    let bad = name.chars().any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c));
    ensure!(
        !bad && !reserved && !name.starts_with('.') && !name.ends_with('.'),
        "{}",
        tr("Ese nombre no vale: evita \\ / : * ? \" < > | y los puntos al principio o al final.", "That name can't be used: avoid \\ / : * ? \" < > | and dots at the start or end.")
    );
    Ok(name.to_string())
}

/// `base`, o `base 2`, `base 3`… si ya está.
pub fn free_name(base: &str) -> String {
    let taken = animation::list();
    let is_taken = |name: &String| taken.iter().any(|t| same(t, name));
    let names = std::iter::once(base.to_string()).chain((2..).map(|n| format!("{base} {n}")));
    names.into_iter().find(|name| !is_taken(name)).unwrap_or_default()
}

/// ¿Lo tiene ya otra que no sea `old`?
fn ensure_free(name: &str, old: Option<&str>) -> Result<()> {
    if !old.is_some_and(|old| same(old, name)) && animation::list().iter().any(|n| same(n, name)) {
        bail!("{}", trf!("Ya hay una transición que se llama «{name}».", "There is already a transition named “{name}”."));
    }
    Ok(())
}

/// Una carpeta recién leída o escrita puede seguir abierta un momento (el motor,
/// el antivirus), y entonces Windows no deja moverla: se insiste un poco.
fn patiently<E>(work: impl Fn() -> Result<(), E>) -> Result<(), E> {
    for _ in 0..25 {
        if work().is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    work()
}

/// Lo que hay que guardar, ya comprobado. Tarda: se ejecuta en segundo plano.
pub struct Save {
    design: Design,
    folder: PathBuf,
    pub name: String,
    old: Option<String>,
}

impl Save {
    /// `old`: la que se estaba editando, que desaparece si cambia de nombre.
    pub fn new(design: &Design, name: &str, old: Option<&str>) -> Result<Self> {
        let name = clean_name(name)?;
        ensure_free(&name, old)?;
        Ok(Self { design: design.clone(), folder: animation::folder(), name, old: old.map(str::to_string) })
    }

    /// Dibuja todas las capas y las guarda. Si algo falla, la de antes sigue entera.
    pub fn run(self) -> Result<()> {
        let built = build(&self.design, HEIGHT)?;
        let new = self.folder.join(format!(".{}", self.name));
        if new.exists() {
            std::fs::remove_dir_all(&new)?;
        }
        std::fs::create_dir_all(&new)?;
        let done = write(&new, &self.design, built).and_then(|()| self.swap(&new));
        if done.is_err() {
            std::fs::remove_dir_all(&new).ok();
        }
        done.with_context(|| tr("No se pudo guardar", "Couldn't save it"))
    }

    fn swap(&self, new: &Path) -> Result<()> {
        let target = self.folder.join(&self.name);
        let Some(previous) = self.old.as_ref().map(|old| self.folder.join(old)).filter(|dir| dir.exists()) else {
            return Ok(patiently(|| std::fs::rename(new, &target))?);
        };
        let aside = self.folder.join(format!(".{}.antes", self.name));
        if aside.exists() {
            std::fs::remove_dir_all(&aside)?;
        }
        patiently(|| std::fs::rename(&previous, &aside))?;
        if let Err(e) = patiently(|| std::fs::rename(new, &target)) {
            patiently(|| std::fs::rename(&aside, &previous))?;
            return Err(e.into());
        }
        // Ya no hace falta; si no se puede borrar, no se lista.
        std::fs::remove_dir_all(&aside).ok();
        Ok(())
    }
}

fn write(dir: &Path, design: &Design, built: Built) -> Result<()> {
    #[derive(Serialize)]
    struct File<'a> {
        #[serde(flatten)]
        spec: &'a Spec,
        design: &'a Design,
    }
    let mut design = design.clone();
    for (name, file) in design.files() {
        if file.is_empty() {
            continue;
        }
        let from = PathBuf::from(file.as_str());
        let to = match from.extension() {
            Some(extension) => format!("{name}.{}", extension.to_string_lossy()),
            None => name.to_string(),
        };
        std::fs::copy(&from, dir.join(&to)).with_context(|| format!("«{}»", from.display()))?;
        *file = to;
    }
    for (file, picture) in &built.pictures {
        let (w, h, data) = picture.pixels();
        // El PNG lleva el color sin multiplicar por la opacidad.
        let straight: Vec<u8> = data
            .chunks_exact(4)
            .flat_map(|p| {
                let a = u32::from(p[3]).max(1);
                let c = |v: u8| ((u32::from(v) * 255 + a / 2) / a).min(255) as u8;
                [c(p[0]), c(p[1]), c(p[2]), p[3]]
            })
            .collect();
        // Sus nombres (`figura`, `texto`…) nunca son los de los originales.
        platform::wic::write_png(&dir.join(file).to_string_lossy(), w as u32, h as u32, &straight)
            .map_err(|e| anyhow!("{e:?}"))?;
    }
    if !built.sound.is_empty() {
        std::fs::write(dir.join(SOUND), super::chime::wav(&built.sound))?;
    }
    let file = File { spec: &built.spec, design: &design };
    std::fs::write(dir.join(animation::FILE), serde_json::to_vec_pretty(&file)?)?;
    Ok(())
}

/// Cambia el nombre sin tocar nada más. Devuelve el que queda y lo que falta
/// por hacer, que puede tardar.
pub fn rename(old: &str, name: &str) -> Result<(String, impl FnOnce() -> Result<()> + Send + use<>)> {
    let name = clean_name(name)?;
    ensure_free(&name, Some(old))?;
    let folder = animation::folder();
    let (from, to) = (folder.join(old), folder.join(&name));
    let work = move || {
        patiently(|| std::fs::rename(&from, &to)).with_context(|| tr("No se pudo cambiar el nombre", "Couldn't rename it"))
    };
    Ok((name, work))
}

/// Copia una transición con otro nombre, que devuelve.
pub fn duplicate(name: &str) -> Result<String> {
    let folder = animation::folder();
    let copy = free_name(&trf!("{name} copia", "{name} copy"));
    let to = folder.join(clean_name(&copy)?);
    std::fs::create_dir_all(&to)?;
    for entry in std::fs::read_dir(folder.join(name))? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(copy)
}

/// La manda a la papelera de reciclaje. Devuelve lo que falta por hacer, que
/// puede tardar.
pub fn delete(name: &str) -> Result<impl FnOnce() -> Result<()> + Send + use<>> {
    ensure!(animation::list().iter().any(|n| n == name), "«{name}» ya no está");
    let dir = animation::folder().join(name);
    let work = move || {
        patiently(|| platform::process::recycle(&dir))
            .map_err(|e| anyhow!(e))
            .with_context(|| tr("No se pudo eliminar", "Couldn't delete it"))
    };
    Ok(work)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn use_folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        crate::config::use_test_dir(dir.path().to_path_buf());
        dir
    }

    fn save(design: &Design, name: &str, old: Option<&str>) -> Result<()> {
        Save::new(design, name, old)?.run()
    }

    fn picture(dir: &Path, name: &str) -> String {
        let path = dir.join(name).to_string_lossy().into_owned();
        let pixels: Vec<u8> =
            (0..40 * 60).flat_map(|i| [30, 90, (i % 40) as u8 * 6, if i % 40 < 5 { 0 } else { 255 }]).collect();
        platform::wic::write_png(&path, 40, 60, &pixels).unwrap();
        path
    }

    /// En el momento del cambio la escena de detrás no se puede ver.
    #[test]
    fn every_template_covers_the_cut_and_leaves_the_screen_clean() {
        let dir = use_folder();
        let image = picture(dir.path(), "figura.png");
        for template in Template::ALL {
            for image in ["", &image] {
                let design = Design { image: image.into(), image2: image.into(), ..Design::new(template) };
                let built = build(&design, 270).unwrap();
                let pictures = built.pictures;
                let find = |f: &str| Ok(pictures.iter().find(|(n, _)| n == f).unwrap().1.clone());
                let animation = Animation::assemble("", built.spec, None, find).unwrap();
                let covered = |t: f32| {
                    let mut frame = Img::new(480, 270);
                    for shown in animation.at(t, (480.0, 270.0)) {
                        let (w, h, data) = shown.image.pixels();
                        frame.draw(&Img { w, h, data: data.to_vec() }, shown.rect, shown.opacity);
                    }
                    frame.data.chunks_exact(4).filter(|p| p[3] > 250).count() as f32 / (480.0 * 270.0)
                };
                for t in [animation.cut - 0.01, animation.cut] {
                    assert!(covered(t) > 0.995, "{template:?} en {t}: {}", covered(t));
                }
                let ends = (covered(0.0), covered(0.999));
                assert!(ends.0 < 0.02 && ends.1 < 0.05, "{template:?}: {ends:?}");
            }
        }
    }

    #[test]
    fn a_design_is_saved_renamed_copied_and_read_back() {
        let dir = use_folder();
        let sound = dir.path().join("pum.wav");
        std::fs::write(&sound, super::super::chime::wav(&hit())).unwrap();
        let design = Design {
            image: picture(dir.path(), "figura.png"),
            sound: Sound::File,
            sound_file: sound.to_string_lossy().into_owned(),
            text: "¡Ñandú!".into(),
            ..Design::new(Template::Clash)
        };
        save(&design, " Mía ", None).unwrap();
        assert_eq!(animation::list(), ["Mía"]);
        let read = Design::read("Mía").unwrap();
        assert!(Path::new(&read.image).is_file() && Path::new(&read.sound_file).is_file() && read.image != design.image);
        assert_eq!((&read.text, read.template), (&design.text, design.template));
        // Se carga como cualquier otra, con su sonido.
        assert!(Animation::load(&animation::folder(), "Mía").unwrap().sound.is_some());
        assert_eq!(duplicate("Mía").unwrap(), "Mía copia");
        assert_eq!(free_name("mía"), "mía 2");
        assert!(rename("Mía copia", "mía").is_err());
        let (new, work) = rename("Mía copia", "MÍA COPIA").unwrap();
        work().unwrap();
        assert!(animation::list().contains(&new) && new == "MÍA COPIA");
        // Otra no puede quitarle el nombre, y editarla la sustituye.
        assert!(save(&design, "mía", None).is_err());
        save(&Design { text: "otro".into(), ..read }, "Suya", Some("Mía")).unwrap();
        assert_eq!(animation::list().len(), 2);
        assert_eq!(Design::read("Suya").unwrap().text, "otro");
        assert!(Path::new(&Design::read("Suya").unwrap().image).is_file());
        // Si algo falla, lo de antes sigue igual.
        assert!(save(&Design { image: "C:/no/existe.png".into(), ..design }, "Suya", Some("Suya")).is_err());
        assert_eq!(Design::read("Suya").unwrap().text, "otro");
        let left = std::fs::read_dir(animation::folder()).unwrap().flatten();
        assert_eq!(left.filter(|e| e.file_name().to_string_lossy().starts_with('.')).count(), 0);
    }

    #[test]
    fn names_that_are_not_folders_are_refused() {
        for name in ["", "  ", "a/b", "..", "..\\x", "con", "NUL.txt", "com1", "a:b", "fin."] {
            assert!(clean_name(name).is_err(), "{name:?}");
        }
        assert_eq!(clean_name(" Táctica 2 ").unwrap(), "Táctica 2");
    }

    /// Dibuja lo que diga `DESIGN_JSON` (lista de [nombre, diseño]) en la carpeta
    /// de configuración `DESIGN_OUT`, con una hoja de cada vista previa.
    #[test]
    #[ignore]
    fn save_designs_from_a_file() {
        let out = PathBuf::from(std::env::var("DESIGN_OUT").unwrap());
        crate::config::use_test_dir(out.clone());
        let json = std::fs::read(std::env::var("DESIGN_JSON").unwrap()).unwrap();
        let list: Vec<(String, Design)> = serde_json::from_slice(&json).unwrap();
        for (name, design) in list {
            let start = std::time::Instant::now();
            let preview = preview(&design).unwrap();
            let quick = start.elapsed();
            let old = animation::list().contains(&name).then_some(name.as_str());
            save(&design, &name, old).unwrap();
            println!("{name}: vista previa {quick:?}, guardar {:?}", start.elapsed() - quick);
            let (w, h) = PREVIEW;
            let (cols, rows, total) = (5, 4, preview.frames.len() - REST.0 - REST.1);
            let mut sheet = Img::new(w * cols, h * rows);
            for i in 0..cols * rows {
                let frame = Img { w, h, data: preview.frames[i * total / (cols * rows)].clone() };
                sheet.draw(&frame, ((i % cols * w) as f32, (i / cols * h) as f32, w as f32, h as f32), 1.0);
            }
            let path = out.join(format!("{name}.png"));
            platform::wic::write_png(&path.to_string_lossy(), sheet.w as u32, sheet.h as u32, &sheet.data).unwrap();
        }
    }
}
