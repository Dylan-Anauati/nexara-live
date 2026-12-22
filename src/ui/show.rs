//! Lo que pasa solo durante el directo: sonidos que activa el chat, marcas,
//! bienvenida a las raids, clips automáticos, subtítulos y los datos de las
//! animaciones. Sus ajustes están en `show_form`.

use super::activity::{Activity, Entry, Kind};
use super::chat::{Badge, Chat, Incoming, Message};
use super::main_view::MainView;
use super::streams::is_owner;
use crate::autoclip::{self, Burst, Shout};
use crate::captions::{self, Heard, Listener, Model};
use crate::config::{ChatSound, MouseAction, Platform, ShowSettings};
use crate::engine::chime;
use crate::engine::phone::Status;
use crate::i18n::tr;
use crate::phone_cut::{Action, Cut, Seen};
use crate::streams::{Mark, mark_list};
use crate::widgets::{Boss, Credits, Picture, Spin, Stage, WidgetKind, open_picture};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Cada cuánto se mira si hay señal del celular.
const PHONE_PACE: Duration = Duration::from_millis(250);
/// Sonidos en espera; los demás se ignoran.
const SOUND_QUEUE: usize = 6;
/// Lo que se queda una votación terminada.
const VOTE_STAYS: Duration = Duration::from_secs(20);
/// De quien escribe, los que se pasan a las animaciones.
const CHATTERS: usize = 120;
/// Los bots conocidos no salen en los créditos ni en la tabla.
pub(super) const BOTS: [&str; 9] =
    ["streamelements", "nightbot", "streamlabs", "moobot", "fossabot", "wizebot", "sery_bot", "botrix", "kickbot"];

/// Un sonido que espera su turno.
struct Play {
    file: String,
    image: String,
    volume: f32,
}

/// La escena a la que volver cuando acabe la bienvenida.
struct Welcome {
    back: u64,
    scene: u64,
    until: Instant,
}

pub struct Show {
    main: WeakEntity<MainView>,
    stage: Stage,
    /// Hay datos que las animaciones todavía no tienen.
    changed: bool,
    /// Por «plataforma:autor»: su nombre y sus mensajes.
    chatters: HashMap<String, (String, u64)>,
    was_live: bool,
    /// La votación que se enseña y cuándo se vio terminada.
    vote: Option<(String, Option<Instant>)>,
    welcome: Option<Welcome>,
    /// Los cortes del celular.
    cut: Cut,
    burst: Burst,
    shout: Shout,
    mic: Option<crossbeam_channel::Receiver<Vec<f32>>>,
    last_clip: Option<Instant>,
    captions: Option<Listener>,
    heard: async_channel::Sender<Heard>,
    pub captions_error: Option<String>,
    /// La descarga en marcha, en tantos por mil.
    downloading: Option<Arc<AtomicU32>>,
    pictures: HashMap<String, Picture>,
    rests: HashMap<u64, Instant>,
    sounds: async_channel::Sender<Play>,
    /// Las marcas de la grabación en marcha.
    marks: (PathBuf, Vec<Mark>),
    _subs: [Subscription; 2],
}

/// Dueño o moderador: puede marcar y girar la ruleta.
fn is_mod(badges: &[Badge]) -> bool {
    is_owner(badges)
        || badges.iter().any(|badge| match badge {
            Badge::Moderator => true,
            Badge::Twitch((set, _)) => matches!(set.as_str(), "moderator" | "lead_moderator"),
            _ => false,
        })
}

fn is_vip(badges: &[Badge]) -> bool {
    badges.iter().any(|badge| matches!(badge, Badge::Twitch((set, _)) if set == "vip"))
}

/// «Raid con 35 espectadores» → 35.
fn raiders(what: &str) -> u32 {
    what.split_whitespace().find_map(|w| w.parse().ok()).unwrap_or(1)
}

/// El daño que le hace al jefe algo de «Actividad».
fn damage(entry: &Entry) -> u32 {
    match entry.kind {
        Kind::Follow => Boss::FOLLOW.saturating_mul(entry.count.max(1)),
        Kind::Subscription | Kind::Resubscription => Boss::SUB,
        Kind::Gift => Boss::SUB.saturating_mul(entry.count.max(1)),
        Kind::Money => match &entry.money {
            Some((amount, currency)) if matches!(currency.as_str(), "Bits" | "Kicks") => *amount as u32,
            _ => Boss::MONEY,
        },
        Kind::Raid => raiders(&entry.what),
        Kind::Reward => 0,
    }
}

