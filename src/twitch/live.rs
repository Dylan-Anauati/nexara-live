//! Lo que Twitch ofrece durante el directo: clips, pausas publicitarias,
//! encuestas, predicciones y puntos del canal. Todo bloquea, como `api`.

use super::api::Client;
use super::http;
use crate::i18n::tr;
use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

/// Lo que admite Twitch, en letras y en segundos.
pub const POLL_TITLE: usize = 60;
pub const PREDICTION_TITLE: usize = 45;
pub const OPTION: usize = 25;
pub const REWARD_TITLE: usize = 45;

#[derive(Debug, Deserialize)]
struct Data<T> {
    data: Vec<T>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Clip {
    pub id: String,
}

impl Clip {
    pub fn url(&self) -> String {
        format!("https://clips.twitch.tv/{}", self.id)
    }
}

/// Las pausas publicitarias programadas. Horas en segundos Unix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ads {
    pub next: Option<i64>,
    /// Lo que dura la próxima, en segundos.
    pub secs: u32,
    /// Veces que todavía se puede posponer.
    pub snoozes: u32,
}

impl Ads {
    fn parse(value: &Value) -> Self {
        let number = |v: &Value| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok());
        // La documentación enseña una fecha y la API manda un número.
        let time = |v: &Value| {
            number(v).or_else(|| Some(chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok()?.timestamp())).filter(|t| *t > 0)
        };
        Self {
            next: time(&value["next_ad_at"]),
            secs: number(&value["duration"]).unwrap_or(0).clamp(0, 3600) as u32,
            snoozes: number(&value["snooze_count"]).unwrap_or(0).clamp(0, 99) as u32,
        }
    }

    /// Segundos hasta la próxima, si no ha pasado.
    pub fn left(&self, now: i64) -> Option<i64> {
        self.next.map(|next| next - now).filter(|left| *left >= 0)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Choice {
    #[serde(default)]
    pub id: String,
    pub title: String,
    /// Los votos, o los puntos apostados.
    #[serde(default, alias = "channel_points")]
    pub votes: u64,
}

/// Una encuesta o una predicción.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Vote {
    pub id: String,
    pub title: String,
    #[serde(alias = "outcomes")]
    pub choices: Vec<Choice>,
    pub status: String,
    /// Lo que dura abierta, en segundos.
    #[serde(alias = "prediction_window")]
    pub duration: u32,
    #[serde(alias = "created_at")]
    pub started_at: String,
    #[serde(default)]
    pub winning_outcome_id: Option<String>,
}

impl Vote {
    /// Se puede votar todavía.
    pub fn is_open(&self) -> bool {
        self.status == "ACTIVE"
    }

    /// Una predicción cerrada que espera el resultado.
    pub fn is_locked(&self) -> bool {
        self.status == "LOCKED"
    }

    /// Segundos que quedan para votar.
    pub fn left(&self, now: i64) -> i64 {
        let started = chrono::DateTime::parse_from_rfc3339(&self.started_at).map_or(now, |t| t.timestamp());
        (started + i64::from(self.duration) - now).max(0)
    }

    pub fn total(&self) -> u64 {
        self.choices.iter().map(|c| c.votes).sum()
    }
}

/// Un canje de puntos del canal.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Reward {
    pub id: String,
    pub title: String,
    pub cost: u64,
    #[serde(default)]
    pub is_enabled: bool,
}

/// Alguien ha canjeado uno.
#[derive(Clone, Debug, PartialEq)]
pub struct Redemption {
    pub reward: String,
    pub title: String,
    pub cost: u64,
    pub who: String,
    /// Lo que escribió, si el canje lo pide.
    pub text: String,
}

impl Redemption {
    pub fn parse(event: &Value) -> Option<Self> {
        let text = |v: &Value| v.as_str().unwrap_or_default().trim().to_string();
        let reward = &event["reward"];
        Some(Self {
            reward: reward["id"].as_str()?.into(),
            title: text(&reward["title"]),
            cost: reward["cost"].as_u64().unwrap_or(0),
            who: text(&event["user_name"]),
            text: text(&event["user_input"]),
        })
    }
}

/// Un texto que Twitch admita: sin espacios de más y con su largo máximo.
pub fn trimmed(text: &str, max: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect::<String>().trim().to_string()
}

/// Título y opciones listos para enviar, o qué les falta.
pub fn check(title: &str, options: &[String], max_title: usize) -> Result<(String, Vec<String>), &'static str> {
    let title = trimmed(title, max_title);
    if title.is_empty() {
        return Err(tr("Escribe la pregunta", "Write the question"));
    }
    let mut out: Vec<String> = Vec::new();
    for option in options.iter().map(|o| trimmed(o, OPTION)).filter(|o| !o.is_empty()) {
        if out.iter().any(|o| o.to_lowercase() == option.to_lowercase()) {
            return Err(tr("Hay dos opciones iguales", "Two options are the same"));
        }
        out.push(option);
    }
    if out.len() < 2 {
        return Err(tr("Escribe al menos dos opciones", "Write at least two options"));
    }
    Ok((title, out))
}

