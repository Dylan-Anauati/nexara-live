//! Abrir un camino UDP directo entre el celular y el PC: los dos se sondean a la vez
//! por todas las direcciones que se pasaron; gana la primera respuesta firmada.
//!
//! Cada datagrama del camino empieza por un byte que dice qué es (`SRT`, `CONTROL`…).
//! Sondeo, respuesta y «sigo aquí» van firmados: `tipo ‖ sesión(8) ‖ contador(4) ‖ firma(16)`,
//! con HMAC-SHA256 y la clave derivada `path`. Un contador que no crece no vale.

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::pairing::derive;

pub const SRT: u8 = 0x00;
pub const CONTROL: u8 = 0x02;
pub const ALIVE: u8 = 0x4B;
pub const PROBE: u8 = 0x50;
pub const REPLY: u8 = 0x51;
pub const TEST: u8 = 0x54;
pub const REPORT: u8 = 0x55;

const SIGNED: usize = 1 + 8 + 4 + 16;
/// Cada cuánto se sondea cada dirección.
const EVERY: Duration = Duration::from_millis(100);
/// Tras la primera respuesta, lo que se espera por una IPv6 (suele ir mejor por datos).
const PREFER_V6: Duration = Duration::from_millis(200);

/// El camino que salió: por qué socket y hacia dónde.
#[derive(Clone)]
pub struct Chosen {
    pub socket: Arc<UdpSocket>,
    pub peer: SocketAddr,
    pub rtt: Duration,
}

fn mac(key: &str, head: &[u8]) -> [u8; 16] {
    let mut m = Hmac::<Sha256>::new_from_slice(derive(key, "path").as_bytes()).expect("HMAC admite cualquier clave");
    m.update(head);
    m.finalize().into_bytes()[..16].try_into().expect("16 bytes")
}

/// Un datagrama firmado.
pub fn sign(key: &str, kind: u8, session: [u8; 8], counter: u32) -> Vec<u8> {
    let mut p = vec![kind];
    p.extend_from_slice(&session);
    p.extend_from_slice(&counter.to_be_bytes());
    let m = mac(key, &p);
    p.extend_from_slice(&m);
    p
}

/// Qué dice un datagrama firmado, si la firma es buena.
pub fn check(key: &str, data: &[u8]) -> Option<(u8, [u8; 8], u32)> {
    if data.len() != SIGNED || ![PROBE, REPLY, ALIVE].contains(&data[0]) {
        return None;
    }
    let expected = mac(key, &data[..13]);
    // Comparación sin atajos, para no dar pistas por el tiempo que tarda.
    if expected.iter().zip(&data[13..]).fold(0, |acc, (a, b)| acc | (a ^ b)) != 0 {
        return None;
    }
    Some((data[0], data[1..9].try_into().ok()?, u32::from_be_bytes(data[9..13].try_into().ok()?)))
}

/// Recuerda el último contador de cada sesión: lo repetido o anterior no vale.
#[derive(Default)]
pub struct Fresh(HashMap<[u8; 8], u32>);

impl Fresh {
    pub fn accept(&mut self, session: [u8; 8], counter: u32) -> bool {
        if self.0.get(&session).is_some_and(|last| counter <= *last) {
            return false;
        }
        if self.0.len() >= 16 && !self.0.contains_key(&session) {
            self.0.clear();
        }
        self.0.insert(session, counter);
        true
    }
}

/// Contesta un sondeo válido y nuevo. Devuelve si lo era.
pub fn answer(key: &str, socket: &UdpSocket, data: &[u8], from: SocketAddr, fresh: &mut Fresh, mine: [u8; 8]) -> bool {
    match check(key, data) {
        Some((PROBE, session, counter)) if session != mine && fresh.accept(session, counter) => {
            let _ = socket.send_to(&sign(key, REPLY, session, counter), from);
            true
        }
        _ => false,
    }
}

