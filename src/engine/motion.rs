//! Transición «Movimiento»: lo que está en las dos escenas viaja de su sitio en
//! la primera al de la segunda; lo demás se funde.

use super::capture::CaptureKey;
use super::core::ease;
use crate::config::{Crop, Scene, Source, SourceKind};

/// De dónde sale cada fuente de la escena mezclada.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin {
    /// Su índice en la escena que se va.
    From(usize),
    /// Su índice en la que llega.
    To(usize),
}

fn shown(source: &Source) -> bool {
    source.visible && source.w >= 1.0 && source.h >= 1.0 && source.opacity > 0.001
}

/// ¿Enseñan lo mismo? La misma cámara en otra escena es otra fuente, con otro id.
fn same(a: &SourceKind, b: &SourceKind) -> bool {
    match (a, b) {
        // Sólo hay uno de cada, aunque cambie su aspecto.
        (SourceKind::ChatFeed(_), SourceKind::ChatFeed(_))
        | (SourceKind::Chat(_), SourceKind::Chat(_))
        | (SourceKind::TwitchAlerts(_), SourceKind::TwitchAlerts(_))
        | (SourceKind::NowPlaying(_), SourceKind::NowPlaying(_)) => true,
        _ => match (CaptureKey::for_source(a), CaptureKey::for_source(b)) {
            (Some(CaptureKey::Display { display: a, .. }), Some(CaptureKey::Display { display: b, .. })) => a == b,
            (Some(a), Some(b)) => a == b,
            _ => a == b,
        },
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// La escena a medio camino (`t` de 0 a 1) y de dónde sale cada fuente.
pub fn blend(from: &Scene, to: &Scene, t: f32) -> (Scene, Vec<Origin>) {
    let travel = ease(t);
    // Lo nuevo aparece en la primera mitad y lo viejo se va en la segunda: a la
    // vez, se transparentaría el negro de detrás.
    let (appear, vanish) = (ease(t * 2.0), 1.0 - ease(t * 2.0 - 1.0));
    let mut partner: Vec<Option<usize>> = vec![None; from.sources.len()];
    let pairs: Vec<Option<usize>> = to
        .sources
        .iter()
        .enumerate()
        .map(|(i, source)| {
            let free = |j: &usize| {
                partner[*j].is_none() && shown(&from.sources[*j]) && same(&from.sources[*j].kind, &source.kind)
            };
            let found = shown(source).then(|| (0..from.sources.len()).find(free)).flatten();
            if let Some(j) = found {
                partner[j] = Some(i);
            }
            found
        })
        .collect();

    let mut scene = Scene { id: to.id, name: String::new(), sources: Vec::new() };
    let mut origins = Vec::new();
    let mut push = |source: Source, origin: Origin| {
        scene.sources.push(source);
        origins.push(origin);
    };
    // Lo que se va conserva su altura: justo encima de lo que tenía debajo.
    let leaving = |start: usize, push: &mut dyn FnMut(Source, Origin)| {
        for j in start..from.sources.len() {
            if partner[j].is_some() {
                break;
            }
            if shown(&from.sources[j]) {
                let mut source = from.sources[j].clone();
                source.opacity *= vanish;
                push(source, Origin::From(j));
            }
        }
    };
    leaving(0, &mut push);
    for (i, target) in to.sources.iter().enumerate() {
        if !shown(target) {
            continue;
        }
        let mut source = target.clone();
        let Some(j) = pairs[i] else {
            source.opacity *= appear;
            push(source, Origin::To(i));
            continue;
        };
        let start = &from.sources[j];
        (source.x, source.y) = (mix(start.x, target.x, travel), mix(start.y, target.y, travel));
        (source.w, source.h) = (mix(start.w, target.w, travel), mix(start.h, target.h, travel));
        let (a, b) = (&start.crop, &target.crop);
        source.crop = Crop {
            left: mix(a.left, b.left, travel),
            top: mix(a.top, b.top, travel),
            right: mix(a.right, b.right, travel),
            bottom: mix(a.bottom, b.bottom, travel),
        };
        source.opacity = mix(start.opacity, target.opacity, travel);
        // Un círculo no se vuelve rectángulo de golpe: se funden por el camino.
        if start.effects != target.effects {
            let mut old = start.clone();
            (old.x, old.y, old.w, old.h, old.crop) = (source.x, source.y, source.w, source.h, source.crop);
            old.opacity = source.opacity * vanish;
            source.opacity *= appear;
            push(old, Origin::From(j));
        }
        push(source, Origin::To(i));
        leaving(j + 1, &mut push);
    }
    (scene, origins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Mask;

    fn source(kind: SourceKind, (x, y, w, h): (f32, f32, f32, f32)) -> Source {
        let mut source = Source::new("f", kind, (1920, 1080));
        source.set_rect((x, y, w, h));
        source
    }

    fn scene(sources: Vec<Source>) -> Scene {
        let mut scene = Scene::new("e");
        scene.sources = sources;
        scene
    }

    const FULL: (f32, f32, f32, f32) = (0.0, 0.0, 1920.0, 1080.0);
    const CORNER: (f32, f32, f32, f32) = (1440.0, 810.0, 480.0, 270.0);

    fn camera(rect: (f32, f32, f32, f32)) -> Source {
        source(SourceKind::Camera { device_id: "c".into() }, rect)
    }

    fn game() -> Source {
        source(SourceKind::Window { window_id: 7, title: String::new() }, FULL)
    }

    #[test]
    fn the_camera_travels_to_its_corner() {
        let (from, to) = (scene(vec![camera(FULL)]), scene(vec![game(), camera(CORNER)]));
        let at = |t: f32| {
            let (mixed, origins) = blend(&from, &to, t);
            assert_eq!(origins, [Origin::To(0), Origin::To(1)], "el juego entra por detrás de la cámara");
            (mixed.sources[0].opacity, mixed.sources[1].clone())
        };
        let (game, start) = at(0.0);
        assert_eq!((game, start.rect(), start.opacity), (0.0, FULL, 1.0));
        let (_, middle) = at(0.5);
        assert_eq!(middle.rect(), (720.0, 405.0, 1200.0, 675.0));
        let (game, end) = at(1.0);
        assert_eq!((game, end.rect()), (1.0, CORNER));
    }

    #[test]
    fn what_leaves_keeps_its_place_in_the_stack() {
        let logo = source(SourceKind::Image { path: "logo.png".into() }, CORNER);
        let back = source(SourceKind::Color { rgb: 1 }, FULL);
        let from = scene(vec![back, game(), logo]);
        let (mixed, origins) = blend(&from, &scene(vec![game()]), 0.25);
        assert_eq!(origins, [Origin::From(0), Origin::To(0), Origin::From(2)]);
        assert!(mixed.sources.iter().all(|s| s.opacity == 1.0), "se van en la segunda mitad");
        let (mixed, _) = blend(&from, &scene(vec![game()]), 1.0);
        assert_eq!((mixed.sources[0].opacity, mixed.sources[2].opacity), (0.0, 0.0));
    }

    #[test]
    fn a_new_shape_is_faded_in_and_hidden_sources_do_not_take_part() {
        let mut round = camera(CORNER);
        round.effects.mask = Mask::Circle;
        let (from, to) = (scene(vec![camera(FULL)]), scene(vec![round]));
        let (mixed, origins) = blend(&from, &to, 0.5);
        assert_eq!(origins, [Origin::From(0), Origin::To(0)]);
        assert_eq!(mixed.sources[0].rect(), mixed.sources[1].rect());
        assert_eq!((mixed.sources[0].opacity, mixed.sources[1].opacity), (1.0, 1.0), "sin hueco a mitad de camino");
        let mut hidden = camera(FULL);
        hidden.visible = false;
        let (mixed, _) = blend(&scene(vec![hidden]), &scene(vec![camera(CORNER)]), 0.0);
        assert_eq!((mixed.sources.len(), mixed.sources[0].opacity), (1, 0.0));
        // Dos copias de la misma cámara no se emparejan con una sola.
        let (_, origins) = blend(&scene(vec![camera(FULL)]), &scene(vec![camera(CORNER), camera(FULL)]), 0.5);
        assert_eq!(origins, [Origin::To(0), Origin::To(1)]);
    }
}
