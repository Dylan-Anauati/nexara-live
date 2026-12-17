//! API oficial de Kick: inicio de sesión (OAuth 2.1 con PKCE), título y
//! categoría del canal y envío de mensajes al chat. Todo es bloqueante. Necesita una app propia registrada
//! en kick.com/settings/developer, con [`REDIRECT`] como dirección de vuelta.

use crate::i18n::tr;
use crate::twitch::api::Category;
use crate::twitch::http::{self, Body, Response, encode, form};
use crate::youtube::api::{Provider, wait_code};
use crate::youtube::pkce::{Pkce, random_state};
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;

const AUTHORIZE: &str = "https://id.kick.com/oauth/authorize";
const TOKEN: &str = "https://id.kick.com/oauth/token";
const API: &str = "https://api.kick.com/public";
const SCOPE: &str = "channel:read channel:write chat:write";
/// Lo que admite Kick en un mensaje del chat.
pub const MAX_MESSAGE: usize = 500;
/// Kick exige que coincida exactamente con la de la app: el puerto es fijo.
const PORT: u16 = 47813;
pub const REDIRECT: &str = "http://localhost:47813/auth/callback";
pub const DEVELOPER_PAGE: &str = "https://kick.com/settings/developer";

#[derive(Debug)]
pub struct NeedsLogin;

impl std::fmt::Display for NeedsLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(
            "La sesión de Kick ha caducado: vuelve a conectar tu cuenta",
            "Your Kick session has expired: reconnect your account",
        ))
    }
}

impl std::error::Error for NeedsLogin {}

pub fn needs_login(error: &anyhow::Error) -> bool {
    error.downcast_ref::<NeedsLogin>().is_some()
}

#[derive(Clone, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    /// Permisos concedidos, si Kick los devuelve.
    #[serde(default)]
    pub scope: Option<String>,
}

impl Tokens {
    /// Si Kick no dice qué concedió, vale lo que se le pidió.
    pub fn can_chat(&self) -> bool {
        self.scope.as_deref().is_none_or(|s| s.split_whitespace().any(|scope| scope == "chat:write"))
    }
}

fn failure(resp: &Response) -> anyhow::Error {
    let text = serde_json::from_slice::<Value>(&resp.body)
        .ok()
        .and_then(|v| ["message", "error_description", "error"].iter().find_map(|k| v[*k].as_str().map(str::to_string)))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| tr("sin más detalles", "no further details").into());
    anyhow!(trf!("Kick respondió {}: {text}", "Kick answered {}: {text}", resp.status))
}

/// Inicio de sesión en curso: el navegador vuelve a [`REDIRECT`].
pub struct Authorization {
    listener: TcpListener,
    pkce: Pkce,
    state: String,
    pub url: String,
}