/// Sondea `theirs` desde `sockets` hasta `until` y contesta a los sondeos del otro lado.
pub fn punch(sockets: &[Arc<UdpSocket>], key: &str, theirs: &[SocketAddr], until: Instant) -> Option<Chosen> {
    let mut session = [0u8; 8];
    getrandom::fill(&mut session).ok()?;
    let befores: Vec<_> = sockets.iter().map(|s| s.read_timeout().ok().flatten()).collect();
    for s in sockets {
        let _ = s.set_read_timeout(Some(Duration::from_millis(5)));
    }
    let mut fresh = Fresh::default();
    let mut sent: HashMap<u32, Instant> = HashMap::new();
    let mut counter = 0u32;
    let mut next = Instant::now();
    let mut won: Option<(Chosen, Instant)> = None;
    let mut buf = [0u8; 2048];
    while Instant::now() < until {
        let now = Instant::now();
        if let Some((c, at)) = &won {
            if c.peer.is_ipv6() || now >= *at + PREFER_V6 {
                break;
            }
        }
        if now >= next {
            next = now + EVERY;
            for s in sockets {
                let v6 = s.local_addr().map(|a| a.is_ipv6()).unwrap_or(false);
                for to in theirs.iter().filter(|t| t.is_ipv6() == v6) {
                    counter += 1;
                    sent.insert(counter, now);
                    let _ = s.send_to(&sign(key, PROBE, session, counter), to);
                }
            }
            sent.retain(|_, at| now.duration_since(*at) < Duration::from_secs(5));
        }
        for s in sockets {
            let Ok((n, from)) = s.recv_from(&mut buf) else { continue };
            let data = &buf[..n];
            if answer(key, s, data, from, &mut fresh, session) {
                continue;
            }
            if let Some((REPLY, sess, c)) = check(key, data) {
                if let (true, Some(at)) = (sess == session, sent.get(&c)) {
                    let chosen = Chosen { socket: s.clone(), peer: from, rtt: now.duration_since(*at) };
                    let better = match &won {
                        None => true,
                        Some((old, _)) => from.is_ipv6() && !old.peer.is_ipv6(),
                    };
                    if better {
                        won = Some((chosen, won.as_ref().map_or(now, |(_, t)| *t)));
                    }
                }
            }
        }
    }
    for (s, before) in sockets.iter().zip(befores) {
        let _ = s.set_read_timeout(before);
    }
    won.map(|(c, _)| c)
}

