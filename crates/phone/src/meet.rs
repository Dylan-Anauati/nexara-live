//! El encuentro: el PC espera en el servicio (un WebSocket); cuando el celular llega
//! con su tarjeta, el PC le devuelve la suya. Las tarjetas llevan las direcciones de
//! cada uno, cifradas con la clave del QR; el servicio sólo ve un resumen de ella.

use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::pairing::derive;
use crate::seal::{open, seal};

/// Las direcciones que se leen de una tarjeta, como mucho.
pub const MAX_ADDRS: usize = 8;
/// Una tarjeta de hace más de esto no vale.
const FRESH_MS: u64 = 60_000;
const PING: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(30) };
const MOST_WAIT: Duration = Duration::from_secs(60);

/// El nombre de la sala en el servicio: un resumen de la clave, que no la deja ver.
pub fn room(key: &str) -> String {
    derive(key, "room")
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Who {
    Pc,
    Phone,
}

impl Who {
    fn name(self) -> &'static str {
        match self {
            Who::Pc => "pc",
            Who::Phone => "celular",
        }
    }
}

/// Quién es, cuándo, y por dónde se le puede llegar.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub who: Who,
    pub at_ms: u64,
    pub session: [u8; 8],
    pub addrs: Vec<SocketAddr>,
}

