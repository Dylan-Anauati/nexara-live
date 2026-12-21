//! El bot con la app: escucha los tres chats, envía y borra lo que decide
//! `crate::bot`, pone al día los datos que se pueden escribir en pantalla y
//! pinta Ajustes → Bot.

use super::activity::{Activity, Entry, Kind};
use super::chat::{Badge, Chat, Incoming, Line, Message};
use super::main_view::MainView;
use super::AppIcon;
use super::settings::{choice, footnote, group, row};
use crate::bot::{Action, Brain, CHATS, Viewer, fill};
use crate::config::{BotCommand, BotReward, BotSettings, BotTimer, Config, GoalKind, GoalStyle, Platform};
use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Cada cuántos segundos se guardan los puntos, si han cambiado.
const SAVE_EVERY: u32 = 30;

/// Lo ocurrido en el directo que se puede escribir en pantalla o en el chat.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    last: HashMap<&'static str, String>,
    followers: u64,
    subs: u64,
    /// Suscripciones regaladas.
    gifts: u64,
    /// Lo donado, por moneda.
    money: HashMap<String, f64>,
    viewers: u64,
    /// Dirección de la página de donaciones.
    donate: Option<String>,
}

impl Values {
    fn add(&mut self, entry: &Entry) {
        let name = match entry.kind {
            Kind::Follow => {
                self.followers += u64::from(entry.count);
                "ultimo_seguidor"
            }
            Kind::Subscription | Kind::Resubscription => {
                self.subs += 1;
                "ultimo_sub"
            }
            Kind::Gift => {
                self.gifts += u64::from(entry.count);
                "ultimo_regalo"
            }
            Kind::Money => {
                if let Some((amount, currency)) = &entry.money {
                    *self.money.entry(currency.to_uppercase()).or_default() += amount;
                }
                "ultima_donacion"
            }
            Kind::Raid => "ultima_raid",
            Kind::Reward => return,
        };
        if !entry.who.is_empty() {
            self.last.insert(name, entry.who.clone());
        }
    }

    /// Por dónde va una meta.
    pub fn goal(&self, style: &GoalStyle) -> f64 {
        let now = match style.counts {
            _ if !style.per_stream => 0.0,
            GoalKind::Followers => self.followers as f64,
            // Ese lo dicen las plataformas, no lo que llega.
            GoalKind::Total => 0.0,
            GoalKind::Subs => (self.subs + self.gifts) as f64,
            GoalKind::Money => self.money.get(&style.currency.trim().to_uppercase()).copied().unwrap_or(0.0),
        };
        style.reached + now
    }

    /// El valor de `{nombre}`, o `None` si no es uno de los conocidos.
    pub fn get(&self, name: &str) -> Option<String> {
        if let Some((name, goal)) = name.split_once(':') {
            let goal: u64 = goal.trim().parse().ok()?;
            return match name.trim() {
                "faltan_seguidores" => Some(goal.saturating_sub(self.followers).to_string()),
                "faltan_subs" => Some(goal.saturating_sub(self.subs).to_string()),
                _ => None,
            };
        }
        match name {
            "donar" => self.donate.clone(),
            "seguidores" => Some(self.followers.to_string()),
            "subs" => Some(self.subs.to_string()),
            "espectadores" => Some(self.viewers.to_string()),
            "ultimo_seguidor" | "ultimo_sub" | "ultimo_regalo" | "ultima_donacion" | "ultima_raid" | "cancion" => {
                Some(self.last.get(name).cloned().unwrap_or_else(|| "—".into()))
            }
            _ => None,
        }
    }

    /// Como `get`, y además lo que sólo tiene sentido en el chat: en pantalla,
    /// `{tiempo}` obligaría a repintar cada segundo.
    fn for_chat(&self, name: &str, live_secs: u64) -> Option<String> {
        (name == "tiempo").then(|| duration(live_secs)).or_else(|| self.get(name))
    }

    pub fn fill(&self, text: &str) -> String {
        fill(text, |name| self.get(name))
    }
}

