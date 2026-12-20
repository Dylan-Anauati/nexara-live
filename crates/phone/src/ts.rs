//! Separa el vídeo y el sonido de un flujo MPEG-TS, que es como lo mandan por
//! SRT tanto la app de NEXARA como Moblin o IRL Pro. Lo que llega es de fuera:
//! nada de lo que traiga puede hacerlo fallar ni llenar la memoria.

use std::mem::take;

const PACKET: usize = 188;
/// Un fotograma clave a 5 Mbps ocupa unos cientos de KB.
const MAX_VIDEO: usize = 3 << 20;
const MAX_AUDIO: usize = 128 << 10;

/// Lo que llega entero. `pts` va en 90 kHz y sin la vuelta a cero de 33 bits.
#[derive(Debug, PartialEq)]
pub enum Unit {
    /// H.264 en formato Annex B.
    Video { pts: u64, data: Vec<u8> },
    /// Una o varias tramas AAC con cabecera ADTS.
    Audio { pts: u64, data: Vec<u8> },
}

/// Una de las dos pistas.
#[derive(Default)]
struct Track {
    pid: Option<u16>,
    /// El último contador visto: si salta, falta un paquete.
    count: Option<u8>,
    pts: u64,
    /// Lo que falta por recibir, si se sabe.
    left: Option<usize>,
    open: bool,
    data: Vec<u8>,
}

#[derive(Default)]
pub struct Demuxer {
    rest: Vec<u8>,
    pmt: Option<u16>,
    video: Track,
    audio: Track,
    /// La última hora, para seguir contando tras la vuelta a cero.
    last: Option<u64>,
}

impl Demuxer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lo que se tiene a medias, en bytes.
    #[cfg(test)]
    fn held(&self) -> usize {
        self.rest.len() + self.video.data.len() + self.audio.data.len()
    }

    pub fn push(&mut self, data: &[u8]) -> Vec<Unit> {
        let mut rest = take(&mut self.rest);
        rest.extend_from_slice(data);
        let (mut at, mut out) = (0, Vec::new());
        while rest.len() - at >= PACKET {
            // Con el paquete siguiente a la vista, se comprueba que sigue ahí.
            if rest[at] != 0x47 || rest.get(at + PACKET).is_some_and(|b| *b != 0x47) {
                at += 1;
                continue;
            }
            self.packet(&rest[at..at + PACKET], &mut out);
            at += PACKET;
        }
        rest.drain(..at);
        self.rest = rest;
        out
    }

    fn packet(&mut self, p: &[u8], out: &mut Vec<Unit>) {
        let pid = u16::from(p[1] & 0x1F) << 8 | u16::from(p[2]);
        let (broken, starts, scrambled) = (p[1] & 0x80 != 0, p[1] & 0x40 != 0, p[3] & 0xC0 != 0);
        let (extra, payload) = (p[3] & 0x20 != 0, p[3] & 0x10 != 0);
        if broken || scrambled || !payload {
            return;
        }
        let from = if extra { 5 + usize::from(p[4]) } else { 4 };
        let Some(body) = p.get(from..).filter(|b| !b.is_empty()) else { return };
        if pid == 0 && starts {
            // Con un solo programa: el primero que no sea la tabla de red.
            if let Some(s) = section(body, 0) {
                self.pmt = s.chunks_exact(4).find(|e| e[0] | e[1] != 0).map(|e| u16::from(e[2] & 0x1F) << 8 | u16::from(e[3]));
            }
        } else if Some(pid) == self.pmt && starts {
            if let Some(s) = section(body, 2) {
                self.tracks(s);
            }
        } else if Some(pid) == self.video.pid || Some(pid) == self.audio.pid {
            self.media(pid, p[3] & 15, starts, body, out);
        }
    }

    fn tracks(&mut self, s: &[u8]) {
        let Some(info) = s.get(2..4).map(|b| usize::from(b[0] & 15) << 8 | usize::from(b[1])) else { return };
        let (mut at, mut video, mut audio) = (4 + info, None, None);
        while let Some(e) = s.get(at..at + 5) {
            let pid = u16::from(e[1] & 0x1F) << 8 | u16::from(e[2]);
            match e[0] {
                0x1B => video = video.or(Some(pid)),
                0x0F => audio = audio.or(Some(pid)),
                _ => {}
            }
            at += 5 + (usize::from(e[3] & 15) << 8 | usize::from(e[4]));
        }
        for (track, pid) in [(&mut self.video, video), (&mut self.audio, audio)] {
            if track.pid != pid {
                *track = Track { pid, ..Track::default() };
            }
        }
    }

    fn media(&mut self, pid: u16, count: u8, starts: bool, body: &[u8], out: &mut Vec<Unit>) {
        let is_video = Some(pid) == self.video.pid;
        let track = if is_video { &mut self.video } else { &mut self.audio };
        let before = track.count.replace(count);
        if before == Some(count) {
            return; // repetido
        }
        if before.is_some_and(|b| (b + 1) & 15 != count) {
            track.open = false;
            track.data.clear();
        }
        if starts {
            if track.open && track.left.is_none() {
                out.push(finish(track, is_video));
            }
            track.open = false;
            track.data.clear();
            let Some((pts, left, media)) = header(body) else { return };
            // La hora más cercana a la última vista: 33 bits dan la vuelta cada 26 h.
            let last = self.last.unwrap_or(pts + (1 << 33));
            let ahead = pts.wrapping_sub(last) & 0x1_FFFF_FFFF;
            let ahead = if ahead >= 1 << 32 { ahead as i64 - (1 << 33) } else { ahead as i64 };
            let pts = last.saturating_add_signed(ahead);
            self.last = Some(pts);
            (track.pts, track.left, track.open) = (pts, left, true);
            add(track, media, is_video, out);
        } else if track.open {
            add(track, body, is_video, out);
        }
    }
}

