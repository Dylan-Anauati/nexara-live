//! El mando del celular: órdenes cortas por UDP, selladas con la clave del QR.
//! Una orden repetida (un contador que no sube) no hace nada.

use std::collections::VecDeque;

use crate::seal::{open, seal};

/// Las sesiones del celular que se recuerdan (cada vez que abre el mando, una nueva).
const SESSIONS: usize = 4;
/// Lo que puede ir adelantado o atrasado el reloj de una orden: una copiada de antes no vale.
const SKEW_MS: u64 = 60_000;
/// Que una orden no pueda devolverse como respuesta, ni al revés.
const ORDER_AAD: &[u8] = b"orden";
const REPLY_AAD: &[u8] = b"respuesta";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub scenes: Vec<String>,
    pub scene: String,
    pub live: bool,
    pub pc_mic: bool,
    pub phone_muted: bool,
    pub brb: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub ok: bool,
    /// Por qué no se pudo, para enseñárselo en el teléfono.
    pub why: Option<String>,
    pub state: State,
}

pub type Answer = Box<dyn FnOnce(Reply) -> Vec<u8> + Send>;

/// Qué hacer con lo que llegó.
pub enum Handled {
    /// Una orden nueva: la ruta y cómo sellar su respuesta.
    New(String, Answer),
    /// La misma orden otra vez (se perdió la respuesta): se contesta lo mismo, sin repetirla.
    Again(Vec<u8>),
}

