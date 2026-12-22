//! Las herramientas de Twitch del directo: clips, pausas publicitarias,
//! encuestas, predicciones y canjes de puntos del canal.

use super::activity::{Activity, Entry, Kind};
use super::main_view::MainView;
use super::palette;
use super::twitch::blocking;
use crate::config::{MouseAction, Platform, RewardAction, TwitchReward};
use crate::engine::chime::Cue;
use crate::i18n::tr;
use crate::twitch::api::Client;
use crate::twitch::events;
use crate::twitch::live::{self, Ads, Clip, Redemption, Reward, Vote};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Cada cuánto se pregunta por los anuncios en directo.
const ADS_EVERY: Duration = Duration::from_secs(60);
/// Y por los votos, mientras se vota.
const VOTES_EVERY: Duration = Duration::from_secs(4);
/// Con cuánto se avisa de una pausa publicitaria.
const AD_WARNING: i64 = 60;
/// Clips que se recuerdan en la sesión.
const MAX_CLIPS: usize = 20;
/// Lo que puede durar una votación, en segundos.
const DURATIONS: [u32; 5] = [60, 120, 300, 600, 1800];

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// «4:05».
fn clock(secs: i64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Busy {
    Clip,
    Snooze,
    Poll,
    Prediction,
    Rewards,
}

pub struct TwitchLive {
    main: WeakEntity<MainView>,
    activity: Entity<Activity>,
    /// El id del canal conectado; `None` sin sesión o sin los permisos.
    who: Option<String>,
    events: Option<(events::Handle, Task<()>)>,
    /// Por qué Twitch no deja escuchar los canjes.
    refused: Option<String>,
    ads: Ads,
    ads_asked: Option<Instant>,
    /// La pausa de la que ya se avisó.
    warned: Option<i64>,
    poll: Option<Vote>,
    prediction: Option<Vote>,
    votes_asked: Option<Instant>,
    rewards: Option<Vec<Reward>>,
    clips: Vec<(String, Clip)>,
    busy: Vec<Busy>,
    error: Option<String>,
    /// Lo que se lee en voz alta, de uno en uno.
    voice: async_channel::Sender<Cue>,
}

impl TwitchLive {
    pub fn new(main: WeakEntity<MainView>, activity: Entity<Activity>, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (voice, queue) = async_channel::bounded::<Cue>(30);
        cx.spawn(async move |this, cx| {
            while let Ok(cue) = queue.recv().await {
                let mixer = this.update(cx, |this, cx| this.main.upgrade().map(|m| m.read(cx).engine.mixer().clone()));
                let Ok(mixer) = mixer else { break };
                let length = cx.background_executor().spawn(async move { cue.play(mixer) }).await;
                cx.background_executor().timer(length + Duration::from_millis(300)).await;
            }
        })
        .detach();
        Self {
            main,
            activity,
            who: None,
            events: None,
            refused: None,
            ads: Ads::default(),
            ads_asked: None,
            warned: None,
            poll: None,
            prediction: None,
            votes_asked: None,
            rewards: None,
            clips: Vec::new(),
            busy: Vec::new(),
            error: None,
            voice,
        }
    }

    /// La sesión de Twitch, si tiene todos los permisos.
    fn session(&self, cx: &App) -> Option<(Arc<Client>, String)> {
        let main = self.main.upgrade()?;
        let twitch = main.read(cx).twitch.read(cx);
        if twitch.expired || twitch.missing_scopes {
            return None;
        }
        Some((twitch.client()?, twitch.user.as_ref()?.id.clone()))
    }

    pub fn is_ready(&self) -> bool {
        self.who.is_some()
    }

    fn is_streaming(&self, cx: &App) -> bool {
        self.main.upgrade().is_some_and(|m| m.read(cx).engine.is_streaming())
    }

    /// La próxima pausa publicitaria, en segundos.
    pub fn next_ad(&self) -> Option<i64> {
        self.ads.left(now())
    }

    pub fn can_snooze(&self) -> bool {
        self.ads.snoozes > 0 && !self.busy.contains(&Busy::Snooze)
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let who = self.session(cx).map(|(_, me)| me);
        if who != self.who {
            self.connect(who, cx);
        }
        if self.who.is_none() {
            return;
        }
        let due = |asked: Option<Instant>, every: Duration| asked.is_none_or(|at| at.elapsed() >= every);
        if !self.is_streaming(cx) {
            self.ads = Ads::default();
            self.ads_asked = None;
        } else {
            if due(self.ads_asked, ADS_EVERY) {
                self.load_ads(cx);
            }
            self.warn_of_ad(cx);
        }
        let voting = |v: &Option<Vote>| v.as_ref().is_some_and(|v| v.is_open());
        if (voting(&self.poll) || voting(&self.prediction)) && due(self.votes_asked, VOTES_EVERY) {
            self.load_votes(cx);
        }
        // Las cuentas atrás del diálogo.
        if self.next_ad().is_some() || voting(&self.poll) || voting(&self.prediction) {
            cx.notify();
        }
    }

    /// Cambia de cuenta: lo de la anterior se olvida.
    fn connect(&mut self, who: Option<String>, cx: &mut Context<Self>) {
        self.who = who;
        (self.events, self.refused, self.error) = (None, None, None);
        (self.poll, self.prediction, self.rewards) = (None, None, None);
        (self.ads, self.ads_asked, self.votes_asked) = (Ads::default(), None, None);
        self.clips.clear();
        self.busy.clear();
        cx.notify();
        // Los tests no usan la red.
        let Some((client, me)) = self.session(cx).filter(|_| !cfg!(test)) else { return };
        let (tx, rx) = async_channel::bounded(100);
        let handle = events::connect(client, me, tx);
        let task = cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() {
                    break;
                }
            }
        });
        self.events = Some((handle, task));
    }

    pub(super) fn on_event(&mut self, event: events::Event, cx: &mut Context<Self>) {
        match event {
            events::Event::Listening => self.refused = None,
            events::Event::Refused(reason) => {
                log::warn!("Twitch no deja escuchar los canjes: {reason}");
                self.refused = Some(reason);
            }
            events::Event::Redeemed(redemption) => self.redeemed(redemption, cx),
        }
        cx.notify();
    }

    /// Lo apunta en «Actividad» y hace lo elegido para ese canje.
    fn redeemed(&mut self, r: Redemption, cx: &mut Context<Self>) {
        let entry = Entry {
            platform: Platform::Twitch,
            kind: Kind::Reward,
            count: 1,
            money: None,
            who: r.who.clone(),
            what: trf!("Canjeó «{}» · {} puntos", "Redeemed “{}” · {} points", r.title, r.cost),
            note: r.text.clone(),
        };
        self.activity.update(cx, |a, cx| a.push([entry], cx));
        let Some(main) = self.main.upgrade() else { return };
        let action = main.read(cx).config.twitch_rewards.iter().find(|own| own.id == r.reward).map(|own| own.action);
        match action {
            None => {}
            Some(RewardAction::Do(action)) => main.update(cx, |m, cx| m.run_mouse_action(action, cx)),
            Some(RewardAction::Speak) => {
                let config = &main.read(cx).config;
                // Lo que el bot borraría del chat tampoco se lee.
                if !crate::bot::is_allowed(&config.bot, &r.text) {
                    return;
                }
                let style = &config.alerts;
                let alert = crate::config::TwitchAlert { name: r.who, text: r.text, ..Default::default() };
                let cue = Cue {
                    sound: crate::config::AlertSound::None,
                    file: String::new(),
                    volume: style.volume,
                    speech: crate::speech::spoken(&alert, crate::config::AlertRead::Title, &style.muted_words),
                    voice: style.voice.clone(),
                    voice_rate: style.voice_rate,
                };
                let _ = self.voice.try_send(cue);
            }
        }
    }

    /// Pide algo a Twitch fuera del hilo de la ventana. Los errores quedan en
    /// `error`; con `quiet`, sólo en el registro.
    fn ask<T: Send + 'static>(
        &mut self,
        busy: Option<Busy>,
        cx: &mut Context<Self>,
        call: impl FnOnce(&Client, &str) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let Some((client, me)) = self.session(cx) else { return };
        if let Some(busy) = busy {
            if self.busy.contains(&busy) {
                return;
            }
            self.busy.push(busy);
            self.error = None;
            cx.notify();
        }
        let who = self.who.clone();
        cx.spawn(async move |this, cx| {
            let result = blocking(move || call(&client, &me)).await;
            this.update(cx, |this, cx| {
                if this.who != who {
                    return;
                }
                this.busy.retain(|b| Some(*b) != busy);
                if let Some(main) = this.main.upgrade() {
                    main.read(cx).twitch.clone().update(cx, |t, cx| t.sync_tokens(cx));
                }
                match result {
                    Ok(value) => done(this, value, cx),
                    Err(e) => {
                        log::warn!("Twitch: {e:#}");
                        if busy.is_some() {
                            this.error = Some(format!("{e:#}"));
                        }
                        if busy == Some(Busy::Clip) {
                            let note = Notification::error(format!("{e:#}")).title(tr("No se pudo crear el clip", "Couldn't create the clip"));
                            this.toast(note, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toast(&self, note: Notification, cx: &mut Context<Self>) {
        let Some(window) = self.main.upgrade().and_then(|m| m.read(cx).window) else { return };
        // En otra tarea: la ventana puede estar en plena actualización.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| window.push_notification(note, cx));
        });
    }

    // ----- anuncios -----

    fn load_ads(&mut self, cx: &mut Context<Self>) {
        self.ads_asked = Some(Instant::now());
        self.ask(None, cx, |client, me| client.ads(me), |this, ads, _| this.ads = ads);
    }

    /// Un minuto antes, con un botón para posponerla.
    fn warn_of_ad(&mut self, cx: &mut Context<Self>) {
        let Some(left) = self.next_ad().filter(|left| *left <= AD_WARNING) else { return };
        if self.warned == self.ads.next {
            return;
        }
        self.warned = self.ads.next;
        let text = trf!(
            "Empiezan en {left} s y duran {} s.",
            "They start in {left} s and last {} s.",
            self.ads.secs
        );
        let mut note = Notification::warning(text).title(tr("Anuncios de Twitch", "Twitch ads"));
        if self.ads.snoozes > 0 {
            let this = cx.entity().downgrade();
            note = note.action(move |_, _, cx| {
                let this = this.clone();
                Button::new("ad-snooze-toast").primary().small().label(tr("Posponer 5 min", "Snooze 5 min")).on_click(cx.listener(
                    move |note, _, window, cx| {
                        this.update(cx, |this, cx| this.snooze(cx)).ok();
                        note.dismiss(window, cx);
                    },
                ))
            });
        }
        self.toast(note, cx);
    }

    pub fn snooze(&mut self, cx: &mut Context<Self>) {
        Self::later(cx, Self::snooze_now);
    }

    /// Los botones y los atajos llaman desde dentro de la ventana principal, que
    /// aquí hace falta leer: se espera a que termine.
    fn later(cx: &mut Context<Self>, run: fn(&mut Self, &mut Context<Self>)) {
        let this = cx.entity();
        cx.defer(move |cx| this.update(cx, run));
    }

    fn snooze_now(&mut self, cx: &mut Context<Self>) {
        self.ask(
            Some(Busy::Snooze),
            cx,
            |client, me| {
                client.snooze_ads(me)?;
                client.ads(me)
            },
            |this, ads, cx| {
                this.ads = ads;
                this.toast(Notification::success(tr("Anuncios pospuestos 5 minutos", "Ads snoozed for 5 minutes")), cx);
            },
        );
    }

    // ----- clips -----

    /// Crea un clip con lo último del directo y copia su enlace.
    pub fn clip(&mut self, cx: &mut Context<Self>) {
        Self::later(cx, Self::clip_now);
    }

    fn clip_now(&mut self, cx: &mut Context<Self>) {
        let problem = if self.who.is_none() {
            Some(tr("Conecta Twitch, o vuelve a conectarla, en Ajustes → Emisión.", "Connect or reconnect Twitch in Settings → Stream."))
        } else if !self.is_streaming(cx) {
            Some(tr("Sólo se puede con el directo en marcha.", "Only while you're live."))
        } else {
            None
        };
        if let Some(problem) = problem {
            return self.toast(Notification::warning(problem).title(tr("Clip de Twitch", "Twitch clip")), cx);
        }
        self.ask(
            Some(Busy::Clip),
            cx,
            |client, me| client.create_clip(me),
            |this, clip, cx| {
                let url = clip.url();
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                this.clips.insert(0, (chrono::Local::now().format("%H:%M").to_string(), clip));
                this.clips.truncate(MAX_CLIPS);
                if let Some(main) = this.main.upgrade() {
                    main.read(cx).streams.clone().update(cx, |s, _| s.clip_saved());
                }
                let note = Notification::success(tr("El enlace ya está copiado. Haz clic para verlo.", "The link is already copied. Click to watch it."))
                    .title(tr("Clip de Twitch creado", "Twitch clip created"))
                    .on_click(move |_, _, cx| cx.open_url(&url));
                this.toast(note, cx);
            },
        );
    }

    fn send_to_chat(&self, text: String, cx: &mut App) {
        if let Some(main) = self.main.upgrade() {
            main.read(cx).twitch.clone().update(cx, |t, cx| t.say(&text, cx));
        }
    }

    // ----- encuestas y predicciones -----

    /// La votación más reciente: su id, título, opciones y si ya terminó.
    pub fn vote(&self) -> Option<(String, String, Vec<(String, u64)>, bool)> {
        let open = |v: &&Vote| v.is_open() || v.is_locked();
        let all = || self.poll.iter().chain(&self.prediction);
        let vote = all().find(open).or_else(|| all().max_by(|a, b| a.started_at.cmp(&b.started_at)))?;
        let choices = vote.choices.iter().map(|c| (c.title.clone(), c.votes)).collect();
        Some((vote.id.clone(), vote.title.clone(), choices, !open(&vote)))
    }

    fn load_votes(&mut self, cx: &mut Context<Self>) {
        self.votes_asked = Some(Instant::now());
        self.ask(None, cx, |client, me| client.poll(me), |this, poll, _| this.poll = poll);
        self.ask(None, cx, |client, me| client.prediction(me), |this, vote, _| this.prediction = vote);
    }

    fn start(&mut self, kind: Busy, title: String, options: Vec<String>, secs: u32, cx: &mut Context<Self>) {
        self.ask(
            Some(kind),
            cx,
            move |client, me| match kind {
                Busy::Poll => client.start_poll(me, &title, &options, secs),
                _ => client.start_prediction(me, &title, &options, secs),
            },
            move |this, vote, _| *this.vote_mut(kind) = Some(vote),
        );
    }

    /// Cierra la encuesta, o la predicción: con `winner` reparte los puntos.
    fn end(&mut self, kind: Busy, winner: Option<String>, cx: &mut Context<Self>) {
        let Some(id) = self.vote_mut(kind).as_ref().map(|v| v.id.clone()) else { return };
        self.ask(
            Some(kind),
            cx,
            move |client, me| match kind {
                Busy::Poll => client.end_poll(me, &id),
                _ => client.end_prediction(me, &id, winner.as_deref()),
            },
            move |this, vote, _| *this.vote_mut(kind) = Some(vote),
        );
    }

    fn vote_mut(&mut self, kind: Busy) -> &mut Option<Vote> {
        if kind == Busy::Poll { &mut self.poll } else { &mut self.prediction }
    }

    // ----- canjes -----

    fn load_rewards(&mut self, cx: &mut Context<Self>) {
        self.ask(Some(Busy::Rewards), cx, |client, me| client.rewards(me), |this, rewards, _| this.rewards = Some(rewards));
    }

    fn create_reward(&mut self, title: String, cost: u64, asks: bool, cx: &mut Context<Self>) {
        self.ask(
            Some(Busy::Rewards),
            cx,
            move |client, me| {
                client.create_reward(me, &title, cost, asks)?;
                client.rewards(me)
            },
            |this, rewards, _| this.rewards = Some(rewards),
        );
    }

    /// Datos de ejemplo, sin red.
    #[cfg(test)]
    pub fn sample(&mut self, cx: &mut Context<Self>) {
        self.who = Some("1".into());
        let vote = |id: &str, status: &str| Vote {
            id: id.into(),
            title: "¿Qué mapa jugamos?".into(),
            choices: ["Banco", "Club", "Litoral"]
                .iter()
                .zip([12, 5, 0])
                .map(|(title, votes)| live::Choice { id: title.to_string(), title: title.to_string(), votes })
                .collect(),
            status: status.into(),
            duration: 120,
            started_at: chrono::Utc::now().to_rfc3339(),
            winning_outcome_id: None,
        };
        self.poll = Some(vote("p", "ACTIVE"));
        self.prediction = Some(vote("q", "LOCKED"));
        self.rewards = Some(vec![Reward { id: "r1".into(), title: "Hidrátate".into(), cost: 100, is_enabled: true }]);
        self.clips = vec![("21:30".into(), Clip { id: "Ejemplo".into() })];
        self.ads = Ads { next: Some(now() + 245), secs: 60, snoozes: 2 };
        cx.notify();
    }
}

/// Lo que hace cada canje, para el menú.
fn actions(main: &MainView) -> Vec<(String, Option<RewardAction>)> {
    let scenes: Vec<(u64, String)> = main.config.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
    let mut all = vec![
        (tr("Sólo avisar en Actividad", "Just note it in Activity").to_string(), None),
        (tr("Leer en voz alta lo que escriba", "Read aloud what they write").into(), Some(RewardAction::Speak)),
    ];
    let shortcuts = super::settings::mouse_actions(&scenes, &main.config.show.sounds, &main.config.show.expressions).into_iter().filter(|(_, a)| *a != MouseAction::TwitchClip);
    all.extend(shortcuts.map(|(label, action)| (label, Some(RewardAction::Do(action)))));
    all
}

// =====================================================================
// El diálogo
// =====================================================================

pub fn open(m: &mut MainView, window: &mut Window, cx: &mut Context<MainView>) {
    let (live, main) = (m.twitch_live.clone(), cx.entity());
    let view = cx.new(|cx| Tools::new(live, main, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.w(px(560.)).title(tr("Herramientas de Twitch", "Twitch tools")).child(view.clone())
    });
}

/// Lo que se escribe para una encuesta o una predicción.
struct Form {
    title: Entity<InputState>,
    options: Vec<Entity<InputState>>,
    secs: u32,
}

impl Form {
    fn new(title: &'static str, window: &mut Window, cx: &mut App) -> Self {
        let mut field = |hint: String| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        Self {
            title: field(title.into()),
            options: (1..=5).map(|n| field(trf!("Opción {n}", "Option {n}"))).collect(),
            secs: 120,
        }
    }
}

pub struct Tools {
    live: Entity<TwitchLive>,
    main: Entity<MainView>,
    pub tab: usize,
    poll: Form,
    prediction: Form,
    /// Lo que falta para poder enviarla.
    hint: Option<&'static str>,
    reward: Entity<InputState>,
    cost: Entity<InputState>,
    asks: bool,
    _subs: [Subscription; 2],
}

impl Tools {
    pub fn new(live: Entity<TwitchLive>, main: Entity<MainView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _subs = [cx.observe(&live, |_, _, cx| cx.notify()), cx.observe(&main, |_, _, cx| cx.notify())];
        let (poll, prediction) = (
            Form::new(tr("¿Qué mapa jugamos?", "Which map do we play?"), window, cx),
            Form::new(tr("¿Ganamos esta partida?", "Will we win this match?"), window, cx),
        );
        let reward = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Nombre del canje", "Reward name")));
        let cost = cx.new(|cx| InputState::new(window, cx).default_value("500"));
        live.update(cx, |_, cx| {
            TwitchLive::later(cx, TwitchLive::load_votes);
            TwitchLive::later(cx, TwitchLive::load_rewards);
        });
        Self { live, main, tab: 0, poll, prediction, hint: None, reward, cost, asks: false, _subs }
    }

    fn start(&mut self, kind: Busy, cx: &mut Context<Self>) {
        let (form, max) = if kind == Busy::Poll { (&self.poll, live::POLL_TITLE) } else { (&self.prediction, live::PREDICTION_TITLE) };
        let read = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let options: Vec<String> = form.options.iter().map(read).collect();
        match live::check(&read(&form.title), &options, max) {
            Ok((title, options)) => {
                let secs = form.secs;
                self.hint = None;
                self.live.update(cx, |live, cx| live.start(kind, title, options, secs, cx));
            }
            Err(hint) => self.hint = Some(hint),
        }
        cx.notify();
    }

    fn add_reward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = live::trimmed(&self.reward.read(cx).value(), live::REWARD_TITLE);
        let cost = self.cost.read(cx).value().trim().parse::<u64>().ok().filter(|c| *c > 0);
        self.hint = match (title.is_empty(), cost) {
            (true, _) => Some(tr("Ponle un nombre al canje", "Give the reward a name")),
            (_, None) => Some(tr("El precio va en puntos: 500, por ejemplo", "The price is in points: 500, for example")),
            (false, Some(cost)) => {
                let asks = self.asks;
                self.live.update(cx, |live, cx| live.create_reward(title, cost, asks, cx));
                self.reward.update(cx, |s, cx| s.set_value("", window, cx));
                None
            }
        };
        cx.notify();
    }

    fn set_action(&mut self, reward: &Reward, action: Option<RewardAction>, cx: &mut Context<Self>) {
        let reward = reward.clone();
        self.main.update(cx, |m, cx| {
            m.config.twitch_rewards.retain(|own| own.id != reward.id);
            if let Some(action) = action {
                m.config.twitch_rewards.push(TwitchReward { id: reward.id, title: reward.title, action });
            }
            m.settings_changed(cx);
        });
    }

    fn vote_tab(&self, kind: Busy, cx: &Context<Self>) -> Div {
        let live = self.live.read(cx);
        let vote = if kind == Busy::Poll { &live.poll } else { &live.prediction };
        let busy = live.busy.contains(&kind);
        let going = vote.as_ref().filter(|v| v.is_open() || v.is_locked());
        v_flex()
            .gap_3()
            .children(vote.as_ref().map(|vote| self.results(kind, vote, busy, cx)))
            .when(going.is_none(), |el| el.child(self.form(kind, busy, cx)))
    }

    /// Cómo va, o cómo acabó la última.
    fn results(&self, kind: Busy, vote: &Vote, busy: bool, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let predicting = kind == Busy::Prediction;
        let state = match vote.status.as_str() {
            "ACTIVE" => trf!("Quedan {} para votar", "{} left to vote", clock(vote.left(now()))),
            "LOCKED" => tr("Cerrada: elige qué pasó", "Closed: choose what happened").into(),
            "CANCELED" => tr("Cancelada: los puntos se devolvieron", "Canceled: points were refunded").into(),
            _ => tr("Terminada", "Finished").into(),
        };
        let total = vote.total().max(1);
        let going = vote.is_open() || vote.is_locked();
        let best = vote.choices.iter().map(|c| c.votes).max().unwrap_or(0);
        let rows = vote.choices.iter().enumerate().map(|(i, choice)| {
            let part = choice.votes as f32 / total as f32;
            let won = if predicting { vote.winning_outcome_id.as_deref() == Some(&choice.id) } else { !going && choice.votes == best && best > 0 };
            let id = choice.id.clone();
            h_flex()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            h_flex()
                                .text_sm()
                                .gap_2()
                                .child(div().flex_1().min_w_0().truncate().when(won, |el| el.font_semibold()).child(choice.title.clone()))
                                .child(div().text_xs().text_color(muted).child(format!("{} · {:.0} %", choice.votes, part * 100.))),
                        )
                        .child(
                            div().h(px(6.)).w_full().rounded_full().bg(theme.border).child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(if won { palette::ok() } else { palette::accent() })
                                    .w(relative(part)),
                            ),
                        ),
                )
                .when(predicting && going, |el| {
                    el.child(
                        div().debug_selector(move || format!("prediction-win-{i}")).child(
                            Button::new(("prediction-win", i))
                                .outline()
                                .xsmall()
                                .disabled(busy)
                                .label(tr("Fue ésta", "This one"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let id = id.clone();
                                    this.live.update(cx, |live, cx| live.end(kind, Some(id), cx));
                                })),
                        ),
                    )
                })
        });
        v_flex()
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().font_semibold().child(vote.title.clone()))
                    .child(div().text_xs().text_color(muted).child(state)),
            )
            .children(rows)
            .when(going, |el| {
                el.child(
                    h_flex().justify_end().child(
                        Button::new("vote-end")
                            .ghost()
                            .small()
                            .loading(busy)
                            .label(if predicting { tr("Cancelar y devolver los puntos", "Cancel and refund") } else { tr("Terminar ya", "End now") })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.live.update(cx, |live, cx| live.end(kind, None, cx));
                            })),
                    ),
                )
            })
    }

    fn form(&self, kind: Busy, busy: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let predicting = kind == Busy::Prediction;
        let form = if predicting { &self.prediction } else { &self.poll };
        let secs = form.secs;
        v_flex()
            .gap_2()
            .child(Input::new(&form.title))
            .children(form.options.iter().enumerate().map(|(i, option)| {
                // Las dos primeras hacen falta; el resto, si se quiere.
                div().when(i >= 2, |el| el.opacity(0.75)).child(Input::new(option).small())
            }))
            .child(
                h_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).mr_1().child(tr("Se vota durante", "Voting lasts")))
                    .children(DURATIONS.into_iter().enumerate().map(|(i, choice)| {
                        Button::new(("vote-secs", i))
                            .xsmall()
                            .outline()
                            .label(format!("{} min", choice / 60))
                            .selected(choice == secs)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let form = if kind == Busy::Prediction { &mut this.prediction } else { &mut this.poll };
                                form.secs = choice;
                                cx.notify();
                            }))
                    }))
                    .child(div().flex_1())
                    .child(
                        div().debug_selector(|| "vote-start".into()).child(
                            Button::new("vote-start")
                                .primary()
                                .small()
                                .loading(busy)
                                .label(if predicting { tr("Empezar predicción", "Start prediction") } else { tr("Empezar encuesta", "Start poll") })
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start(kind, cx))),
                        ),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(if predicting {
                tr(
                    "Tus espectadores apuestan puntos del canal. Cuando se sepa, vuelve aquí y marca qué pasó: los que acertaron se reparten los puntos.",
                    "Your viewers bet channel points. Once you know, come back and mark what happened: those who got it right share the points.",
                )
            } else {
                tr("Sale en el chat de Twitch. Las opciones 3 a 5 se pueden dejar vacías.", "It shows in the Twitch chat. Options 3 to 5 can be left empty.")
            }))
    }

    fn rewards_tab(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let live = self.live.read(cx);
        let main = self.main.read(cx);
        let busy = live.busy.contains(&Busy::Rewards);
        let choices = actions(main);
        let rows: Vec<_> = live
            .rewards
            .iter()
            .flatten()
            .enumerate()
            .map(|(i, reward)| {
                let current = main.config.twitch_rewards.iter().find(|own| own.id == reward.id).map(|own| own.action);
                let label = choices.iter().find(|(_, a)| *a == current).map_or_else(|| "—".to_string(), |(l, _)| l.clone());
                let (choices, view, reward_) = (choices.clone(), cx.entity().downgrade(), reward.clone());
                h_flex()
                    .gap_3()
                    .py_1()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .when(!reward.is_enabled, |el| el.opacity(0.5))
                            .child(div().text_sm().truncate().child(reward.title.clone()))
                            .child(div().text_xs().text_color(muted).child(trf!("{} puntos", "{} points", reward.cost))),
                    )
                    .child(
                        div().debug_selector(move || format!("reward-{i}")).child(
                            Button::new(("reward", i)).outline().small().label(label).dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
                                menu = menu.scrollable(true).max_h(px(320.));
                                for (label, action) in &choices {
                                    let (view, reward, action) = (view.clone(), reward_.clone(), *action);
                                    menu = menu.item(PopupMenuItem::new(label.clone()).checked(action == current).on_click(move |_, _, cx| {
                                        view.update(cx, |this, cx| this.set_action(&reward, action, cx)).ok();
                                    }));
                                }
                                menu
                            }),
                        ),
                    )
            })
            .collect();
        let empty = live.rewards.as_ref().is_some_and(|r| r.is_empty());
        v_flex()
            .gap_3()
            .child(div().text_xs().text_color(muted).child(tr(
                "Elige qué hace NEXARA LIVE cuando alguien canjea puntos del canal. Todos salen también en Actividad.",
                "Choose what NEXARA LIVE does when someone redeems channel points. They all show in Activity too.",
            )))
            .children(live.refused.as_ref().map(|reason| {
                div().text_xs().text_color(palette::warn()).child(trf!(
                    "Twitch no está avisando de los canjes: {reason}",
                    "Twitch isn't reporting redemptions: {reason}"
                ))
            }))
            .when(empty, |el| el.child(div().text_sm().child(tr("Todavía no tienes canjes. Crea el primero:", "You have no rewards yet. Create the first one:"))))
            .when(!rows.is_empty(), |el| el.child(v_flex().max_h(px(260.)).overflow_y_scrollbar().children(rows)))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.reward).small()))
                    .child(div().w(px(120.)).child(Input::new(&self.cost).small().suffix(div().text_xs().text_color(muted).child(tr("puntos", "points")))))
                    .child(div().debug_selector(|| "reward-create".into()).child(
                        Button::new("reward-create").primary().small().loading(busy).label(tr("Crear canje", "Create reward")).on_click(
                            cx.listener(|this, _: &ClickEvent, window, cx| this.add_reward(window, cx)),
                        ),
                    )),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Switch::new("reward-asks")
                            .small()
                            .label(tr("Pedir que escriba algo (para leerlo en voz alta)", "Ask them to write something (to read it aloud)"))
                            .checked(self.asks)
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                this.asks = *on;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("rewards-site")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ExternalLink)
                            .label(tr("Editar en Twitch", "Edit on Twitch"))
                            .on_click(|_, _, cx| cx.open_url("https://dashboard.twitch.tv/viewer-rewards/channel-points/rewards")),
                    ),
            )
    }

    fn clips_tab(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let live = self.live.read(cx);
        let streaming = live.is_streaming(cx);
        let ads = match live.next_ad() {
            Some(left) => trf!(
                "Próximos anuncios en {} · duran {} s · puedes posponerlos {} veces",
                "Next ads in {} · they last {} s · you can snooze them {} times",
                clock(left),
                live.ads.secs,
                live.ads.snoozes
            ),
            None if streaming => tr("No hay anuncios programados ahora.", "No ads are scheduled right now.").into(),
            None => tr("En directo verás aquí cuánto falta para los anuncios, y te avisaremos un minuto antes.", "While live you'll see here how long until the ads, and we'll warn you a minute before.").into(),
        };
        let section = |title: &'static str| div().text_sm().font_semibold().child(title);
        v_flex()
            .gap_3()
            .child(section(tr("Clips", "Clips")))
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        div().debug_selector(|| "twitch-clip".into()).child(
                            Button::new("twitch-clip")
                                .primary()
                                .small()
                                .icon(super::AppIcon::Clapperboard.icon())
                                .loading(live.busy.contains(&Busy::Clip))
                                .disabled(!streaming)
                                .label(tr("Crear clip", "Create clip"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.live.update(cx, |live, cx| live.clip(cx)))),
                        ),
                    )
                    .child(div().flex_1().min_w_0().text_xs().text_color(muted).child(tr(
                        "Guarda en Twitch los últimos 30 segundos y copia el enlace. También con un atajo: Ajustes → General.",
                        "Saves the last 30 seconds on Twitch and copies the link. Also with a shortcut: Settings → General.",
                    ))),
            )
            .children(live.clips.iter().enumerate().map(|(i, (time, clip))| {
                let (copy, open, chat) = (clip.url(), clip.url(), clip.url());
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().child(format!("{time} · {}", clip.url())))
                    .child(Button::new(("clip-copy", i)).ghost().xsmall().icon(IconName::Copy).tooltip(tr("Copiar enlace", "Copy link")).on_click(
                        move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())),
                    ))
                    .child(
                        Button::new(("clip-chat", i)).ghost().xsmall().icon(super::AppIcon::Send.icon()).tooltip(tr("Enviar al chat", "Send to chat")).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let url = chat.clone();
                                this.live.update(cx, |live, cx| live.send_to_chat(url, cx));
                            }),
                        ),
                    )
                    .child(Button::new(("clip-open", i)).ghost().xsmall().icon(IconName::ExternalLink).tooltip(tr("Ver", "Watch")).on_click(
                        move |_, _, cx| cx.open_url(&open),
                    ))
            }))
            .child(section(tr("Anuncios", "Ads")))
            .child(div().text_sm().child(ads))
            .when(live.next_ad().is_some(), |el| {
                el.child(
                    h_flex().child(
                        Button::new("ads-snooze")
                            .outline()
                            .small()
                            .loading(live.busy.contains(&Busy::Snooze))
                            .disabled(!live.can_snooze())
                            .label(tr("Posponer 5 minutos", "Snooze 5 minutes"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.live.update(cx, |live, cx| live.snooze(cx)))),
                    ),
                )
            })
    }
}