impl Card {
    pub fn json(&self) -> String {
        let session: String = self.session.iter().map(|b| format!("{b:02x}")).collect();
        // A mano, para que el orden sea siempre el mismo que en el celular.
        let addrs = serde_json::to_string(&self.addrs.iter().map(|a| a.to_string()).collect::<Vec<_>>()).unwrap_or_default();
        format!(r#"{{"v":1,"quien":"{}","t":{},"s":"{session}","dir":{addrs}}}"#, self.who.name(), self.at_ms)
    }

    pub fn seal(&self, key: &str) -> Vec<u8> {
        seal(key, "meet", room(key).as_bytes(), self.json().as_bytes())
    }

    /// La tarjeta de `who`, si es de esta sala, está firmada y es de hace menos de un minuto.
    pub fn open(key: &str, sealed: &[u8], who: Who, now_ms: u64) -> Option<Card> {
        let plain = open(key, "meet", room(key).as_bytes(), sealed)?;
        let v: serde_json::Value = serde_json::from_slice(&plain).ok()?;
        if v["v"] != 1 || v["quien"] != who.name() {
            return None;
        }
        let at_ms = v["t"].as_u64()?;
        if at_ms.abs_diff(now_ms) > FRESH_MS {
            return None;
        }
        let s = v["s"].as_str()?;
        if s.len() != 16 {
            return None;
        }
        let mut session = [0u8; 8];
        for (i, b) in session.iter_mut().enumerate() {
            *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        let addrs = v["dir"].as_array()?.iter().filter_map(|a| a.as_str()?.parse().ok()).take(MAX_ADDRS).collect();
        Some(Card { who, at_ms, session, addrs })
    }
}

pub type Answer = Box<dyn FnMut(Card) -> Option<Card> + Send>;

/// El PC esperando en el servicio mientras exista. Al soltarlo se despide.
pub struct Meet {
    stop: Arc<AtomicBool>,
    online: Arc<AtomicBool>,
}

impl Meet {
    /// `url`: `https://…` o `ws://…` (en pruebas). `answer` recibe la tarjeta del celular y da la del PC.
    pub fn start(url: &str, key: &str, mut answer: Answer) -> Meet {
        let stop = Arc::new(AtomicBool::new(false));
        let online = Arc::new(AtomicBool::new(false));
        let base = url.trim_end_matches('/').replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
        let address = format!("{base}/v1/{}/pc", room(key));
        let (key, stopped, reached) = (key.to_string(), stop.clone(), online.clone());
        let spawned = std::thread::Builder::new().name("nexara-encuentro".into()).spawn(move || {
            let mut wait = Duration::from_secs(1);
            while !stopped.load(Ordering::Relaxed) {
                match tungstenite::connect(address.as_str()) {
                    Ok((ws, _)) => {
                        wait = Duration::from_secs(1);
                        reached.store(true, Ordering::Relaxed);
                        serve(ws, &key, &mut answer, &stopped);
                        reached.store(false, Ordering::Relaxed);
                    }
                    Err(e) => log::debug!("El servicio de encuentro no contesta: {e}"),
                }
                let until = Instant::now() + wait;
                while Instant::now() < until && !stopped.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                wait = (wait * 2).min(MOST_WAIT);
            }
        });
        if let Err(e) = spawned {
            log::warn!("No se pudo esperar al celular por internet: {e}");
        }
        Meet { stop, online }
    }

    /// Está esperando en el servicio ahora mismo.
    pub fn online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }
}

impl Drop for Meet {
    fn drop(&mut self) {
        // Sin esperar al hilo: puede estar conectando y tardar.
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn serve(mut ws: WebSocket<MaybeTlsStream<TcpStream>>, key: &str, answer: &mut Answer, stop: &AtomicBool) {
    let timeout = Some(Duration::from_millis(200));
    let _ = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s.set_read_timeout(timeout),
        MaybeTlsStream::Rustls(s) => s.sock.set_read_timeout(timeout),
        _ => Ok(()),
    };
    let mut pinged = Instant::now();
    // Un «ping» sin «pong» en todo un intervalo: la conexión está medio muerta; se vuelve a llamar.
    let mut unanswered: Option<Instant> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = ws.close(None);
            let _ = ws.flush();
            return;
        }
        if unanswered.is_some_and(|at| at.elapsed() >= PING) {
            log::info!("El servicio de encuentro no contesta: se vuelve a llamar");
            return;
        }
        if pinged.elapsed() >= PING {
            if ws.send(Message::text("ping")).is_err() {
                return;
            }
            pinged = Instant::now();
            unanswered.get_or_insert(pinged);
        }
        match ws.read() {
            Ok(Message::Text(text)) if text.as_str() == "pong" => unanswered = None,
            Ok(Message::Text(text)) => {
                if let Some(reply) = handle(text.as_str(), key, answer) {
                    if ws.send(Message::text(reply)).is_err() {
                        return;
                    }
                }
            }
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

fn handle(text: &str, key: &str, answer: &mut Answer) -> Option<String> {
    if text == "pong" || text.len() > 8192 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = v["id"].as_u64()?;
    let sealed = STANDARD.decode(v["celular"].as_str()?).ok()?;
    let phone = Card::open(key, &sealed, Who::Phone, now_ms())?;
    let mine = answer(phone)?;
    Some(serde_json::json!({ "id": id, "pc": STANDARD.encode(mine.seal(key)) }).to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::{SocketAddr, TcpListener};
    use std::sync::mpsc;
    use std::time::Duration;

    const KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn card(who: Who, at_ms: u64) -> Card {
        Card { who, at_ms, session: [9; 8], addrs: vec!["203.0.113.5:4550".parse().unwrap(), "[2001:db8::7]:4550".parse().unwrap()] }
    }

    #[test]
    fn a_card_goes_and_comes_back() {
        let c = card(Who::Phone, 1_000_000);
        let sealed = c.seal(KEY);
        assert_eq!(Card::open(KEY, &sealed, Who::Phone, 1_030_000), Some(c.clone()));
        assert_eq!(
            c.json(),
            r#"{"v":1,"quien":"celular","t":1000000,"s":"0909090909090909","dir":["203.0.113.5:4550","[2001:db8::7]:4550"]}"#
        );
    }

    #[test]
    fn an_old_or_foreign_card_is_refused() {
        let sealed = card(Who::Phone, 1_000_000).seal(KEY);
        assert_eq!(Card::open(KEY, &sealed, Who::Phone, 1_061_000), None, "de hace más de un minuto");
        assert_eq!(Card::open(KEY, &sealed, Who::Pc, 1_000_000), None, "de quien no toca");
        assert_eq!(Card::open(&"2".repeat(64), &sealed, Who::Phone, 1_000_000), None, "con otra clave");
        let mut many = card(Who::Phone, 1_000_000);
        many.addrs = (0..40).map(|i| SocketAddr::from(([10, 0, 0, i], 1))).collect();
        assert_eq!(Card::open(KEY, &many.seal(KEY), Who::Phone, 1_000_000).map(|c| c.addrs.len()), Some(MAX_ADDRS));
    }

    #[test]
    fn unpairing_changes_the_room() {
        assert_eq!(room(KEY).len(), 64);
        assert_ne!(room(KEY), room(&"2".repeat(64)));
        assert!(!room(KEY).contains(KEY));
    }

    /// Un servicio de encuentro falso: manda cada tarjeta de `cards` al PC que se conecte
    /// y pasa por `back` lo que conteste. Se cae (cierra) tras `drop_after` tarjetas.
    pub(crate) fn fake_service(cards: Vec<Vec<u8>>, back: mpsc::Sender<String>, drop_after: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut pending = cards.into_iter();
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let mut path = String::new();
                let Ok(mut ws) = tungstenite::accept_hdr(stream, |req: &tungstenite::handshake::server::Request, res| {
                    path = req.uri().path().to_string();
                    Ok(res)
                }) else { continue };
                let _ = back.send(format!("conectado {path}"));
                for (i, c) in pending.by_ref().enumerate() {
                    let text = format!(r#"{{"id":{i},"celular":"{}"}}"#, base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &c));
                    if ws.send(tungstenite::Message::text(text)).is_err() { break; }
                    loop {
                        match ws.read() {
                            Ok(tungstenite::Message::Text(t)) if t.as_str() == "ping" => {
                                let _ = ws.send(tungstenite::Message::text("pong"));
                                continue;
                            }
                            Ok(tungstenite::Message::Text(t)) => { let _ = back.send(t.to_string()); break; }
                            _ => break,
                        }
                    }
                    if i + 1 >= drop_after { break; }
                }
                let _ = ws.close(None);
            }
        });
        url
    }

    #[test]
    fn the_pc_answers_each_phone_card() {
        let now = now_ms();
        let (tx, rx) = mpsc::channel();
        let url = fake_service(vec![card(Who::Phone, now).seal(KEY)], tx, 9);
        let meet = Meet::start(&url, KEY, Box::new(|phone: Card| Some(Card { who: Who::Pc, addrs: vec!["198.51.100.1:4550".parse().unwrap()], ..phone })));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), format!("conectado /v1/{}/pc", room(KEY)));
        assert!(meet.online(), "esperando en el servicio");
        let reply: serde_json::Value = serde_json::from_str(&rx.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
        assert_eq!(reply["id"], 0);
        let sealed = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, reply["pc"].as_str().unwrap()).unwrap();
        let pc = Card::open(KEY, &sealed, Who::Pc, now_ms()).unwrap();
        assert_eq!(pc.addrs, vec!["198.51.100.1:4550".parse::<SocketAddr>().unwrap()]);
    }

