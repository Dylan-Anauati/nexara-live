//! Emparejar: una clave al azar que el teléfono lee del código QR. De ella sale
//! una distinta para cada uso, y con ella el teléfono encuentra a este equipo en
//! la red de casa aunque haya cambiado de dirección.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Donde se contesta a los teléfonos que buscan este equipo.
pub const FIND_PORT: u16 = 4547;
/// Por donde llega el vídeo.
pub const VIDEO_PORT: u16 = 4548;
/// El mando del celular, en UDP (en la red de casa y detrás del puente).
pub const CONTROL_PORT: u16 = 4549;
/// Cómo se presenta la app de NEXARA al conectar; las demás usan otra clave.
pub const STREAM: &str = "celular";

/// Preguntas recientes que no se contestan dos veces.
const REMEMBERED: usize = 256;

/// 256 bits al azar.
pub fn new_key() -> Option<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sign(key: &str, text: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC admite claves de cualquier largo");
    mac.update(text.as_bytes());
    mac
}

/// La clave para un uso: «video», «other-app» o «find».
pub fn derive(key: &str, purpose: &str) -> String {
    hex(&sign(key, purpose).finalize().into_bytes())
}

/// La contraseña para otras apps: corta, porque puede tocar escribirla.
pub fn other_app_password(key: &str) -> String {
    derive(key, "other-app")[..16].to_string()
}

/// Lo que va en el código QR. Detrás de «#», por si se abre en un navegador.
pub fn qr_text(key: &str, address: Ipv4Addr, port: u16) -> String {
    format!("nexaralive://celular#1.{key}.{address}.{port}")
}

/// Contesta en la red de casa a quien demuestre que tiene la clave.
///
/// Pregunta: «NXL1 ? número firma»; respuesta: «NXL1 ! número puerto aire firma»,
/// con «1» en «aire» si lo que manda el teléfono se está viendo en un directo.
/// Se firma todo lo de delante, con la clave de «find».
pub struct Finder {
    stop: Arc<AtomicBool>,
    port: u16,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Finder {
    pub fn start(at: SocketAddr, key: &str, video_port: u16, on_air: Arc<AtomicBool>) -> io::Result<Self> {
        let socket = UdpSocket::bind(at)?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let port = socket.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, key) = (stop.clone(), derive(key, "find"));
        let thread = std::thread::Builder::new().name("nexara-celular-busca".into()).spawn(move || {
            let mut data = [0u8; 256];
            let mut seen = VecDeque::new();
            while !stopped.load(Ordering::Relaxed) {
                let Ok((n, from)) = socket.recv_from(&mut data) else { continue };
                if let Some(reply) = answer(&data[..n], &key, video_port, on_air.load(Ordering::Relaxed), &mut seen) {
                    let _ = socket.send_to(reply.as_bytes(), from);
                }
            }
        })?;
        Ok(Self { stop, port, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(data: &[u8], key: &str, video_port: u16, on_air: bool, seen: &mut VecDeque<String>) -> Option<String> {
    let (text, signature) = std::str::from_utf8(data).ok()?.rsplit_once(' ')?;
    let number = text.strip_prefix("NXL1 ? ")?;
    if number.len() != 32 || signature.len() != 64 {
        return None;
    }
    let given: Option<Vec<u8>> =
        signature.as_bytes().chunks(2).map(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 16).ok()).collect();
    // Compara siempre entera: el tiempo no da pistas.
    sign(key, text).verify_slice(&given?).ok()?;
    if seen.iter().any(|n| n == number) {
        return None;
    }
    if seen.len() == REMEMBERED {
        seen.pop_front();
    }
    seen.push_back(number.to_string());
    let text = format!("NXL1 ! {number} {video_port} {}", u8::from(on_air));
    Some(format!("{text} {}", derive(key, &text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const NUMBER: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn each_use_has_its_own_key() {
        let a = new_key().unwrap();
        assert!(a.len() == 64 && a != new_key().unwrap());
        let uses = ["video", "other-app", "find"].map(|p| derive(KEY, p));
        assert!(uses[0] != uses[1] && uses[1] != uses[2] && uses[0] != uses[2]);
        assert!(uses.iter().all(|u| u.len() == 64 && u != KEY));
        // El mismo valor que comprueba la app Android.
        assert_eq!(uses[0], "c99c37c56ad2111f12f629d662fad3829defa04fbc22cf68970ee32cc8ae8014");
        assert_eq!(qr_text(KEY, [192, 168, 1, 20].into(), 4548), format!("nexaralive://celular#1.{KEY}.192.168.1.20.4548"));
    }

    fn ask(finder: &Finder, key: &str, number: &str) -> Option<String> {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
        let text = format!("NXL1 ? {number}");
        let question = format!("{text} {}", derive(&derive(key, "find"), &text));
        socket.send_to(question.as_bytes(), ("127.0.0.1", finder.port())).unwrap();
        let mut data = [0; 256];
        let n = socket.recv(&mut data).ok()?;
        Some(String::from_utf8(data[..n].to_vec()).unwrap())
    }

    #[test]
    fn finder_answers_only_with_the_key() {
        let on_air = Arc::new(AtomicBool::new(false));
        let finder = Finder::start(([127, 0, 0, 1], 0).into(), KEY, 4548, on_air.clone()).unwrap();
        assert_eq!(ask(&finder, &KEY.replace('1', "2"), NUMBER), None);
        let answer = ask(&finder, KEY, NUMBER).unwrap();
        let (text, signature) = answer.rsplit_once(' ').unwrap();
        assert_eq!(text, format!("NXL1 ! {NUMBER} 4548 0"));
        assert_eq!(signature, derive(&derive(KEY, "find"), text));
        assert!(!answer.contains(KEY));
        on_air.store(true, Ordering::Relaxed);
        let answer = ask(&finder, KEY, &NUMBER.replace('0', "e")).unwrap();
        assert!(answer.contains(" 4548 1 "), "{answer}");
    }

    #[test]
    fn a_repeated_question_is_not_answered() {
        let finder = Finder::start(([127, 0, 0, 1], 0).into(), KEY, 4548, Default::default()).unwrap();
        assert!(ask(&finder, KEY, NUMBER).is_some());
        assert_eq!(ask(&finder, KEY, NUMBER), None);
        assert!(ask(&finder, KEY, &NUMBER.replace('0', "f")).is_some());
    }

    #[test]
    fn strange_questions_are_ignored() {
        let mut seen = VecDeque::new();
        for bad in ["", " ", "NXL1 ? x y", "NXL1 ? ", "ñ ñ", "NXL1 ! 0 1 2"] {
            assert_eq!(answer(bad.as_bytes(), KEY, 1, false, &mut seen), None);
        }
        let odd = format!("NXL1 ? {NUMBER} {}ñ", "0".repeat(62));
        assert_eq!(answer(odd.as_bytes(), KEY, 1, false, &mut seen), None);
        assert_eq!(answer(&[0xFF; 200], KEY, 1, false, &mut seen), None);
    }
}
