//! Bot de los tres chats: comandos, mensajes cada cierto tiempo, filtro de spam,
//! puntos y sorteos. Aquí sólo decide; enviar y borrar es cosa de `ui::bot`.

use crate::config::{BotSettings, Platform};
use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// Los chats a los que el bot puede escribir.
pub const CHATS: [Platform; 3] = [Platform::Twitch, Platform::YouTube, Platform::Kick];

const MINUTE: u64 = 60_000;
/// Mensajes de los espectadores entre dos avisos: sin conversación no se repiten.
const LINES_BETWEEN_TIMERS: u32 = 5;
/// Cuánto se recuerda lo enviado, para no contestarse a sí mismo cuando vuelve.
const ECHO_MS: u64 = MINUTE;
const REPEAT_MS: u64 = 30_000;
const REPEATS: usize = 3;
/// Puntos por hablar, como mucho una vez por minuto.
const POINTS: u64 = 10;

pub struct Incoming<'a> {
    pub platform: Platform,
    pub author: &'a str,
    pub name: &'a str,
    pub text: &'a str,
    /// Dueño, moderador o VIP: el filtro no le afecta.
    pub trusted: bool,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Say { platform: Platform, text: String },
    /// Borrar el mensaje que se acaba de mirar, y por qué.
    Remove(&'static str),
    /// Aviso sólo para quien emite.
    Tell(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Viewer {
    pub name: String,
    pub points: u64,
}

#[derive(Default)]
pub struct Raffle {
    pub open: bool,
    entries: BTreeMap<String, (Platform, String)>,
}

impl Raffle {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Default)]
pub struct Brain {
    /// Por `key`.
    pub viewers: HashMap<String, Viewer>,
    pub raffle: Raffle,
    /// Los puntos han cambiado desde que se guardaron.
    pub dirty: bool,
    rewarded: HashMap<String, u64>,
    sent: VecDeque<(u64, String)>,
    /// Últimos mensajes: cuándo, de quién y qué.
    recent: VecDeque<(u64, String, String)>,
    cooldowns: HashMap<(Platform, String), u64>,
    /// Cuándo salió por última vez cada aviso, por su texto.
    timers: HashMap<String, u64>,
    lines_since_timer: u32,
}

fn key(platform: Platform, author: &str) -> String {
    format!("{platform:?}:{author}")
}

fn mention(name: &str) -> String {
    format!("@{}", name.trim_start_matches('@'))
}

/// Cambia cada `{nombre}` por su valor. Los que no conoce se quedan como están.
pub fn fill(text: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else { break };
        out.push_str(&rest[..start]);
        let whole = &rest[start..=start + len];
        match value(whole[1..whole.len() - 1].trim()) {
            Some(value) => out.push_str(&value),
            None => out.push_str(whole),
        }
        rest = &rest[start + len + 1..];
    }
    out + rest
}

/// Para comparar: cada plataforma devuelve los espacios a su manera.
fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lo que cabe en un mensaje de cada chat.
fn fit(platform: Platform, text: &str) -> String {
    let max = if platform == Platform::YouTube { 200 } else { 500 };
    text.chars().take(max).collect()
}

fn has_link(text: &str) -> bool {
    const ENDINGS: [&str; 20] = [
        "com", "net", "org", "tv", "gg", "io", "ly", "me", "co", "xyz", "ru", "link", "shop", "site", "online", "top", "club",
        "info", "live", "app",
    ];
    text.split_whitespace().any(|word| {
        let word = word.to_lowercase();
        if word.contains("://") || word.starts_with("www.") {
            return true;
        }
        let host = word.split(['/', '?', '#']).next().unwrap_or_default().trim_end_matches(|c: char| !c.is_alphanumeric());
        host.rsplit_once('.').is_some_and(|(name, ending)| {
            ENDINGS.contains(&ending) && name.chars().last().is_some_and(char::is_alphanumeric)
        })
    })
}

fn is_shouting(text: &str) -> bool {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let upper = text.chars().filter(|c| c.is_uppercase()).count();
    letters >= 15 && upper * 10 >= letters * 8
}

/// ¿Contiene alguna de las palabras (separadas por comas)? Enteras: prohibir
/// «ana» no borra «mañana».
fn has_blocked(text: &str, blocked: &str) -> bool {
    let padded = |text: &str| {
        let words: Vec<String> = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect();
        format!(" {} ", words.join(" "))
    };
    let text = padded(text);
    blocked.split(',').map(padded).any(|word| !word.trim().is_empty() && text.contains(&word))
}

