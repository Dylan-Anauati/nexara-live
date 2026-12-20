//! Chat y actividad de un canal de Kick, sólo lectura y sin iniciar sesión.
//!
//! La API oficial de Kick sólo avisa a servidores públicos (webhooks), así que
//! se usa lo mismo que su web: se le pregunta a qué servidor de Pusher
//! conectarse y se escuchan los canales del chat. No está documentado: si Kick
//! lo cambia, deja de funcionar hasta adaptarlo. Un hilo por conexión, que se
//! reconecta solo.

pub mod api;

use crate::i18n::tr;
use crate::twitch::http::{self, Body};
use crate::websocket::{Socket, random};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Plazo de cada lectura: cada cuánto se mira la orden de parar.
const POLL: Duration = Duration::from_millis(250);
/// Tras este silencio se le hace PING al servidor…
const PING_AFTER: Duration = Duration::from_secs(60);
/// …y sin respuesta en este tiempo, la conexión está muerta.
const PONG_WAIT: Duration = Duration::from_secs(20);
/// Kick no avisa de los seguidores: se compara el total cada poco.
const FOLLOWERS_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Connecting,
    Connected,
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Owner,
    Moderator,
    Subscriber,
    Verified,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub color: Option<u32>,
    /// Con el nombre de cada emote en lugar de su código.
    pub text: String,
    /// En orden: qué parte de `text` ocupan (en bytes) y su id.
    pub emotes: Vec<(Range<usize>, String)>,
    pub roles: Vec<Role>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Status(Status),
    Message(Message),
    Deleted(String),
    /// Id del usuario expulsado: se borran sus mensajes.
    Banned(String),
    Cleared,
    /// Cuántos seguidores nuevos (Kick no dice quiénes).
    Followers(u64),
    /// Y cuántos tiene en total.
    FollowerTotal(u64),
    Subscription { name: String, months: u64 },
    GiftedSubscriptions { name: String, count: u64 },
    /// Propina en la moneda de Kick.
    Kicks { name: String, gift: String, amount: u64, message: String },
    Host { name: String, viewers: u64 },
}

