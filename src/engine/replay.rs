//! Repetición: los últimos segundos ya codificados del directo o de la
//! grabación, en memoria. Guardarla sólo los escribe en un MP4: no codifica
//! nada ni toca lo que se está emitiendo.

use super::flv::{MediaPacket, PacketKind};
use std::collections::VecDeque;

pub struct Replay {
    keep_ms: u32,
    packets: VecDeque<MediaPacket>,
    /// Cuándo entró cada keyframe que sigue guardado.
    keyframes: VecDeque<u32>,
}

impl Replay {
    pub fn new(secs: u32) -> Self {
        Self { keep_ms: secs.saturating_mul(1000), packets: VecDeque::new(), keyframes: VecDeque::new() }
    }

    pub fn push(&mut self, pkt: &MediaPacket) {
        // Sólo la imagen principal y la mezcla normal; las cabeceras las tiene el reparto.
        if pkt.track != 0 || pkt.header || pkt.kind == PacketKind::Script {
            return;
        }
        if pkt.kind == PacketKind::Video {
            if pkt.keyframe {
                self.keyframes.push_back(pkt.ts_ms);
            } else if self.keyframes.is_empty() {
                return; // Sin el keyframe del que depende no se puede ver.
            }
            // Se suelta el primer GOP entero cuando los demás ya cubren el tiempo pedido.
            while self.keyframes.get(1).is_some_and(|next| pkt.ts_ms.wrapping_sub(*next) as i32 >= self.keep_ms as i32) {
                self.keyframes.pop_front();
                self.packets.pop_front();
                while self.packets.front().is_some_and(|p| !(p.kind == PacketKind::Video && p.keyframe)) {
                    self.packets.pop_front();
                }
            }
        } else if self.keyframes.is_empty() {
            return;
        }
        self.packets.push_back(pkt.clone());
    }

    /// Copia de lo guardado (los datos se comparten, no se copian).
    pub fn packets(&self) -> Vec<MediaPacket> {
        self.packets.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::flv;

    /// 60 fps con un keyframe cada 2 s y audio entre medias, desde `from` ms.
    fn fill(replay: &mut Replay, from: u32, secs: u32) {
        for i in 0..secs * 60 {
            let ts = from.wrapping_add(i * 1000 / 60);
            replay.push(&flv::video_frame(&[1], i % 120 == 0, ts, 0, false));
            replay.push(&flv::audio_frame(&[1], ts));
        }
    }

    fn span(replay: &Replay) -> u32 {
        let p = replay.packets();
        assert!(p[0].keyframe && p[0].kind == PacketKind::Video, "empieza en un keyframe");
        p.last().unwrap().ts_ms.wrapping_sub(p[0].ts_ms)
    }

    #[test]
    fn keeps_at_least_the_time_asked_and_at_most_one_gop_more() {
        let mut replay = Replay::new(30);
        fill(&mut replay, 5, 10);
        assert!(span(&replay) > 9_900, "todavía no hay más");
        fill(&mut replay, 10_005, 300);
        assert!((30_000..32_100).contains(&span(&replay)), "{}", span(&replay));
        // El contador de 32 bits da la vuelta a los 49 días.
        let mut replay = Replay::new(10);
        fill(&mut replay, u32::MAX - 20_000, 60);
        assert!((10_000..12_100).contains(&span(&replay)), "{}", span(&replay));
    }

    #[test]
    fn starts_at_a_keyframe_and_ignores_what_it_cannot_use() {
        let mut replay = Replay::new(30);
        replay.push(&flv::video_frame(&[1], false, 0, 0, false));
        replay.push(&flv::audio_frame(&[1], 0));
        replay.push(&flv::audio_sequence_header());
        assert!(replay.packets().is_empty());
        replay.push(&flv::video_frame(&[1], true, 10, 0, false));
        replay.push(&flv::audio_frame_track(&[1], 12, 3));
        assert_eq!(replay.packets().len(), 1);
    }
}