/// Por qué no hay puntos, encuestas ni predicciones, en claro.
fn explain(error: anyhow::Error) -> anyhow::Error {
    if error.to_string().ends_with("(403)") {
        return anyhow!(
            "{}",
            trf!(
                "Twitch no lo permite en tu canal: hace falta ser Afiliado y tener activados los puntos del canal. ({error})",
                "Twitch doesn't allow it on your channel: you need to be an Affiliate with channel points turned on. ({error})"
            )
        );
    }
    error
}

impl Client {
    /// Crea un clip de lo último del directo y espera a que Twitch lo tenga.
    pub fn create_clip(&self, me: &str) -> Result<Clip> {
        let me = http::encode(me);
        let data: Data<Clip> = self.helix("POST", &format!("/clips?broadcaster_id={me}"), None)?.json()?;
        let clip = data.data.into_iter().next().ok_or_else(|| anyhow!("Twitch: {}", tr("sin clip", "no clip")))?;
        // Twitch lo prepara aparte: si en 15 s no aparece, es que no pudo.
        for _ in 0..8 {
            std::thread::sleep(Duration::from_secs(2));
            let ready: Data<Clip> = self.helix("GET", &format!("/clips?id={}", http::encode(&clip.id)), None)?.json()?;
            if !ready.data.is_empty() {
                return Ok(clip);
            }
        }
        bail!("{}", tr("Twitch no pudo crear el clip. Prueba otra vez en unos segundos.", "Twitch couldn't create the clip. Try again in a few seconds."))
    }

    pub fn ads(&self, me: &str) -> Result<Ads> {
        let data: Data<Value> = self.helix("GET", &format!("/channels/ads?broadcaster_id={}", http::encode(me)), None)?.json()?;
        Ok(data.data.first().map(Ads::parse).unwrap_or_default())
    }

    /// Retrasa 5 minutos la próxima pausa.
    pub fn snooze_ads(&self, me: &str) -> Result<()> {
        let path = format!("/channels/ads/schedule/snooze?broadcaster_id={}", http::encode(me));
        self.helix("POST", &path, None).map(drop)
    }

    /// La última encuesta (`polls`) o predicción (`predictions`).
    fn last_vote(&self, what: &str, me: &str) -> Result<Option<Vote>> {
        let path = format!("/{what}?broadcaster_id={}&first=1", http::encode(me));
        let data: Data<Vote> = self.helix("GET", &path, None).map_err(explain)?.json()?;
        Ok(data.data.into_iter().next())
    }

    fn vote(&self, method: &str, what: &str, body: Value) -> Result<Vote> {
        let data: Data<Vote> = self.helix(method, &format!("/{what}"), Some(&body)).map_err(explain)?.json()?;
        data.data.into_iter().next().ok_or_else(|| anyhow!(tr("Twitch devolvió una respuesta vacía", "Twitch returned an empty response")))
    }

    pub fn poll(&self, me: &str) -> Result<Option<Vote>> {
        self.last_vote("polls", me)
    }

    pub fn start_poll(&self, me: &str, title: &str, options: &[String], secs: u32) -> Result<Vote> {
        let choices: Vec<Value> = options.iter().map(|o| json!({ "title": o })).collect();
        self.vote("POST", "polls", json!({ "broadcaster_id": me, "title": title, "choices": choices, "duration": secs }))
    }

    /// La cierra ya, con los resultados a la vista.
    pub fn end_poll(&self, me: &str, id: &str) -> Result<Vote> {
        self.vote("PATCH", "polls", json!({ "broadcaster_id": me, "id": id, "status": "TERMINATED" }))
    }

    pub fn prediction(&self, me: &str) -> Result<Option<Vote>> {
        self.last_vote("predictions", me)
    }

    pub fn start_prediction(&self, me: &str, title: &str, options: &[String], secs: u32) -> Result<Vote> {
        let outcomes: Vec<Value> = options.iter().map(|o| json!({ "title": o })).collect();
        let body = json!({ "broadcaster_id": me, "title": title, "outcomes": outcomes, "prediction_window": secs });
        self.vote("POST", "predictions", body)
    }

    /// Con `winner`, reparte los puntos; sin él, los devuelve.
    pub fn end_prediction(&self, me: &str, id: &str, winner: Option<&str>) -> Result<Vote> {
        let mut body = json!({ "broadcaster_id": me, "id": id, "status": if winner.is_some() { "RESOLVED" } else { "CANCELED" } });
        if let Some(winner) = winner {
            body["winning_outcome_id"] = json!(winner);
        }
        self.vote("PATCH", "predictions", body)
    }