/// Conexión activa. Al soltarla se cierra.
pub struct Handle(Arc<AtomicBool>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// El nombre del canal tal como lo usa Kick, a partir de lo que se escriba:
/// la dirección, `@nombre` o el nombre.
pub fn slug(text: &str) -> String {
    let text = text.trim().trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.");
    let text = text.strip_prefix("kick.com/").unwrap_or(text);
    text.split(['/', '?', '#']).next().unwrap_or_default().trim_start_matches('@').to_lowercase()
}

pub fn connect(slug: String, events: async_channel::Sender<Event>) -> Handle {
    let stop = Arc::new(AtomicBool::new(false));
    let handle = Handle(stop.clone());
    let report = events.clone();
    let spawned = std::thread::Builder::new().name("kick-chat".into()).spawn(move || {
        let mut backoff = Duration::from_secs(2);
        let mut followers = None;
        let stopped = || stop.load(Ordering::Relaxed) || events.is_closed();
        while !stopped() {
            let _ = events.send_blocking(Event::Status(Status::Connecting));
            let started = Instant::now();
            let Err(e) = session(&slug, &events, &stopped, &mut followers) else { break };
            if stopped() {
                break;
            }
            log::warn!("Kick: {e:#}");
            let _ = events.send_blocking(Event::Status(Status::Error(format!("{e:#}"))));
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
        log::error!("Kick: no se pudo crear su hilo: {e}");
        let _ = report.try_send(Event::Status(Status::Error(e.to_string())));
    }
    handle
}

struct Channel {
    id: u64,
    chatroom: u64,
    followers: Option<u64>,
}

fn channel(slug: &str) -> Result<Channel> {
    let get = |slug: &str| http::request("GET", &format!("https://kick.com/api/v2/channels/{}", http::encode(slug)), &[], Body::None);
    let mut resp = get(slug)?;
    // La dirección de un canal suele llevar «-» donde el nombre lleva «_», pero no siempre.
    if resp.status == 404 && slug.contains('_') {
        resp = get(&slug.replace('_', "-"))?;
    }
    if resp.status == 404 {
        bail!("{}", trf!("No existe el canal «{slug}»", "The channel “{slug}” does not exist"));
    }
    if !resp.ok() {
        bail!("{}", trf!("Kick no respondió ({})", "Kick did not respond ({})", resp.status));
    }
    let data: Value = resp.json()?;
    let number = |v: &Value| v.as_u64().or_else(|| v.as_str()?.parse().ok());
    let missing = || anyhow!(tr("Kick devolvió una respuesta inesperada", "Kick returned an unexpected response"));
    Ok(Channel {
        id: number(&data["id"]).ok_or_else(missing)?,
        chatroom: number(&data["chatroom"]["id"]).ok_or_else(missing)?,
        followers: number(&data["followers_count"]),
    })
}

/// Las vistas de un directo ya terminado, por cuándo empezó (segundos Unix).
/// `None`: Kick aún no lo tiene listo o el canal no guarda sus vídeos.
pub fn views(slug: &str, started: i64) -> Result<Option<u64>> {
    let resp = http::request("GET", &format!("https://kick.com/api/v2/channels/{}/videos", http::encode(slug)), &[], Body::None)?;
    if !resp.ok() {
        bail!("{}", trf!("Kick no respondió ({})", "Kick did not respond ({})", resp.status));
    }
    Ok(parse_views(&resp.json()?, started))
}

fn parse_views(videos: &Value, started: i64) -> Option<u64> {
    let away = |v: &Value| {
        let at = chrono::NaiveDateTime::parse_from_str(v["start_time"].as_str()?, "%Y-%m-%d %H:%M:%S").ok()?;
        Some((at.and_utc().timestamp() - started).abs())
    };
    let (away, video) = videos.as_array()?.iter().filter_map(|v| Some((away(v)?, v))).min_by_key(|(away, _)| *away)?;
    (away < 180).then(|| video["views"].as_u64()).flatten().filter(|n| *n > 0)
}

/// (clave, servidor) de Pusher que Kick indica para el chat de un canal.
fn endpoint(channel: u64) -> Result<(String, String)> {
    let client: String = random::<16>()?.iter().map(|b| format!("{b:02x}")).collect();
    let body = json!({
        "client": { "id": client, "type": "web" },
        "capabilities": { "accepted_providers": [{ "provider": "pusher" }] },
    });
    let url = format!("https://web.kick.com/api/v1/realtime/channels/{channel}/chat/connection");
    let resp = http::request("POST", &url, &[], Body::Json(&body))?;
    if !resp.ok() {
        bail!("{}", trf!("Kick no dio acceso al chat ({})", "Kick did not give access to the chat ({})", resp.status));
    }
    pusher_endpoint(&resp.json()?)
        .ok_or_else(|| anyhow!(tr("Kick ha cambiado su chat: hace falta actualizar la app", "Kick changed its chat: the app needs an update")))
}

fn pusher_endpoint(data: &Value) -> Option<(String, String)> {
    let connection = data["data"]["connections"].as_array()?.iter().find(|c| c["provider"] == "pusher")?;
    let safe = |v: &Value| {
        let text = v.as_str()?;
        (!text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then(|| text.to_string())
    };
    let credentials = &connection["credentials"];
    Some((safe(&credentials["app_key"])?, format!("ws-{}.pusher.com", safe(&credentials["cluster"])?)))
}

/// `followers`: último total conocido; se conserva entre reconexiones.
fn session(
    slug: &str,
    events: &async_channel::Sender<Event>,
    stopped: &impl Fn() -> bool,
    followers: &mut Option<u64>,
) -> Result<()> {
    let info = channel(slug)?;
    let mut count_followers = |now: Option<u64>| {
        let Some(now) = now else { return };
        let before = followers.replace(now);
        if before != Some(now) {
            let _ = events.send_blocking(Event::FollowerTotal(now));
        }
        if let Some(new) = before.and_then(|before| now.checked_sub(before)).filter(|new| *new > 0) {
            let _ = events.send_blocking(Event::Followers(new));
        }
    };
    count_followers(info.followers);
    let mut followers_at = Instant::now();
    let (key, host) = endpoint(info.id)?;
    let mut socket = Socket::open(&host, &format!("/app/{key}?protocol=7&client=nexara-live&version={}", env!("CARGO_PKG_VERSION")))?;
    for name in [
        format!("chatrooms.{}.v2", info.chatroom),
        format!("chatrooms.{}", info.chatroom),
        format!("chatroom_{}", info.chatroom),
        format!("channel_{}", info.id),
    ] {
        socket.send(&json!({ "event": "pusher:subscribe", "data": { "auth": "", "channel": name } }).to_string())?;
    }
    let mut last_data = Instant::now();
    let mut ping_sent: Option<Instant> = None;
    loop {
        if stopped() {
            return Ok(());
        }
        match ping_sent {
            Some(at) if at.elapsed() >= PONG_WAIT => bail!("{}", tr("El chat dejó de responder", "The chat stopped responding")),
            None if last_data.elapsed() >= PING_AFTER => {
                socket.send(r#"{"event":"pusher:ping","data":{}}"#)?;
                ping_sent = Some(Instant::now());
            }
            _ => {}
        }
        if followers_at.elapsed() >= FOLLOWERS_EVERY {
            followers_at = Instant::now();
            match channel(slug) {
                Ok(info) => count_followers(info.followers),
                Err(e) => log::warn!("Kick: no se pudieron leer los seguidores: {e:#}"),
            }
        }
        for text in socket.receive()? {
            last_data = Instant::now();
            ping_sent = None;
            let Ok(packet) = serde_json::from_str::<Value>(&text) else { continue };
            // Los datos llegan como texto JSON dentro del JSON.
            let data = match &packet["data"] {
                Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
                other => other.clone(),
            };
            match packet["event"].as_str().unwrap_or_default() {
                "pusher:ping" => socket.send(r#"{"event":"pusher:pong","data":{}}"#)?,
                "pusher:error" => bail!("{}", data["message"].as_str().unwrap_or("Pusher")),
                "pusher_internal:subscription_succeeded" if packet["channel"].as_str().is_some_and(|c| c.ends_with(".v2")) => {
                    let _ = events.send_blocking(Event::Status(Status::Connected));
                }
                name => {
                    if let Some(event) = parse(name, &data) {
                        let _ = events.send_blocking(event);
                    }
                }
            }
        }
    }
}

fn parse(event: &str, data: &Value) -> Option<Event> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let id = |v: &Value| v.as_u64().map(|n| n.to_string());
    Some(match event.rsplit('\\').next()? {
        "ChatMessageEvent" => {
            let sender = &data["sender"];
            let (content, emotes) = split_emotes(data["content"].as_str().unwrap_or_default());
            let roles = sender["identity"]["badges"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|badge| match badge["type"].as_str()? {
                    "broadcaster" => Some(Role::Owner),
                    "moderator" => Some(Role::Moderator),
                    "subscriber" | "founder" => Some(Role::Subscriber),
                    "verified" => Some(Role::Verified),
                    _ => None,
                })
                .collect();
            Event::Message(Message {
                id: text(&data["id"]),
                user_id: id(&sender["id"]).unwrap_or_default(),
                name: text(&sender["username"]),
                color: sender["identity"]["color"].as_str().and_then(|c| u32::from_str_radix(c.strip_prefix('#')?, 16).ok()),
                text: content,
                emotes,
                roles,
            })
        }
        "MessageDeletedEvent" => Event::Deleted(data["message"]["id"].as_str()?.to_string()),
        "UserBannedEvent" => Event::Banned(id(&data["user"]["id"])?),
        "ChatroomClearEvent" => Event::Cleared,
        "SubscriptionEvent" => Event::Subscription { name: text(&data["username"]), months: data["months"].as_u64().unwrap_or(1) },
        "GiftedSubscriptionsEvent" => {
            // Un regalo grande llega en varios trozos, todos con el total.
            if data["chunk_details"]["chunk_index"].as_u64().unwrap_or(0) > 0 {
                return None;
            }
            let listed = data["gifted_usernames"].as_array().map_or(0, Vec::len) as u64;
            Event::GiftedSubscriptions {
                name: text(&data["gifter_username"]),
                count: data["gifted_total"].as_u64().unwrap_or(0).max(listed).max(1),
            }
        }
        "KicksGifted" => Event::Kicks {
            name: text(&data["sender"]["username"]),
            gift: text(&data["gift"]["name"]),
            amount: data["gift"]["amount"].as_u64().unwrap_or(0),
            message: text(&data["message"]),
        },
        "StreamHostedEvent" => Event::Host {
            name: text(&data["user"]["username"]),
            viewers: data["message"]["numberOfViewers"].as_u64().unwrap_or(0),
        },
        _ => return None,
    })
}

/// Cambia cada `[emote:123:nombre]` por su nombre y apunta dónde ha quedado.
fn split_emotes(content: &str) -> (String, Vec<(Range<usize>, String)>) {
    let mut text = String::with_capacity(content.len());
    let mut emotes = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("[emote:") {
        let (before, code) = rest.split_at(start);
        text.push_str(before);
        let emote = code.find(']').and_then(|end| {
            let (id, name) = code["[emote:".len()..end].split_once(':')?;
            (!id.is_empty() && !name.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some((id, name, end + 1))
        });
        match emote {
            Some((id, name, used)) => {
                let at = text.len();
                text.push_str(name);
                emotes.push((at..text.len(), id.to_string()));
                rest = &code[used..];
            }
            None => {
                text.push('[');
                rest = &code[1..];
            }
        }
    }
    text.push_str(rest);
    (text, emotes)
}

pub fn emote_url(id: &str) -> String {
    format!("https://files.kick.com/emotes/{id}/fullsize")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_from_what_is_typed() {
        for text in ["mi_canal", " @Mi_Canal ", "https://kick.com/mi_canal", "https://www.kick.com/Mi_Canal/about?x=1", "kick.com/mi_canal"] {
            assert_eq!(slug(text), "mi_canal", "{text}");
        }
        assert_eq!(slug("  "), "");
    }

    // Formatos tomados del servicio el 2026-12-16 (recortados, con otros nombres).
    #[test]
    fn parses_chat_messages() {
        let data = json!({
            "id": "c5", "content": "hola [emote:4148074:HYPERCLAP] [emote:mal] ¡ñ!", "type": "message",
            "sender": { "id": 509, "username": "ana", "identity": {
                "color": "#4CFF75", "badges": [{ "type": "moderator", "text": "Moderator" }, { "type": "og", "text": "OG" }], "badges_v2": [] } }
        });
        let Some(Event::Message(m)) = parse("App\\Events\\ChatMessageEvent", &data) else { panic!() };
        assert_eq!(m.text, "hola HYPERCLAP [emote:mal] ¡ñ!");
        assert_eq!(m.emotes, [(5..14, "4148074".to_string())]);
        assert_eq!(&m.text[m.emotes[0].0.clone()], "HYPERCLAP");
        assert_eq!((m.user_id.as_str(), m.color, m.roles.as_slice()), ("509", Some(0x4CFF75), &[Role::Moderator][..]));
    }

    #[test]
    fn parses_activity_and_moderation() {
        let event = |name: &str, data: Value| parse(name, &data);
        assert_eq!(
            event("App\\Events\\SubscriptionEvent", json!({ "chatroom_id": 1, "username": "ana", "months": 3 })),
            Some(Event::Subscription { name: "ana".into(), months: 3 })
        );
        let gifts = |chunk: Value| json!({ "gifted_usernames": ["a", "b"], "gifter_username": "ana", "gifted_total": 2, "gifter_total": 9, "chunk_details": chunk });
        assert_eq!(event("GiftedSubscriptionsEvent", gifts(Value::Null)), Some(Event::GiftedSubscriptions { name: "ana".into(), count: 2 }));
        assert!(event("GiftedSubscriptionsEvent", gifts(json!({ "chunk_index": 0, "total_chunks": 2 }))).is_some());
        assert_eq!(event("GiftedSubscriptionsEvent", gifts(json!({ "chunk_index": 1, "total_chunks": 2 }))), None);
        assert_eq!(
            event("KicksGifted", json!({ "message": "", "sender": { "username": "ana" }, "gift": { "name": "Hell Yeah", "amount": 1 } })),
            Some(Event::Kicks { name: "ana".into(), gift: "Hell Yeah".into(), amount: 1, message: String::new() })
        );
        assert_eq!(
            event("App\\Events\\StreamHostedEvent", json!({ "user": { "id": 1, "username": "ana" }, "message": { "numberOfViewers": 12 } })),
            Some(Event::Host { name: "ana".into(), viewers: 12 })
        );
        assert_eq!(event("App\\Events\\MessageDeletedEvent", json!({ "id": "x", "message": { "id": "c5" } })), Some(Event::Deleted("c5".into())));
        assert_eq!(event("App\\Events\\UserBannedEvent", json!({ "user": { "id": 509 } })), Some(Event::Banned("509".into())));
        assert_eq!(event("KicksLeaderboardUpdated", json!({})), None);
    }

    #[test]
    fn finds_the_views_of_its_stream() {
        let videos = json!([
            { "start_time": "2026-12-19 19:34:30", "is_live": true, "views": 0 },
            { "start_time": "2026-12-19 19:22:48", "views": 20 },
            { "start_time": "2026-12-16 19:50:39", "views": 24 },
        ]);
        assert_eq!(parse_views(&videos, 1_797_708_160), Some(20));
        assert_eq!(parse_views(&videos, 1_797_708_870), None, "aún sin contar");
        assert_eq!(parse_views(&videos, 1_797_000_000), None);
        assert_eq!(parse_views(&json!({}), 0), None);
    }

    #[test]
    fn only_connects_to_pusher() {
        let reply = |key: &str, cluster: &str| {
            json!({ "data": { "connections": [{ "provider": "pusher", "credentials": { "app_key": key, "cluster": cluster } }] } })
        };
        assert_eq!(pusher_endpoint(&reply("34bf", "us2")), Some(("34bf".into(), "ws-us2.pusher.com".into())));
        assert_eq!(pusher_endpoint(&reply("34bf", "x.example.com/")), None);
        assert_eq!(pusher_endpoint(&json!({ "data": { "connections": [] } })), None);
    }

    /// Con red: escucha un canal público un rato.
    /// `KICK_CHANNEL=… cargo test … -- --ignored kick_live --nocapture`
    #[test]
    #[ignore = "usa la red"]
    fn kick_live() {
        let channel = std::env::var("KICK_CHANNEL").expect("KICK_CHANNEL");
        let (tx, rx) = async_channel::bounded(500);
        let handle = connect(slug(&channel), tx);
        let until = Instant::now() + Duration::from_secs(100);
        let (mut connected, mut messages) = (false, 0);
        while Instant::now() < until {
            match rx.try_recv() {
                Ok(Event::Message(_)) => messages += 1,
                Ok(Event::Status(status)) => {
                    println!("{status:?}");
                    connected |= status == Status::Connected;
                }
                Ok(Event::Deleted(_) | Event::Banned(_)) => {}
                Ok(other) => println!("{other:?}"),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        println!("{messages} mensajes");
        drop(handle);
        assert!(connected && messages > 0);
    }
}
