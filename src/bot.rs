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
/// Canciones en cola: en total y por persona.
const SONGS: usize = 50;
const SONGS_EACH: usize = 2;
const SONG_CHARS: usize = 100;
/// Lo que se espera a que alguien acepte un duelo.
const DUEL_MS: u64 = MINUTE;
/// Puntos de un duelo si no se dice cuántos.
const DUEL_POINTS: u64 = 50;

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

/// Una canción pedida en el chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    pub id: u64,
    who: String,
    pub name: String,
    /// Lo que escribió: un título o un enlace.
    pub text: String,
}

impl Song {
    /// Dirección que la abre. Nunca la que escribió el espectador: de un enlace
    /// sólo se toma el identificador, y lo demás se busca como texto.
    pub fn url(&self, spotify: bool) -> String {
        if let Some(url) = song_link(&self.text) {
            return url;
        }
        let mut search = String::new();
        for byte in self.text.bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => search.push(byte as char),
                _ => search += &format!("%{byte:02X}"),
            }
        }
        if spotify { format!("spotify:search:{search}") } else { format!("https://www.youtube.com/results?search_query={search}") }
    }
}

/// La canción de un enlace de Spotify o YouTube.
fn song_link(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
    let (host, path) = rest.split_once('/')?;
    let id = |id: &str, len: usize| {
        let id: String = id.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        (id.len() == len).then_some(id)
    };
    let youtube = |found: &str| id(found, 11).map(|id| format!("https://www.youtube.com/watch?v={id}"));
    match host.to_lowercase().as_str() {
        // Puede llevar el idioma delante: /intl-es/track/…
        "open.spotify.com" => {
            let (before, track) = path.split_once("track/")?;
            (before.is_empty() || before.starts_with("intl-")).then(|| id(track, 22))?.map(|id| format!("spotify:track:{id}"))
        }
        "youtu.be" => youtube(path),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            let query = path.strip_prefix("watch?")?;
            youtube(query.split('&').find_map(|pair| pair.strip_prefix("v="))?)
        }
        _ => None,
    }
}

