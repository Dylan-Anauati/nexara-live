//! Transiciones propias: imágenes con transparencia que se mueven por delante y
//! tapan el cambio de escena. Cada una es una carpeta de `transiciones`, junto a
//! la configuración, con un `transicion.json` y sus imágenes.
//!
//! Las posiciones son fracciones del lienzo (0,5 es el centro): valen igual para
//! el horizontal y el vertical.

use super::compositor::{Picture, load_picture};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const FILE: &str = "transicion.json";
pub const MAX_MS: u32 = 5000;

#[derive(Serialize, Deserialize)]
pub(super) struct Spec {
    pub duration_ms: u32,
    /// En qué momento (0-1) cambia la escena de detrás.
    pub cut: f32,
    #[serde(default)]
    pub sound: String,
    #[serde(default = "one")]
    pub volume: f32,
    pub layers: Vec<LayerSpec>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct LayerSpec {
    /// Varias: se suceden a `fps`.
    pub images: Vec<String>,
    #[serde(default)]
    pub fps: f32,
    /// Al acabar las imágenes, vuelve a empezar (si no, se queda la última).
    #[serde(default)]
    pub repeat: bool,
    #[serde(default)]
    pub fit: Fit,
    pub keys: Vec<Key>,
}

/// A qué se refieren las medidas de una capa.
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Fit {
    /// `h`, al lado menor del lienzo; el ancho sale de la imagen, sin deformarla.
    #[default]
    Height,
    /// Al lienzo entero, aunque la deforme.
    Stretch,
    /// A un cuadro 16:9 centrado que cubre el lienzo: lo que no cabe se corta.
    Cover,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Key {
    pub t: f32,
    /// El centro.
    #[serde(default = "half")]
    pub x: f32,
    #[serde(default = "half")]
    pub y: f32,
    #[serde(default = "one")]
    pub w: f32,
    #[serde(default = "one")]
    pub h: f32,
    #[serde(default = "one")]
    pub opacity: f32,
    /// Cómo llega a este punto desde el anterior.
    #[serde(default)]
    pub ease: Ease,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Ease {
    #[default]
    Linear,
    /// Arranca despacio.
    In,
    /// Frena al llegar.
    Out,
    Both,
    /// De golpe.
    Step,
}

fn one() -> f32 {
    1.0
}

fn half() -> f32 {
    0.5
}

impl Ease {
    fn at(self, t: f32) -> f32 {
        match self {
            Ease::Linear => t,
            Ease::In => t * t * t,
            Ease::Out => 1.0 - (1.0 - t).powi(3),
            Ease::Both => super::core::ease(t),
            Ease::Step => f32::from(t >= 1.0),
        }
    }
}

struct Moving {
    images: Vec<Picture>,
    fps: f32,
    repeat: bool,
    fit: Fit,
    keys: Vec<Key>,
}

impl Moving {
    /// Dónde está en `t`, o `None` si no se ve.
    fn pose(&self, t: f32) -> Option<Key> {
        let next = self.keys.iter().position(|k| k.t > t).unwrap_or(self.keys.len());
        let from = *self.keys.get(next.checked_sub(1)?)?;
        // Sin siguiente, la capa ya ha acabado.
        let to = *self.keys.get(next)?;
        let part = to.ease.at(((t - from.t) / (to.t - from.t).max(1e-6)).clamp(0.0, 1.0));
        let mix = |a: f32, b: f32| a + (b - a) * part;
        Some(Key {
            t,
            x: mix(from.x, to.x),
            y: mix(from.y, to.y),
            w: mix(from.w, to.w),
            h: mix(from.h, to.h),
            opacity: mix(from.opacity, to.opacity),
            ease: Ease::Linear,
        })
    }

    fn image(&self, t: f32, secs: f32) -> &Picture {
        let count = self.images.len();
        let ix = ((t - self.keys[0].t).max(0.0) * secs * self.fps) as usize;
        &self.images[if self.repeat { ix % count } else { ix.min(count - 1) }]
    }
}

/// Lo que se pinta en un instante: imagen, rectángulo (px de lienzo) y opacidad.
pub struct Shown<'a> {
    pub image: &'a Picture,
    pub rect: (f32, f32, f32, f32),
    pub opacity: f32,
}

pub struct Animation {
    pub name: String,
    pub duration: Duration,
    pub cut: f32,
    /// Ya listo para sonar.
    pub sound: Option<Arc<Vec<f32>>>,
    layers: Vec<Moving>,
}

impl Animation {
    /// Lee la animación y todas sus imágenes: lleva un rato.
    pub fn load(folder: &Path, name: &str) -> Result<Self> {
        Self::open(&folder.join(name), name)
    }

    fn open(dir: &Path, name: &str) -> Result<Self> {
        let data = std::fs::read(dir.join(FILE)).context("no se puede leer transicion.json")?;
        let spec: Spec = serde_json::from_slice(&data).context("transicion.json no es válido")?;
        let sound = (!spec.sound.is_empty() && Path::new(&spec.sound).file_name().is_some_and(|f| f == spec.sound.as_str()))
            .then(|| super::chime::load(&dir.join(&spec.sound).to_string_lossy(), spec.volume.clamp(0.0, 1.0)))
            .flatten();
        Self::assemble(name, spec, sound, |file| load_picture(&dir.join(file).to_string_lossy()))
    }

    /// `read`: de dónde sale cada imagen. `sound` ya lleva su volumen.
    pub(super) fn assemble(
        name: &str,
        spec: Spec,
        sound: Option<Vec<f32>>,
        read: impl Fn(&str) -> Result<Picture>,
    ) -> Result<Self> {
        ensure!((1..=MAX_MS).contains(&spec.duration_ms), "duración de 1 a {MAX_MS} ms");
        let mut loaded: HashMap<String, Picture> = HashMap::new();
        let mut layers = Vec::new();
        for layer in spec.layers {
            ensure!(!layer.images.is_empty() && !layer.keys.is_empty(), "una capa sin imágenes o sin posiciones");
            ensure!(layer.keys.is_sorted_by(|a, b| a.t <= b.t), "las posiciones de una capa no están en orden");
            let mut images = Vec::new();
            for file in &layer.images {
                // Sólo lo que hay dentro de su carpeta.
                ensure!(Path::new(file).file_name().is_some_and(|f| f == file.as_str()), "«{file}» no es un archivo de la carpeta");
                let image = match loaded.get(file) {
                    Some(image) => image.clone(),
                    None => {
                        let image = read(file).with_context(|| format!("no se puede leer «{file}»"))?;
                        loaded.insert(file.clone(), image.clone());
                        image
                    }
                };
                images.push(image);
            }
            layers.push(Moving { images, fps: layer.fps.max(0.0), repeat: layer.repeat, fit: layer.fit, keys: layer.keys });
        }
        Ok(Self {
            name: name.to_string(),
            duration: Duration::from_millis(spec.duration_ms.into()),
            cut: spec.cut.clamp(0.0, 1.0),
            sound: sound.map(Arc::new),
            layers,
        })
    }

    /// Lo que se ve en `t` (0-1) en un lienzo de este tamaño, de atrás adelante.
    pub fn at(&self, t: f32, canvas: (f32, f32)) -> impl Iterator<Item = Shown<'_>> {
        let secs = self.duration.as_secs_f32();
        self.layers.iter().filter_map(move |layer| {
            let pose = layer.pose(t).filter(|p| p.opacity > 0.001)?;
            let image = layer.image(t, secs);
            let frame = match layer.fit {
                Fit::Cover => {
                    let h = canvas.1.max(canvas.0 * 9.0 / 16.0);
                    (h * 16.0 / 9.0, h)
                }
                _ => canvas,
            };
            let (w, h) = if layer.fit == Fit::Height {
                let h = pose.h * canvas.0.min(canvas.1);
                let (iw, ih) = image.size();
                (h * iw / ih.max(1.0), h)
            } else {
                (pose.w * frame.0, pose.h * frame.1)
            };
            let (x, y) = (canvas.0 / 2.0 + (pose.x - 0.5) * frame.0, canvas.1 / 2.0 + (pose.y - 0.5) * frame.1);
            (w >= 1.0 && h >= 1.0).then(|| Shown {
                image,
                rect: (x - w / 2.0, y - h / 2.0, w, h),
                opacity: pose.opacity.clamp(0.0, 1.0),
            })
        })
    }
}

/// Donde se buscan, junto a la configuración.
pub fn folder() -> PathBuf {
    crate::config::Config::path().with_file_name("transiciones")
}

/// Las que hay, por orden alfabético.
pub fn list() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join(FILE).is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        // Las que se están guardando (ver `design::save`).
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, json: &str) -> Result<Animation> {
        platform::wic::write_png(&dir.join("a.png").to_string_lossy(), 4, 2, &[255; 32]).unwrap();
        std::fs::write(dir.join(FILE), json).unwrap();
        Animation::open(dir, "prueba")
    }

    #[test]
    fn layers_travel_between_their_keys_and_then_leave() {
        let dir = tempfile::tempdir().unwrap();
        let json = r#"{"duration_ms": 1000, "cut": 0.5, "layers": [
            {"images": ["a.png"], "fit": "stretch", "keys": [{"t": 0.2, "x": -0.5}, {"t": 0.4}, {"t": 0.8, "opacity": 0}]},
            {"images": ["a.png"], "keys": [{"t": 0, "h": 0.5}, {"t": 1, "h": 0.5}]}]}"#;
        let animation = write(dir.path(), json).unwrap();
        let rects = |t: f32, canvas| -> Vec<_> { animation.at(t, canvas).map(|s| (s.rect, s.opacity)).collect() };
        assert_eq!(rects(0.1, (1920.0, 1080.0)), [((420.0, 270.0, 1080.0, 540.0), 1.0)], "la primera aún no sale");
        let half = rects(0.3, (1920.0, 1080.0))[0].0;
        assert!((half.0 + 960.0).abs() < 1.0 && half.2 == 1920.0, "{half:?}");
        assert!((rects(0.6, (1920.0, 1080.0))[0].1 - 0.5).abs() < 0.01);
        assert_eq!(rects(0.9, (1920.0, 1080.0)).len(), 1);
        assert_eq!(rects(0.9, (1080.0, 1920.0))[0].0, (0.0, 690.0, 1080.0, 540.0), "en vertical no se deforma");
    }

    #[test]
    fn a_covering_layer_is_cropped_instead_of_deformed() {
        let dir = tempfile::tempdir().unwrap();
        let json = r#"{"duration_ms": 1000, "cut": 0.5, "layers": [
            {"images": ["a.png"], "fit": "cover", "keys": [{"t": 0, "x": 0.25, "w": 0.5}, {"t": 1, "x": 0.25, "w": 0.5}]}]}"#;
        let animation = write(dir.path(), json).unwrap();
        let rect = |canvas| animation.at(0.5, canvas).next().unwrap().rect;
        assert_eq!(rect((1920.0, 1080.0)), (0.0, 0.0, 960.0, 1080.0));
        assert_eq!(rect((1080.0, 1080.0)), (-420.0, 0.0, 960.0, 1080.0));
    }

    #[test]
    fn broken_animations_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        for json in [
            "{",
            r#"{"duration_ms": 0, "cut": 0.5, "layers": []}"#,
            r#"{"duration_ms": 9, "cut": 0.5, "layers": [{"images": [], "keys": [{"t": 0}]}]}"#,
            r#"{"duration_ms": 9, "cut": 0.5, "layers": [{"images": ["../a.png"], "keys": [{"t": 0}]}]}"#,
            r#"{"duration_ms": 9, "cut": 0.5, "layers": [{"images": ["no.png"], "keys": [{"t": 0}]}]}"#,
            r#"{"duration_ms": 9, "cut": 0.5, "layers": [{"images": ["a.png"], "keys": [{"t": 1}, {"t": 0}]}]}"#,
        ] {
            assert!(write(dir.path(), json).is_err(), "{json}");
        }
    }
}