impl Brain {
    /// `values`: los datos del directo que pueden usar las respuestas.
    pub fn on_message(
        &mut self,
        settings: &BotSettings,
        message: Incoming<'_>,
        now: u64,
        live: bool,
        values: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<Action> {
        let text = message.text.trim();
        if !settings.enabled || text.is_empty() || self.is_echo(text, now) {
            return Vec::new();
        }
        let who = key(message.platform, message.author);
        if !message.trusted
            && let Some(reason) = self.spam(settings, &who, text, now)
        {
            return vec![Action::Remove(reason)];
        }
        self.lines_since_timer += 1;
        if settings.points && live {
            self.reward(&who, message.name, now);
        }
        let mut words = text.splitn(2, char::is_whitespace);
        let first = words.next().unwrap_or_default().to_lowercase();
        let rest = words.next().unwrap_or_default().trim();
        if self.raffle.open && first == settings.raffle_word.trim().to_lowercase() {
            self.raffle.entries.entry(who).or_insert((message.platform, message.name.to_string()));
            return Vec::new();
        }
        let Some(command) = first.strip_prefix('!') else { return Vec::new() };
        let mut actions = Vec::new();
        let Some(reply) = self.reply(settings, command, rest, &who, &message, values, &mut actions) else { return actions };
        // Un canje siempre se contesta: ya se le han cobrado los puntos.
        if !actions.is_empty() || self.ready(message.platform, command, now) {
            actions.push(self.say(message.platform, &reply, now));
        }
        actions
    }

    #[allow(clippy::too_many_arguments)]
    fn reply(
        &mut self,
        settings: &BotSettings,
        command: &str,
        rest: &str,
        who: &str,
        message: &Incoming<'_>,
        values: &dyn Fn(&str) -> Option<String>,
        actions: &mut Vec<Action>,
    ) -> Option<String> {
        let user = mention(message.name);
        if let Some(own) = settings.commands.iter().find(|c| c.name.to_lowercase() == command) {
            return Some(fill(&own.reply, |name| match name {
                "usuario" | "user" => Some(user.clone()),
                _ => values(name),
            }));
        }
        let points = self.viewers.get(who).map_or(0, |v| v.points);
        match command {
            "comandos" | "commands" => {
                let mut all: Vec<String> = settings.commands.iter().map(|c| format!("!{}", c.name)).collect();
                if settings.points {
                    all.push("!puntos".into());
                    all.push("!top".into());
                    if !settings.rewards.is_empty() {
                        all.push("!premios".into());
                    }
                }
                (!all.is_empty()).then(|| trf!("Comandos: {}", "Commands: {}", all.join(" ")))
            }
            "puntos" | "points" if settings.points => {
                Some(trf!("{user}, tienes {points} puntos", "{user}, you have {points} points"))
            }
            "top" if settings.points => {
                let mut best: Vec<&Viewer> = self.viewers.values().filter(|v| v.points > 0).collect();
                best.sort_by(|a, b| b.points.cmp(&a.points).then_with(|| a.name.cmp(&b.name)));
                let list: Vec<String> = (1..).zip(best.iter().take(5)).map(|(i, v)| format!("{i}. {} ({})", v.name, v.points)).collect();
                (!list.is_empty()).then(|| list.join("  "))
            }
            "premios" | "rewards" if settings.points && !settings.rewards.is_empty() => {
                let list: Vec<String> = settings.rewards.iter().map(|r| format!("{} ({})", r.name, r.cost)).collect();
                Some(trf!("Se canjean con !canjear y el nombre: {}", "Redeem with !redeem and the name: {}", list.join(" · ")))
            }
            "canjear" | "redeem" if settings.points => {
                let reward = settings.rewards.iter().find(|r| r.name.to_lowercase() == rest.to_lowercase())?;
                let (name, cost) = (&reward.name, reward.cost);
                if points < cost {
                    return Some(trf!("{user}, «{name}» cuesta {cost} puntos y tienes {points}", "{user}, \"{name}\" costs {cost} points and you have {points}"));
                }
                if let Some(viewer) = self.viewers.get_mut(who) {
                    viewer.points -= cost;
                    self.dirty = true;
                }
                actions.push(Action::Tell(trf!("{} ha canjeado «{name}»", "{} redeemed \"{name}\"", message.name)));
                Some(trf!("{user} ha canjeado «{name}»", "{user} redeemed \"{name}\""))
            }
            _ => None,
        }
    }

    /// Lo enviado vuelve por el chat como un mensaje más.
    fn is_echo(&mut self, text: &str, now: u64) -> bool {
        self.sent.retain(|(at, _)| now.saturating_sub(*at) < ECHO_MS);
        let text = squeeze(text);
        self.sent.iter().any(|(_, sent)| *sent == text)
    }

    /// Un comando no se contesta dos veces seguidas en el mismo chat. En YouTube
    /// hay que medirlos más: cada mensaje gasta del cupo diario de la cuenta.
    fn ready(&mut self, platform: Platform, command: &str, now: u64) -> bool {
        let wait = if platform == Platform::YouTube { 20_000 } else { 5_000 };
        let last = self.cooldowns.entry((platform, command.to_string())).or_default();
        let ready = *last == 0 || now.saturating_sub(*last) >= wait;
        if ready {
            *last = now;
        }
        ready
    }

    fn say(&mut self, platform: Platform, text: &str, now: u64) -> Action {
        // «/» y «.» al principio serían una orden para Twitch.
        let text = fit(platform, text.trim_start_matches(|c: char| c.is_whitespace() || c == '/' || c == '.').trim_end());
        self.sent.push_back((now, squeeze(&text)));
        Action::Say { platform, text }
    }

    fn spam(&mut self, settings: &BotSettings, who: &str, text: &str, now: u64) -> Option<&'static str> {
        self.recent.retain(|(at, _, _)| now.saturating_sub(*at) < REPEAT_MS);
        self.recent.push_back((now, who.to_string(), text.to_lowercase()));
        let last = &self.recent.back()?.2;
        let repeats = self.recent.iter().filter(|(_, w, t)| w == who && t == last).count();
        // Entrar en un sorteo o pedir un comando varias veces no es spam.
        let repeated = settings.block_repeats && repeats >= REPEATS && !text.starts_with('!');
        match () {
            _ if has_blocked(text, &settings.blocked_words) => Some(tr("palabra prohibida", "blocked word")),
            _ if settings.block_links && has_link(text) => Some(tr("enlace", "link")),
            _ if settings.block_caps && is_shouting(text) => Some(tr("mayúsculas", "caps")),
            _ if repeated => Some(tr("mensaje repetido", "repeated message")),
            _ => None,
        }
    }