/// Como `punch`, pero sin elegir: el PC sigue al celular. Sondea para abrir sus puertas,
/// contesta los sondeos y se queda con la puerta y la dirección del primer «sigo aquí»
/// firmado que llegue: así los dos usan siempre el mismo camino (IPv4 o IPv6).
pub fn follow(sockets: &[Arc<UdpSocket>], key: &str, theirs: &[SocketAddr], until: Instant) -> Option<Chosen> {
    let mut session = [0u8; 8];
    getrandom::fill(&mut session).ok()?;
    let befores: Vec<_> = sockets.iter().map(|s| s.read_timeout().ok().flatten()).collect();
    for s in sockets {
        let _ = s.set_read_timeout(Some(Duration::from_millis(5)));
    }
    let (mut fresh, mut alive) = (Fresh::default(), Fresh::default());
    let mut sent: HashMap<u32, Instant> = HashMap::new();
    let mut rtts: HashMap<SocketAddr, Duration> = HashMap::new();
    let (mut counter, mut next) = (0u32, Instant::now());
    let mut buf = [0u8; 2048];
    let mut found = None;
    'outer: while Instant::now() < until {
        let now = Instant::now();
        if now >= next {
            next = now + EVERY;
            for s in sockets {
                let v6 = s.local_addr().map(|a| a.is_ipv6()).unwrap_or(false);
                for to in theirs.iter().filter(|t| t.is_ipv6() == v6) {
                    counter += 1;
                    sent.insert(counter, now);
                    let _ = s.send_to(&sign(key, PROBE, session, counter), to);
                }
            }
            sent.retain(|_, at| now.duration_since(*at) < Duration::from_secs(5));
        }
        for s in sockets {
            let Ok((n, from)) = s.recv_from(&mut buf) else { continue };
            let data = &buf[..n];
            if answer(key, s, data, from, &mut fresh, session) {
                continue;
            }
            match check(key, data) {
                Some((REPLY, sess, c)) if sess == session => {
                    if let Some(at) = sent.get(&c) {
                        rtts.entry(from).or_insert(now.duration_since(*at));
                    }
                }
                Some((ALIVE, sess, c)) if sess != session && alive.accept(sess, c) => {
                    found = Some(Chosen { socket: s.clone(), peer: from, rtt: rtts.get(&from).copied().unwrap_or_default() });
                    break 'outer;
                }
                _ => {}
            }
        }
    }
    for (s, before) in sockets.iter().zip(befores) {
        let _ = s.set_read_timeout(before);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::sync::Arc;

    const FOLLOW_KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn the_pc_follows_the_path_the_phone_chose() {
        // El PC con dos puertas (como IPv4 e IPv6); el celular eligió la segunda.
        let a = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let b = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let phone = UdpSocket::bind("127.0.0.1:0").unwrap();
        let (theirs, b_at) = (vec![phone.local_addr().unwrap()], b.local_addr().unwrap());
        let (sa, sb) = (a.clone(), b.clone());
        let pc = std::thread::spawn(move || follow(&[sa, sb], FOLLOW_KEY, &theirs, Instant::now() + Duration::from_secs(3)));
        std::thread::sleep(Duration::from_millis(200));
        phone.send_to(&sign(FOLLOW_KEY, ALIVE, [7; 8], 1), b_at).unwrap();
        let chosen = pc.join().unwrap().expect("sigue al celular");
        assert_eq!(chosen.socket.local_addr().unwrap(), b_at);
        assert_eq!(chosen.peer, phone.local_addr().unwrap());
    }

    #[test]
    fn a_stranger_is_not_followed() {
        let a = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = a.local_addr().unwrap();
        let theirs = vec![stranger.local_addr().unwrap()];
        let pc = std::thread::spawn(move || follow(&[a], FOLLOW_KEY, &theirs, Instant::now() + Duration::from_millis(800)));
        std::thread::sleep(Duration::from_millis(100));
        stranger.send_to(&sign(&"2".repeat(64), ALIVE, [7; 8], 1), at).unwrap();
        assert!(pc.join().unwrap().is_none(), "con otra clave no");
    }
    use std::time::{Duration, Instant};

    const KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn socket() -> Arc<UdpSocket> {
        Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap())
    }

    #[test]
    fn finds_the_one_that_answers() {
        let (a, b) = (socket(), socket());
        let dead: Vec<_> = (0..3).map(|_| socket()).collect();
        let mut theirs: Vec<_> = dead.iter().map(|d| d.local_addr().unwrap()).collect();
        theirs.push(b.local_addr().unwrap());
        let a_at = a.local_addr().unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        let other = std::thread::spawn({
            let b = b.clone();
            move || punch(&[b], KEY, &[a_at], until)
        });
        let mine = punch(&[a.clone()], KEY, &theirs, until).expect("A encuentra a B");
        assert_eq!(mine.peer, b.local_addr().unwrap());
        assert!(mine.rtt < Duration::from_millis(500));
        let theirs = other.join().unwrap().expect("B encuentra a A");
        assert_eq!(theirs.peer, a_at);
    }

    #[test]
    fn a_wrong_key_never_wins() {
        let (a, b) = (socket(), socket());
        let (a_at, b_at) = (a.local_addr().unwrap(), b.local_addr().unwrap());
        let until = Instant::now() + Duration::from_millis(1200);
        let other = std::thread::spawn(move || punch(&[b], &"2".repeat(64), &[a_at], until));
        assert!(punch(&[a], KEY, &[b_at], until).is_none());
        assert!(other.join().unwrap().is_none());
    }

    #[test]
    fn an_old_probe_is_ignored() {
        let b = socket();
        let b_at = b.local_addr().unwrap();
        // Con margen: con toda la batería a la vez, este hilo puede tardar en arrancar.
        let until = Instant::now() + Duration::from_secs(4);
        let listener = std::thread::spawn(move || punch(&[b], KEY, &[], until));
        let raw = UdpSocket::bind("127.0.0.1:0").unwrap();
        raw.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        let answered = |packet: &[u8]| {
            raw.send_to(packet, b_at).unwrap();
            let mut buf = [0; 64];
            raw.recv_from(&mut buf).ok().map(|(n, _)| buf[..n].to_vec())
        };
        let session = [7; 8];
        let first = sign(KEY, PROBE, session, 5);
        let reply = answered(&first).expect("contesta al primero");
        assert_eq!(check(KEY, &reply), Some((REPLY, session, 5)));
        assert_eq!(answered(&first), None, "el mismo otra vez no vale");
        assert_eq!(answered(&sign(KEY, PROBE, session, 4)), None, "uno anterior tampoco");
        assert!(answered(&sign(KEY, PROBE, session, 6)).is_some());
        listener.join().unwrap();
    }

    #[test]
    fn same_signature_as_the_phone() {
        let session = [1, 2, 3, 4, 5, 6, 7, 8];
        let hex: String = sign(&"0".repeat(64), PROBE, session, 7).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "5001020304050607080000000741e2c4f1af281197e296b1727302e98e");
    }

    #[test]
    fn signed_packets_are_checked() {
        let p = sign(KEY, ALIVE, [1; 8], 9);
        assert_eq!(check(KEY, &p), Some((ALIVE, [1; 8], 9)));
        assert_eq!(check(&"3".repeat(64), &p), None);
        let mut bad = p.clone();
        bad[3] ^= 1;
        assert_eq!(check(KEY, &bad), None);
        assert_eq!(check(KEY, &p[..10]), None);
        assert_eq!(check(KEY, &[SRT; 29]), None);
    }
}