impl Render for Tools {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.live.read(cx).is_ready() {
            let twitch = self.main.read(cx).twitch.read(cx);
            let connected = twitch.user.is_some();
            let main = self.main.clone();
            return v_flex()
                .debug_selector(|| "twitch-tools-reconnect".into())
                .gap_3()
                .text_sm()
                .child(if connected {
                    tr(
                        "Para esto Twitch pide permisos nuevos: entra en Ajustes → Emisión → Twitch y pulsa «Volver a conectar». Es una sola vez, y no cambia nada más.",
                        "Twitch needs new permissions for this: go to Settings → Stream → Twitch and press “Reconnect”. It's only once, and nothing else changes.",
                    )
                } else {
                    tr("Conecta primero tu cuenta de Twitch en Ajustes → Emisión.", "First connect your Twitch account in Settings → Stream.")
                })
                .child(h_flex().child(Button::new("twitch-tools-settings").primary().small().label(tr("Ir a Ajustes", "Go to Settings")).on_click(
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        main.update(cx, |m, cx| super::settings::open_tab(m, 0, window, cx));
                    },
                )))
                .into_any_element();
        }
        let tabs = [tr("Encuesta", "Poll"), tr("Predicción", "Prediction"), tr("Canjes", "Rewards"), tr("Clips y anuncios", "Clips and ads")];
        let body = match self.tab {
            0 => self.vote_tab(Busy::Poll, cx),
            1 => self.vote_tab(Busy::Prediction, cx),
            2 => self.rewards_tab(cx),
            _ => self.clips_tab(cx),
        };
        let problem = self.hint.map(str::to_string).or_else(|| self.live.read(cx).error.clone());
        v_flex()
            .debug_selector(|| "twitch-tools".into())
            .gap_4()
            .child(TabBar::new("twitch-tools-tabs").underline().small().selected_index(self.tab).children(tabs.map(|tab| Tab::new().label(tab))).on_click(
                cx.listener(|this, ix: &usize, _, cx| {
                    (this.tab, this.hint) = (*ix, None);
                    cx.notify();
                }),
            ))
            .child(body)
            .children(problem.map(|text| div().text_xs().text_color(palette::warn()).child(text)))
            .into_any_element()
    }
}