fn duration(secs: u64) -> String {
    match (secs / 3600, secs / 60 % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// Cuánto suma `entry` a una meta.
pub fn counts_for(style: &GoalStyle, entry: &Entry) -> f64 {
    let mut values = Values::default();
    values.add(entry);
    values.goal(&GoalStyle { per_stream: true, reached: 0.0, ..style.clone() })
}

pub struct Bot {
    main: WeakEntity<MainView>,
    chat: Entity<Chat>,
    pub brain: Brain,
    started: Instant,
    was_live: bool,
    ticks: u32,
    _subs: [Subscription; 3],
}

/// Los puntos, junto a la configuración.
fn points_path() -> PathBuf {
    Config::path().with_file_name("puntos.json")
}

fn load_points(path: &std::path::Path) -> HashMap<String, Viewer> {
    let Ok(data) = std::fs::read(path) else { return HashMap::new() };
    serde_json::from_slice(&data).unwrap_or_else(|e| {
        // No se pisa: puede tener arreglo a mano.
        log::warn!("No se pudieron leer los puntos: {e}");
        let _ = std::fs::rename(path, path.with_extension("json.roto"));
        HashMap::new()
    })
}

fn save_points(path: &std::path::Path, viewers: &HashMap<String, Viewer>) -> std::io::Result<()> {
    let data = serde_json::to_vec(viewers).map_err(std::io::Error::other)?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, data)?;
    std::fs::rename(temp, path)
}

impl Bot {
    pub fn new(main: WeakEntity<MainView>, chat: Entity<Chat>, activity: &Entity<Activity>, cx: &mut Context<Self>) -> Self {
        let path = points_path();
        let last_save = path.clone();
        let subs = [
            cx.subscribe(&chat, |this: &mut Self, _, ev: &Incoming, cx| this.on_messages(&ev.0, cx)),
            cx.subscribe(activity, |this: &mut Self, _, entries: &Vec<Entry>, cx| {
                // Primero las que se guardan: luego se repintan todas juntas.
                if let Some(main) = this.main.upgrade() {
                    main.update(cx, |m, cx| m.add_to_goals(entries, cx));
                }
                this.update_values(cx, |values| entries.iter().for_each(|e| values.add(e)));
            }),
            // Al cerrar, lo ganado desde el último guardado.
            cx.on_release(move |this, _| {
                if this.brain.dirty {
                    let _ = save_points(&last_save, &this.brain.viewers);
                }
            }),
        ];
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut brain = Brain::default();
        brain.viewers = load_points(&path);
        let mut seed = [0; 8];
        let _ = getrandom::fill(&mut seed);
        brain.seed = u64::from_le_bytes(seed);
        Self { main, chat, brain, started: Instant::now(), was_live: false, ticks: 0, _subs: subs }
    }

    fn now(&self) -> u64 {
        // Nunca 0: es «todavía no» en los plazos.
        self.started.elapsed().as_millis() as u64 + 1
    }

    fn update_values(&self, cx: &mut App, change: impl FnOnce(&mut Values)) {
        let Some(main) = self.main.upgrade() else { return };
        let mut values = main.read(cx).values.clone();
        change(&mut values);
        if values != main.read(cx).values {
            main.update(cx, |m, cx| m.set_values(values, cx));
        }
    }

    fn on_messages(&mut self, messages: &[Message], cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let (settings, live, values) = (m.config.bot.clone(), m.engine.is_streaming(), m.values.clone());
        let live_secs = m.engine.live_secs();
        if !settings.enabled {
            return;
        }
        let now = self.now();
        for message in messages {
            let trusted = message.badges.iter().any(|badge| match badge {
                Badge::Owner | Badge::Moderator => true,
                Badge::Twitch((set, _)) => matches!(set.as_str(), "broadcaster" | "moderator" | "lead_moderator" | "vip"),
                _ => false,
            });
            let incoming = crate::bot::Incoming {
                platform: message.platform,
                author: &message.author,
                name: &message.name,
                text: &message.text,
                trusted,
            };
            let actions = self.brain.on_message(&settings, incoming, now, live, &|name| values.for_chat(name, live_secs));
            for action in actions {
                match action {
                    Action::Remove(reason) => self.remove(message, reason, cx),
                    other => self.act(other, cx),
                }
            }
        }
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let live = m.engine.is_streaming();
        let viewers = [m.viewers.twitch, m.viewers.youtube, m.viewers.kick].into_iter().flatten().sum();
        let donate = m.config.donations.url();
        let fresh = live && !self.was_live;
        self.was_live = live;
        self.update_values(cx, |values| {
            if fresh {
                (values.followers, values.subs, values.gifts) = (0, 0, 0);
                values.money.clear();
            }
            values.viewers = viewers;
            values.donate = donate;
        });
        let m = main.read(cx);
        let (settings, values, live_secs) = (m.config.bot.clone(), m.values.clone(), m.engine.live_secs());
        let open = self.open_chats(cx);
        let actions = self.brain.tick(&settings, &open, self.now(), live, &|name| values.for_chat(name, live_secs));
        actions.into_iter().for_each(|a| self.act(a, cx));
        self.ticks += 1;
        if self.ticks.is_multiple_of(SAVE_EVERY) && std::mem::take(&mut self.brain.dirty) {
            let viewers = self.brain.viewers.clone();
            let path = points_path();
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = save_points(&path, &viewers) {
                        log::warn!("No se pudieron guardar los puntos: {e}");
                    }
                })
                .detach();
        }
    }

    /// Los chats en los que se puede escribir ahora.
    fn open_chats(&self, cx: &App) -> Vec<Platform> {
        let Some(main) = self.main.upgrade() else { return Vec::new() };
        let m = main.read(cx);
        CHATS
            .into_iter()
            .filter(|platform| match platform {
                Platform::Twitch => m.twitch.read(cx).can_write(),
                Platform::YouTube => m.youtube.read(cx).is_live(),
                _ => m.kick_account.read(cx).can_write(),
            })
            .collect()
    }

    /// Escribe en el chat de `platform`, esté encendido el bot o no.
    pub fn announce(&mut self, platform: Platform, text: &str, cx: &mut Context<Self>) {
        if self.open_chats(cx).contains(&platform) {
            let action = self.brain.announce(platform, text, self.now());
            self.act(action, cx);
        }
    }

    /// Los que más puntos tienen.
    pub fn richest(&self, count: usize) -> Vec<(String, u64)> {
        let mut all: Vec<_> = self.brain.viewers.values().map(|v| (v.name.clone(), v.points)).collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all.truncate(count);
        all
    }

    fn act(&self, action: Action, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        match action {
            Action::Say { platform, text } => {
                let m = main.read(cx);
                let (twitch, youtube, kick) = (m.twitch.clone(), m.youtube.clone(), m.kick_account.clone());
                // Como texto, nunca como comando: una respuesta no puede expulsar a nadie.
                match platform {
                    Platform::Twitch => twitch.update(cx, |t, cx| t.say(&text, cx)),
                    Platform::YouTube => youtube.update(cx, |y, cx| y.is_live() && y.send_message(&text, cx)),
                    _ => kick.update(cx, |k, cx| k.send_message(&text, cx)),
                };
            }
            Action::Tell(text) => self.chat.update(cx, |c, cx| c.push(Line::Notice(format!("Bot · {text}")), cx)),
            Action::Remove(_) => {}
        }
    }

    /// Quita un mensaje del chat en pantalla y, donde se puede, de la plataforma.
    fn remove(&self, message: &Message, reason: &str, cx: &mut Context<Self>) {
        let (platform, id) = (message.platform, message.id.clone());
        let (name, place) = (&message.name, platform.label());
        let notice = trf!(
            "Bot · {place}: borrado un mensaje de {name} ({reason})",
            "Bot · {place}: removed a message from {name} ({reason})"
        );
        self.chat.update(cx, |c, cx| {
            c.mark_deleted(|m| m.platform == platform && m.id == id, cx);
            c.push(Line::Notice(notice), cx);
        });
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let (twitch, youtube) = (m.twitch.clone(), m.youtube.clone());
        match platform {
            Platform::Twitch => twitch.update(cx, |t, cx| t.delete_message(id, cx)),
            Platform::YouTube => youtube.update(cx, |y, cx| y.delete_message(id, cx)),
            // Kick: NEXARA no tiene permiso de moderación.
            _ => {}
        }
    }

    /// Abre una canción de la cola, que sale de ella, y la deja en `{cancion}`.
    pub fn play_song(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let Some(ix) = self.brain.songs.iter().position(|s| s.id == id) else { return };
        let Some(song) = self.brain.songs.remove(ix) else { return };
        let spotify = main.read(cx).config.audio.music_apps.iter().any(|a| a.to_lowercase().contains("spotify"));
        cx.open_url(&song.url(spotify));
        // Un enlace en pantalla no dice nada: quién la pidió, sí.
        let shown = if song.text.contains("://") { trf!("pedida por {}", "requested by {}", song.name) } else { song.text };
        self.update_values(cx, |values| drop(values.last.insert("cancion", shown)));
        cx.notify();
    }

    pub fn drop_song(&mut self, id: u64, cx: &mut Context<Self>) {
        self.brain.songs.retain(|s| s.id != id);
        cx.notify();
    }

    pub fn open_raffle(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let settings = main.read(cx).config.bot.clone();
        let open = self.open_chats(cx);
        let actions = self.brain.open_raffle(&settings, &open, self.now());
        actions.into_iter().for_each(|a| self.act(a, cx));
        cx.notify();
    }

    pub fn close_raffle(&mut self, cx: &mut Context<Self>) {
        let open = self.open_chats(cx);
        let actions = self.brain.close_raffle(&open, self.now());
        actions.into_iter().for_each(|a| self.act(a, cx));
        cx.notify();
    }

    pub fn cancel_raffle(&mut self, cx: &mut Context<Self>) {
        let open = self.open_chats(cx);
        let actions = self.brain.cancel_raffle(&open, self.now());
        actions.into_iter().for_each(|a| self.act(a, cx));
        cx.notify();
    }

    pub fn draw_raffle(&mut self, cx: &mut Context<Self>) {
        let mut random = [0; 8];
        if getrandom::fill(&mut random).is_err() {
            return;
        }
        let open = self.open_chats(cx);
        if let Some(actions) = self.brain.draw(u64::from_le_bytes(random), &open, self.now()) {
            actions.into_iter().for_each(|a| self.act(a, cx));
        }
        cx.notify();
    }
}

