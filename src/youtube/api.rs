//! OAuth de Google para apps de escritorio (redirección a 127.0.0.1 + PKCE) y
//! la parte de la API de YouTube que usa Midulive. Todo es bloqueante.

use super::pkce::{Pkce, random_state};
use crate::followers::Follower;
use crate::i18n::tr;
use crate::twitch::http::{self, Body, Response, encode, form};
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::Value;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const REVOKE: &str = "https://oauth2.googleapis.com/revoke";
const API: &str = "https://www.googleapis.com/youtube/v3";
/// Gestionar la cuenta de YouTube: emisiones, claves y chat.
pub const SCOPE: &str = "https://www.googleapis.com/auth/youtube";

#[derive(Debug)]
pub struct NeedsLogin;

impl std::fmt::Display for NeedsLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(
            "La sesión de YouTube ha caducado: vuelve a conectar tu cuenta",
            "Your YouTube session has expired: reconnect your account",
        ))
    }
}

impl std::error::Error for NeedsLogin {}

pub fn needs_login(error: &anyhow::Error) -> bool {
    error.downcast_ref::<NeedsLogin>().is_some()
}

/// Error de la API de Google con su motivo (`liveChatEnded`, `quotaExceeded`…).
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub reason: String,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.reason.as_str() {
            "quotaExceeded" | "dailyLimitExceeded" => f.write_str(tr(
                "El vídeo sigue bien, pero YouTube no deja leer más datos hoy: el chat vuelve a medianoche, hora del Pacífico",
                "The video is fine, but YouTube allows no more data reads today: chat returns at midnight Pacific Time",
            )),
            "liveStreamingNotEnabled" => f.write_str(tr(
                "Tu canal no tiene activadas las emisiones en directo (YouTube Studio)",
                "Live streaming is not enabled on your channel (YouTube Studio)",
            )),
            _ => write!(f, "{} ({})", self.message, self.status),
        }
    }
}

impl std::error::Error for ApiError {}

pub fn api_reason(error: &anyhow::Error) -> Option<&str> {
    error.downcast_ref::<ApiError>().map(|e| e.reason.as_str())
}

fn api_error(resp: &Response) -> ApiError {
    #[derive(Deserialize)]
    struct Envelope {
        error: Inner,
    }
    #[derive(Deserialize)]
    struct Inner {
        #[serde(default)]
        message: String,
        #[serde(default)]
        errors: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        #[serde(default)]
        reason: String,
    }
    match serde_json::from_slice::<Envelope>(&resp.body) {
        Ok(e) => ApiError {
            status: resp.status,
            reason: e.error.errors.into_iter().next().map(|i| i.reason).unwrap_or_default(),
            message: e.error.message,
        },
        Err(_) => ApiError { status: resp.status, reason: String::new(), message: resp.error_message() },
    }
}

// ---------- OAuth ----------

#[derive(Clone, Debug, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
}

fn token_request(fields: &[(&str, &str)]) -> Result<Tokens> {
    let resp = http::request("POST", TOKEN, &[], Body::Form(form(fields)))?;
    if resp.ok() {
        return resp.json();
    }
    #[derive(Deserialize)]
    struct OAuthError {
        error: String,
        #[serde(default)]
        error_description: String,
    }
    match serde_json::from_slice::<OAuthError>(&resp.body) {
        Ok(e) if e.error == "invalid_grant" => Err(NeedsLogin.into()),
        Ok(e) => bail!(
            "{}",
            trf!("Google rechazó el inicio de sesión: {} {}", "Google rejected the sign-in: {} {}", e.error, e.error_description)
        ),
        Err(_) => bail!("{}", trf!("Google rechazó el inicio de sesión ({})", "Google rejected the sign-in ({})", resp.status)),
    }
}

fn with_secret<'a>(mut fields: Vec<(&'a str, &'a str)>, client_secret: Option<&'a str>) -> Vec<(&'a str, &'a str)> {
    if let Some(secret) = client_secret {
        fields.push(("client_secret", secret));
    }
    fields
}

/// Inicio de sesión en curso: el navegador vuelve a `http://127.0.0.1:<puerto>`.
pub struct Authorization {
    listener: TcpListener,
    pkce: Pkce,
    state: String,
    redirect_uri: String,
    pub url: String,
}