fn add(track: &mut Track, body: &[u8], is_video: bool, out: &mut Vec<Unit>) {
    let body = &body[..body.len().min(track.left.unwrap_or(usize::MAX))];
    if track.data.len() + body.len() > if is_video { MAX_VIDEO } else { MAX_AUDIO } {
        track.open = false;
        track.data = Vec::new();
        return;
    }
    track.data.extend_from_slice(body);
    if let Some(left) = &mut track.left {
        *left -= body.len();
        if *left == 0 {
            track.open = false;
            out.push(finish(track, is_video));
        }
    }
}

fn finish(track: &mut Track, is_video: bool) -> Unit {
    let (pts, data) = (track.pts, take(&mut track.data));
    if is_video { Unit::Video { pts, data } } else { Unit::Audio { pts, data } }
}

/// La cabecera de un PES: su hora, cuánto falta (si lo dice) y el contenido.
fn header(p: &[u8]) -> Option<(u64, Option<usize>, &[u8])> {
    if p.len() < 14 || p[..3] != [0, 0, 1] || p[7] & 0x80 == 0 {
        return None;
    }
    let after = usize::from(p[8]) + 9;
    let pts = u64::from(p[9] >> 1 & 7) << 30
        | u64::from(p[10]) << 22
        | u64::from(p[11] >> 1) << 15
        | u64::from(p[12]) << 7
        | u64::from(p[13] >> 1);
    let len = usize::from(p[4]) << 8 | usize::from(p[5]);
    let left = match len {
        0 => None,
        len => Some((len + 6).checked_sub(after).filter(|l| *l > 0)?),
    };
    Some((pts, left, p.get(after..)?))
}

/// El contenido de una tabla, si cabe en el paquete y su suma está bien.
fn section(p: &[u8], id: u8) -> Option<&[u8]> {
    let s = p.get(1 + usize::from(p[0])..)?;
    let len = usize::from(s.get(1)? & 15) << 8 | usize::from(*s.get(2)?);
    let s = s.get(..len + 3)?;
    (len >= 9 && s[0] == id && crc(s) == 0).then(|| &s[8..len - 1])
}