type Fields = [Entity<InputState>; 2];

/// Cada lista que se puede rellenar a mano.
#[derive(Clone, Copy, Debug, PartialEq)]
enum List {
    Commands,
    Timers,
    Rewards,
}

impl List {
    fn add(self, s: &mut BotSettings, a: String, b: String) -> bool {
        match self {
            Self::Commands => add_command(s, a, b),
            Self::Timers => add_timer(s, a, b),
            Self::Rewards => add_reward(s, a, b),
        }
    }

    fn remove(self, s: &mut BotSettings, ix: usize) {
        match self {
            Self::Commands => drop(s.commands.remove(ix)),
            Self::Timers => drop(s.timers.remove(ix)),
            Self::Rewards => drop(s.rewards.remove(ix)),
        }
    }

    /// Lo que va en sus dos campos, si sigue ahí.
    fn values(self, s: &BotSettings, ix: usize) -> Option<[String; 2]> {
        match self {
            Self::Commands => s.commands.get(ix).map(|c| [c.name.clone(), c.reply.clone()]),
            Self::Timers => s.timers.get(ix).map(|t| [t.minutes.to_string(), t.text.clone()]),
            Self::Rewards => s.rewards.get(ix).map(|r| [r.name.clone(), r.cost.to_string()]),
        }
    }

