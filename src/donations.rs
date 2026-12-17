//! Página de donaciones propia (carpeta `donaciones`): pregunta cada pocos
//! segundos por las que se han cobrado. La dirección y la clave van juntas en
//! un código, «https://…#clave», que nunca se escribe en el registro.

use crate::config::{Config, TwitchAlertEvent};
use crate::i18n::tr;
use crate::tips::{Status, Tip};
use crate::twitch::http::{self, Body, Response};
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(5);
const AFTER_ERROR: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq)]
pub enum Event {
    Status(Status),
    /// Una donación, y hasta cuál se lleva leído.
    Tip(Tip, u64),
    Seen(u64),
}

/// Dirección y clave de un código bien escrito.
pub fn parse_code(code: &str) -> Option<(&str, &str)> {
    let (url, key) = code.trim().split_once('#')?;
    let url = url.trim_end_matches('/');
    let host = url.strip_prefix("https://")?;
    let valid = host.contains('.') && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    (valid && key.len() >= 32 && key.bytes().all(|b| b.is_ascii_alphanumeric())).then_some((url, key))
}

#[derive(Deserialize)]
struct News {
    ultima: u64,
    donaciones: Vec<Donation>,
}

#[derive(Deserialize)]
struct Donation {
    n: u64,
    nombre: String,
    mensaje: String,
    monto: f64,
    moneda: String,
}

impl Donation {
    fn tip(self) -> Tip {
        let amount = if self.monto.fract() == 0. { format!("{:.0}", self.monto) } else { format!("{:.2}", self.monto) };
        Tip { id: self.n.to_string(), name: self.nombre, amount: format!("{amount} {}", self.moneda), message: self.mensaje }
    }
}

/// Lo que hay que contar de una respuesta, y por dónde seguir.
fn news(body: News, seen: Option<u64>) -> (Vec<Event>, u64) {
    let Some(seen) = seen else { return (vec![Event::Seen(body.ultima)], body.ultima) };
    // Página publicada de nuevo desde cero: se empieza con ella.
    if body.ultima < seen {
        return (vec![Event::Seen(0)], 0);
    }
    let last = body.donaciones.last().map_or(seen, |d| d.n);
    (body.donaciones.into_iter().map(|d| { let n = d.n; Event::Tip(d.tip(), n) }).collect(), last)
}

fn call(method: &str, url: &str, key: &str, body: Body) -> Result<Response> {
    http::request(method, url, &[("Authorization", &format!("Bearer {key}"))], body)
}

