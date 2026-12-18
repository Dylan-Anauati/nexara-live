//! Donaciones de StreamElements, por su WebSocket documentado:
//! <https://docs.streamelements.com/websockets>. Sólo escucha `channel.tips`;
//! los seguidores y suscripciones ya llegan de cada plataforma. Un hilo por
//! conexión, que se reconecta solo. El token nunca se escribe en el registro.

use crate::i18n::tr;
use crate::websocket::Socket;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const HOST: &str = "astro.streamelements.com";
const TOPIC: &str = "channel.tips";
/// El servidor hace PING cada 30 s: con este silencio, la conexión está muerta.
const SILENCE: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Connecting,
    Connected,
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tip {
    pub id: String,
    pub name: String,
    /// Con su moneda: «4.20 USD».
    pub amount: String,
    pub message: String,
}

impl Tip {
    /// Importe y moneda por separado.
    pub fn money(&self) -> Option<(f64, String)> {
        let (amount, currency) = self.amount.split_once(' ')?;
        Some((amount.parse().ok()?, currency.trim().to_uppercase()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Status(Status),
    Tip(Tip),
}

/// Conexión activa. Al soltarla se cierra.
pub struct Handle(Arc<AtomicBool>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Por qué acabó una conexión sin que se pidiera.
enum End {
    Stopped,
    /// El servidor pide conectarse de nuevo.
    Reconnect,
    /// Token rechazado: reintentar no sirve.
    Rejected(String),
}

pub fn connect(token: String, events: async_channel::Sender<Event>) -> Handle {
    let stop = Arc::new(AtomicBool::new(false));
    let handle = Handle(stop.clone());
    let report = events.clone();
    let spawned = std::thread::Builder::new().name("streamelements".into()).spawn(move || {
        let stopped = || stop.load(Ordering::Relaxed) || events.is_closed();
        let status = |status| {
            let _ = events.send_blocking(Event::Status(status));
        };
        let mut seen = VecDeque::new();
        let mut backoff = Duration::from_secs(2);
        while !stopped() {
            status(Status::Connecting);
            let started = Instant::now();
            match session(&token, &events, &stopped, &mut seen) {
                Ok(End::Stopped) => break,
                Ok(End::Rejected(reason)) => {
                    log::warn!("StreamElements: token rechazado");
                    status(Status::Error(reason));
                    break;
                }
                Ok(End::Reconnect) => {}
                Err(_) if stopped() => break,
                Err(e) => {
                    log::warn!("StreamElements: {e:#}");
                    status(Status::Error(format!("{e:#}")));
                }
            }
            if started.elapsed() > Duration::from_secs(60) {
                backoff = Duration::from_secs(2);
            }
            let until = Instant::now() + backoff;
            while Instant::now() < until && !stopped() {
                std::thread::sleep(POLL);
            }
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    });
    if let Err(e) = spawned {
        log::error!("StreamElements: no se pudo crear su hilo: {e}");
        let _ = report.try_send(Event::Status(Status::Error(e.to_string())));
    }
    handle
}

fn session(
    token: &str,
    events: &async_channel::Sender<Event>,
    stopped: &impl Fn() -> bool,
    seen: &mut VecDeque<String>,
) -> Result<End> {
    let mut socket = Socket::open(HOST, "/")?;
    socket.send(&subscribe(token).to_string())?;
    loop {
        if stopped() {
            return Ok(End::Stopped);
        }
        if socket.silence() >= SILENCE {
            bail!("{}", tr("StreamElements dejó de responder", "StreamElements stopped responding"));
        }
        for text in socket.receive()? {
            let Ok(packet) = serde_json::from_str::<Value>(&text) else { continue };
            match packet["type"].as_str().unwrap_or_default() {
                "response" => match packet["error"].as_str().filter(|e| !e.is_empty()) {
                    None => {
                        let _ = events.send_blocking(Event::Status(Status::Connected));
                    }
                    Some("err_unauthorized") => {
                        return Ok(End::Rejected(
                            tr(
                                "StreamElements no aceptó el token. Copia de nuevo el «JWT Token» de tu cuenta.",
                                "StreamElements did not accept the token. Copy your account's “JWT Token” again.",
                            )
                            .into(),
                        ));
                    }
                    Some(error) => bail!("StreamElements: {error}"),
                },
                "reconnect" => return Ok(End::Reconnect),
                "message" if packet["topic"] == TOPIC => {
                    let Some(tip) = parse_tip(&packet["data"]) else { continue };
                    if !tip.id.is_empty() {
                        if seen.contains(&tip.id) {
                            continue;
                        }
                        seen.push_back(tip.id.clone());
                        if seen.len() > 100 {
                            seen.pop_front();
                        }
                    }
                    let _ = events.send_blocking(Event::Tip(tip));
                }
                _ => {}
            }
        }
    }
}

/// Admite el «JWT Token» y el «Overlay Token» de la cuenta.
fn subscribe(token: &str) -> Value {
    let jwt = token.split('.').count() == 3;
    let mut data = json!({ "topic": TOPIC, "token": token, "token_type": if jwt { "jwt" } else { "apikey" } });
    if let Some(channel) = jwt_channel(token) {
        data["room"] = channel.into();
    }
    json!({ "type": "subscribe", "nonce": "tips", "data": data })
}

/// El canal que nombra el propio token, si lo lleva.
fn jwt_channel(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let mut bytes = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for c in payload.trim_end_matches('=').bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | value as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    Some(claims["channel"].as_str().filter(|c| !c.is_empty())?.to_string())
}

/// Del donante sólo se toma el nombre: el aviso trae también su correo.
fn parse_tip(data: &Value) -> Option<Tip> {
    if data["status"].as_str().is_some_and(|status| status != "success") {
        return None;
    }
    let donation = &data["donation"];
    let text = |v: &Value| v.as_str().unwrap_or_default().trim().to_string();
    let amount = donation["amount"].as_f64()?;
    Some(Tip {
        id: text(&data["_id"]),
        name: text(&donation["user"]["username"]),
        amount: format!("{amount:.2} {}", text(&donation["currency"])).trim().to_string(),
        message: text(&donation["message"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Campos según la documentación de StreamElements (2026-12-16).
    #[test]
    fn parses_tips() {
        let data = |status: &str| {
            json!({
                "_id": "t1", "channel": "c", "provider": "paypal", "approved": "allowed", "status": status,
                "donation": { "user": { "username": "Ana", "email": "ana@example.com" },
                    "message": " ¡Vamos! ", "amount": 4.2, "currency": "USD", "paymentMethod": "x" }
            })
        };
        assert_eq!(
            parse_tip(&data("success")),
            Some(Tip { id: "t1".into(), name: "Ana".into(), amount: "4.20 USD".into(), message: "¡Vamos!".into() })
        );
        assert_eq!(parse_tip(&data("refunded")), None);
        assert_eq!(parse_tip(&json!({})), None);
    }

    #[test]
    fn subscribes_with_either_token() {
        // {"channel":"5b2e","role":"owner"}
        let jwt = subscribe("eyJhbGciOiJIUzI1NiJ9.eyJjaGFubmVsIjoiNWIyZSIsInJvbGUiOiJvd25lciJ9.firma");
        assert_eq!((&jwt["data"]["token_type"], &jwt["data"]["room"]), (&json!("jwt"), &json!("5b2e")));
        let overlay = subscribe("abc123");
        assert_eq!((&overlay["data"]["token_type"], &overlay["data"]["room"]), (&json!("apikey"), &Value::Null));
    }

    /// Con red: un token inventado se rechaza sin reintentar. Comprueba la
    /// conexión y el formato de la petición, no las donaciones.
    #[test]
    #[ignore = "usa la red"]
    fn tips_live_rejects_unknown_token() {
        let (tx, rx) = async_channel::bounded(50);
        let _handle = connect("token-inventado".into(), tx);
        let mut last = None;
        while let Ok(event) = rx.recv_blocking() {
            println!("{event:?}");
            last = Some(event);
        }
        assert!(matches!(last, Some(Event::Status(Status::Error(e))) if e.contains("token")));
    }
}