    /// Cambia el de `ix` sin moverlo de su sitio. Si lo nuevo no vale, no toca nada.
    fn replace(self, s: &mut BotSettings, ix: usize, a: String, b: String) -> bool {
        let before = s.clone();
        if self.values(s, ix).is_some() {
            self.remove(s, ix);
        }
        if !self.add(s, a, b) {
            *s = before;
            return false;
        }
        // Se agrega al final: vuelve a su sitio.
        fn back<T>(list: &mut [T], ix: usize) {
            if let Some(tail) = list.get_mut(ix..) {
                tail.rotate_right(tail.len().min(1));
            }
        }
        match self {
            Self::Commands => back(&mut s.commands, ix),
            Self::Timers => back(&mut s.timers, ix),
            Self::Rewards => back(&mut s.rewards, ix),
        }
        true
    }
}

/// Ajustes → Bot.
pub struct BotForm {
    main: Entity<MainView>,
    command: Fields,
    timer: Fields,
    reward: Fields,
    /// Lo que se está cambiando, en los campos de su lista.
    editing: Option<(List, usize)>,
    blocked: Entity<InputState>,
    word: Entity<InputState>,
    _subs: Vec<Subscription>,
}

impl BotForm {
    pub fn new(main: Entity<MainView>, bot: &Entity<Bot>, saved: BotSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |value: String, placeholder: &'static str| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder))
        };
        let command = [
            input(String::new(), tr("redes", "socials")),
            input(String::new(), tr("{usuario}, sígueme en Instagram: …", "{usuario}, follow me on Instagram: …")),
        ];
        let timer = [
            input("15".into(), "15"),
            input(String::new(), tr("¡Sígueme para no perderte el próximo directo!", "Follow so you don't miss the next stream!")),
        ];
        let reward = [input(String::new(), tr("Elegir mapa", "Pick the map")), input(String::new(), "500")];
        let blocked = input(saved.blocked_words, tr("separadas por comas", "separated by commas"));
        let word = input(saved.raffle_word, "!participar");
        let mut subs = vec![cx.observe(&main, |_, _, cx| cx.notify()), cx.observe(bot, |_, _, cx| cx.notify())];
        let fields: [(&Entity<InputState>, fn(&mut BotSettings, String)); 2] = [
            (&blocked, |s, v| s.blocked_words = v),
            (&word, |s, v| {
                // Una sola palabra: se compara con la primera del mensaje.
                if !v.is_empty() && !v.contains(char::is_whitespace) {
                    s.raffle_word = v;
                }
            }),
        ];
        for (state, set) in fields {
            subs.push(cx.subscribe(state, move |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let value = state.read(cx).value().trim().to_string();
                    this.change(cx, |s| set(s, value));
                }
            }));
        }
        Self { main, command, timer, reward, editing: None, blocked, word, _subs: subs }
    }

    fn change(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut BotSettings)) {
        self.main.update(cx, |m, cx| {
            change(&mut m.config.bot);
            m.settings_changed(cx);
        });
    }

    fn switch(&self, id: &'static str, value: bool, set: fn(&mut BotSettings, bool), cx: &Context<Self>) -> Switch {
        Switch::new(id).checked(value).on_change(cx.listener(move |this, on: &bool, _, cx| {
            let on = *on;
            this.change(cx, |s| set(s, on))
        }))
    }

    fn fields(&self, list: List) -> &Fields {
        match list {
            List::Commands => &self.command,
            List::Timers => &self.timer,
            List::Rewards => &self.reward,
        }
    }

    fn set_fields(&self, list: List, values: [String; 2], window: &mut Window, cx: &mut Context<Self>) {
        for (field, value) in self.fields(list).iter().zip(values) {
            field.update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }

    /// Pasa uno a los campos para cambiarlo.
    fn edit(&mut self, list: List, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(values) = list.values(&self.main.read(cx).config.bot, ix) else { return };
        self.stop_editing(window, cx);
        self.editing = Some((list, ix));
        self.set_fields(list, values, window, cx);
        self.fields(list)[1].update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((list, _)) = self.editing.take() {
            self.set_fields(list, Default::default(), window, cx);
            cx.notify();
        }
    }

    /// Agrega lo escrito en los campos de `list`, o guarda el que se estaba cambiando.
    fn save(&mut self, list: List, window: &mut Window, cx: &mut Context<Self>) {
        let [a, b] = self.fields(list).each_ref().map(|f| f.read(cx).value().trim().to_string());
        let editing = self.editing.filter(|(l, _)| *l == list).map(|(_, ix)| ix);
        let mut saved = false;
        self.change(cx, |s| {
            saved = match editing {
                Some(ix) => list.replace(s, ix, a, b),
                None => list.add(s, a, b),
            }
        });
        if saved {
            if editing.is_some() {
                self.editing = None;
            }
            self.set_fields(list, Default::default(), window, cx);
            cx.notify();
        }
    }

    /// Fila de algo ya añadido, con sus botones de cambiar y quitar.
    fn item(&self, list: List, id: (&'static str, usize), title: String, hint: String, cx: &Context<Self>) -> AnyElement {
        let ix = id.1;
        let editing = self.editing == Some((list, ix));
        h_flex()
            .px_4()
            .py_2()
            .gap_3()
            .when(editing, |el| el.bg(super::palette::row_selected()))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_medium().child(title))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(hint)),
            )
            .child(
                h_flex()
                    .child(
                        div().debug_selector(|| format!("{}-edit-{ix}", id.0)).child(
                            Button::new((id.0, ix + 100_000))
                                .ghost()
                                .small()
                                .icon(AppIcon::Pencil.icon())
                                .tooltip(tr("Cambiar", "Edit"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.edit(list, ix, window, cx))),
                        ),
                    )
                    .child(
                        Button::new(id).ghost().small().icon(IconName::Close).tooltip(tr("Quitar", "Remove")).on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                // Los demás cambian de número.
                                if this.editing.is_some_and(|(l, _)| l == list) {
                                    this.stop_editing(window, cx);
                                }
                                this.change(cx, |s| {
                                    if list.values(s, ix).is_some() {
                                        list.remove(s, ix);
                                    }
                                });
                            },
                        )),
                    ),
            )
            .into_any_element()
    }

    /// Los dos campos para añadir algo; con `None`, el que ocupa lo que sobra.
    fn adder(&self, id: &'static str, widths: [Option<f32>; 2], list: List, cx: &Context<Self>) -> AnyElement {
        let editing = self.editing.is_some_and(|(l, _)| l == list);
        h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .children(self.fields(list).iter().zip(widths).map(|(input, width)| {
                let field = match width {
                    Some(width) => div().w(px(width)).flex_none(),
                    None => div().flex_1().min_w_0(),
                };
                field.child(Input::new(input).small())
            }))
            .child(
                div().debug_selector(move || id.into()).child(
                    Button::new(id)
                        .small()
                        .map(|b| {
                            if editing {
                                b.primary().icon(IconName::Check).label(tr("Guardar", "Save"))
                            } else {
                                b.outline().icon(IconName::Plus).label(tr("Agregar", "Add"))
                            }
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.save(list, window, cx))),
                ),
            )
            .when(editing, |el| {
                el.child(
                    Button::new((id, 1usize))
                        .ghost()
                        .small()
                        .label(tr("Cancelar", "Cancel"))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.stop_editing(window, cx))),
                )
            })
            .into_any_element()
    }
}