    #[test]
    fn meet_reconnects_after_the_service_drops() {
        let now = now_ms();
        let (tx, rx) = mpsc::channel();
        let cards = vec![card(Who::Phone, now).seal(KEY), card(Who::Phone, now).seal(KEY)];
        let url = fake_service(cards, tx, 1);
        let _meet = Meet::start(&url, KEY, Box::new(|phone: Card| Some(Card { who: Who::Pc, ..phone })));
        let mut connections = 0;
        let mut answers = 0;
        while let Ok(m) = rx.recv_timeout(Duration::from_secs(5)) {
            if m.starts_with("conectado") { connections += 1 } else { answers += 1 }
            if answers == 2 { break; }
        }
        assert_eq!((connections, answers), (2, 2), "vuelve a conectar y contesta la segunda");
    }

    #[test]
    fn a_silent_service_is_left_and_called_again() {
        // Una conexión medio muerta: acepta, pero nunca contesta «pong».
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let (Ok(s), tx) = (s, tx.clone()) else { continue };
                std::thread::spawn(move || {
                    let Ok(mut ws) = tungstenite::accept(s) else { return };
                    let _ = tx.send(());
                    while ws.read().is_ok() {}
                });
            }
        });
        let _meet = Meet::start(&url, KEY, Box::new(|_| None));
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        rx.recv_timeout(Duration::from_secs(4)).expect("sin «pong», cuelga y vuelve a llamar");
    }

    #[test]
    fn without_a_service_it_is_not_online() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let meet = Meet::start(&format!("ws://127.0.0.1:{port}"), KEY, Box::new(|_| None));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!meet.online());
    }

    #[test]
    fn dropping_meet_leaves_the_service() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let meet = Meet::start(&url, KEY, Box::new(|_| None));
        let (stream, _) = listener.accept().unwrap();
        let mut ws = tungstenite::accept(stream).unwrap();
        drop(meet);
        let start = std::time::Instant::now();
        loop {
            match ws.read() {
                Ok(tungstenite::Message::Close(_)) | Err(_) => break,
                _ => assert!(start.elapsed() < Duration::from_secs(3), "se despide al soltarlo"),
            }
        }
    }
}
