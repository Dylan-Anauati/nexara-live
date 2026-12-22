//! Cuándo se da por cortado el celular, cuándo ha vuelto y qué hacer entonces.
//! Sólo decide: quien mueve las escenas y termina el directo es `ui/show.rs`, y
//! quien pone «Ya vuelvo» en la fuente, `engine/phone.rs`.

use std::time::{Duration, Instant};

/// Sin imagen, para darlo por cortado; y con ella, seguida, para darlo por vuelto.
const CUT: Duration = Duration::from_secs(3);
const BACK: Duration = Duration::from_secs(3);
/// Un hueco así ya no es «seguida».
const GAP: Duration = Duration::from_millis(500);

/// Si hay señal, sin parpadeos.
#[derive(Default)]
pub struct Signal {
    gone: bool,
    steady: Option<Instant>,
}

impl Signal {
    /// `last`: la última imagen; `None` si aún no ha llegado ninguna.
    /// Devuelve si está cortado.
    pub fn step(&mut self, now: Instant, last: Option<Instant>) -> bool {
        let Some(last) = last else {
            *self = Self::default();
            return false;
        };
        let silent = now.saturating_duration_since(last);
        if silent >= GAP {
            self.steady = None;
            self.gone |= silent >= CUT;
        } else {
            let since = *self.steady.get_or_insert(now);
            self.gone &= now.saturating_duration_since(since) < BACK;
        }
        self.gone
    }
}

/// Lo que se ve ahora.
#[derive(Clone, Copy)]
pub struct Seen {
    pub streaming: bool,
    /// La fuente se ve en la escena en emisión.
    pub on_air: bool,
    pub studio: bool,
    pub last_image: Option<Instant>,
    pub left_on_purpose: bool,
    /// Pidió «Ya vuelvo» desde el teléfono: este corte no termina el directo.
    pub be_right_back: bool,
    pub scene: u64,
    /// La escena elegida para los cortes, si la hay y no es ésta.
    pub cut_scene: Option<u64>,
    /// Cuánto se espera para terminar el directo; `None`: siempre.
    pub end_after: Option<Duration>,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    /// Se cortó. Sin escena, la fuente ya enseña «Ya vuelvo».
    Hide { scene: Option<u64> },
    Return { scene: u64 },
    EndStream,
}

struct Hidden {
    since: Instant,
    /// La del celular, y la que tiene que seguir puesta.
    back: u64,
    showing: u64,
    ended: bool,
}

#[derive(Default)]
pub struct Cut {
    signal: Signal,
    hidden: Option<Hidden>,
    /// En este directo ya llegó imagen: lo perdido antes de empezar no es un corte.
    arrived: bool,
    /// Alguien cambió de escena: hasta que vuelva la señal, no se toca nada.
    hands_off: bool,
}

impl Cut {
    /// Si ahora manda ella en la escena.
    pub fn hiding(&self) -> bool {
        self.hidden.is_some()
    }

