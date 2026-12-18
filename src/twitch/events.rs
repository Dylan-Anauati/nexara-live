//! Los canjes de puntos del canal, por el WebSocket de EventSub
//! (<https://dev.twitch.tv/docs/eventsub/handling-websocket-events/>). Un hilo
//! que se reconecta solo.

use super::api::Client;
use super::live::Redemption;
use crate::i18n::tr;
use crate::websocket::Socket;
use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const HOST: &str = "eventsub.wss.twitch.tv";
const PATH: &str = "/ws?keepalive_timeout_seconds=30";
/// Con un aviso cada 30 s, este silencio es una conexión muerta.
const SILENCE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Listening,
    Redeemed(Redemption),
    /// Twitch no deja escuchar los canjes: reintentar no sirve.
    Refused(String),
}

/// Conexión activa. Al soltarla se cierra.
pub struct Handle(Arc<AtomicBool>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Lo que hay que hacer con un mensaje.
#[derive(Debug, PartialEq)]
enum Message {
    /// La conexión está lista; su identificador.
    Welcome(String),
    Redeemed(Redemption),
    /// Pasarse a esta otra conexión: conserva lo pedido.
    Move(String),
    Revoked(String),
    Nothing,
}

fn read(text: &str, seen: &mut VecDeque<String>) -> Message {
    let Ok(message) = serde_json::from_str::<Value>(text) else { return Message::Nothing };
    let (meta, payload) = (&message["metadata"], &message["payload"]);
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    match meta["message_type"].as_str().unwrap_or_default() {
        "session_welcome" => Message::Welcome(text(&payload["session"]["id"])),
        "session_reconnect" => Message::Move(text(&payload["session"]["reconnect_url"])),
        "revocation" => Message::Revoked(text(&payload["subscription"]["status"])),
        "notification" => {
            // Twitch puede mandar el mismo dos veces.
            let id = text(&meta["message_id"]);
            if seen.contains(&id) {
                return Message::Nothing;
            }
            seen.push_back(id);
            if seen.len() > 100 {
                seen.pop_front();
            }
            Redemption::parse(&payload["event"]).map_or(Message::Nothing, Message::Redeemed)
        }
        _ => Message::Nothing,
    }
}

/// Servidor y ruta de la dirección a la que manda pasarse. Sólo de Twitch.
fn target(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("wss://")?;
    let at = rest.find('/')?;
    let (host, path) = rest.split_at(at);
    host.ends_with(".twitch.tv").then_some((host, path))
}

pub fn connect(client: Arc<Client>, me: String, events: async_channel::Sender<Event>) -> Handle {
    let stop = Arc::new(AtomicBool::new(false));
    let handle = Handle(stop.clone());
    let spawned = std::thread::Builder::new().name("twitch-eventsub".into()).spawn(move || {
        let stopped = || stop.load(Ordering::Relaxed) || events.is_closed();
        let mut seen = VecDeque::new();
        let mut backoff = Duration::from_secs(2);
        while !stopped() {
            let started = Instant::now();
            match session(&client, &me, &events, &stopped, &mut seen) {
                Ok(()) => break,
                Err(_) if stopped() => break,
                Err(e) => log::warn!("Canjes de Twitch: {e:#}"),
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
        log::error!("Canjes de Twitch: no se pudo crear su hilo: {e}");
    }
    handle
}

/// `Ok` si no hay que volver a conectarse.
fn session(
    client: &Client,
    me: &str,
    events: &async_channel::Sender<Event>,
    stopped: &impl Fn() -> bool,
    seen: &mut VecDeque<String>,
) -> Result<()> {
    let mut socket = Socket::open(HOST, PATH)?;
    let mut asked = false;
    loop {
        if stopped() {
            return Ok(());
        }
        if socket.silence() >= SILENCE {
            bail!("{}", tr("Twitch dejó de responder", "Twitch stopped responding"));
        }
        for text in socket.receive()? {
            match read(&text, seen) {
                Message::Welcome(id) if !asked => {
                    if let Err(e) = client.listen_redemptions(me, &id) {
                        let reason = format!("{e:#}");
                        // Sin permiso o sin puntos del canal: no va a cambiar solo.
                        if super::api::needs_login(&e) || reason.ends_with("(403)") || reason.contains("scope") {
                            let _ = events.send_blocking(Event::Refused(reason));
                            return Ok(());
                        }
                        return Err(e);
                    }
                    asked = true;
                    let _ = events.send_blocking(Event::Listening);
                }
                Message::Redeemed(redemption) => {
                    let _ = events.send_blocking(Event::Redeemed(redemption));
                }
                Message::Move(url) => {
                    let Some((host, path)) = target(&url) else { bail!("reconnect_url") };
                    socket = Socket::open(host, path)?;
                    break;
                }
                Message::Revoked(reason) => {
                    let _ = events.send_blocking(Event::Refused(reason));
                    return Ok(());
                }
                Message::Welcome(_) | Message::Nothing => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_are_understood_once() {
        let mut seen = VecDeque::new();
        let mut read = |kind: &str, id: &str, payload: Value| {
            read(&json!({ "metadata": { "message_type": kind, "message_id": id }, "payload": payload }).to_string(), &mut seen)
        };
        assert_eq!(read("session_welcome", "1", json!({ "session": { "id": "s" } })), Message::Welcome("s".into()));
        assert_eq!(read("session_keepalive", "2", json!({})), Message::Nothing);
        let event = json!({ "event": { "user_name": "Ana", "user_input": "", "reward": { "id": "r", "title": "Agua", "cost": 5 } } });
        assert!(matches!(read("notification", "3", event.clone()), Message::Redeemed(r) if r.who == "Ana"));
        assert_eq!(read("notification", "3", event), Message::Nothing, "repetido");
        let url = "wss://cell-a.eventsub.wss.twitch.tv/ws?id=1";
        assert_eq!(read("session_reconnect", "4", json!({ "session": { "reconnect_url": url } })), Message::Move(url.into()));
        assert_eq!(read("revocation", "5", json!({ "subscription": { "status": "x" } })), Message::Revoked("x".into()));
    }

    #[test]
    fn it_only_moves_within_twitch() {
        assert_eq!(target("wss://cell-a.eventsub.wss.twitch.tv/ws?id=1"), Some(("cell-a.eventsub.wss.twitch.tv", "/ws?id=1")));
        for bad in ["wss://malo.example/ws", "wss://nottwitch.tv/ws", "https://x.twitch.tv/", "wss://x.twitch.tv"] {
            assert_eq!(target(bad), None, "{bad}");
        }
    }
}