impl Authorization {
    pub fn start(client_id: &str) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).context(tr(
            "No se pudo abrir el puerto local para el inicio de sesión",
            "Could not open the local port for sign-in",
        ))?;
        listener.set_nonblocking(true)?;
        let redirect_uri = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let (pkce, state) = (Pkce::new(), random_state());
        let url = format!(
            "{AUTHORIZE}?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={}\
             &code_challenge_method=S256&state={}&access_type=offline&prompt=consent",
            encode(client_id),
            encode(&redirect_uri),
            encode(SCOPE),
            pkce.challenge,
            state
        );
        Ok(Self { listener, pkce, state, redirect_uri, url })
    }

    /// Espera la vuelta del navegador (o `cancel`) y canjea el código por tokens.
    pub fn finish(self, client_id: &str, client_secret: Option<&str>, cancel: &AtomicBool) -> Result<Tokens> {
        let code = wait_code(&self.listener, &self.state, Provider::GOOGLE, cancel)?;
        let fields = vec![
            ("client_id", client_id),
            ("code", code.as_str()),
            ("code_verifier", self.pkce.verifier.as_str()),
            ("grant_type", "authorization_code"),
            ("redirect_uri", self.redirect_uri.as_str()),
        ];
        token_request(&with_secret(fields, client_secret))
    }
}

/// Con quién se inicia sesión: lo que se conecta y quién lo autoriza.
#[derive(Clone, Copy)]
pub struct Provider {
    service: &'static str,
    issuer: &'static str,
}

impl Provider {
    pub const GOOGLE: Self = Self { service: "YouTube", issuer: "Google" };
    pub const KICK: Self = Self { service: "Kick", issuer: "Kick" };
}

/// Espera en el puerto local la vuelta del navegador con el código.
pub fn wait_code(listener: &TcpListener, state: &str, provider: Provider, cancel: &AtomicBool) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(10 * 60);
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("{}", tr("Cancelado", "Canceled"));
        }
        if Instant::now() > deadline {
            bail!("{}", tr("No se completó el inicio de sesión a tiempo. Vuelve a intentarlo.", "Sign-in was not completed in time. Try again."));
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(code) = handle_redirect(stream, state, provider)? {
                    return Ok(code);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.into()),
        }
    }
}

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>NEXARA LIVE</title>\
<body style=\"font:16px -apple-system,sans-serif;background:#0e0f13;color:#e6e8ee;display:grid;place-items:center;height:90vh\">\
<div style=\"text-align:center\"><h2>{title}</h2><p style=\"color:#8b93a7\">{detail}</p></div>";