    pub fn step(&mut self, now: Instant, seen: Seen) -> Option<Action> {
        let gone = self.signal.step(now, seen.last_image);
        if !gone {
            self.hands_off = false;
        }
        let fresh = seen.last_image.is_some_and(|last| now.saturating_duration_since(last) < GAP);
        self.arrived = seen.streaming && (self.arrived || fresh);
        if !seen.streaming || seen.studio || seen.last_image.is_none() {
            self.hidden = None;
            return None;
        }
        let Some(hidden) = &mut self.hidden else {
            if !gone || self.hands_off || !seen.on_air || seen.left_on_purpose || !self.arrived {
                return None;
            }
            let showing = seen.cut_scene.unwrap_or(seen.scene);
            self.hidden = Some(Hidden { since: now, back: seen.scene, showing, ended: seen.be_right_back });
            return Some(Action::Hide { scene: seen.cut_scene });
        };
        hidden.ended |= seen.be_right_back;
        let moved = seen.scene != hidden.showing || (hidden.showing == hidden.back && !seen.on_air);
        if moved {
            (self.hidden, self.hands_off) = (None, gone);
            return None;
        }
        if !gone {
            let (back, showing) = (hidden.back, hidden.showing);
            self.hidden = None;
            return (back != showing).then_some(Action::Return { scene: back });
        }
        if seen.left_on_purpose {
            // Se fue a propósito: no termina el directo, pero si vuelve, se le ve.
            hidden.since = now;
            return None;
        }
        if !hidden.ended && seen.end_after.is_some_and(|after| now.saturating_duration_since(hidden.since) >= after) {
            hidden.ended = true;
            return Some(Action::EndStream);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: u64 = 1;
    const CUT_SCENE: u64 = 2;

    /// Un directo simulado, a pasos de 100 ms.
    struct Live {
        cut: Cut,
        start: Instant,
        now: Instant,
        seen: Seen,
        image: bool,
    }

    impl Live {
        /// Con imagen desde hace un rato.
        fn new() -> Self {
            let now = Instant::now();
            let seen = Seen {
                streaming: true, on_air: true, studio: false, last_image: None, left_on_purpose: false, be_right_back: false,
                scene: PHONE, cut_scene: Some(CUT_SCENE), end_after: Some(Duration::from_secs(1800)),
            };
            let mut live = Self { cut: Cut::default(), start: now, now, seen, image: true };
            assert_eq!(live.run(10.0), []);
            live.start = live.now;
            live
        }

        /// Pasa el tiempo, haciendo lo que se pida. Devuelve a los cuántos segundos fue cada cosa.
        fn run(&mut self, secs: f32) -> Vec<(f32, Action)> {
            let mut done = Vec::new();
            for _ in 0..(secs * 10.0) as u32 {
                self.now += Duration::from_millis(100);
                if self.image {
                    self.seen.last_image = Some(self.now);
                }
                if let Some(action) = self.cut.step(self.now, self.seen) {
                    match action {
                        Action::Hide { scene: Some(scene) } | Action::Return { scene } => {
                            (self.seen.scene, self.seen.on_air) = (scene, scene == PHONE);
                        }
                        Action::EndStream | Action::Hide { scene: None } => {}
                    }
                    done.push(((self.now - self.start).as_secs_f32(), action));
                }
            }
            self.start = self.now;
            done
        }
    }

    #[test]
    fn cuts_after_three_seconds_and_not_before() {
        let mut live = Live::new();
        live.image = false;
        assert_eq!(live.run(2.9), []);
        assert_eq!(live.run(0.2), [(0.1, Action::Hide { scene: Some(CUT_SCENE) })]);
        assert!(live.cut.hiding());
    }

    #[test]
    fn a_short_gap_changes_nothing() {
        let mut live = Live::new();
        for _ in 0..5 {
            live.image = false;
            assert_eq!(live.run(2.5), []);
            live.image = true;
            assert_eq!(live.run(0.5), []);
        }
    }

    #[test]
    fn comes_back_after_three_steady_seconds() {
        let mut live = Live::new();
        live.image = false;
        live.run(10.0);
        // Una imagen suelta no basta.
        live.image = true;
        assert_eq!(live.run(0.1), []);
        live.image = false;
        assert_eq!(live.run(5.0), []);
        live.image = true;
        assert_eq!(live.run(3.0), []);
        assert_eq!(live.run(0.5), [(0.1, Action::Return { scene: PHONE })]);
        assert_eq!(live.run(60.0), []);
    }

    #[test]
    fn changing_by_hand_stops_everything() {
        let mut live = Live::new();
        live.image = false;
        live.run(5.0);
        live.seen.scene = 3;
        assert_eq!(live.run(3600.0), [], "ni vuelve ni termina");
        // Vuelve a mano a la del celular, aún sin señal: tampoco.
        (live.seen.scene, live.seen.on_air) = (PHONE, true);
        assert_eq!(live.run(3600.0), []);
        live.image = true;
        assert_eq!(live.run(10.0), []);
        live.image = false;
        assert_eq!(live.run(5.0).len(), 1, "el corte siguiente sí");
    }

    #[test]
    fn never_acts_where_it_should_not() {
        let quiet = |change: fn(&mut Live)| {
            let mut live = Live::new();
            change(&mut live);
            live.image = false;
            assert_eq!(live.run(3600.0), []);
        };
        quiet(|live| live.seen.studio = true);
        quiet(|live| live.seen.on_air = false);
        quiet(|live| live.seen.streaming = false);
        quiet(|live| live.seen.left_on_purpose = true);
        quiet(|live| (live.seen.last_image, live.cut) = (None, Cut::default()));
    }

    #[test]
    fn be_right_back_from_the_phone_cancels_the_end_by_absence() {
        // Lo pide y luego se corta (un túnel).
        let mut live = Live::new();
        live.seen.be_right_back = true;
        live.image = false;
        assert_eq!(live.run(5.0).len(), 1);
        live.seen.be_right_back = false;
        assert_eq!(live.run(7200.0), [], "pidió «Ya vuelvo»: no lo termina");
        // Se corta y, en un momento de señal, lo pide.
        let mut live = Live::new();
        live.image = false;
        assert_eq!(live.run(5.0).len(), 1);
        live.seen.be_right_back = true;
        live.run(1.0);
        live.seen.be_right_back = false;
        assert_eq!(live.run(7200.0), []);
        live.image = true;
        assert_eq!(live.run(10.0).last().unwrap().1, Action::Return { scene: PHONE }, "y al volver, vuelve");
    }

    #[test]
    fn ends_the_stream_once() {
        let mut live = Live::new();
        live.image = false;
        let done = live.run(7200.0);
        assert_eq!(done.len(), 2, "{done:?}");
        assert!(done[1].1 == Action::EndStream && (done[1].0 - 1803.0).abs() < 0.2, "{done:?}");

        let mut live = Live::new();
        (live.image, live.seen.end_after) = (false, None);
        assert_eq!(live.run(7200.0).len(), 1, "con «nunca», jamás");
    }

    #[test]
    fn without_a_scene_the_source_covers_itself() {
        let mut live = Live::new();
        (live.image, live.seen.cut_scene) = (false, None);
        assert_eq!(live.run(5.0), [(3.0, Action::Hide { scene: None })]);
        live.image = true;
        assert_eq!(live.run(10.0), [], "no hay escena a la que volver");
        assert!(!live.cut.hiding());
        live.image = false;
        assert_eq!(live.run(1900.0).last().unwrap().1, Action::EndStream);
        // Ocultar la fuente también es quitarla a mano.
        let mut live = Live::new();
        (live.image, live.seen.cut_scene) = (false, None);
        live.run(5.0);
        live.seen.on_air = false;
        assert_eq!(live.run(3600.0), []);
    }

    #[test]
    fn reconnecting_by_hand_also_returns() {
        let mut live = Live::new();
        live.image = false;
        assert_eq!(live.run(5.0).len(), 1);
        // Toca «Desconectar» y, un rato después, «Conectar».
        live.seen.left_on_purpose = true;
        assert_eq!(live.run(3600.0), [], "si se fue a propósito, no termina");
        live.seen.left_on_purpose = false;
        assert_eq!(live.run(5.0), []);
        live.image = true;
        assert_eq!(live.run(10.0).last().unwrap().1, Action::Return { scene: PHONE });
        assert_eq!(live.seen.scene, PHONE);
    }

    #[test]
    fn a_phone_lost_before_the_stream_ends_nothing() {
        let mut live = Live::new();
        (live.seen.streaming, live.image) = (false, false);
        live.run(600.0);
        live.seen.streaming = true;
        assert_eq!(live.run(3600.0), [], "no se cortó en este directo");
        // Cuando vuelve, los cortes cuentan.
        live.image = true;
        live.run(10.0);
        live.image = false;
        assert_eq!(live.run(5.0).len(), 1);
        // Y el directo siguiente empieza de cero.
        live.seen.streaming = false;
        live.run(1.0);
        (live.seen.streaming, live.seen.scene, live.seen.on_air) = (true, PHONE, true);
        assert_eq!(live.run(3600.0), []);
    }

    #[test]
    fn pairing_again_forgets_the_cut() {
        let mut live = Live::new();
        live.image = false;
        live.run(5.0);
        live.seen.last_image = None;
        assert_eq!(live.run(3600.0), []);
    }
}