/// «C:\…\vídeo.mp4» → «C:\…\vídeo marcas.txt».
fn marks_file(video: &Path) -> PathBuf {
    let name = video.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    video.with_file_name(format!("{name} {}.txt", tr("marcas", "marks")))
}

impl Show {
    pub fn new(main: WeakEntity<MainView>, chat: &Entity<Chat>, activity: &Entity<Activity>, cx: &mut Context<Self>) -> Self {
        let subs = [
            cx.subscribe(chat, |this: &mut Self, _, ev: &Incoming, cx| this.on_messages(&ev.0, cx)),
            cx.subscribe(activity, |this: &mut Self, _, entries: &Vec<Entry>, cx| this.on_activity(entries, cx)),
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
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PHONE_PACE).await;
                if this.update(cx, |this, cx| this.watch_phone(Instant::now(), cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (heard, said) = async_channel::bounded::<Heard>(8);
        cx.spawn(async move |this, cx| {
            while let Ok(text) = said.recv().await {
                if this.update(cx, |this, cx| this.caption(text, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (sounds, queue) = async_channel::bounded::<Play>(SOUND_QUEUE);
        cx.spawn(async move |this, cx| {
            while let Ok(Play { file, image, volume }) = queue.recv().await {
                let Ok(known) = this.update(cx, |this, _| this.pictures.get(&image).cloned()) else { break };
                let path = image.clone();
                // Leer el archivo y abrir el GIF puede tardar.
                let (samples, picture) = cx
                    .background_executor()
                    .spawn(async move {
                        let open = || open_picture(&path).inspect_err(|e| log::warn!("{path}: {e:#}")).ok();
                        let picture = known.or_else(|| if path.is_empty() { None } else { open() });
                        (chime::load(&file, volume).unwrap_or_default(), picture)
                    })
                    .await;
                let played = this.update(cx, |this, cx| {
                    let mixer = this.main.upgrade().map(|m| m.read(cx).engine.mixer().clone());
                    if let Some(picture) = picture {
                        // Pocos a la vez: cada GIF abierto ocupa memoria.
                        if this.pictures.len() >= 8 {
                            this.pictures.clear();
                        }
                        this.pictures.insert(image, picture.clone());
                        this.stage.reaction = Some((picture, Instant::now()));
                        this.push(cx);
                    }
                    chime::start(Arc::new(samples), mixer)
                });
                let Ok(length) = played else { break };
                cx.background_executor().timer(length.max(Duration::from_millis(1500)) + Duration::from_millis(300)).await;
            }
        })
        .detach();
        Self {
            main,
            stage: Stage::default(),
            changed: false,
            chatters: HashMap::new(),
            was_live: false,
            vote: None,
            welcome: None,
            cut: Cut::default(),
            burst: Burst::default(),
            shout: Shout::default(),
            mic: None,
            last_clip: None,
            captions: None,
            heard,
            captions_error: None,
            downloading: None,
            pictures: HashMap::new(),
            rests: HashMap::new(),
            sounds,
            marks: Default::default(),
            _subs: subs,
        }
    }

    /// Pasa lo último a las animaciones.
    fn push(&mut self, cx: &mut Context<Self>) {
        self.changed = false;
        if let Some(main) = self.main.upgrade() {
            let stage = self.stage.clone();
            main.update(cx, |m, cx| m.set_stage(stage, cx));
        }
    }

    fn on_messages(&mut self, messages: &[Message], cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let settings = m.config.show.clone();
        let boss = m.engine.is_streaming() && settings.boss_chat && m.has_widget(WidgetKind::Boss);
        let mut hits: Vec<String> = Vec::new();
        for message in messages {
            if !is_owner(&message.badges) && !BOTS.contains(&message.author.to_lowercase().as_str()) {
                let key = crate::bot::key(message.platform, &message.author);
                let chatter = self.chatters.entry(key).or_default();
                chatter.0 = message.name.trim_start_matches('@').to_string();
                chatter.1 += 1;
                if boss {
                    hits.push(chatter.0.clone());
                }
                self.changed = true;
                if settings.clips.burst && self.burst.message(Instant::now()) {
                    self.moment(tr("El chat se disparó", "The chat went wild"), cx);
                }
            }
            self.command(message, &settings, cx);
        }
        if !hits.is_empty() {
            main.update(cx, |m, cx| {
                for who in &hits {
                    m.config.show.boss.hit(who, Boss::CHAT);
                }
                m.boss_changed(cx);
            });
        }
    }

    fn command(&mut self, message: &Message, settings: &ShowSettings, cx: &mut Context<Self>) {
        let mut words = message.text.trim().splitn(2, char::is_whitespace);
        let Some(command) = words.next().and_then(|w| w.strip_prefix('!')).map(str::to_lowercase) else { return };
        let rest = words.next().unwrap_or_default().trim();
        if settings.mods && is_mod(&message.badges) {
            match command.as_str() {
                "marca" | "marcar" | "mark" => return self.mark(rest, true, cx),
                "ruleta" | "wheel" => return self.spin(cx),
                _ => {}
            }
        }
        let Some(sound) = settings.sounds.iter().find(|s| settings.sounds_on && s.name == command) else { return };
        if sound.trusted && !is_mod(&message.badges) && !is_vip(&message.badges) {
            return;
        }
        if self.rests.get(&sound.id).is_some_and(|at| at.elapsed() < Duration::from_secs(settings.sound_rest.into())) || self.sounds.is_full() {
            return;
        }
        // Se cobra lo último: sólo si de verdad va a sonar.
        if sound.cost > 0 && !is_owner(&message.badges) {
            let Some(bot) = self.main.upgrade().map(|m| m.read(cx).bot.clone()) else { return };
            let who = crate::bot::key(message.platform, &message.author);
            if !bot.update(cx, |b, _| b.brain.charge(&who, sound.cost)) {
                return;
            }
        }
        self.play(sound);
    }

    fn play(&mut self, sound: &ChatSound) {
        self.rests.insert(sound.id, Instant::now());
        let play = Play { file: sound.file.clone(), image: sound.image.clone(), volume: sound.volume };
        let _ = self.sounds.try_send(play);
    }

    /// Uno de los sonidos, desde un atajo, un canje o el celular.
    pub fn play_sound(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let sound = main.read(cx).config.show.sounds.iter().find(|s| s.id == id).cloned();
        if let Some(sound) = sound {
            self.play(&sound);
        }
    }

    fn on_activity(&mut self, entries: &[Entry], cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        for e in entries {
            let credits = &mut self.stage.credits;
            match e.kind {
                Kind::Follow => Credits::add(&mut credits.followers, &e.who),
                Kind::Subscription | Kind::Resubscription | Kind::Gift => Credits::add(&mut credits.subs, &e.who),
                Kind::Raid => Credits::add(&mut credits.raids, &e.who),
                Kind::Money => {
                    Credits::add(&mut credits.donors, &e.who);
                    if let Some((amount, currency)) = &e.money {
                        self.stage.donated(&e.who, *amount, currency);
                    }
                }
                Kind::Reward => {}
            }
            if e.kind == Kind::Raid && main.read(cx).engine.is_streaming() {
                self.raid(e.platform, &e.who, raiders(&e.what), false, cx);
            }
        }
        self.changed = true;
        let m = main.read(cx);
        if m.engine.is_streaming() && m.has_widget(WidgetKind::Boss) {
            main.update(cx, |m, cx| {
                for e in entries.iter().filter(|e| !e.who.is_empty()) {
                    m.config.show.boss.hit(&e.who, damage(e));
                }
                m.boss_changed(cx);
            });
        }
    }

    // ----- cortes del celular -----

    /// Si se corta en directo, pone la escena elegida; cuando vuelve, la quita. Si
    /// no vuelve a tiempo, termina el directo.
    pub fn watch_phone(&mut self, now: Instant, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let (phone, settings, scene) = (m.engine.phone(), &m.config.phone_camera, m.config.active_scene);
        let seen = Seen {
            streaming: m.engine.is_streaming(),
            on_air: phone.on_air(),
            studio: m.config.ui.studio,
            last_image: phone.last_image(),
            left_on_purpose: matches!(phone.status(), Status::Left { .. }),
            be_right_back: phone.be_right_back(),
            scene,
            cut_scene: settings.cut_scene.filter(|id| *id != scene && m.config.scenes.iter().any(|s| s.id == *id)),
            end_after: (settings.end_after > 0).then(|| Duration::from_secs(u64::from(settings.end_after) * 60)),
        };
        phone.set_seen_live(seen.streaming && seen.on_air);
        let (window, minutes) = (m.window, settings.end_after);
        let Some(action) = self.cut.step(now, seen) else { return };
        log::info!("Celular: {action:?}");
        let text = match action {
            Action::Hide { scene } => {
                if let Some(scene) = scene {
                    main.update(cx, |m, cx| m.run_mouse_action(MouseAction::Scene(scene), cx));
                }
                tr("Se cortó el celular. Vuelve solo cuando haya señal.", "The phone dropped. It comes back by itself when there's signal.").to_string()
            }
            Action::Return { scene } => {
                main.update(cx, |m, cx| m.run_mouse_action(MouseAction::Scene(scene), cx));
                return;
            }
            Action::EndStream => {
                main.update(cx, |m, cx| m.stop_stream(cx));
                trf!(
                    "Directo terminado: el celular no volvió en {minutes} minutos.",
                    "Stream ended: the phone didn't come back in {minutes} minutes."
                )
            }
        };
        let Some(window) = window else { return };
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| window.push_notification(Notification::warning(text), cx));
        });
    }

    // ----- raids -----

    /// Hace lo elegido para una raid. `test`: desde Ajustes, sin recomendar a nadie.
    pub fn raid(&mut self, platform: Platform, who: &str, viewers: u32, test: bool, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let raid = m.config.show.raid.clone();
        if viewers < raid.min && !test {
            return;
        }
        let (bot, twitch) = (m.bot.clone(), m.twitch.clone());
        let (now, until) = (m.config.active_scene, Instant::now() + Duration::from_secs(raid.secs.into()));
        // En modo estudio cambiaría lo que se está preparando, no lo que sale. Y con
        // el celular cortado, nadie volvería a poner su escena.
        let scene = raid.scene.filter(|id| !m.config.ui.studio && !self.cut.hiding() && m.config.scenes.iter().any(|s| s.id == *id));
        match (scene, &mut self.welcome) {
            (Some(scene), Some(welcome)) if now == scene => welcome.until = until,
            (Some(scene), _) if now != scene => {
                self.welcome = Some(Welcome { back: now, scene, until });
                main.update(cx, |m, cx| m.run_mouse_action(MouseAction::Scene(scene), cx));
            }
            _ => {}
        }
        if raid.greet {
            let text = crate::bot::fill(&raid.text, |name| match name {
                "nombre" | "name" | "usuario" => Some(who.to_string()),
                "espectadores" | "viewers" => Some(viewers.to_string()),
                _ => None,
            });
            bot.update(cx, |b, cx| b.announce(platform, &text, cx));
        }
        if raid.shoutout && platform == Platform::Twitch && !test {
            twitch.update(cx, |t, cx| t.shoutout(who.to_string(), cx));
        }
    }

    /// Vuelve a la escena de antes, salvo que se haya cambiado a mano.
    fn end_welcome(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let now = main.read(cx).config.active_scene;
        let Some(welcome) = &self.welcome else { return };
        if now != welcome.scene {
            self.welcome = None;
        } else if Instant::now() >= welcome.until {
            let back = welcome.back;
            self.welcome = None;
            main.update(cx, |m, cx| m.run_mouse_action(MouseAction::Scene(back), cx));
        }
    }

    // ----- marcas -----

    /// Apunta este momento. `quiet`: sin aviso en la ventana.
    pub fn mark(&mut self, name: &str, quiet: bool, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let back = u64::from(m.config.show.mark_back);
        let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
        let live = m.engine.is_streaming().then(|| m.engine.live_secs());
        let recording = m.engine.recording();
        let (streams, twitch) = (m.streams.clone(), m.twitch.clone());
        let on_twitch = m.config.destinations.iter().any(|d| d.enabled && d.platform == Platform::Twitch);
        let mark = |secs: u64| Mark { at: secs.saturating_sub(back), name: name.clone() };
        if let Some(secs) = live {
            streams.update(cx, |s, _| s.mark(mark(secs)));
            if on_twitch {
                twitch.update(cx, |t, cx| t.mark(name.clone(), cx));
            }
        }
        if let Some((video, secs)) = &recording {
            if self.marks.0 != *video {
                self.marks = (video.clone(), Vec::new());
            }
            self.marks.1.push(mark(*secs));
            // En cada marca: si la app se cierra de golpe, ya están.
            if let Err(e) = std::fs::write(marks_file(video), mark_list(&self.marks.1)) {
                log::warn!("No se pudieron guardar las marcas: {e}");
            }
        }
        if quiet {
            return;
        }
        let note = match live.or(recording.map(|r| r.1)) {
            Some(secs) => {
                let at = secs.saturating_sub(back);
                let time = format!("{}:{:02}:{:02}", at / 3600, at / 60 % 60, at % 60);
                Notification::success(time).title(tr("Momento marcado", "Moment marked"))
            }
            None => Notification::warning(tr("Sólo con el directo o la grabación en marcha.", "Only while you're live or recording."))
                .title(tr("Marcas", "Marks")),
        };
        self.toast(note, cx);
    }

    fn toast(&self, note: Notification, cx: &mut Context<Self>) {
        let Some(window) = self.main.upgrade().and_then(|m| m.read(cx).window) else { return };
        // En otra tarea: la ventana puede estar en plena actualización.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| window.push_notification(note, cx));
        });
    }

    // ----- ruleta -----

    pub fn spin(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        if !main.read(cx).shows_widget(WidgetKind::Wheel) {
            let note = Notification::warning(tr(
                "Agrega una a la escena: Fuentes → + → Animaciones.",
                "Add one to the scene: Sources → + → Animations.",
            ));
            return self.toast(note.title(tr("No hay ninguna ruleta en pantalla", "There's no wheel on screen")), cx);
        }
        // Mientras gira, otra orden no la empieza de nuevo.
        if self.stage.spin.as_ref().is_some_and(|s| s.since.elapsed() < crate::widgets::SPIN) {
            return;
        }
        let mut roll = [0; 8];
        if getrandom::fill(&mut roll).is_ok() {
            self.stage.spin = Some(Spin { since: Instant::now(), roll: u64::from_le_bytes(roll) });
            self.push(cx);
        }
    }

    // ----- clips automáticos -----

    fn moment(&mut self, why: &'static str, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let streaming = m.engine.is_streaming();
        if self.last_clip.is_some_and(|at| at.elapsed() < autoclip::REST) || !(streaming || m.engine.is_recording()) {
            return;
        }
        let clips = m.config.show.clips.clone();
        let twitch = clips.twitch && streaming && m.twitch_live.read(cx).is_ready();
        self.last_clip = Some(Instant::now());
        self.mark(why, true, cx);
        let main = self.main.clone();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(autoclip::TAIL).await;
            let _ = main.update(cx, |m, cx| {
                if clips.replay && m.engine.replay_ready() {
                    m.save_replay(cx);
                }
                if twitch {
                    m.run_mouse_action(MouseAction::TwitchClip, cx);
                }
            });
        })
        .detach();
    }