    fn reward(&mut self, who: &str, name: &str, now: u64) {
        self.rewarded.retain(|_, at| now.saturating_sub(*at) < MINUTE);
        if self.rewarded.contains_key(who) {
            return;
        }
        self.rewarded.insert(who.to_string(), now);
        let viewer = self.viewers.entry(who.to_string()).or_default();
        viewer.name = name.trim_start_matches('@').to_string();
        viewer.points += POINTS;
        self.dirty = true;
    }

    /// Los avisos que tocan ahora, para los chats `open`. Uno cada vez.
    pub fn tick(
        &mut self,
        settings: &BotSettings,
        open: &[Platform],
        now: u64,
        live: bool,
        values: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<Action> {
        if !settings.enabled || !live {
            self.timers.clear();
            return Vec::new();
        }
        self.timers.retain(|text, _| settings.timers.iter().any(|t| t.text == *text));
        for timer in &settings.timers {
            // El primero, al cumplirse su plazo desde que empieza el directo.
            let last = *self.timers.entry(timer.text.clone()).or_insert(now);
            if now.saturating_sub(last) < u64::from(timer.minutes.max(1)) * MINUTE || self.lines_since_timer < LINES_BETWEEN_TIMERS {
                continue;
            }
            self.timers.insert(timer.text.clone(), now);
            self.lines_since_timer = 0;
            let text = fill(&timer.text, values);
            return open.iter().map(|p| self.say(*p, &text, now)).collect();
        }
        Vec::new()
    }

    pub fn open_raffle(&mut self, settings: &BotSettings, open: &[Platform], now: u64) -> Vec<Action> {
        self.raffle = Raffle { open: true, entries: BTreeMap::new() };
        let word = settings.raffle_word.trim();
        let text = trf!("¡Sorteo abierto! Escribe {word} para participar", "Giveaway open! Type {word} to enter");
        open.iter().map(|p| self.say(*p, &text, now)).collect()
    }

    /// Cierra el sorteo y saca a alguien; `random` es un número cualquiera. Se
    /// puede repetir: quien ya ha salido no vuelve a salir.
    pub fn draw(&mut self, random: u64, open: &[Platform], now: u64) -> Option<Vec<Action>> {
        self.raffle.open = false;
        let count = self.raffle.entries.len() as u64;
        let picked = self.raffle.entries.keys().nth(random.checked_rem(count)? as usize)?.clone();
        let (platform, name) = self.raffle.entries.remove(&picked)?;
        let (user, place) = (mention(&name), platform.label());
        let text = trf!("¡{user} ({place}) ha ganado el sorteo!", "{user} ({place}) won the giveaway!");
        let mut actions = vec![Action::Tell(text.clone())];
        actions.extend(open.iter().map(|p| self.say(*p, &text, now)));
        Some(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BotCommand, BotReward, BotTimer};

    fn settings() -> BotSettings {
        BotSettings {
            enabled: true,
            commands: vec![BotCommand { name: "redes".into(), reply: "{usuario} Instagram: nexara, {espectadores} mirando, {otro}".into() }],
            timers: vec![BotTimer { text: "Sígueme".into(), minutes: 10 }],
            rewards: vec![BotReward { name: "Elegir mapa".into(), cost: 30 }],
            points: true,
            ..Default::default()
        }
    }

    fn none(_: &str) -> Option<String> {
        None
    }

    fn send(brain: &mut Brain, s: &BotSettings, author: &str, text: &str, now: u64) -> Vec<Action> {
        let message = Incoming { platform: Platform::Twitch, author, name: author, text, trusted: false };
        brain.on_message(s, message, now, true, &|name| (name == "espectadores").then(|| "7".into()))
    }

    fn said(text: &str) -> Vec<Action> {
        vec![Action::Say { platform: Platform::Twitch, text: text.into() }]
    }

    #[test]
    fn answers_commands_once_and_never_itself() {
        let (mut brain, s) = (Brain::default(), settings());
        let reply = "@ana Instagram: nexara, 7 mirando, {otro}";
        assert_eq!(send(&mut brain, &s, "ana", "!Redes por favor", 1_000), said(reply));
        assert!(send(&mut brain, &s, "luis", "!redes", 3_000).is_empty(), "acaba de contestarlo");
        assert_eq!(send(&mut brain, &s, "ana", "!redes", 7_000), said(reply));
        assert!(send(&mut brain, &s, "ana", "!noexiste", 8_000).is_empty());
        // Un comando cuya respuesta es otro comando no entra en bucle.
        let mut loops = settings();
        loops.commands = vec![BotCommand { name: "eco".into(), reply: "!eco".into() }];
        assert_eq!(send(&mut brain, &loops, "ana", "!eco", 20_000), said("!eco"));
        assert!(send(&mut brain, &loops, "yo", "!eco", 30_000).is_empty());
        loops.commands[0].reply = "/ban  !eco".into();
        assert_eq!(send(&mut brain, &loops, "ana", "!eco", 100_000), said("ban  !eco"));
        loops.commands[0].reply = "!eco  !eco".into();
        assert_eq!(send(&mut brain, &loops, "ana", "!eco", 200_000), said("!eco  !eco"));
        assert!(send(&mut brain, &loops, "yo", "!eco !eco", 210_000).is_empty(), "vuelve con un solo espacio");
        assert_eq!(send(&mut brain, &settings(), "ana", "!comandos", 220_000), said("Comandos: !redes !puntos !top !premios"));
        loops.enabled = false;
        assert!(send(&mut brain, &loops, "ana", "!eco", 500_000).is_empty(), "apagado no hace nada");
    }

    #[test]
    fn spam_is_removed_except_from_moderators() {
        let mut s = settings();
        (s.block_links, s.block_caps, s.block_repeats) = (true, true, true);
        s.blocked_words = "ana, compra ya".into();
        let mut brain = Brain::default();
        let mut removed = |text: &str, now| matches!(send(&mut brain, &s, "x", text, now)[..], [Action::Remove(_)]);
        assert!(removed("mira https://malo.example/a", 0));
        assert!(removed("entra en bit.ly/abc!", 100_000));
        assert!(!removed("quedó 3.5 y listo...me voy", 200_000));
        assert!(removed("COMPRAD SEGUIDORES BARATOS", 300_000));
        assert!(!removed("GG WP JAJAJA", 400_000), "corto: es celebrar, no gritar");
        assert!(removed("hola ANA", 500_000) && removed("¡Compra, ya!", 600_000));
        assert!(!removed("hasta mañana", 700_000));
        assert!(!removed("hola", 800_000) && !removed("hola", 801_000) && removed("hola", 802_000));
        assert!(!removed("hola", 900_000), "medio minuto después ya no cuenta");
        let message = Incoming { platform: Platform::Kick, author: "mod", name: "mod", text: "https://nexara.example", trusted: true };
        assert!(brain.on_message(&s, message, 0, true, &none).is_empty());
    }

    #[test]
    fn points_are_earned_and_spent() {
        let (mut brain, s) = (Brain::default(), settings());
        for i in 0..4 {
            send(&mut brain, &s, "ana", "hola", i * 30_000);
        }
        // Cuatro mensajes en minuto y medio: cuentan dos. El de pedirlos suma otro.
        assert_eq!(send(&mut brain, &s, "ana", "!puntos", 130_000), said("@ana, tienes 30 puntos"));
        assert_eq!(send(&mut brain, &s, "luis", "!canjear elegir mapa", 131_000), said("@luis, «Elegir mapa» cuesta 30 puntos y tienes 10"));
        let redeemed = send(&mut brain, &s, "ana", "!canjear Elegir Mapa", 131_500);
        assert_eq!(redeemed[0], Action::Tell("ana ha canjeado «Elegir mapa»".into()));
        assert_eq!(redeemed.len(), 2, "se contesta aunque acabe de usarse el comando");
        assert_eq!(brain.viewers["Twitch:ana"].points, 0);
        assert_eq!(send(&mut brain, &s, "ana", "!top", 132_000), said("1. luis (10)"));
        assert!(brain.dirty);
        let message = Incoming { platform: Platform::Twitch, author: "eva", name: "eva", text: "hola", trusted: false };
        brain.on_message(&s, message, 0, false, &none);
        assert!(!brain.viewers.contains_key("Twitch:eva"), "sin directo no se ganan");
    }

    #[test]
    fn timers_wait_for_their_time_and_for_conversation() {
        let (mut brain, s) = (Brain::default(), settings());
        let open = [Platform::Twitch, Platform::Kick];
        let talk = |brain: &mut Brain, now| (0..5).for_each(|i| drop(send(brain, &s, "ana", &format!("hola {i}"), now)));
        assert!(brain.tick(&s, &open, 0, true, &none).is_empty());
        assert!(brain.tick(&s, &open, 10 * MINUTE, true, &none).is_empty(), "nadie habla");
        talk(&mut brain, 10 * MINUTE);
        assert_eq!(brain.tick(&s, &open, 10 * MINUTE, true, &none).len(), 2, "en los dos chats");
        talk(&mut brain, 11 * MINUTE);
        assert!(brain.tick(&s, &open, 19 * MINUTE, true, &none).is_empty());
        assert_eq!(brain.tick(&s, &open, 20 * MINUTE, true, &none).len(), 2);
        talk(&mut brain, 40 * MINUTE);
        assert!(brain.tick(&s, &open, 40 * MINUTE, false, &none).is_empty(), "sin directo, nada");
        assert!(brain.tick(&s, &open, 41 * MINUTE, true, &none).is_empty(), "el plazo empieza con el directo");
    }

    #[test]
    fn a_raffle_counts_each_viewer_once() {
        let (mut brain, s) = (Brain::default(), settings());
        let word = s.raffle_word.clone();
        send(&mut brain, &s, "pronto", &word, 0);
        assert_eq!(brain.open_raffle(&s, &[Platform::Twitch], 0).len(), 1);
        for (i, who) in ["ana", "luis", "ana"].into_iter().enumerate() {
            assert!(send(&mut brain, &s, who, &word.to_uppercase(), 1_000 + i as u64).is_empty());
        }
        assert_eq!(brain.raffle.len(), 2);
        let first = brain.draw(7, &[Platform::Twitch], 5_000).unwrap();
        assert_eq!(first[0], Action::Tell("¡@luis (Twitch) ha ganado el sorteo!".into()));
        send(&mut brain, &s, "tarde", &word, 6_000);
        assert_eq!(brain.raffle.len(), 1, "cerrado y sin quien ya ha ganado");
        assert!(brain.draw(0, &[], 7_000).is_some() && brain.draw(0, &[], 8_000).is_none());
    }

    #[test]
    fn long_replies_fit_every_chat() {
        assert_eq!(fit(Platform::YouTube, &"ñ".repeat(900)).chars().count(), 200);
        assert_eq!(fill("a {x} {y {x}", |n| (n == "x").then(|| "1".into())), "a 1 {y {x}");
        assert_eq!(fill("sin cerrar {x", |_| Some("1".into())), "sin cerrar {x");
    }
}