/// Lo que se pide si el mensaje es una petición de canción.
fn song_request(text: &str) -> Option<&str> {
    let (command, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let is_song = matches!(command.to_lowercase().as_str(), "!cancion" | "!canción" | "!song" | "!sr");
    is_song.then(|| rest.trim())
}

/// Un reto sin contestar.
struct Duel {
    until: u64,
    /// Quien reta: su clave, su nombre y dónde escribe.
    who: String,
    name: String,
    platform: Platform,
    /// A quién, en minúsculas.
    rival: String,
    points: u64,
}

#[derive(Default)]
pub struct Brain {
    /// Semilla de los juegos; quien lo crea pone una al azar.
    pub seed: u64,
    duels: Vec<Duel>,
    /// Canciones pedidas, por orden de llegada.
    pub songs: VecDeque<Song>,
    next_song: u64,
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

pub fn key(platform: Platform, author: &str) -> String {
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

fn is_shouting(text: &str, percent: u32) -> bool {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let upper = text.chars().filter(|c| c.is_uppercase()).count();
    letters >= 15 && upper * 100 >= letters * percent as usize
}

/// ¿Contiene alguna de las palabras (separadas por comas)? Enteras: prohibir
/// «ana» no borra «mañana».
pub fn has_blocked(text: &str, blocked: &str) -> bool {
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

/// ¿Se puede enseñar este texto de fuera del chat (una donación)?
pub fn is_allowed(settings: &BotSettings, text: &str) -> bool {
    !has_blocked(text, &settings.blocked_words) && !(settings.block_links && has_link(text))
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
            self.reward(&who, message.name, settings.points_each, now);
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
        let Some(reply) = self.reply(settings, command, rest, &who, &message, now, values, &mut actions) else { return actions };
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
        now: u64,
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
                if values("donar").is_some() {
                    all.push("!donar".into());
                }
                if settings.songs {
                    all.push("!cancion".into());
                    all.push("!cola".into());
                }
                if settings.games {
                    all.push("!dado".into());
                    all.push("!8ball".into());
                    if settings.points {
                        all.push("!duelo".into());
                    }
                }
                if settings.points {
                    all.push("!puntos".into());
                    all.push("!top".into());
                    if !settings.rewards.is_empty() {
                        all.push("!premios".into());
                    }
                }
                (!all.is_empty()).then(|| trf!("Comandos: {}", "Commands: {}", all.join(" ")))
            }
            "donar" | "donate" => values("donar").map(|url| trf!("Puedes apoyar el directo aquí: {url}", "You can support the stream here: {url}")),
            // No sale en !comandos: es para quien pregunta con qué se transmite.
            "nexara" => Some(
                tr(
                    "Este directo sale con NEXARA LIVE: transmite a varias plataformas a la vez, gratis. nexara.lat/live",
                    "This stream runs on NEXARA LIVE: stream to several platforms at once, for free. nexara.lat/live",
                )
                .into(),
            ),
            "cancion" | "canción" | "song" | "sr" if settings.songs => Some(self.request_song(rest, who, message.name, actions)),
            "cola" | "queue" if settings.songs => {
                if self.songs.is_empty() {
                    return Some(tr("No hay canciones en cola. Pide una con !cancion y el título", "No songs queued. Ask for one with !song and the title").into());
                }
                let next: Vec<String> = (1..).zip(self.songs.iter().take(3)).map(|(i, s)| format!("{i}. {}", s.text)).collect();
                Some(trf!("{} en cola: {}", "{} queued: {}", self.songs.len(), next.join("  ")))
            }
            "dado" | "dice" if settings.games => {
                let sides = rest.parse().ok().filter(|n| (2..=1000).contains(n)).unwrap_or(6);
                let rolled = self.random(sides) + 1;
                Some(trf!("{user} ha sacado un {rolled} (de 1 a {sides})", "{user} rolled a {rolled} (1 to {sides})"))
            }
            "8ball" | "bola8" if settings.games => {
                if rest.is_empty() {
                    return Some(trf!("{user}, pregúntame algo: !8ball ¿ganaremos esta?", "{user}, ask me something: !8ball will we win this one?"));
                }
                let answers = [
                    tr("Sí, sin duda", "Yes, definitely"),
                    tr("Todo apunta a que sí", "All signs point to yes"),
                    tr("Puede que sí", "Maybe"),
                    tr("Pregúntamelo después de esta ronda", "Ask me again after this round"),
                    tr("No lo veo claro", "I'm not so sure"),
                    tr("Yo no apostaría por ello", "I wouldn't bet on it"),
                    tr("Ni de broma", "No way"),
                ];
                let answer = answers[self.random(answers.len() as u64) as usize];
                Some(trf!("{user}, {answer}", "{user}, {answer}"))
            }
            "duelo" | "duel" if settings.games && settings.points => self.challenge(rest, who, message, now, actions),
            "aceptar" | "accept" if settings.games && settings.points => self.fight(who, message, now, actions),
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

    /// Un número de 0 a `below` - 1 (SplitMix64: para jugar, de sobra).
    fn random(&mut self, below: u64) -> u64 {
        self.seed = self.seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % below.max(1)
    }

    /// Cobra `cost` puntos, si los tiene.
    pub fn charge(&mut self, who: &str, cost: u64) -> bool {
        match self.viewers.get_mut(who).filter(|v| v.points >= cost) {
            Some(viewer) => {
                viewer.points -= cost;
                self.dirty = true;
                true
            }
            None => cost == 0,
        }
    }

    /// Algo que se escribe sin que nadie lo pida.
    pub fn announce(&mut self, platform: Platform, text: &str, now: u64) -> Action {
        self.say(platform, text, now)
    }

    fn points_of(&self, who: &str) -> u64 {
        self.viewers.get(who).map_or(0, |v| v.points)
    }

    /// «!duelo @nombre 100». Lo que devuelve es un «no se puede»; el reto sale
    /// por `actions`, que se envían siempre.
    fn challenge(&mut self, rest: &str, who: &str, message: &Incoming<'_>, now: u64, actions: &mut Vec<Action>) -> Option<String> {
        let user = mention(message.name);
        // Los nombres de YouTube pueden llevar espacios: los puntos van al final.
        let (rival, points) = match rest.rsplit_once(char::is_whitespace).map(|(name, n)| (name, n.parse::<u64>())) {
            Some((name, Ok(points))) => (name, points),
            _ => (rest, DUEL_POINTS),
        };
        let rival = rival.trim().trim_start_matches('@').to_lowercase();
        if rival.is_empty() || points == 0 {
            return Some(trf!("{user}, escribe !duelo, el nombre y los puntos: !duelo @nombre 50", "{user}, type !duel, the name and the points: !duel @name 50"));
        }
        self.duels.retain(|d| d.until > now);
        if self.duels.iter().any(|d| d.who == who) {
            return Some(trf!("{user}, ya tienes un duelo esperando", "{user}, you already have a duel waiting"));
        }
        let have = self.points_of(who);
        if have < points {
            return Some(trf!("{user}, no te alcanza: tienes {have} puntos", "{user}, you don't have enough: you have {have} points"));
        }
        let found = self.viewers.iter().find(|(key, v)| *key != who && v.name.to_lowercase() == rival && v.points >= points);
        let Some((key, viewer)) = found else {
            return Some(trf!("{user}, no encuentro a ese rival con {points} puntos", "{user}, I can't find that rival with {points} points"));
        };
        let other = mention(&viewer.name);
        // Si está en otro chat, también se le avisa allí.
        let place = CHATS.into_iter().find(|p| key.starts_with(&format!("{p:?}:")));
        let text = trf!(
            "{other}, {user} te reta a un duelo por {points} puntos. Tienes un minuto para escribir !aceptar",
            "{other}, {user} challenges you to a duel for {points} points. You have a minute to type !accept"
        );
        self.duels.push(Duel {
            until: now + DUEL_MS,
            who: who.into(),
            name: message.name.into(),
            platform: message.platform,
            rival,
            points,
        });
        self.tell_both(message.platform, place, &text, now, actions);
        None
    }

    /// «!aceptar»: se juega el duelo más antiguo que espera a esta persona.
    fn fight(&mut self, who: &str, message: &Incoming<'_>, now: u64, actions: &mut Vec<Action>) -> Option<String> {
        self.duels.retain(|d| d.until > now);
        let name = message.name.trim_start_matches('@').to_lowercase();
        let ix = self.duels.iter().position(|d| d.rival == name && d.who != who)?;
        let points = self.duels[ix].points;
        if self.points_of(who) < points {
            return Some(trf!("{}, no te alcanzan los puntos", "{}, you don't have enough points", mention(message.name)));
        }
        let duel = self.duels.remove(ix);
        // Pudo gastarlos mientras esperaba.
        if self.points_of(&duel.who) < points {
            return Some(trf!("{} ya no tiene esos puntos", "{} no longer has those points", mention(&duel.name)));
        }
        let (mut winner, mut loser) = ((duel.who.as_str(), duel.name.as_str()), (who, message.name));
        if self.random(2) == 1 {
            std::mem::swap(&mut winner, &mut loser);
        }
        if let Some(v) = self.viewers.get_mut(loser.0) {
            v.points -= points;
        }
        if let Some(v) = self.viewers.get_mut(winner.0) {
            v.points += points;
        }
        self.dirty = true;
        let (won, lost) = (mention(winner.1), mention(loser.1));
        let text = trf!("¡{won} gana el duelo y se lleva {points} puntos de {lost}!", "{won} wins the duel and takes {points} points from {lost}!");
        self.tell_both(message.platform, Some(duel.platform), &text, now, actions);
        None
    }

    fn tell_both(&mut self, here: Platform, there: Option<Platform>, text: &str, now: u64, actions: &mut Vec<Action>) {
        actions.push(self.say(here, text, now));
        if let Some(there) = there.filter(|p| *p != here) {
            actions.push(self.say(there, text, now));
        }
    }

    fn request_song(&mut self, text: &str, who: &str, name: &str, actions: &mut Vec<Action>) -> String {
        let user = mention(name);
        let text: String = squeeze(text).chars().filter(|c| !c.is_control()).take(SONG_CHARS).collect();
        if text.is_empty() {
            return trf!("{user}, escribe !cancion y el título", "{user}, type !song and the title");
        }
        // Un enlace que no es de una canción no se busca ni se repite en el chat.
        if has_link(&text) && song_link(&text).is_none() {
            return trf!("{user}, sólo valen títulos o enlaces de Spotify y YouTube", "{user}, only titles or Spotify and YouTube links work");
        }
        if self.songs.iter().any(|s| s.text.to_lowercase() == text.to_lowercase()) {
            return trf!("{user}, esa ya está en la cola", "{user}, that one is already queued");
        }
        if self.songs.len() >= SONGS {
            return trf!("{user}, la cola está llena", "{user}, the queue is full");
        }
        if self.songs.iter().filter(|s| s.who == who).count() >= SONGS_EACH {
            return trf!("{user}, ya tienes {SONGS_EACH} canciones en la cola", "{user}, you already have {SONGS_EACH} songs queued");
        }
        self.next_song += 1;
        let name = name.trim_start_matches('@').to_string();
        actions.push(Action::Tell(trf!("{name} pide «{text}»", "{name} asks for \"{text}\"")));
        self.songs.push_back(Song { id: self.next_song, who: who.into(), name, text });
        trf!("{user}, canción añadida: es la número {}", "{user}, song added: it's number {}", self.songs.len())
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
        let repeated = settings.block_repeats && repeats >= settings.repeats.max(2) as usize && !text.starts_with('!');
        match () {
            _ if has_blocked(text, &settings.blocked_words) => Some(tr("palabra prohibida", "blocked word")),
            // El enlace de una canción pedida no es spam.
            _ if settings.songs && song_request(text).is_some_and(|s| song_link(s).is_some()) => None,
            _ if settings.block_links && has_link(text) => Some(tr("enlace", "link")),
            _ if settings.block_caps && is_shouting(text, settings.caps_percent) => Some(tr("mayúsculas", "caps")),
            _ if repeated => Some(tr("mensaje repetido", "repeated message")),
            _ => None,
        }
    }

    fn reward(&mut self, who: &str, name: &str, points: u64, now: u64) {
        self.rewarded.retain(|_, at| now.saturating_sub(*at) < MINUTE);
        if self.rewarded.contains_key(who) {
            return;
        }
        self.rewarded.insert(who.to_string(), now);
        let viewer = self.viewers.entry(who.to_string()).or_default();
        viewer.name = name.trim_start_matches('@').to_string();
        viewer.points += points;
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

    /// Deja de admitir gente y lo avisa; los que entraron siguen en la lista.
    pub fn close_raffle(&mut self, open: &[Platform], now: u64) -> Vec<Action> {
        if !std::mem::take(&mut self.raffle.open) {
            return Vec::new();
        }
        let count = self.raffle.entries.len();
        let text = trf!("Sorteo cerrado. Participantes: {count}", "Giveaway closed. Entries: {count}");
        open.iter().map(|p| self.say(*p, &text, now)).collect()
    }

    /// Se olvida del sorteo y de quién participó, sin ganador. Si aún estaba
    /// abierto, lo avisa.
    pub fn cancel_raffle(&mut self, open: &[Platform], now: u64) -> Vec<Action> {
        if !std::mem::take(&mut self.raffle).open {
            return Vec::new();
        }
        let text = tr("El sorteo se ha cancelado", "The giveaway was cancelled");
        open.iter().map(|p| self.say(*p, text, now)).collect()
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
    fn songs_are_queued_and_only_known_links_open() {
        let mut s = settings();
        (s.songs, s.block_links, s.commands) = (true, true, Vec::new());
        let mut brain = Brain::default();
        let mut send = |author: &str, text: &str, now| send(&mut brain, &s, author, text, now);
        let added = send("ana", "!Canción  Bad  Bunny & Tití", 1_000);
        assert_eq!(added[0], Action::Tell("ana pide «Bad Bunny & Tití»".into()));
        assert_eq!(added[1..], said("@ana, canción añadida: es la número 1"));
        // Otra persona, enseguida: también se le contesta.
        assert_eq!(send("luis", "!sr https://youtu.be/dQw4w9WgXcQ?si=abc", 1_100).len(), 2);
        assert_eq!(send("eva", "!cancion bad bunny & tití", 9_000), said("@eva, esa ya está en la cola"));
        assert!(matches!(send("eva", "!cancion https://malo.example/track/x", 20_000)[..], [Action::Remove(_)]));
        assert_eq!(send("ana", "!cancion otra", 30_000).len(), 2);
        assert_eq!(send("ana", "!cancion tercera", 40_000), said("@ana, ya tienes 2 canciones en la cola"));
        assert_eq!(send("eva", "!cancion", 50_000), said("@eva, escribe !cancion y el título"));
        let urls: Vec<String> = brain.songs.iter().map(|s| s.url(true)).collect();
        assert_eq!(urls, ["spotify:search:Bad%20Bunny%20%26%20Tit%C3%AD", "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "spotify:search:otra"]);
        assert_eq!(brain.songs[2].url(false), "https://www.youtube.com/results?search_query=otra");
        let track = "spotify:track:4uLU6hMCjMI75M1A2tKUQC".to_string();
        assert_eq!(song_link("https://open.spotify.com/intl-es/track/4uLU6hMCjMI75M1A2tKUQC?si=1"), Some(track));
        for bad in ["https://open.spotify.com.malo.tv/track/4uLU6hMCjMI75M1A2tKUQC", "https://youtu.be/corto", "file:///c:/x.exe", "https://open.spotify.com/x/track/4uLU6hMCjMI75M1A2tKUQC"] {
            assert_eq!(song_link(bad), None, "{bad}");
        }
        // Apagadas, la orden no existe.
        s.songs = false;
        s.block_links = false;
        assert!(super::tests::send(&mut brain, &s, "eva", "!cancion hola", 90_000).is_empty());
    }

    #[test]
    fn dice_and_the_8_ball_answer_only_when_games_are_on() {
        let (mut brain, mut s) = (Brain::default(), settings());
        assert!(send(&mut brain, &s, "ana", "!dado", 1_000).is_empty());
        s.games = true;
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..200 {
            let Action::Say { text, .. } = send(&mut brain, &s, "ana", "!dado", 10_000 * (i + 1)).remove(0) else { panic!() };
            seen.insert(text.strip_prefix("@ana ha sacado un ").unwrap().chars().next().unwrap());
        }
        assert_eq!(seen.into_iter().collect::<String>(), "123456");
        assert!(matches!(&send(&mut brain, &s, "ana", "!8ball ¿ganamos?", 9_000_000)[..], [Action::Say { text, .. }] if text.starts_with("@ana, ")));
        assert!(matches!(&send(&mut brain, &s, "ana", "!8ball", 9_100_000)[..], [Action::Say { text, .. }] if text.contains("pregúntame")));
    }

    #[test]
    fn duels_move_points_only_when_accepted_in_time() {
        let (mut brain, mut s) = (Brain::default(), settings());
        (s.games, s.points) = (true, true);
        for (who, points) in [("Twitch:ana", 100), ("Kick:Luis Gil", 80), ("Twitch:eva", 10)] {
            let name = who.split_once(':').unwrap().1.into();
            brain.viewers.insert(who.into(), Viewer { name, points });
        }
        let as_luis = |brain: &mut Brain, text: &str, now| {
            let message = Incoming { platform: Platform::Kick, author: "Luis Gil", name: "Luis Gil", text, trusted: false };
            // Sin directo no se ganan puntos por hablar.
            brain.on_message(&s, message, now, false, &none)
        };
        let as_ana = |brain: &mut Brain, text: &str, now| {
            let message = Incoming { platform: Platform::Twitch, author: "ana", name: "ana", text, trusted: false };
            brain.on_message(&s, message, now, false, &none)
        };
        let total = |b: &Brain| (b.points_of("Twitch:ana"), b.points_of("Kick:Luis Gil"));
        let refused = |actions: Vec<Action>, why: &str| assert!(matches!(&actions[..], [Action::Say { text, .. }] if text.contains(why)), "{actions:?}");
        refused(as_ana(&mut brain, "!duelo", 1_000), "!duelo @nombre 50");
        refused(as_ana(&mut brain, "!duelo @ana 50", 10_000), "no encuentro");
        refused(as_ana(&mut brain, "!duelo @eva 50", 20_000), "no encuentro");
        refused(as_ana(&mut brain, "!duelo @luis gil 101", 30_000), "no te alcanza");
        // El rival está en Kick: se le avisa también allí.
        assert_eq!(as_ana(&mut brain, "!duelo @Luis Gil 80", 40_000).len(), 2);
        refused(as_ana(&mut brain, "!duelo @luis gil 10", 50_000), "ya tienes un duelo");
        assert!(as_ana(&mut brain, "!aceptar", 51_000).is_empty(), "nadie se acepta a sí mismo");
        assert!(as_luis(&mut brain, "!aceptar", 101_000).is_empty(), "ya había pasado el minuto");
        assert_eq!(total(&brain), (100, 80));
        as_ana(&mut brain, "!duelo @luis gil 80", 110_000);
        assert_eq!(as_luis(&mut brain, "!aceptar", 120_000).len(), 2);
        assert!(matches!(total(&brain), (180, 0) | (20, 160)), "{:?}", total(&brain));
        assert!(brain.dirty);
        assert!(as_luis(&mut brain, "!aceptar", 130_000).is_empty(), "no se juega dos veces");
    }

    #[test]
    fn the_donation_link_is_only_given_if_there_is_a_page() {
        let (mut brain, s) = (Brain::default(), settings());
        let message = || Incoming { platform: Platform::Twitch, author: "ana", name: "ana", text: "!donar", trusted: false };
        assert!(brain.on_message(&s, message(), 1_000, true, &none).is_empty());
        let page = |name: &str| (name == "donar").then(|| "https://don.example".to_string());
        assert_eq!(brain.on_message(&s, message(), 2_000, true, &page), said("Puedes apoyar el directo aquí: https://don.example"));
        let s = BotSettings { blocked_words: "malo".into(), block_links: true, ..settings() };
        assert!(is_allowed(&s, "¡Vamos!") && !is_allowed(&s, "eres MALO") && !is_allowed(&s, "mira bit.ly/x"));
    }

    #[test]
    fn nexara_says_what_the_stream_runs_on() {
        let (mut brain, s) = (Brain::default(), settings());
        let message = Incoming { platform: Platform::Kick, author: "ana", name: "ana", text: "!nexara", trusted: false };
        let answer = brain.on_message(&s, message, 1_000, true, &none);
        assert!(matches!(&answer[..], [Action::Say { text, .. }] if text.contains("NEXARA LIVE") && text.contains("nexara.lat")), "{answer:?}");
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
        let strict = BotSettings { caps_percent: 50, repeats: 2, ..s.clone() };
        let mut brain = Brain::default();
        let mut removed = |s: &BotSettings, text: &str, now| matches!(send(&mut brain, s, "x", text, now)[..], [Action::Remove(_)]);
        assert!(!removed(&s, "MIRA ESTO que acaba de pasar AHORA MISMO", 0));
        assert!(removed(&strict, "MIRA ESTO QUE ACABA DE PASAR ahora mismo", 100_000));
        assert!(!removed(&strict, "hey", 200_000) && removed(&strict, "hey", 201_000));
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
    fn a_raffle_can_be_closed_before_drawing_and_then_finished() {
        let (mut brain, s) = (Brain::default(), settings());
        let word = s.raffle_word.clone();
        assert!(brain.close_raffle(&[Platform::Twitch], 0).is_empty(), "no hay ninguno abierto");
        brain.open_raffle(&s, &[Platform::Twitch], 0);
        send(&mut brain, &s, "ana", &word, 1_000);
        assert_eq!(brain.close_raffle(&[Platform::Twitch, Platform::Kick], 2_000).len(), 2, "se avisa en los dos chats");
        assert!(brain.close_raffle(&[Platform::Twitch], 2_500).is_empty(), "sólo una vez");
        send(&mut brain, &s, "tarde", &word, 3_000);
        assert_eq!(brain.raffle.len(), 1, "ya no entra nadie, y quien entró sigue");
        assert!(brain.draw(0, &[], 4_000).is_some());
        brain.open_raffle(&s, &[], 5_000);
        send(&mut brain, &s, "ana", &word, 6_000);
        assert_eq!(brain.cancel_raffle(&[Platform::Twitch], 7_000).len(), 1);
        assert!(!brain.raffle.open && brain.draw(0, &[], 8_000).is_none());
        assert!(brain.cancel_raffle(&[Platform::Twitch], 9_000).is_empty());
    }

    #[test]
    fn long_replies_fit_every_chat() {
        assert_eq!(fit(Platform::YouTube, &"ñ".repeat(900)).chars().count(), 200);
        assert_eq!(fill("a {x} {y {x}", |n| (n == "x").then(|| "1".into())), "a 1 {y {x}");
        assert_eq!(fill("sin cerrar {x", |_| Some("1".into())), "sin cerrar {x");
    }
}