fn add_command(s: &mut BotSettings, name: String, reply: String) -> bool {
    let name = name.trim_start_matches('!').to_lowercase();
    if name.is_empty() || name.contains(char::is_whitespace) || reply.is_empty() {
        return false;
    }
    // Con el mismo nombre, se cambia su respuesta.
    s.commands.retain(|c| c.name != name);
    s.commands.push(BotCommand { name, reply });
    true
}

fn add_timer(s: &mut BotSettings, minutes: String, text: String) -> bool {
    let Ok(minutes @ 1..=1440) = minutes.parse() else { return false };
    if text.is_empty() {
        return false;
    }
    s.timers.retain(|t| t.text != text);
    s.timers.push(BotTimer { text, minutes });
    true
}

fn add_reward(s: &mut BotSettings, name: String, cost: String) -> bool {
    let Ok(cost @ 1..) = cost.parse() else { return false };
    if name.is_empty() {
        return false;
    }
    s.rewards.retain(|r| !r.name.eq_ignore_ascii_case(&name));
    s.rewards.push(BotReward { name, cost });
    true
}

impl Render for BotForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.main.read(cx);
        let (s, bot) = (m.config.bot.clone(), m.bot.clone());
        let raffle = &bot.read(cx).brain.raffle;
        let (raffle_open, entries) = (raffle.open, raffle.len());
        let mut commands: Vec<AnyElement> = Vec::new();
        for (ix, c) in s.commands.iter().enumerate() {
            commands.push(self.item(List::Commands, ("bot-command", ix), format!("!{}", c.name), c.reply.clone(), cx));
        }
        commands.push(self.adder("bot-command-add", [Some(130.), None], List::Commands, cx));
        let mut timers: Vec<AnyElement> = Vec::new();
        for (ix, t) in s.timers.iter().enumerate() {
            let title = trf!("Cada {} min", "Every {} min", t.minutes);
            timers.push(self.item(List::Timers, ("bot-timer", ix), title, t.text.clone(), cx));
        }
        timers.push(self.adder("bot-timer-add", [Some(60.), None], List::Timers, cx));
        let mut points = vec![
            row(
                tr("Dar puntos por hablar", "Give points for chatting"),
                Some(tr(
                    "Cada minuto, a quien escriba durante el directo. Se consultan con !puntos y !top.",
                    "Every minute, to anyone who writes during the stream. Checked with !points and !top.",
                )),
                self.switch("bot-points", s.points, |s, on| s.points = on, cx),
                cx,
            )
            .into_any_element(),
        ];
        if s.points {
            let amounts = [1u64, 5, 10, 20, 50, 100].map(|n| (n.to_string(), n)).to_vec();
            let pick = choice("bot-points-each", &self.main, amounts, s.points_each, false, |m, n, cx| {
                m.config.bot.points_each = n;
                m.settings_changed(cx);
            });
            points.push(row(tr("Puntos por minuto", "Points per minute"), None, pick, cx).into_any_element());
            for (ix, r) in s.rewards.iter().enumerate() {
                let hint = trf!("{} puntos", "{} points", r.cost);
                points.push(self.item(List::Rewards, ("bot-reward", ix), r.name.clone(), hint, cx));
            }
            points.push(self.adder("bot-reward-add", [None, Some(90.)], List::Rewards, cx));
        }
        points.push(
            row(
                tr("Juegos", "Games"),
                Some(tr(
                    "!dado, !8ball y, con los puntos encendidos, !duelo @nombre 50: el rival tiene un minuto para escribir !aceptar.",
                    "!dice, !8ball and, with points on, !duel @name 50: the rival has a minute to type !accept.",
                )),
                self.switch("bot-games", s.games, |s, on| s.games = on, cx),
                cx,
            )
            .into_any_element(),
        );
        let mut songs = vec![
            row(
                tr("Aceptar peticiones", "Accept requests"),
                Some(tr(
                    "Se piden con !cancion y el título, o un enlace de Spotify o YouTube. !cola enseña las siguientes.",
                    "Viewers type !song and the title, or a Spotify or YouTube link. !queue shows what's next.",
                )),
                self.switch("bot-songs", s.songs, |s, on| s.songs = on, cx),
                cx,
            )
            .into_any_element(),
        ];
        for song in &bot.read(cx).brain.songs {
            let (id, play, remove) = (song.id, bot.clone(), bot.clone());
            let buttons = h_flex()
                .gap_2()
                .child(
                    Button::new(("bot-song-open", id))
                        .outline()
                        .small()
                        .icon(IconName::ExternalLink)
                        .label(tr("Abrir", "Open"))
                        .on_click(move |_, _, cx| play.update(cx, |b, cx| b.play_song(id, cx))),
                )
                .child(
                    Button::new(("bot-song-drop", id))
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .tooltip(tr("Quitar", "Remove"))
                        .on_click(move |_, _, cx| remove.update(cx, |b, cx| b.drop_song(id, cx))),
                );
            let texts = v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().font_medium().truncate().child(song.text.clone()))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(song.name.clone()));
            songs.push(h_flex().px_4().py_2().gap_3().child(texts).child(buttons).into_any_element());
        }
        let title = match (raffle_open, entries) {
            (true, n) => trf!("Abierto · {n} participantes", "Open · {n} entries"),
            (false, 0) => tr("Ningún sorteo abierto", "No giveaway open").to_string(),
            (false, n) => trf!("Cerrado · quedan {n} participantes", "Closed · {n} entries left"),
        };
        let (first_bot, cancel_bot, draw_bot) = (bot.clone(), bot.clone(), bot);
        let raffle = h_flex()
            .gap_2()
            .child(
                Button::new("bot-raffle-open")
                    .outline()
                    .small()
                    .label(if raffle_open { tr("Cerrar", "Close") } else { tr("Abrir sorteo", "Open giveaway") })
                    .when(raffle_open, |b| {
                        b.tooltip(tr("Ya no entra nadie más; luego puedes sacar al ganador", "Nobody else can enter; you can draw the winner later"))
                    })
                    .disabled(!s.enabled && !raffle_open)
                    .on_click(move |_, _, cx| {
                        first_bot.update(cx, |b, cx| if raffle_open { b.close_raffle(cx) } else { b.open_raffle(cx) })
                    }),
            )
            .when(raffle_open || entries > 0, |el| {
                el.child(
                    Button::new("bot-raffle-cancel")
                        .outline()
                        .small()
                        .label(if raffle_open { tr("Cancelar", "Cancel") } else { tr("Terminar", "Finish") })
                        .tooltip(tr("Borra la lista de participantes, sin ganador", "Clears the list of entries, with no winner"))
                        .on_click(move |_, _, cx| cancel_bot.update(cx, |b, cx| b.cancel_raffle(cx))),
                )
            })
            .child(
                Button::new("bot-raffle-draw")
                    .primary()
                    .small()
                    .label(tr("Sacar ganador", "Draw winner"))
                    .disabled(!s.enabled || entries == 0)
                    .on_click(move |_, _, cx| draw_bot.update(cx, |b, cx| b.draw_raffle(cx))),
            );
        let section = |group: AnyElement, note: &'static str, cx: &App| v_flex().gap_2().child(group).child(footnote(note, cx));
        v_flex()
            .gap_6()
            .child(section(
                group(
                    tr("Bot del chat", "Chat bot"),
                    [row(
                        tr("Activar el bot", "Turn on the bot"),
                        Some(tr(
                            "Escribe en los chats de Twitch, YouTube y Kick con tu propia cuenta.",
                            "Writes in your Twitch, YouTube and Kick chats with your own account.",
                        )),
                        self.switch("bot-enabled", s.enabled, |s, on| s.enabled = on, cx),
                        cx,
                    )],
                    cx,
                )
                .into_any_element(),
                tr(
                    "Si ya usas el bot de StreamElements, no repitas aquí los mismos comandos: contestarían los dos. En YouTube cada mensaje gasta del cupo diario de tu cuenta de Google.",
                    "If you already use the StreamElements bot, don't repeat the same commands here: both would answer. On YouTube every message uses up your Google account's daily quota.",
                ),
                cx,
            ))
            .child(section(
                group(tr("Comandos", "Commands"), commands, cx).into_any_element(),
                tr(
                    "Escribe el nombre sin «!». En la respuesta puedes poner {usuario}, {donar} (el enlace de tu página de donaciones), {tiempo} (lo que llevas en directo), {espectadores}, {seguidores}, {ultimo_seguidor} o {ultimo_sub}. !comandos enseña la lista.",
                    "Type the name without \"!\". Replies can use {usuario}, {donar} (the link to your donation page), {tiempo} (how long you've been live), {espectadores}, {seguidores}, {ultimo_seguidor} or {ultimo_sub}. !commands shows the list.",
                ),
                cx,
            ))
            .child(section(
                group(tr("Mensajes automáticos", "Timed messages"), timers, cx).into_any_element(),
                tr(
                    "Los minutos y el mensaje. Sólo durante el directo, y si se ha escrito algo desde el anterior.",
                    "The minutes and the message. Only while live, and if people have chatted since the last one.",
                ),
                cx,
            ))
            .child(section(
                group(
                    tr("Filtro de spam", "Spam filter"),
                    [
                        row(tr("Enlaces", "Links"), None, self.switch("bot-links", s.block_links, |s, on| s.block_links = on, cx), cx),
                        row(
                            tr("Mensajes en mayúsculas", "Messages in all caps"),
                            None,
                            h_flex()
                                .gap_3()
                                .when(s.block_caps, |el| {
                                    let parts = [50u32, 60, 70, 80, 90, 100]
                                        .map(|n| (if n == 100 { tr("Enteros", "All of it").to_string() } else { trf!("Desde el {n} %", "From {n}%") }, n));
                                    el.child(choice("bot-caps-percent", &self.main, parts.to_vec(), s.caps_percent, false, |m, n, cx| {
                                        m.config.bot.caps_percent = n;
                                        m.settings_changed(cx);
                                    }))
                                })
                                .child(self.switch("bot-caps", s.block_caps, |s, on| s.block_caps = on, cx)),
                            cx,
                        ),
                        row(
                            tr("El mismo mensaje varias veces", "The same message several times"),
                            Some(tr("En menos de medio minuto.", "Within half a minute.")),
                            h_flex()
                                .gap_3()
                                .when(s.block_repeats, |el| {
                                    let times = [2u32, 3, 4, 5].map(|n| (trf!("A la {n}.ª vez", "After {n} times"), n));
                                    el.child(choice("bot-repeats-count", &self.main, times.to_vec(), s.repeats, false, |m, n, cx| {
                                        m.config.bot.repeats = n;
                                        m.settings_changed(cx);
                                    }))
                                })
                                .child(self.switch("bot-repeats", s.block_repeats, |s, on| s.block_repeats = on, cx)),
                            cx,
                        ),
                        row(
                            tr("Palabras prohibidas", "Blocked words"),
                            None,
                            div().w(px(320.)).child(Input::new(&self.blocked).small()),
                            cx,
                        ),
                    ],
                    cx,
                )
                .into_any_element(),
                tr(
                    "No afecta a moderadores ni VIP. En Twitch y YouTube borra el mensaje; en Kick sólo lo quita de NEXARA y de tu directo.",
                    "Doesn't affect moderators or VIPs. On Twitch and YouTube it deletes the message; on Kick it's only removed from NEXARA and your stream.",
                ),
                cx,
            ))
            .child(section(
                group(tr("Puntos y premios", "Points and rewards"), points, cx).into_any_element(),
                tr(
                    "Cada premio, con su nombre y lo que cuesta. Se piden con «!canjear» y el nombre, y te llega el aviso al chat de NEXARA.",
                    "Each reward with its name and cost. Viewers ask with \"!redeem\" and the name, and you get a notice in NEXARA's chat.",
                ),
                cx,
            ))
            .child(section(
                group(tr("Canciones", "Songs"), songs, cx).into_any_element(),
                tr(
                    "Nada suena solo: «Abrir» la busca en Spotify si es tu programa de música (Ajustes → Audio); si no, en YouTube. Con {cancion} en una fuente Texto sale la última que abriste.",
                    "Nothing plays by itself: \"Open\" looks it up in Spotify if that's your music app (Settings → Audio), otherwise on YouTube. {cancion} in a Text source shows the last one you opened.",
                ),
                cx,
            ))
            .child(group(
                tr("Sorteo", "Giveaway"),
                [
                    row(
                        tr("Palabra para participar", "Word to enter"),
                        None,
                        div().w(px(160.)).child(Input::new(&self.word).small()),
                        cx,
                    )
                    .into_any_element(),
                    row(title, None, raffle, cx).into_any_element(),
                ],
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    // Sin `super::*`: traería el `#[test]` de GPUI.
    use super::{Entry, Kind, List, Values, add_command, add_reward, add_timer, counts_for, load_points, save_points};
    use crate::bot::Viewer;
    use crate::config::{BotCommand, BotSettings, GoalKind, GoalStyle, Platform};
    use std::collections::HashMap;

    #[test]
    fn goals_count_down_with_each_follower() {
        let mut values = Values::default();
        assert_eq!(values.fill("Faltan {faltan_seguidores:12} · {ultimo_seguidor}"), "Faltan 12 · —");
        for who in ["ana", "luis"] {
            values.add(&Entry::follow(Platform::Kick, who.into()));
        }
        assert_eq!(values.fill("Faltan {faltan_seguidores:12} · {ultimo_seguidor}"), "Faltan 10 · luis");
        assert_eq!(values.fill("{faltan_seguidores: 1} {faltan_subs:x} {nada}"), "0 {faltan_subs:x} {nada}");
    }

    #[test]
    fn goals_count_followers_gifts_and_one_currency() {
        let entry = |kind, count, money: Option<(f64, &str)>| Entry {
            kind,
            count,
            money: money.map(|(n, c)| (n, c.to_string())),
            ..Entry::follow(Platform::Twitch, "ana".into())
        };
        let mut values = Values::default();
        for e in [
            entry(Kind::Follow, 3, None),
            entry(Kind::Subscription, 1, None),
            entry(Kind::Gift, 5, None),
            entry(Kind::Money, 1, Some((1500.5, "ARS"))),
            entry(Kind::Money, 1, Some((100.0, "Bits"))),
        ] {
            values.add(&e);
        }
        let style = |counts, currency: &str| GoalStyle { counts, currency: currency.into(), reached: 10.0, ..GoalStyle::default() };
        assert_eq!(values.goal(&style(GoalKind::Followers, "")), 13.0);
        assert_eq!(values.goal(&style(GoalKind::Subs, "")), 16.0);
        assert_eq!(values.goal(&style(GoalKind::Money, "ars")), 1510.5);
        assert_eq!(values.goal(&style(GoalKind::Money, "bits")), 110.0);
        assert_eq!(values.goal(&style(GoalKind::Money, "USD")), 10.0);
        let kept = GoalStyle { per_stream: false, ..style(GoalKind::Subs, "") };
        assert_eq!(values.goal(&kept), 10.0, "la que sigue ya lo lleva sumado");
        assert_eq!(counts_for(&kept, &entry(Kind::Gift, 5, None)), 5.0);
    }

    #[test]
    fn only_valid_entries_are_added() {
        let mut s = BotSettings::default();
        assert!(add_command(&mut s, "!Redes".into(), "a".into()) && add_command(&mut s, "redes".into(), "b".into()));
        assert_eq!(s.commands, [BotCommand { name: "redes".into(), reply: "b".into() }]);
        assert!(!add_command(&mut s, "dos palabras".into(), "a".into()) && !add_command(&mut s, "x".into(), String::new()));
        assert!(!add_timer(&mut s, "0".into(), "a".into()) && add_timer(&mut s, "5".into(), "a".into()));
        assert!(!add_reward(&mut s, "a".into(), "gratis".into()) && add_reward(&mut s, "a".into(), "5".into()));
    }

    #[test]
    fn editing_keeps_the_place_and_never_loses_one() {
        let mut s = BotSettings::default();
        for name in ["a", "b", "c"] {
            add_command(&mut s, name.into(), name.into());
        }
        let names = |s: &BotSettings| s.commands.iter().map(|c| format!("{}={}", c.name, c.reply)).collect::<Vec<_>>();
        assert!(List::Commands.replace(&mut s, 0, "z".into(), "1".into()));
        assert_eq!(names(&s), ["z=1", "b=b", "c=c"]);
        assert!(!List::Commands.replace(&mut s, 1, "dos palabras".into(), "1".into()));
        assert_eq!(names(&s), ["z=1", "b=b", "c=c"], "si no vale, sigue el de antes");
        assert!(List::Commands.replace(&mut s, 2, "z".into(), "2".into()));
        assert_eq!(names(&s), ["b=b", "z=2"], "con el nombre de otro, lo sustituye");
        assert!(List::Commands.replace(&mut s, 9, "n".into(), "3".into()), "si ya no está, se agrega");
    }

    #[test]
    fn points_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("puntos.json");
        let viewers = HashMap::from([("Kick:1".to_string(), Viewer { name: "ana".into(), points: 40 })]);
        save_points(&path, &viewers).unwrap();
        assert_eq!(load_points(&path), viewers);
        std::fs::write(&path, "{roto").unwrap();
        assert!(load_points(&path).is_empty());
        assert!(path.with_extension("json.roto").exists(), "el archivo dañado se conserva");
    }
}