    // ----- subtítulos -----

    fn caption(&mut self, heard: Heard, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        match heard {
            Ok(text) => {
                // Lo que no se deja escribir en el chat tampoco sale en pantalla.
                let blocked = &main.read(cx).config.bot.blocked_words;
                if self.captions.is_some() && !crate::bot::has_blocked(&text, blocked) {
                    self.stage.caption = Some((text, Instant::now()));
                    self.push(cx);
                }
            }
            Err(e) => {
                log::warn!("Subtítulos: {e}");
                self.captions = None;
                self.captions_error = Some(e);
                cx.notify();
            }
        }
    }

    /// Escucha sólo mientras haya subtítulos en pantalla.
    fn sync_captions(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let (model, language) = (m.config.show.caption_model, m.config.show.caption_language.clone());
        if !(m.shows_widget(WidgetKind::Captions) && captions::supported() && model.is_here()) {
            self.captions = None;
            return;
        }
        let same = self.captions.as_ref().is_some_and(|c| c.model == model && c.language == language);
        if same || self.captions_error.is_some() {
            return;
        }
        // Antes se suelta el anterior: no tiene sentido tener dos modelos abiertos.
        self.captions = None;
        match Listener::start(m.engine.mixer().listen(), model, language, self.heard.clone()) {
            Ok(listener) => self.captions = Some(listener),
            Err(e) => self.captions_error = Some(e.to_string()),
        }
    }