/// CRC-32/MPEG-2. Con la suma incluida da cero.
fn crc(data: &[u8]) -> u32 {
    data.iter().fold(u32::MAX, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b) << 24, |c, _| if c >> 31 == 1 { c << 1 ^ 0x04C1_1DB7 } else { c << 1 })
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const PMT: u16 = 0x1000;
    pub const VIDEO: u16 = 0x100;
    pub const AUDIO: u16 = 0x101;

    /// Un multiplexor mínimo, para las pruebas.
    #[derive(Default)]
    pub struct Muxer(std::collections::HashMap<u16, u8>);

    impl Muxer {
        pub fn packets(&mut self, pid: u16, mut data: &[u8]) -> Vec<[u8; PACKET]> {
            let mut out = Vec::new();
            let mut first = true;
            while first || !data.is_empty() {
                let count = self.0.entry(pid).or_default();
                let mut p = [0xFFu8; PACKET];
                p[0] = 0x47;
                p[1] = (pid >> 8) as u8 | if first { 0x40 } else { 0 };
                p[2] = pid as u8;
                let room = PACKET - 4;
                let take = data.len().min(room);
                if take < room {
                    p[3] = 0x30 | *count;
                    let stuffing = room - take - 1;
                    p[4] = stuffing as u8;
                    if stuffing > 0 {
                        p[5] = 0;
                    }
                } else {
                    p[3] = 0x10 | *count;
                }
                p[PACKET - take..].copy_from_slice(&data[..take]);
                *count = (*count + 1) & 15;
                data = &data[take..];
                first = false;
                out.push(p);
            }
            out
        }

        pub fn tables(&mut self) -> Vec<u8> {
            let section = |id: u8, body: &[u8]| {
                let len = body.len() + 9;
                let mut s = vec![id, 0xB0 | (len >> 8) as u8, len as u8, 0, 1, 0xC1, 0, 0];
                s.extend(body);
                s.extend(crc(&s).to_be_bytes());
                s.insert(0, 0);
                s
            };
            let pat = section(0, &[0, 1, 0xE0 | (PMT >> 8) as u8, PMT as u8]);
            let pmt = section(2, &[
                0xE1, 0, 0xF0, 0,
                0x1B, 0xE0 | (VIDEO >> 8) as u8, VIDEO as u8, 0xF0, 0,
                0x0F, 0xE0 | (AUDIO >> 8) as u8, AUDIO as u8, 0xF0, 0,
            ]);
            let mut out = self.packets(0, &pat);
            out.extend(self.packets(PMT, &pmt));
            out.concat()
        }

        pub fn pes(&mut self, pid: u16, pts: u64, data: &[u8]) -> Vec<[u8; PACKET]> {
            let t = pts & 0x1_FFFF_FFFF;
            let len = if pid == AUDIO { data.len() + 8 } else { 0 };
            let mut pes = vec![0, 0, 1, if pid == AUDIO { 0xC0 } else { 0xE0 }, (len >> 8) as u8, len as u8, 0x80, 0x80, 5];
            pes.extend([
                0x21 | (t >> 29) as u8 & 0x0E,
                (t >> 22) as u8,
                (t >> 14) as u8 | 1,
                (t >> 7) as u8,
                (t << 1) as u8 | 1,
            ]);
            pes.extend(data);
            self.packets(pid, &pes)
        }
    }

    fn video(units: &[Unit]) -> Vec<(u64, Vec<u8>)> {
        units.iter().filter_map(|u| match u { Unit::Video { pts, data } => Some((*pts, data.clone())), _ => None }).collect()
    }

    #[test]
    fn joins_a_frame_split_in_packets() {
        let mut m = Muxer::default();
        let frame: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        let mut stream = m.tables();
        stream.extend(m.pes(VIDEO, 9000, &frame).concat());
        stream.extend(m.pes(VIDEO, 12000, &[1, 2, 3]).concat());
        let mut d = Demuxer::new();
        // A trozos que no coinciden con los paquetes, como puede venir.
        let units: Vec<Unit> = stream.chunks(61).flat_map(|c| d.push(c)).collect();
        let got = video(&units);
        assert_eq!(got.len(), 1, "el segundo sigue abierto");
        assert_eq!(got[0].1, frame);
    }

    #[test]
    fn keeps_audio_and_video_apart() {
        let mut m = Muxer::default();
        let (v, a) = (vec![7u8; 900], vec![9u8; 300]);
        let mut stream = m.tables();
        let (vp, ap) = (m.pes(VIDEO, 90_000, &v), m.pes(AUDIO, 90_900, &a));
        for i in 0..vp.len().max(ap.len()) {
            for p in [vp.get(i), ap.get(i)].into_iter().flatten() {
                stream.extend(p);
            }
        }
        stream.extend(m.pes(VIDEO, 93_000, &[1]).concat());
        let units = Demuxer::new().push(&stream);
        // El sonido dice su longitud: sale en cuanto está, sin esperar al siguiente.
        let sound: Vec<_> = units.iter().filter_map(|u| match u { Unit::Audio { pts, data } => Some((*pts, data.clone())), _ => None }).collect();
        assert_eq!(sound.len(), 1);
        assert_eq!(sound[0].1, a);
        let image = video(&units);
        assert_eq!(image[0].1, v);
        assert_eq!(sound[0].0 - image[0].0, 900, "el mismo reloj para los dos");
    }

    #[test]
    fn pts_goes_on_after_the_33_bit_wrap() {
        let mut m = Muxer::default();
        let mut stream = m.tables();
        let end = 1u64 << 33;
        for pts in [end - 3000, end, end + 3000, end + 6000] {
            stream.extend(m.pes(VIDEO, pts, &[1]).concat());
        }
        let got = video(&Demuxer::new().push(&stream));
        assert_eq!(got.len(), 3);
        assert!(got.windows(2).all(|w| w[1].0 - w[0].0 == 3000), "{:?}", got.iter().map(|g| g.0).collect::<Vec<_>>());
    }

    #[test]
    fn drops_a_frame_with_a_gap() {
        let mut m = Muxer::default();
        let mut stream = m.tables();
        let mut broken = m.pes(VIDEO, 0, &[1; 2000]);
        broken.remove(3);
        stream.extend(broken.concat());
        stream.extend(m.pes(VIDEO, 3000, &[2; 2000]).concat());
        stream.extend(m.pes(VIDEO, 6000, &[3]).concat());
        let got = video(&Demuxer::new().push(&stream));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, [2; 2000]);
    }

    #[test]
    fn survives_garbage() {
        let mut noise = vec![0u8; 100_000];
        getrandom::fill(&mut noise).unwrap();
        // La mitad, con cabeceras creíbles: así llega más adentro.
        let mut m = Muxer::default();
        let mut d = Demuxer::new();
        d.push(&m.tables());
        for (i, p) in noise.chunks_mut(PACKET).enumerate().filter(|(i, _)| i % 2 == 0) {
            p[0] = 0x47;
            if p.len() > 3 {
                p[1] = p[1] & 0x40 | 1;
                p[2] = (i / 2 % 2) as u8;
                p[3] = p[3] & 0x3F;
            }
        }
        for chunk in noise.chunks(997) {
            d.push(chunk);
        }
        // Un fotograma que no acaba nunca no llena la memoria.
        let endless = m.pes(VIDEO, 0, &vec![5; 6_000_000]).concat();
        for chunk in endless.chunks(1316) {
            d.push(chunk);
            assert!(d.held() <= 4 << 20);
        }
        // Y después sigue sirviendo.
        let mut ok = m.pes(VIDEO, 3000, &[8; 10]).concat();
        ok.extend(m.pes(VIDEO, 6000, &[9]).concat());
        assert_eq!(video(&d.push(&ok)).last().unwrap().1, [8; 10]);
    }
}
