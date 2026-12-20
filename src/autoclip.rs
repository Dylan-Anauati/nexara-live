//! Cuándo merece la pena guardar un momento: un grito, o el chat que se dispara.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Entre dos clips automáticos.
pub const REST: Duration = Duration::from_secs(90);
/// Lo que se espera para que el clip incluya lo que viene después.
pub const TAIL: Duration = Duration::from_secs(8);

/// Por debajo no es voz (dBFS).
const VOICE: f32 = -50.0;
/// Un grito nunca es más bajo que esto, por mucho que se hable en susurros.
const LOUD: f32 = -24.0;
/// Bloques de voz (≈21 ms) antes de saber cómo habla alguien: unos 15 s.
const LEARN: u32 = 700;
/// De los últimos bloques, cuántos tienen que gritar.
const WINDOW: usize = 16;
const NEEDED: usize = 9;

/// Aprende el nivel con el que se habla y avisa cuando se sube mucho.
#[derive(Default)]
pub struct Shout {
    usual: f32,
    heard: u32,
    recent: VecDeque<bool>,
}

impl Shout {
    /// `margin`: los dB por encima de lo habitual que cuentan como grito.
    pub fn hear(&mut self, samples: &[f32], margin: f32) -> bool {
        let energy = samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32;
        let level = 10.0 * energy.max(1e-10).log10();
        let shouts = self.heard >= LEARN && level > (self.usual + margin).max(LOUD);
        self.recent.push_back(shouts);
        if self.recent.len() > WINDOW {
            self.recent.pop_front();
        }
        if level > VOICE {
            // Gritar no cambia lo que es normal.
            if self.heard < LEARN {
                self.usual += (level - self.usual) / (self.heard + 1) as f32;
                self.heard += 1;
            } else if !shouts {
                self.usual += (level - self.usual) * 0.001;
            }
        }
        let hit = self.recent.iter().filter(|s| **s).count() >= NEEDED;
        if hit {
            self.recent.clear();
        }
        hit
    }
}

/// Mensajes de golpe: muchos más de los que suele haber.
#[derive(Default)]
pub struct Burst {
    at: VecDeque<Instant>,
}

impl Burst {
    const NOW: Duration = Duration::from_secs(8);
    const MEMORY: Duration = Duration::from_secs(300);
    /// Con un chat tranquilo, dos personas hablando no son un momento.
    const LEAST: usize = 10;

    pub fn message(&mut self, now: Instant) -> bool {
        self.at.push_back(now);
        while self.at.front().is_some_and(|t| now.duration_since(*t) > Self::MEMORY) {
            self.at.pop_front();
        }
        let quick = self.at.iter().rev().take_while(|t| now.duration_since(**t) <= Self::NOW).count();
        let before = self.at.len() - quick;
        let span = self.at.front().map_or(0.0, |t| now.duration_since(*t).as_secs_f32()) - Self::NOW.as_secs_f32();
        let usual = if span > 30.0 { before as f32 / span * Self::NOW.as_secs_f32() } else { 0.0 };
        quick >= Self::LEAST && quick as f32 >= usual * 4.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(level: f32) -> Vec<f32> {
        (0..1024).map(|i| if i % 2 == 0 { level } else { -level }).collect()
    }

    #[test]
    fn a_shout_stands_out_from_the_usual_voice() {
        let mut shout = Shout::default();
        let mut hear = |level: f32, blocks: usize| (0..blocks).filter(|_| shout.hear(&block(level), 9.0)).count();
        assert_eq!(hear(0.5, 20), 0, "todavía no sabe cómo habla");
        assert_eq!(hear(0.05, 2000), 0);
        assert_eq!(hear(0.0, 500), 0);
        assert_eq!(hear(0.4, 4), 0, "un golpe no es un grito");
        hear(0.05, 40);
        assert_eq!(hear(0.4, 12), 1);
    }

    #[test]
    fn a_busy_chat_needs_more_to_stand_out() {
        let start = Instant::now();
        let at = |secs: f32| start + Duration::from_secs_f32(secs);
        let mut quiet = Burst::default();
        assert!(!(0..20).any(|i| quiet.message(at(i as f32 * 10.0))));
        assert!((0..12).any(|i| quiet.message(at(200.0 + i as f32 * 0.4))));
        let mut busy = Burst::default();
        // 2 por segundo es lo normal aquí.
        let usual = (0..400).filter(|i| busy.message(at(*i as f32 * 0.5))).count();
        assert!(usual < 70, "sólo mientras no conoce el ritmo: {usual}");
        assert!(!(0..20).any(|i| busy.message(at(201.0 + i as f32 * 0.4))));
        assert!((0..120).any(|i| busy.message(at(210.0 + i as f32 * 0.05))));
    }
}