    /// Por dónde va la descarga, de 0 a 100.
    pub fn download_percent(&self) -> Option<u32> {
        self.downloading.as_ref().map(|p| p.load(Ordering::Relaxed) / 10)
    }

    pub fn download(&mut self, model: Model, cx: &mut Context<Self>) {
        if self.downloading.is_some() {
            return;
        }
        self.captions_error = None;
        let progress = Arc::new(AtomicU32::new(0));
        self.downloading = Some(progress.clone());
        cx.spawn(async move |this, cx| {
            let work = move || model.download(&mut |part| progress.store((part * 1000.0) as u32, Ordering::Relaxed));
            let result = super::twitch::blocking(work).await;
            this.update(cx, |this, cx| {
                this.downloading = None;
                if let Err(e) = result {
                    this.captions_error = Some(trf!("No se pudo descargar: {e:#}", "Couldn't download it: {e:#}"));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ----- cada segundo -----

    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let live = main.read(cx).engine.is_streaming();
        if live && !self.was_live {
            // Un directo nuevo empieza de cero.
            self.chatters.clear();
            self.stage = Stage { spin: self.stage.spin.take(), ..Stage::default() };
            self.changed = true;
        }
        self.was_live = live;
        self.end_welcome(cx);
        self.follow_vote(cx);

        let m = main.read(cx);
        let clips = &m.config.show.clips;
        if clips.shout && (live || m.engine.is_recording()) {
            let margin = clips.margin;
            let mic = self.mic.get_or_insert_with(|| m.engine.mixer().listen()).clone();
            // Hay que oír todos los bloques, aunque el primero ya sea un grito.
            let shouted = mic.try_iter().fold(false, |hit, block| self.shout.hear(&block, margin) | hit);
            if shouted {
                self.moment(tr("Grito", "Shout"), cx);
            }
        } else {
            self.mic = None;
        }
        self.sync_captions(cx);
        if self.downloading.is_some() {
            cx.notify();
        }

        let m = main.read(cx);
        if m.shows_widget(WidgetKind::Leaders) {
            let points = m.bot.read(cx).richest(10);
            if points != self.stage.points {
                self.stage.points = points;
                self.changed = true;
            }
        }
        if self.changed {
            let mut chatters: Vec<_> = self.chatters.values().cloned().collect();
            chatters.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            chatters.truncate(CHATTERS);
            self.stage.chatters = chatters;
            self.push(cx);
        }
    }

    /// Enseña la votación en marcha y, un rato, cómo acabó.
    fn follow_vote(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let now = main.read(cx).twitch_live.read(cx).vote();
        let shown = now.and_then(|(id, title, choices, done)| {
            let known = self.vote.as_ref().filter(|v| v.0 == id).map(|v| v.1);
            let ended = match (done, known) {
                (false, _) => None,
                // Terminó antes de abrir la app: ya no interesa.
                (true, None) => return None,
                (true, Some(ended)) => Some(ended.unwrap_or_else(Instant::now)),
            };
            self.vote = Some((id, ended));
            ended.is_none_or(|at| at.elapsed() < VOTE_STAYS).then_some((title, choices, done))
        });
        if shown != self.stage.vote {
            self.stage.vote = shown;
            self.changed = true;
        }
    }

    #[cfg(test)]
    pub fn test_tick(&mut self, cx: &mut Context<Self>) {
        self.tick(cx);
    }

    #[cfg(test)]
    pub fn expire_welcome(&mut self) {
        if let Some(welcome) = &mut self.welcome {
            welcome.until = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{damage, marks_file, raiders};
    use crate::config::Platform;
    use crate::ui::activity::{Entry, Kind};
    use std::path::Path;

    #[test]
    fn reads_what_the_notices_say() {
        assert_eq!((raiders("Raid con 35 espectadores"), raiders("Raid with 1 viewer"), raiders("Raid")), (35, 1, 1));
        let entry = |kind, count, money: Option<(f64, &str)>| Entry {
            platform: Platform::Twitch,
            kind,
            who: "Ana".into(),
            what: String::new(),
            note: String::new(),
            count,
            money: money.map(|(n, c)| (n, c.to_string())),
        };
        assert_eq!(damage(&entry(Kind::Follow, 1, None)), 25);
        assert_eq!(damage(&entry(Kind::Gift, 5, None)), 750);
        assert_eq!(damage(&entry(Kind::Money, 1, Some((300.0, "Bits")))), 300);
        assert_eq!(damage(&entry(Kind::Money, 1, Some((99999.0, "ARS")))), 150, "las monedas no se comparan");
        assert_eq!(marks_file(Path::new("C:/v/hoy.mp4")), Path::new("C:/v/hoy marcas.txt"));
    }
}