pub struct Remote {
    key: String,
    /// El último contador de cada sesión y su respuesta, la más reciente al final.
    seen: VecDeque<([u8; 8], u64, Option<Vec<u8>>)>,
    last: Option<[u8; 8]>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Remote {
    pub fn new(key: &str) -> Remote {
        Remote { key: key.to_string(), seen: VecDeque::new(), last: None }
    }

    /// La ruta pedida y cómo sellar la respuesta, si la orden es buena y nueva.
    pub fn handle(&mut self, sealed: &[u8]) -> Option<Handled> {
        self.handle_at(sealed, crate::meet::now_ms())
    }

    /// Guarda la respuesta sellada de la última orden nueva, por si la pide otra vez.
    pub fn kept(&mut self, reply: &[u8]) {
        let Some(session) = self.last.take() else { return };
        if let Some(entry) = self.seen.iter_mut().find(|(s, _, _)| *s == session) {
            entry.2 = Some(reply.to_vec());
        }
    }

    pub fn handle_at(&mut self, sealed: &[u8], now_ms: u64) -> Option<Handled> {
        let plain = open(&self.key, "control", ORDER_AAD, sealed)?;
        let v: serde_json::Value = serde_json::from_slice(&plain).ok()?;
        let s = v["s"].as_str().filter(|s| s.len() == 16)?;
        let mut session = [0u8; 8];
        for (i, b) in session.iter_mut().enumerate() {
            *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        let n = v["n"].as_u64()?;
        let path = v["o"].as_str()?.to_string();
        if v["t"].as_u64()?.abs_diff(now_ms) > SKEW_MS {
            return None;
        }
        match self.seen.iter().position(|(s, _, _)| *s == session) {
            Some(i) if self.seen[i].1 == n => return self.seen[i].2.clone().map(Handled::Again),
            Some(i) if self.seen[i].1 > n => return None,
            Some(i) => {
                self.seen.remove(i);
            }
            None if self.seen.len() >= SESSIONS => {
                self.seen.pop_front();
            }
            None => {}
        }
        self.seen.push_back((session, n, None));
        self.last = Some(session);
        let key = self.key.clone();
        Some(Handled::New(path, Box::new(move |reply: Reply| seal(&key, "control", REPLY_AAD, reply_json(n, &reply).as_bytes()))))
    }
}

/// A mano, para que el orden sea siempre el mismo que en el celular.
fn reply_json(n: u64, r: &Reply) -> String {
    let text = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let why = r.why.as_deref().map(|w| format!(r#","por":{}"#, text(w))).unwrap_or_default();
    let scenes = r.state.scenes.iter().map(|s| text(s)).collect::<Vec<_>>().join(",");
    let s = &r.state;
    format!(
        r#"{{"n":{n},"ok":{}{why},"estado":{{"escenas":[{scenes}],"escena":{},"directo":{},"microPc":{},"celularMudo":{},"yaVuelvo":{}}}}}"#,
        r.ok,
        text(&s.scene),
        s.live,
        s.pc_mic,
        s.phone_muted,
        s.brb,
    )
}

/// Una orden como la manda el celular (para pruebas y como referencia).
pub fn ask(key: &str, session: [u8; 8], n: u64, path: &str) -> Vec<u8> {
    ask_at(key, session, n, path, crate::meet::now_ms())
}

pub fn ask_at(key: &str, session: [u8; 8], n: u64, path: &str, t: u64) -> Vec<u8> {
    let json = serde_json::json!({ "s": hex(&session), "n": n, "o": path, "t": t }).to_string();
    seal(key, "control", ORDER_AAD, json.as_bytes())
}

/// Lo que contesta el PC (para pruebas).
pub fn read_reply(key: &str, sealed: &[u8]) -> Option<(u64, Reply)> {
    let v: serde_json::Value = serde_json::from_slice(&open(key, "control", REPLY_AAD, sealed)?).ok()?;
    let e = &v["estado"];
    let state = State {
        scenes: e["escenas"].as_array()?.iter().filter_map(|s| Some(s.as_str()?.to_string())).collect(),
        scene: e["escena"].as_str()?.to_string(),
        live: e["directo"].as_bool()?,
        pc_mic: e["microPc"].as_bool()?,
        phone_muted: e["celularMudo"].as_bool()?,
        brb: e["yaVuelvo"].as_bool()?,
    };
    Some((v["n"].as_u64()?, Reply { ok: v["ok"].as_bool()?, why: v["por"].as_str().map(String::from), state }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    /// La orden nueva que salió, o falla.
    fn new(h: Option<Handled>) -> (String, Answer) {
        match h {
            Some(Handled::New(path, answer)) => (path, answer),
            _ => panic!("no era una orden nueva"),
        }
    }

    fn state() -> State {
        State { scenes: vec!["Calle".into(), "Charla".into()], scene: "Calle".into(), live: true, pc_mic: false, phone_muted: false, brb: false }
    }

    #[test]
    fn an_order_goes_and_its_reply_comes_back() {
        let mut remote = Remote::new(KEY);
        let (path, reply) = new(remote.handle(&ask(KEY, [1; 8], 1, "escena/Charla")));
        assert_eq!(path, "escena/Charla");
        let sealed = reply(Reply { ok: false, why: Some("Sin destinos".into()), state: state() });
        let (n, back) = read_reply(KEY, &sealed).expect("se abre");
        assert_eq!(n, 1);
        assert_eq!((back.ok, back.why.as_deref(), back.state), (false, Some("Sin destinos"), state()));
        let plain = crate::seal::open(KEY, "control", b"respuesta", &sealed).unwrap();
        assert_eq!(
            String::from_utf8(plain).unwrap(),
            r#"{"n":1,"ok":false,"por":"Sin destinos","estado":{"escenas":["Calle","Charla"],"escena":"Calle","directo":true,"microPc":false,"celularMudo":false,"yaVuelvo":false}}"#
        );
    }

    #[test]
    fn a_repeated_order_does_nothing() {
        let mut remote = Remote::new(KEY);
        let order = ask(KEY, [1; 8], 5, "micro");
        assert!(remote.handle(&order).is_some());
        assert!(remote.handle(&order).is_none(), "la misma otra vez");
        assert!(remote.handle(&ask(KEY, [1; 8], 4, "micro")).is_none(), "una anterior");
        assert!(remote.handle(&ask(KEY, [1; 8], 6, "micro")).is_some());
        assert!(remote.handle(&ask(KEY, [2; 8], 1, "micro")).is_some(), "otra sesión empieza de cero");
    }

    #[test]
    fn four_sessions_are_remembered() {
        let mut remote = Remote::new(KEY);
        for s in 1..=4 {
            assert!(remote.handle(&ask(KEY, [s; 8], 9, "micro")).is_some());
        }
        assert!(remote.handle(&ask(KEY, [1; 8], 9, "micro")).is_none(), "aún la recuerda");
        assert!(remote.handle(&ask(KEY, [5; 8], 1, "micro")).is_some());
        assert!(remote.handle(&ask(KEY, [4; 8], 9, "micro")).is_none(), "las recientes siguen");
    }

    #[test]
    fn another_key_gets_no_answer() {
        let mut remote = Remote::new(KEY);
        assert!(remote.handle(&ask(&"2".repeat(64), [1; 8], 1, "micro")).is_none());
        assert!(remote.handle(b"basura").is_none());
        // Una respuesta no vale como orden.
        let (_, reply) = new(remote.handle(&ask(KEY, [1; 8], 1, "micro")));
        assert!(remote.handle(&reply(Reply { ok: true, why: None, state: state() })).is_none());
    }

    #[test]
    fn an_order_from_another_time_is_refused() {
        let mut remote = Remote::new(KEY);
        let at = 1_000_000_000;
        assert!(remote.handle_at(&ask_at(KEY, [1; 8], 1, "directo/detener", at), at + 61_000).is_none(), "copiada hace más de un minuto");
        assert!(remote.handle_at(&ask_at(KEY, [2; 8], 1, "directo/detener", at + 61_000), at).is_none(), "del futuro");
        assert!(remote.handle_at(&ask_at(KEY, [3; 8], 1, "directo/detener", at), at + 30_000).is_some());
    }

    #[test]
    fn a_repeated_order_gets_the_same_answer_again() {
        let mut remote = Remote::new(KEY);
        let order = ask(KEY, [1; 8], 3, "micro");
        let (_, reply) = new(remote.handle(&order));
        let sealed = reply(Reply { ok: true, why: None, state: state() });
        remote.kept(&sealed);
        // La respuesta se perdió y el celular manda lo mismo: no se repite, se contesta igual.
        match remote.handle(&order) {
            Some(Handled::Again(again)) => assert_eq!(again, sealed),
            _ => panic!("debía contestar lo mismo sin repetirla"),
        }
        assert!(remote.handle(&ask(KEY, [1; 8], 2, "micro")).is_none(), "una anterior sigue sin valer");
    }
}