impl Authorization {
    pub fn start(client_id: &str) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", PORT)).with_context(|| {
            trf!(
                "No se pudo abrir el puerto local {PORT} para el inicio de sesión",
                "Could not open local port {PORT} for sign-in"
            )
        })?;
        listener.set_nonblocking(true)?;
        let (pkce, state) = (Pkce::new(), random_state());
        let url = format!(
            "{AUTHORIZE}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}\
             &code_challenge_method=S256&state={state}",
            encode(client_id),
            encode(REDIRECT),
            encode(SCOPE),
            pkce.challenge,
        );
        Ok(Self { listener, pkce, state, url })
    }

    /// Espera la vuelta del navegador (o `cancel`) y canjea el código por tokens.
    pub fn finish(self, client_id: &str, client_secret: &str, cancel: &AtomicBool) -> Result<Tokens> {
        let code = wait_code(&self.listener, &self.state, Provider::KICK, cancel)?;
        let fields = [
            ("grant_type", "authorization_code"),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("redirect_uri", REDIRECT),
            ("code_verifier", self.pkce.verifier.as_str()),
            ("code", code.as_str()),
        ];
        let resp = http::request("POST", TOKEN, &[], Body::Form(form(&fields)))?;
        if resp.ok() { resp.json() } else { Err(failure(&resp)) }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Channel {
    /// Id de usuario del dueño; 0 si aún no se ha leído.
    pub id: u64,
    pub slug: String,
    pub title: String,
    pub category: Option<Category>,
}

struct Session {
    access: String,
    refresh: String,
    generation: u64,
}

type RefreshCallback = Box<dyn Fn(String, String) + Send + Sync>;

pub struct Client {
    id: String,
    secret: String,
    session: Mutex<Session>,
    /// Un solo refresco a la vez, sin retener `session` durante la petición.
    refreshing: Mutex<()>,
    on_refresh: RefreshCallback,
}

impl Client {
    pub fn new(
        id: String,
        secret: String,
        tokens: Tokens,
        on_refresh: impl Fn(String, String) + Send + Sync + 'static,
    ) -> Self {
        Self {
            id,
            secret,
            session: Mutex::new(Session { access: tokens.access_token, refresh: tokens.refresh_token, generation: 0 }),
            refreshing: Mutex::new(()),
            on_refresh: Box::new(on_refresh),
        }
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
        let fields = [
            ("grant_type", "refresh_token"),
            ("client_id", self.id.as_str()),
            ("client_secret", self.secret.as_str()),
            ("refresh_token", refresh.as_str()),
        ];
        let resp = http::request("POST", TOKEN, &[], Body::Form(form(&fields)))?;
        if matches!(resp.status, 400 | 401) {
            log::warn!("{:#}", failure(&resp));
            return Err(NeedsLogin.into());
        }
        if !resp.ok() {
            return Err(failure(&resp));
        }
        let tokens: Tokens = resp.json()?;
        {
            let mut s = self.session.lock();
            s.access = tokens.access_token;
            if !tokens.refresh_token.is_empty() {
                s.refresh = tokens.refresh_token;
            }
            s.generation += 1;
        }
        let (access, refresh) = self.tokens();
        (self.on_refresh)(access, refresh);
        Ok(())
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Response> {
        let url = format!("{API}{path}");
        let send = || {
            let (token, generation) = {
                let s = self.session.lock();
                (s.access.clone(), s.generation)
            };
            let auth = format!("Bearer {token}");
            http::request(method, &url, &[("Authorization", &auth)], body.map_or(Body::None, Body::Json))
                .map(|resp| (resp, generation))
        };
        let (mut resp, generation) = send()?;
        if resp.status == 401 {
            self.refresh(generation)?;
            resp = send()?.0;
            if resp.status == 401 {
                return Err(NeedsLogin.into());
            }
        }
        if resp.ok() { Ok(resp) } else { Err(failure(&resp)) }
    }

    /// El canal de la cuenta conectada.
    pub fn channel(&self) -> Result<Channel> {
        let data: Value = self.call("GET", "/v1/channels", None)?.json()?;
        parse_channel(&data).ok_or_else(|| anyhow!(tr("Kick no devolvió tu canal", "Kick didn't return your channel")))
    }

    /// Espectadores del directo. `None`: Kick aún no lo da por empezado.
    pub fn viewers(&self) -> Result<Option<u64>> {
        let data: Value = self.call("GET", "/v1/channels", None)?.json()?;
        Ok(parse_viewers(&data))
    }

    /// Sin categoría no se toca la que haya: Kick no deja quitarla.
    pub fn update_channel(&self, title: &str, category: Option<&Category>) -> Result<()> {
        self.call("PATCH", "/v1/channels", Some(&update_body(title, category)?))?;
        Ok(())
    }

    /// Escribe en el chat del canal propio como el usuario. `broadcaster`: su
    /// [`Channel::id`]; con 0 se pregunta antes.
    pub fn send_message(&self, broadcaster: u64, text: &str) -> Result<()> {
        let broadcaster = if broadcaster == 0 { self.channel()?.id } else { broadcaster };
        let data: Value = self.call("POST", "/v1/chat", Some(&chat_body(broadcaster, text)))?.json()?;
        if data["data"]["is_sent"].as_bool() == Some(false) {
            bail!("{}", tr("Kick no publicó el mensaje", "Kick didn't post the message"));
        }
        Ok(())
    }

    /// La búsqueda de la v1 está marcada como obsoleta; si la retiran, la v2.
    pub fn search_categories(&self, query: &str) -> Result<Vec<Category>> {
        let query = encode(query);
        let found = match self.call("GET", &format!("/v1/categories?q={query}"), None) {
            Ok(resp) => resp,
            Err(e) if needs_login(&e) => return Err(e),
            Err(_) => self.call("GET", &format!("/v2/categories?limit=8&name={query}"), None)?,
        };
        let mut categories = parse_categories(&found.json()?);
        categories.truncate(8);
        Ok(categories)
    }
}

fn parse_category(value: &Value) -> Option<Category> {
    let id = value["id"].as_u64().filter(|id| *id > 0)?;
    let name = value["name"].as_str().filter(|n| !n.is_empty())?;
    Some(Category { id: id.to_string(), name: name.to_string() })
}

fn parse_categories(data: &Value) -> Vec<Category> {
    data["data"].as_array().into_iter().flatten().filter_map(parse_category).collect()
}

fn parse_channel(data: &Value) -> Option<Channel> {
    let item = data["data"].get(0)?;
    Some(Channel {
        id: item["broadcaster_user_id"].as_u64().unwrap_or_default(),
        slug: item["slug"].as_str()?.to_string(),
        title: item["stream_title"].as_str().unwrap_or_default().to_string(),
        category: parse_category(&item["category"]),
    })
}

fn parse_viewers(data: &Value) -> Option<u64> {
    let stream = &data["data"].get(0)?["stream"];
    stream["is_live"].as_bool().unwrap_or(false).then(|| stream["viewer_count"].as_u64()).flatten()
}

fn chat_body(broadcaster: u64, text: &str) -> Value {
    json!({ "broadcaster_user_id": broadcaster, "content": text, "type": "user" })
}

fn update_body(title: &str, category: Option<&Category>) -> Result<Value> {
    let mut body = json!({ "stream_title": title });
    if let Some(category) = category {
        let Ok(id) = category.id.parse::<u64>() else {
            bail!("{}", tr("Categoría de Kick no válida", "Invalid Kick category"));
        };
        body["category_id"] = id.into();
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_uses_the_fixed_port() {
        assert!(REDIRECT.contains(&format!("localhost:{PORT}/")));
    }

    #[test]
    fn parses_channel_and_categories() {
        let data = json!({ "data": [{ "broadcaster_user_id": 509, "slug": "jr", "stream_title": "Ranked", "category": { "id": 12, "name": "Siege" } }] });
        let category = Category { id: "12".into(), name: "Siege".into() };
        let channel = Channel { id: 509, slug: "jr".into(), title: "Ranked".into(), category: Some(category.clone()) };
        assert_eq!(parse_channel(&data), Some(channel));
        let empty = json!({ "data": [{ "slug": "jr", "stream_title": "", "category": { "id": 0, "name": "" } }] });
        assert_eq!(parse_channel(&empty).unwrap().category, None);
        assert_eq!(parse_channel(&json!({ "data": [] })), None);
        assert_eq!(parse_categories(&json!({ "data": [{ "id": 12, "name": "Siege" }] })), [category]);
    }

    #[test]
    fn writes_in_the_chat_as_the_user() {
        assert_eq!(chat_body(509, "hola ñ"), json!({ "broadcaster_user_id": 509, "content": "hola ñ", "type": "user" }));
        let tokens = |data: Value| serde_json::from_value::<Tokens>(data).unwrap();
        assert!(tokens(json!({ "access_token": "a" })).can_chat());
        assert!(tokens(json!({ "access_token": "a", "scope": "channel:read chat:write" })).can_chat());
        assert!(!tokens(json!({ "access_token": "a", "scope": "channel:read channel:write" })).can_chat());
    }

    #[test]
    fn viewers_only_while_live() {
        let channel = |stream: Value| json!({ "data": [{ "slug": "jr", "stream": stream }] });
        assert_eq!(parse_viewers(&channel(json!({ "is_live": true, "viewer_count": 7 }))), Some(7));
        assert_eq!(parse_viewers(&channel(json!({ "is_live": true, "viewer_count": 0 }))), Some(0));
        assert_eq!(parse_viewers(&channel(json!({ "is_live": false, "viewer_count": 0 }))), None);
        assert_eq!(parse_viewers(&channel(Value::Null)), None);
        assert_eq!(parse_viewers(&json!({ "data": [] })), None);
    }

    #[test]
    fn update_sends_a_numeric_category_only_when_chosen() {
        let category = Category { id: "12".into(), name: "X".into() };
        assert_eq!(update_body("Hola", Some(&category)).unwrap(), json!({ "stream_title": "Hola", "category_id": 12 }));
        assert_eq!(update_body("Hola", None).unwrap(), json!({ "stream_title": "Hola" }));
    }
}