    /// Los canjes del canal, del más barato al más caro.
    pub fn rewards(&self, me: &str) -> Result<Vec<Reward>> {
        let path = format!("/channel_points/custom_rewards?broadcaster_id={}", http::encode(me));
        let data: Data<Reward> = self.helix("GET", &path, None).map_err(explain)?.json()?;
        let mut rewards = data.data;
        rewards.sort_by(|a, b| a.cost.cmp(&b.cost).then_with(|| a.title.cmp(&b.title)));
        Ok(rewards)
    }

    /// `asks`: quien lo canjea tiene que escribir algo.
    pub fn create_reward(&self, me: &str, title: &str, cost: u64, asks: bool) -> Result<Reward> {
        let path = format!("/channel_points/custom_rewards?broadcaster_id={}", http::encode(me));
        let body = json!({
            "title": title,
            "cost": cost,
            "is_user_input_required": asks,
            // NEXARA los cumple en el momento: no hay nada que aprobar a mano.
            "should_redemptions_skip_request_queue": true,
        });
        let data: Data<Reward> = self.helix("POST", &path, Some(&body)).map_err(explain)?.json()?;
        data.data.into_iter().next().ok_or_else(|| anyhow!(tr("Twitch devolvió una respuesta vacía", "Twitch returned an empty response")))
    }

    /// Pide que los canjes lleguen por la conexión `session` (ver `events`).
    pub(super) fn listen_redemptions(&self, me: &str, session: &str) -> Result<()> {
        let body = json!({
            "type": "channel.channel_points_custom_reward_redemption.add",
            "version": "1",
            "condition": { "broadcaster_user_id": me },
            "transport": { "method": "websocket", "session_id": session },
        });
        self.helix("POST", "/eventsub/subscriptions", Some(&body)).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ads_come_as_numbers_or_dates() {
        let ads = Ads::parse(&json!({ "next_ad_at": 1690931298, "duration": 60, "snooze_count": 3 }));
        assert_eq!(ads, Ads { next: Some(1690931298), secs: 60, snoozes: 3 });
        assert_eq!((ads.left(1690931200), ads.left(1690931299)), (Some(98), None));
        let dated = Ads::parse(&json!({ "next_ad_at": "2023-08-01T23:08:18+00:00", "duration": "60", "snooze_count": "1" }));
        assert_eq!(dated, Ads { next: Some(1690931298), secs: 60, snoozes: 1 });
        for none in [json!({ "next_ad_at": "" }), json!({ "next_ad_at": 0 }), json!({})] {
            assert_eq!(Ads::parse(&none).next, None);
        }
    }

    #[test]
    fn polls_and_predictions_are_the_same_vote() {
        let poll: Vote = serde_json::from_value(json!({
            "id": "1", "title": "¿Mapa?", "status": "ACTIVE", "duration": 60, "started_at": "2023-08-01T23:08:18.5Z",
            "choices": [{ "id": "a", "title": "Banco", "votes": 3, "channel_points_votes": 0 }, { "id": "b", "title": "Club", "votes": 1 }],
        }))
        .unwrap();
        assert!(poll.is_open());
        assert_eq!((poll.total(), poll.left(1690931298 + 20), poll.left(1690931298 + 99)), (4, 40, 0));
        let prediction: Vote = serde_json::from_value(json!({
            "id": "2", "title": "¿Ganamos?", "status": "LOCKED", "prediction_window": 120, "created_at": "2023-08-01T23:08:18Z",
            "winning_outcome_id": null, "outcomes": [{ "id": "x", "title": "Sí", "users": 2, "channel_points": 500, "color": "BLUE" }],
        }))
        .unwrap();
        assert!(prediction.is_locked() && !prediction.is_open());
        assert_eq!(prediction.choices[0].votes, 500);
    }

    #[test]
    fn votes_are_checked_before_sending() {
        let options = |all: &[&str]| all.iter().map(|o| o.to_string()).collect::<Vec<_>>();
        let (title, sent) = check("  ¿Qué   mapa? ", &options(&["Banco", "", " Club "]), POLL_TITLE).unwrap();
        assert_eq!((title.as_str(), sent), ("¿Qué mapa?", options(&["Banco", "Club"])));
        assert!(check("", &options(&["a", "b"]), POLL_TITLE).is_err());
        assert!(check("x", &options(&["a", " "]), POLL_TITLE).is_err());
        assert!(check("x", &options(&["Sí", "sí"]), POLL_TITLE).is_err());
        assert_eq!(check(&"ñ".repeat(90), &options(&["a", "b"]), PREDICTION_TITLE).unwrap().0.chars().count(), PREDICTION_TITLE);
    }

    #[test]
    fn redemptions_are_read() {
        let event = json!({
            "user_name": "Ana", "user_input": " hola ", "status": "fulfilled",
            "reward": { "id": "r1", "title": "Hidrátate", "cost": 100, "prompt": "" },
        });
        let expected = Redemption { reward: "r1".into(), title: "Hidrátate".into(), cost: 100, who: "Ana".into(), text: "hola".into() };
        assert_eq!(Redemption::parse(&event), Some(expected));
        assert_eq!(Redemption::parse(&json!({})), None);
    }
}