/// Atiende una petición al puerto local. `Ok(Some(código))` si es la vuelta del inicio de sesión.
fn handle_redirect(mut stream: TcpStream, state: &str, provider: Provider) -> Result<Option<String>> {
    let Provider { service, issuer } = provider;
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let read_deadline = Instant::now() + Duration::from_secs(5);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16 * 1024 {
        if Instant::now() >= read_deadline {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let request = String::from_utf8_lossy(&buf);
    let request_line = request.lines().next().unwrap_or_default();
    let respond = |stream: &mut TcpStream, status: &str, title: &str, detail: &str| {
        let body = PAGE.replace("{title}", title).replace("{detail}", detail);
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    };
    let mut parts = request_line.split_whitespace();
    if parts.next() != Some("GET") {
        respond(&mut stream, "405 Method Not Allowed", "NEXARA LIVE", "");
        return Ok(None);
    }
    let target = parts.next().unwrap_or("/");
    let params = query_params(target);
    let param = |name: &str| params.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let (code, error) = (param("code"), param("error"));
    if code.is_none() && error.is_none() {
        respond(&mut stream, "404 Not Found", "NEXARA LIVE", "");
        return Ok(None);
    }
    if param("state").as_deref() != Some(state) {
        // Una pestaña antigua o petición ajena al puerto local no debe abortar el login activo.
        respond(
            &mut stream,
            "400 Bad Request",
            tr("Petición no válida", "Invalid request"),
            tr("Vuelve a NEXARA LIVE e inténtalo de nuevo.", "Go back to NEXARA LIVE and try again."),
        );
        return Ok(None);
    }
    if let Some(error) = error {
        respond(
            &mut stream,
            "200 OK",
            &trf!("No se ha conectado {service}", "{service} was not connected"),
            tr("Puedes cerrar esta pestaña.", "You can close this tab."),
        );
        if error == "access_denied" {
            bail!("{}", trf!("Has rechazado el acceso en {issuer}.", "You denied access on {issuer}."));
        }
        bail!("{}", trf!("{issuer} devolvió un error: {error}", "{issuer} returned an error: {error}"));
    }
    respond(
        &mut stream,
        "200 OK",
        &trf!("{service} conectado", "{service} connected"),
        tr("Ya puedes cerrar esta pestaña y volver a NEXARA LIVE.", "You can now close this tab and go back to NEXARA LIVE."),
    );
    Ok(code)
}

fn percent_decode(text: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(high), Some(low)) => {
                    out.push(high * 16 + low);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_params(target: &str) -> Vec<(String, String)> {
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or_default();
    query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

pub fn revoke(token: &str) {
    if let Err(e) = http::request("POST", REVOKE, &[], Body::Form(form(&[("token", token)]))) {
        log::warn!("No se pudo revocar el token de YouTube: {e:#}");
    }
}

// ---------- Cliente ----------

/// Suma de `concurrentViewers` de los vídeos pedidos. Llega como texto y falta
/// si el directo no ha empezado: `None` si no hay ningún dato.
fn parse_viewers(data: &Value) -> Option<u64> {
    sum(data, "liveStreamingDetails", "concurrentViewers")
}

fn parse_views(data: &Value) -> Option<u64> {
    sum(data, "statistics", "viewCount")
}

fn sum(data: &Value, part: &str, field: &str) -> Option<u64> {
    data["items"]
        .as_array()?
        .iter()
        .filter_map(|item| {
            let value = &item[part][field];
            value.as_u64().or_else(|| value.as_str()?.parse().ok())
        })
        .reduce(|a, b| a + b)
}

/// Directos con chat de una respuesta de `liveBroadcasts.list`.
fn parse_broadcasts(data: &Value) -> Vec<Broadcast> {
    data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let live_chat_id = item["snippet"]["liveChatId"].as_str()?.to_string();
            let title = item["snippet"]["title"].as_str().unwrap_or_default().to_string();
            let id = item["id"].as_str().unwrap_or_default().to_string();
            Some(Broadcast { id, title, live_chat_id })
        })
        .collect()
}

#[cfg(test)]
mod viewers_tests {
    #[test]
    fn parses_concurrent_viewers() {
        let data = serde_json::json!({"items": [{"liveStreamingDetails": {"concurrentViewers": "1234"}}]});
        assert_eq!(super::parse_viewers(&data), Some(1234));
        assert_eq!(super::parse_viewers(&serde_json::json!({"items": []})), None);
        // Horizontal y vertical a la vez: se suman.
        let data = serde_json::json!({"items": [
            {"liveStreamingDetails": {"concurrentViewers": "100"}, "statistics": {"viewCount": "57"}},
            {"liveStreamingDetails": {"concurrentViewers": 23}},
            {"liveStreamingDetails": {}}
        ]});
        assert_eq!((super::parse_viewers(&data), super::parse_views(&data)), (Some(123), Some(57)));
    }

    #[test]
    fn parses_broadcasts_with_chat() {
        let data = serde_json::json!({"items": [
            {"id": "v1", "snippet": {"title": "Horizontal", "liveChatId": "c1"}},
            {"id": "v2", "snippet": {"title": "Sin chat"}},
            {"id": "v3", "snippet": {"title": "Vertical", "liveChatId": "c3"}}
        ]});
        let ids: Vec<_> = super::parse_broadcasts(&data).into_iter().map(|b| (b.id, b.live_chat_id)).collect();
        assert_eq!(ids, [("v1".to_string(), "c1".to_string()), ("v3".to_string(), "c3".to_string())]);
    }
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ingest {
    pub server: String,
    pub key: String,
}

#[derive(Clone, Debug)]
pub struct Broadcast {
    /// Id del vídeo del directo.
    pub id: String,
    pub title: String,
    pub live_chat_id: String,
}

/// Lo que se pone en el directo antes de emitir.
#[derive(Clone, Debug, PartialEq)]
pub struct BroadcastInfo {
    pub title: String,
    pub category_id: String,
    /// `public`, `unlisted` o `private`.
    pub privacy: String,
    /// `normal`, `low` o `ultraLow` (ver `latency_for`).
    pub latency: &'static str,
}

/// La menor espera que YouTube admite para ese tamaño: `ultraLow` (menos de
/// 5 s para casi todos) llega hasta 1080p.
pub fn latency_for((width, height): (u32, u32)) -> &'static str {
    if width.min(height) <= 1080 { "ultraLow" } else { "low" }
}

pub struct ChatPage {
    pub items: Vec<Value>,
    pub next_page_token: Option<String>,
    pub polling_interval: Duration,
    /// El chat ya terminó.
    pub offline: bool,
}

struct Session {
    access: String,
    refresh: String,
    generation: u64,
}

type RefreshCallback = Box<dyn Fn(String, String) + Send + Sync>;

pub struct Client {
    pub client_id: String,
    client_secret: Option<String>,
    session: Mutex<Session>,
    /// Un solo refresco a la vez, con la petición fuera del cerrojo de `session`
    /// (la interfaz lo toma para leer los tokens).
    refreshing: Mutex<()>,
    on_refresh: Mutex<Option<RefreshCallback>>,
}

impl Client {
    pub fn new(client_id: String, client_secret: Option<String>, access: String, refresh: String) -> Self {
        Self {
            client_id,
            client_secret,
            session: Mutex::new(Session { access, refresh, generation: 0 }),
            refreshing: Mutex::new(()),
            on_refresh: Mutex::new(None),
        }
    }

    pub fn set_on_refresh(&self, callback: impl Fn(String, String) + Send + Sync + 'static) {
        *self.on_refresh.lock() = Some(Box::new(callback));
    }

    pub fn tokens(&self) -> (String, String) {
        let s = self.session.lock();
        (s.access.clone(), s.refresh.clone())
    }

    fn refresh(&self, generation: u64) -> Result<()> {
        let _one = self.refreshing.lock();
        let refresh = {
            let s = self.session.lock();
            if s.generation != generation {
                return Ok(());
            }
            s.refresh.clone()
        };
        if refresh.is_empty() {
            return Err(NeedsLogin.into());
        }
        let fields = vec![
            ("client_id", self.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.as_str()),
        ];
        let tokens = token_request(&with_secret(fields, self.client_secret.as_deref()))?;
        let (access, refresh) = {
            let mut s = self.session.lock();
            s.access = tokens.access_token;
            // Google sólo devuelve un refresh token nuevo de vez en cuando.
            if !tokens.refresh_token.is_empty() {
                s.refresh = tokens.refresh_token;
            }
            s.generation += 1;
            (s.access.clone(), s.refresh.clone())
        };
        if let Some(cb) = self.on_refresh.lock().as_ref() {
            cb(access, refresh);
        }
        Ok(())
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let url = format!("{API}{path}");
        let send = |token: &str| {
            let auth = format!("Bearer {token}");
            http::request(method, &url, &[("Authorization", &auth)], body.map_or(Body::None, Body::Json))
        };
        let (token, generation) = {
            let s = self.session.lock();
            (s.access.clone(), s.generation)
        };
        let mut resp = send(&token)?;
        if resp.status == 401 {
            self.refresh(generation)?;
            resp = send(&self.tokens().0)?;
            if resp.status == 401 {
                return Err(NeedsLogin.into());
            }
        }
        if !resp.ok() {
            return Err(api_error(&resp).into());
        }
        if resp.body.is_empty() { Ok(Value::Null) } else { resp.json() }
    }

    pub fn channel(&self) -> Result<Channel> {
        let data = self.call("GET", "/channels?part=snippet&mine=true", None)?;
        let item = data["items"].get(0).ok_or_else(|| anyhow!(tr("Esta cuenta de Google no tiene canal de YouTube", "This Google account has no YouTube channel")))?;
        Ok(Channel {
            id: item["id"].as_str().unwrap_or_default().to_string(),
            title: item["snippet"]["title"].as_str().unwrap_or_default().to_string(),
        })
    }

    /// Los suscriptores más recientes, de los que tienen la suscripción pública.
    /// Cuántos suscriptores tiene el canal (1 unidad de cuota). YouTube lo
    /// redondea a tres cifras; `None` si el canal lo oculta.
    pub fn subscriber_total(&self) -> Result<Option<u64>> {
        let data = self.call("GET", "/channels?part=statistics&mine=true", None)?;
        Ok(sum(&data, "statistics", "subscriberCount"))
    }

    pub fn subscribers(&self) -> Result<Vec<Follower>> {
        let data = self.call("GET", "/subscriptions?part=snippet,subscriberSnippet&myRecentSubscribers=true&maxResults=50", None)?;
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        Ok(data["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| Follower {
                id: text(&item["subscriberSnippet"]["channelId"]),
                name: text(&item["subscriberSnippet"]["title"]),
                at: text(&item["snippet"]["publishedAt"]),
            })
            .collect())
    }

    /// Servidor y clave de emisión: la emisión por defecto o, si no, la primera.
    pub fn ingest(&self) -> Result<Ingest> {
        let data = self.call("GET", "/liveStreams?part=snippet,cdn&mine=true&maxResults=50", None)?;
        pick_ingest(&data).ok_or_else(|| {
            anyhow!(tr(
                "No hay ninguna clave de emisión: crea una en YouTube Studio → Emitir en directo",
                "There is no stream key: create one in YouTube Studio → Go live",
            ))
        })
    }

    /// Directos activos del canal con chat: puede haber varios a la vez (por
    /// ejemplo, uno horizontal y otro vertical con otra clave).
    pub fn active_broadcasts(&self) -> Result<Vec<Broadcast>> {
        let data = self.call("GET", "/liveBroadcasts?part=snippet&broadcastStatus=active&broadcastType=all&maxResults=5", None)?;
        Ok(parse_broadcasts(&data))
    }

    /// Deja listo el directo que recibirá la señal de `key`, con su título y
    /// categoría. Si ya hay uno esperando esa clave (o en marcha) se reutiliza;
    /// si no, se crea uno que empieza y termina solo con la señal.
    pub fn prepare_broadcast(&self, key: &str, info: &BroadcastInfo) -> Result<()> {
        let streams = self.call("GET", "/liveStreams?part=cdn&mine=true&maxResults=50", None)?;
        let stream = stream_id(&streams, key).ok_or_else(|| {
            anyhow!(tr(
                "la clave de emisión no es del canal conectado; copia la de YouTube Studio → Emitir en directo",
                "the stream key doesn't belong to the connected channel; copy it from YouTube Studio → Go live",
            ))
        })?;
        let list = |status: &str| {
            let path =
                format!("/liveBroadcasts?part=snippet,contentDetails,status&broadcastStatus={status}&broadcastType=all&maxResults=50");
            self.call("GET", &path, None)
        };
        let video = if let Some(live) = bound_broadcast(&list("active")?, &stream, false) {
            live.id
        } else if let Some(waiting) = bound_broadcast(&list("upcoming")?, &stream, true) {
            if waiting.privacy != info.privacy {
                let body = serde_json::json!({ "id": waiting.id, "status": { "privacyStatus": info.privacy } });
                self.call("PUT", "/liveBroadcasts?part=status", Some(&body))?;
            }
            // Una vez en marcha ya no se puede cambiar. Si falla, se emite con la que tenga.
            if waiting.details["latencyPreference"].as_str() != Some(info.latency) {
                let body = latency_body(&waiting, info.latency);
                if let Err(e) = self.call("PUT", "/liveBroadcasts?part=contentDetails", Some(&body)) {
                    log::warn!("YouTube: no se pudo reducir la latencia del directo: {e:#}");
                }
            }
            waiting.id
        } else {
            self.create_broadcast(&stream, info)?
        };
        self.update_video(&video, info)
    }

    fn create_broadcast(&self, stream: &str, info: &BroadcastInfo) -> Result<String> {
        let body = serde_json::json!({
            "snippet": {
                "title": info.title,
                "scheduledStartTime": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            },
            "status": { "privacyStatus": info.privacy, "selfDeclaredMadeForKids": false },
            "contentDetails": {
                "enableAutoStart": true,
                "enableAutoStop": true,
                "latencyPreference": info.latency,
                "monitorStream": { "enableMonitorStream": false },
            },
        });
        let created = self.call("POST", "/liveBroadcasts?part=snippet,status,contentDetails", Some(&body))?;
        let id = created["id"].as_str().context(tr("YouTube no devolvió el directo creado", "YouTube didn't return the new broadcast"))?;
        let path = format!("/liveBroadcasts/bind?part=id,contentDetails&id={}&streamId={}", encode(id), encode(stream));
        if let Err(error) = self.call("POST", &path, None) {
            // Sin clave no serviría: se quita para no dejar un directo suelto en el canal.
            if let Err(e) = self.call("DELETE", &format!("/liveBroadcasts?id={}", encode(id)), None) {
                log::warn!("YouTube: no se pudo quitar el directo sin clave: {e:#}");
            }
            return Err(error);
        }
        Ok(id.to_string())
    }

    /// Título y categoría del vídeo del directo, sin perder el resto de sus datos.
    fn update_video(&self, id: &str, info: &BroadcastInfo) -> Result<()> {
        let data = self.call("GET", &format!("/videos?part=snippet&id={}", encode(id)), None)?;
        let current = data["items"]
            .get(0)
            .ok_or_else(|| anyhow!(tr("YouTube no encuentra el directo preparado", "YouTube can't find the prepared broadcast")))?;
        let body = serde_json::json!({ "id": id, "snippet": video_snippet(&current["snippet"], info) });
        self.call("PUT", "/videos?part=snippet", Some(&body))?;
        Ok(())
    }

    /// Espectadores simultáneos y vistas, sumados, de uno o varios directos (1 unidad de cuota).
    pub fn concurrent_viewers(&self, video_ids: &[&str]) -> Result<(Option<u64>, Option<u64>)> {
        let ids = video_ids.iter().map(|id| encode(id)).collect::<Vec<_>>().join(",");
        let data = self.call("GET", &format!("/videos?part=liveStreamingDetails,statistics&id={ids}"), None)?;
        Ok((parse_viewers(&data), parse_views(&data)))
    }

    pub fn chat_messages(&self, live_chat_id: &str, page_token: Option<&str>) -> Result<ChatPage> {
        let mut path = format!(
            "/liveChat/messages?liveChatId={}&part=id,snippet,authorDetails&maxResults=200",
            encode(live_chat_id)
        );
        if let Some(token) = page_token {
            path.push_str(&format!("&pageToken={}", encode(token)));
        }
        let mut data = self.call("GET", &path, None)?;
        Ok(ChatPage {
            // `data["items"]` como destino haría un pánico si la respuesta no es un objeto.
            items: match data.get_mut("items").map(Value::take).unwrap_or_default() {
                Value::Array(items) => items,
                _ => Vec::new(),
            },
            next_page_token: data["nextPageToken"].as_str().map(str::to_string),
            polling_interval: Duration::from_millis(data["pollingIntervalMillis"].as_u64().unwrap_or(5000)),
            offline: data.get("offlineAt").is_some_and(|v| !v.is_null()),
        })
    }

    /// Envía un mensaje; devuelve el mensaje creado (para mostrarlo sin esperar al siguiente sondeo).
    pub fn send_message(&self, live_chat_id: &str, text: &str) -> Result<Value> {
        let truncated: String = text.chars().take(200).collect();
        let body = serde_json::json!({
            "snippet": {
                "liveChatId": live_chat_id,
                "type": "textMessageEvent",
                "textMessageDetails": { "messageText": truncated },
            }
        });
        self.call("POST", "/liveChat/messages?part=snippet,authorDetails", Some(&body))
    }

    pub fn delete_message(&self, id: &str) -> Result<()> {
        self.call("DELETE", &format!("/liveChat/messages?id={}", encode(id)), None).map(drop)
    }
}

/// Id de la emisión (`liveStreams`) que usa esa clave.
fn stream_id(data: &Value, key: &str) -> Option<String> {
    let key = key.trim();
    let item = data["items"].as_array()?.iter().find(|i| i["cdn"]["ingestionInfo"]["streamName"].as_str() == Some(key))?;
    item["id"].as_str().map(str::to_string)
}

#[derive(Debug, PartialEq)]
struct Bound {
    id: String,
    privacy: String,
    /// Su `contentDetails`.
    details: Value,
}

/// El directo asociado a la emisión `stream`; con `auto_start`, sólo los que
/// empiezan solos al llegar la señal. De varios, el programado antes.
fn bound_broadcast(data: &Value, stream: &str, auto_start: bool) -> Option<Bound> {
    let item = data["items"]
        .as_array()?
        .iter()
        .filter(|i| i["contentDetails"]["boundStreamId"].as_str() == Some(stream))
        .filter(|i| !auto_start || i["contentDetails"]["enableAutoStart"].as_bool() == Some(true))
        .min_by_key(|i| i["snippet"]["scheduledStartTime"].as_str().unwrap_or_default().to_string())?;
    Some(Bound {
        id: item["id"].as_str()?.to_string(),
        privacy: item["status"]["privacyStatus"].as_str().unwrap_or_default().to_string(),
        details: item["contentDetails"].clone(),
    })
}

/// YouTube exige reenviar `monitorStream`, y sin `closedCaptionsType` quitaría
/// los subtítulos; lo demás que falte se queda como estaba.
fn latency_body(broadcast: &Bound, latency: &str) -> Value {
    let mut details = serde_json::json!({
        "latencyPreference": latency,
        "monitorStream": { "enableMonitorStream": false },
    });
    if broadcast.details["monitorStream"]["enableMonitorStream"].as_bool() == Some(true) {
        details["monitorStream"] = serde_json::json!({
            "enableMonitorStream": true,
            "broadcastStreamDelayMs": broadcast.details["monitorStream"]["broadcastStreamDelayMs"].as_u64().unwrap_or(0),
        });
    }
    if let Some(captions) = broadcast.details.get("closedCaptionsType") {
        details["closedCaptionsType"] = captions.clone();
    }
    serde_json::json!({ "id": broadcast.id, "contentDetails": details })
}

/// YouTube borra lo que no se le reenvía: se copia lo que ya tenía el vídeo.
fn video_snippet(current: &Value, info: &BroadcastInfo) -> Value {
    let mut snippet = serde_json::json!({ "title": info.title, "categoryId": info.category_id });
    for field in ["description", "tags", "defaultLanguage", "defaultAudioLanguage"] {
        if let Some(value) = current.get(field) {
            snippet[field] = value.clone();
        }
    }
    snippet
}

fn pick_ingest(data: &Value) -> Option<Ingest> {
    let items = data["items"].as_array()?;
    let item = items.iter().find(|i| i["snippet"]["isDefaultStream"].as_bool() == Some(true)).or(items.first())?;
    let info = &item["cdn"]["ingestionInfo"];
    let key = info["streamName"].as_str().filter(|k| !k.is_empty())?.to_string();
    let server = info["rtmpsIngestionAddress"]
        .as_str()
        .or(info["ingestionAddress"].as_str())
        .unwrap_or(crate::config::Platform::YouTube.default_server())
        .to_string();
    Some(Ingest { server, key })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_redirect_query() {
        let params = query_params("/?state=abc&code=4%2F0AQ-x_y&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fyoutube+x");
        assert_eq!(params[0], ("state".into(), "abc".into()));
        assert_eq!(params[1], ("code".into(), "4/0AQ-x_y".into()));
        assert_eq!(params[2].1, "https://www.googleapis.com/auth/youtube x");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn loopback_redirect_returns_code() {
        let auth = Authorization::start("cliente").unwrap();
        assert!(auth.url.contains("code_challenge_method=S256") && auth.url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A"));
        let get = |path: &str| {
            let mut stream = TcpStream::connect(auth.redirect_uri.trim_start_matches("http://")).unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            stream
        };
        // Las dos peticiones ya están en la cola de accept cuando empieza la espera.
        let favicon = get("/favicon.ico");
        let redirect = get(&format!("/?state={}&code=4%2Fabc&scope=x", auth.state));
        assert_eq!(wait_code(&auth.listener, &auth.state, Provider::GOOGLE, &AtomicBool::new(false)).unwrap(), "4/abc");
        let response = |mut stream: TcpStream| {
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut page = String::new();
            stream.read_to_string(&mut page).unwrap();
            page
        };
        assert!(response(favicon).starts_with("HTTP/1.1 404"));
        assert!(response(redirect).contains("YouTube conectado"));
    }

    #[test]
    fn finds_the_stream_of_a_key() {
        let data = serde_json::json!({ "items": [
            { "id": "s1", "cdn": { "ingestionInfo": { "streamName": "una" } } },
            { "id": "s2", "cdn": { "ingestionInfo": { "streamName": "otra" } } }
        ]});
        assert_eq!(stream_id(&data, " otra "), Some("s2".into()));
        assert_eq!(stream_id(&data, "ajena"), None);
    }

    #[test]
    fn reuses_only_broadcasts_bound_to_the_stream() {
        let item = |id: &str, stream: &str, auto: bool, at: &str| {
            serde_json::json!({
                "id": id,
                "snippet": { "scheduledStartTime": at },
                "status": { "privacyStatus": "unlisted" },
                "contentDetails": { "boundStreamId": stream, "enableAutoStart": auto }
            })
        };
        let data = serde_json::json!({ "items": [
            item("ajeno", "s1", true, "2026-01-01T00:00:00Z"),
            item("manual", "s2", false, "2026-01-02T00:00:00Z"),
            item("tarde", "s2", true, "2026-01-04T00:00:00Z"),
            item("pronto", "s2", true, "2026-01-03T00:00:00Z")
        ]});
        let found = bound_broadcast(&data, "s2", true).unwrap();
        assert_eq!((found.id.as_str(), found.privacy.as_str()), ("pronto", "unlisted"));
        assert_eq!(bound_broadcast(&data, "s2", false).unwrap().id, "manual");
        assert_eq!(bound_broadcast(&data, "s3", false), None);
    }

    #[test]
    fn lowers_the_latency_without_losing_the_rest() {
        assert_eq!(latency_for((1920, 1080)), "ultraLow");
        assert_eq!(latency_for((1080, 1920)), "ultraLow");
        assert_eq!(latency_for((2560, 1440)), "low");
        let bound = |details: Value| Bound { id: "b1".into(), privacy: "public".into(), details };
        assert_eq!(
            latency_body(&bound(serde_json::json!({ "latencyPreference": "normal", "closedCaptionsType": "closedCaptionsDisabled" })), "ultraLow"),
            serde_json::json!({ "id": "b1", "contentDetails": {
                "latencyPreference": "ultraLow",
                "monitorStream": { "enableMonitorStream": false },
                "closedCaptionsType": "closedCaptionsDisabled"
            }})
        );
        let monitored = bound(serde_json::json!({ "monitorStream": { "enableMonitorStream": true, "broadcastStreamDelayMs": 0, "embedHtml": "x" } }));
        assert_eq!(
            latency_body(&monitored, "low")["contentDetails"]["monitorStream"],
            serde_json::json!({ "enableMonitorStream": true, "broadcastStreamDelayMs": 0 })
        );
    }

    #[test]
    fn video_update_keeps_the_other_fields() {
        let current = serde_json::json!({ "title": "Viejo", "categoryId": "24", "description": "Mis redes", "tags": ["r6"], "channelId": "UC1" });
        let info = BroadcastInfo { title: "Nuevo".into(), category_id: "20".into(), privacy: "public".into(), latency: "low" };
        assert_eq!(
            video_snippet(&current, &info),
            serde_json::json!({ "title": "Nuevo", "categoryId": "20", "description": "Mis redes", "tags": ["r6"] })
        );
    }

    #[test]
    fn picks_default_stream() {
        let data = serde_json::json!({ "items": [
            { "snippet": { "isDefaultStream": false }, "cdn": { "ingestionInfo": { "streamName": "otra", "rtmpsIngestionAddress": "rtmps://a.rtmps.youtube.com/live2" } } },
            { "snippet": { "isDefaultStream": true }, "cdn": { "ingestionInfo": { "streamName": "abcd-efgh", "rtmpsIngestionAddress": "rtmps://a.rtmps.youtube.com/live2" } } }
        ]});
        assert_eq!(pick_ingest(&data), Some(Ingest { server: "rtmps://a.rtmps.youtube.com/live2".into(), key: "abcd-efgh".into() }));
        assert_eq!(pick_ingest(&serde_json::json!({ "items": [] })), None);
    }

    #[test]
    fn parses_google_errors() {
        let resp = Response {
            status: 403,
            body: br#"{"error":{"code":403,"message":"The live chat is no longer live.","errors":[{"reason":"liveChatEnded"}]}}"#.to_vec(),
        };
        let e = api_error(&resp);
        assert_eq!((e.reason.as_str(), e.status), ("liveChatEnded", 403));
    }
}
