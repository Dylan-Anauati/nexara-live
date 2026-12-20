//! Kick en la interfaz: sigue el chat y la actividad del canal puesto en
//! Ajustes → Emisión → Kick. Sólo lectura, sin iniciar sesión.

use super::activity::{Activity, Entry, Kind};
use super::chat::{self as combined, Badge, Chat, Line};
use crate::config::Platform;
use crate::i18n::tr;
use crate::kick::{self, Event, Role, Status};
use gpui_kit::*;
use std::time::Duration;

/// Al escribir el canal en Ajustes se espera a que se termine.
const TYPING: Duration = Duration::from_millis(900);

pub struct Kick {
    main: WeakEntity<super::main_view::MainView>,
    chat: Entity<Chat>,
    activity: Entity<Activity>,
    /// Canal que se sigue; vacío, ninguno.
    pub channel: String,
    pub status: Status,
    handle: Option<kick::Handle>,
    /// Lee los eventos de la conexión actual; al cambiar de canal se cancela.
    task: Option<Task<()>>,
}

impl Kick {
    pub fn new(main: WeakEntity<super::main_view::MainView>, chat: Entity<Chat>, activity: Entity<Activity>) -> Self {
        Self { main, chat, activity, channel: String::new(), status: Status::Connecting, handle: None, task: None }
    }

    /// Sigue el canal `text` (vacío: ninguno). `typing`: puede que falten letras.
    pub fn follow(&mut self, text: &str, typing: bool, cx: &mut Context<Self>) {
        let channel = kick::slug(text);
        if channel == self.channel {
            return;
        }
        self.channel = channel.clone();
        self.handle = None;
        self.task = None;
        self.status = Status::Connecting;
        self.chat.update(cx, |c, cx| c.remove_platform(Platform::Kick, cx));
        cx.notify();
        // Los tests no usan la red.
        if channel.is_empty() || cfg!(test) {
            return;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            if typing {
                cx.background_executor().timer(TYPING).await;
            }
            let (tx, rx) = combined::events();
            if this.update(cx, |this, _| this.handle = Some(kick::connect(channel, tx))).is_err() {
                return;
            }
            let mut batch = Vec::with_capacity(combined::EVENT_BATCH);
            while let Ok(first) = rx.recv().await {
                batch.push(first);
                batch.extend((1..combined::EVENT_BATCH).map_while(|_| rx.try_recv().ok()));
                let full = batch.len() == combined::EVENT_BATCH;
                if this.update(cx, |this, cx| this.on_events(batch.drain(..), cx)).is_err() {
                    break;
                }
                if full {
                    cx.background_executor().timer(Duration::from_millis(16)).await;
                }
            }
        }));
    }

    pub fn on_events(&mut self, events: impl IntoIterator<Item = Event>, cx: &mut Context<Self>) {
        let mut lines = Vec::new();
        let mut entries = Vec::new();
        for event in events {
            let (mut count, mut money) = (1, None);
            let (kind, who, what, note) = match event {
                Event::Status(status) => {
                    if self.status != status {
                        self.status = status;
                        cx.notify();
                    }
                    continue;
                }
                Event::Message(message) => {
                    lines.push(Line::Message(to_message(message)));
                    continue;
                }
                Event::Deleted(id) => {
                    self.delete(&mut lines, |m| m.id == id, cx);
                    continue;
                }
                Event::Banned(user) => {
                    self.delete(&mut lines, |m| m.author == user, cx);
                    continue;
                }
                Event::Cleared => {
                    self.delete(&mut lines, |_| true, cx);
                    lines.push(Line::Notice(tr("Un moderador ha vaciado el chat de Kick", "A moderator cleared the Kick chat").into()));
                    continue;
                }
                Event::FollowerTotal(total) => {
                    self.main.update(cx, |m, cx| m.set_follower_total(Platform::Kick, total, cx)).ok();
                    continue;
                }
                Event::Followers(new) => {
                    count = new as u32;
                    let what = match new {
                        1 => tr("Nuevo seguidor", "New follower").to_string(),
                        n => trf!("{n} seguidores nuevos", "{n} new followers"),
                    };
                    (Kind::Follow, String::new(), what, String::new())
                }
                Event::Subscription { name, months } => {
                    let what = match months {
                        0 | 1 => tr("Suscripción", "Subscription").to_string(),
                        n => trf!("Suscripción · {n} meses", "Subscription · {n} months"),
                    };
                    (if months > 1 { Kind::Resubscription } else { Kind::Subscription }, name, what, String::new())
                }
                Event::GiftedSubscriptions { name, count: gifts } => {
                    count = gifts as u32;
                    let what = match gifts {
                        1 => tr("Regala 1 suscripción", "Gifts 1 subscription").to_string(),
                        n => trf!("Regala {n} suscripciones", "Gifts {n} subscriptions"),
                    };
                    (Kind::Gift, name, what, String::new())
                }
                Event::Kicks { name, gift, amount, message } => {
                    money = Some((amount as f64, "Kicks".to_string()));
                    (Kind::Money, name, format!("{amount} Kicks · {gift}"), message)
                }
                Event::Host { name, viewers } => {
                    let what = match viewers {
                        1 => tr("Raid con 1 espectador", "Raid with 1 viewer").to_string(),
                        n => trf!("Raid con {n} espectadores", "Raid with {n} viewers"),
                    };
                    (Kind::Raid, name, what, String::new())
                }
            };
            if !who.is_empty() {
                lines.push(Line::Notice(format!("Kick · {who}: {what}")));
            }
            entries.push(Entry { platform: Platform::Kick, kind, who, what, note, count, money });
        }
        self.flush(&mut lines, cx);
        if !entries.is_empty() {
            self.activity.update(cx, |a, cx| a.push(entries, cx));
        }
    }

    fn flush(&self, lines: &mut Vec<Line>, cx: &mut Context<Self>) {
        if !lines.is_empty() {
            let batch = std::mem::take(lines);
            self.chat.update(cx, |c, cx| c.push_batch(batch, cx));
        }
    }

    /// Marca como eliminados los mensajes de Kick que cumplen `matches`, también
    /// los que aún no se han añadido.
    fn delete(&self, lines: &mut Vec<Line>, matches: impl Fn(&combined::Message) -> bool, cx: &mut Context<Self>) {
        self.flush(lines, cx);
        self.chat.update(cx, |c, cx| c.mark_deleted(|m| m.platform == Platform::Kick && matches(m), cx));
    }
}

/// Mensaje de Kick en el formato del chat combinado.
fn to_message(m: kick::Message) -> combined::Message {
    let badge = |role| match role {
        Role::Owner => Badge::Owner,
        Role::Moderator => Badge::Moderator,
        Role::Subscriber => Badge::Member,
        Role::Verified => Badge::Verified,
    };
    combined::Message {
        platform: Platform::Kick,
        id: m.id,
        author: m.user_id,
        name: m.name,
        color: m.color,
        text: m.text,
        action: false,
        badges: m.roles.into_iter().map(badge).collect(),
        label: None,
        super_chat: None,
        emotes: m.emotes.into_iter().map(|(range, id)| combined::Emote { range, url: kick::emote_url(&id) }).collect(),
        avatar: None,
    }
}