/// Conexión activa. Al soltarla se cierra.
pub struct Handle(Arc<AtomicBool>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// `seen`: la última que ya se anunció; `None` la primera vez, y entonces no
/// se anuncian las de antes.
pub fn connect(code: &str, mut seen: Option<u64>, events: async_channel::Sender<Event>) -> Option<Handle> {
    let (url, key) = parse_code(code).map(|(u, k)| (u.to_string(), k.to_string()))?;
    let stop = Arc::new(AtomicBool::new(false));
    let handle = Handle(stop.clone());
    let spawned = std::thread::Builder::new().name("donaciones".into()).spawn(move || {
        let stopped = || stop.load(Ordering::Relaxed) || events.is_closed();
        while !stopped() {
            let path = seen.map_or("/api/nuevas".to_string(), |n| format!("/api/nuevas?desde={n}"));
            let answer = call("GET", &(url.clone() + &path), &key, Body::None).and_then(|r| match r.status {
                401 => Ok(None),
                200 => r.json::<News>().map(Some),
                status => bail!("{}", trf!("Tu página respondió {status}", "Your page answered {status}")),
            });
            let wait = match answer {
                Ok(Some(body)) => {
                    let (found, next) = news(body, seen);
                    seen = Some(next);
                    for event in std::iter::once(Event::Status(Status::Connected)).chain(found) {
                        let _ = events.send_blocking(event);
                    }
                    EVERY
                }
                // Recién publicada, la clave tarda unos segundos en valer: se insiste.
                Ok(None) => {
                    let reason = tr("Tu página no acepta este código. Publícala otra vez para tener uno nuevo.", "Your page doesn't accept this code. Publish it again to get a new one.");
                    let _ = events.send_blocking(Event::Status(Status::Error(reason.into())));
                    AFTER_ERROR
                }
                Err(e) => {
                    log::warn!("Donaciones: {e:#}");
                    let _ = events.send_blocking(Event::Status(Status::Error(format!("{e:#}"))));
                    AFTER_ERROR
                }
            };
            let until = Instant::now() + wait;
            while Instant::now() < until && !stopped() {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    });
    spawned.inspect_err(|e| log::error!("Donaciones: no se pudo crear su hilo: {e}")).ok().map(|_| handle)
}

/// «1000, 2500 5000» → los montos.
pub fn amounts(text: &str) -> Vec<f64> {
    text.split([',', ' ', ';']).filter_map(|n| n.trim().parse().ok()).filter(|n: &f64| n.is_finite() && *n > 0.).collect()
}

/// Lo que enseña la página: los textos de Ajustes, los canales conectados y el
/// aspecto de la alerta de donación.
pub fn page(config: &Config) -> Value {
    let (s, look) = (&config.donations, config.alerts.look(TwitchAlertEvent::Money));
    let mut channels = Vec::new();
    if let Some(a) = &config.twitch {
        channels.push(json!({ "red": "twitch", "nombre": a.display_name, "id": a.login }));
    }
    if let Some(a) = &config.youtube {
        channels.push(json!({ "red": "youtube", "nombre": a.title, "id": a.channel_id }));
    }
    if !config.kick_channel.is_empty() {
        channels.push(json!({ "red": "kick", "nombre": config.kick_channel, "id": config.kick_channel }));
    }
    json!({
        "titulo": s.title, "texto": s.text, "ars": amounts(&s.ars), "usd": amounts(&s.usd), "canales": channels,
        "color": format!("#{:06x}", look.rgb), "alerta": look.text.replace("{detail}", "{detalle}"),
    })
}

/// Manda a la página lo de [`page`]. Bloqueante.
pub fn publish(code: &str, body: &Value) -> Result<()> {
    let Some((url, key)) = parse_code(code) else { bail!("{}", tr("Falta el código de conexión", "The connection code is missing")) };
    let response = call("POST", &format!("{url}/api/pagina"), key, Body::Json(body))?;
    if !response.ok() {
        bail!("{}", trf!("Tu página respondió {}", "Your page answered {}", response.status));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn only_whole_codes_are_accepted() {
        assert_eq!(parse_code(&format!(" https://don.ana.workers.dev/#{KEY}\n")), Some(("https://don.ana.workers.dev", KEY)));
        for bad in ["https://don.workers.dev".to_string(), format!("http://don.dev#{KEY}"), format!("https://a@b.dev#{KEY}"), "https://don.dev#corta".into(), format!("https://don.dev/x#{KEY}")] {
            assert_eq!(parse_code(&bad), None, "{bad}");
        }
        assert_eq!(amounts("1000, 2500;x 7.5 -3"), [1000., 2500., 7.5]);
    }

    #[test]
    fn the_page_gets_the_channel_but_no_secrets() {
        let mut config = Config::default();
        config.donations.code = format!("https://don.dev#{KEY}");
        config.donations.ars = "500, 900".into();
        config.kick_channel = "ana".into();
        config.alerts.looks.money.rgb = 0x00FF0A;
        let page = page(&config);
        assert_eq!((&page["color"], &page["ars"], &page["canales"][0]["id"]), (&json!("#00ff0a"), &json!([500., 900.]), &json!("ana")));
        assert!(!page.to_string().contains(KEY));
    }

    #[test]
    fn old_donations_are_not_announced_again() {
        let body = |json: &str| serde_json::from_str::<News>(json).unwrap();
        let two = r#"{"ultima":9,"medios":["paypal"],"donaciones":[{"n":8,"medio":"mercadopago","nombre":"Ana","mensaje":"¡Vamos!","monto":1500,"moneda":"ARS"},{"n":9,"medio":"paypal","nombre":"","mensaje":"","monto":4.5,"moneda":"USD"}]}"#;
        assert_eq!(news(body(r#"{"ultima":7,"donaciones":[]}"#), None), (vec![Event::Seen(7)], 7));
        let (events, next) = news(body(two), Some(7));
        let tip = Tip { id: "8".into(), name: "Ana".into(), amount: "1500 ARS".into(), message: "¡Vamos!".into() };
        assert_eq!((&events[0], events.len(), next), (&Event::Tip(tip, 8), 2, 9));
        assert!(matches!(&events[1], Event::Tip(tip, 9) if tip.amount == "4.50 USD"));
        assert_eq!(news(body(r#"{"ultima":9,"donaciones":[]}"#), Some(9)), (vec![], 9));
        assert_eq!(news(body(r#"{"ultima":2,"donaciones":[]}"#), Some(9)), (vec![Event::Seen(0)], 0));
    }
}
