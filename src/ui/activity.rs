//! Panel «Actividad»: seguidores, suscripciones, regalos, propinas y raids de
//! todas las plataformas, lo último arriba. Es de la sesión: no se guarda.

use super::AppIcon;
use crate::config::Platform;
use crate::i18n::tr;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::VecDeque;

/// Los más antiguos se descartan.
const MAX_ENTRIES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Follow,
    Subscription,
    /// Renueva la suya.
    Resubscription,
    Gift,
    /// Donaciones, bits, Super Chats, Kicks.
    Money,
    Raid,
    /// Un canje de puntos del canal.
    Reward,
}

impl Kind {
    fn icon(self) -> AppIcon {
        match self {
            Kind::Follow => AppIcon::BadgeCheck,
            Kind::Subscription | Kind::Resubscription => AppIcon::Star,
            Kind::Gift => AppIcon::Gift,
            Kind::Money => AppIcon::Sparkles,
            Kind::Raid => AppIcon::Users,
            Kind::Reward => AppIcon::Gift,
        }
    }

    pub fn color(self) -> Hsla {
        rgb(match self {
            Kind::Follow => 0x5E9BFF,
            Kind::Subscription | Kind::Resubscription => 0xBF94FF,
            Kind::Gift => 0xFF7EB6,
            Kind::Money => 0xFFCA28,
            Kind::Raid => 0x4CD9A0,
            Kind::Reward => 0x9146FF,
        })
        .into()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// `Custom`: no viene de una plataforma, sino de una donación.
    pub platform: Platform,
    pub kind: Kind,
    /// Vacío si la plataforma no dice quién.
    pub who: String,
    pub what: String,
    /// El mensaje que lo acompaña, si lo hay.
    pub note: String,
    /// Cuántos: seguidores nuevos o suscripciones regaladas a la vez.
    pub count: u32,
    /// Importe y moneda («ARS», «Bits»…), si se sabe.
    pub money: Option<(f64, String)>,
}

impl Entry {
    pub fn follow(platform: Platform, who: String) -> Self {
        Self { platform, kind: Kind::Follow, who, what: tr("Nuevo seguidor", "New follower").into(), note: String::new(), count: 1, money: None }
    }
}

pub struct Activity {
    /// Con la hora a la que llegó; lo último, primero.
    entries: VecDeque<(String, Entry)>,
}

/// Lo que se acaba de añadir, para las alertas del directo.
impl EventEmitter<Vec<Entry>> for Activity {}

impl Activity {
    pub fn new() -> Self {
        Self { entries: VecDeque::new() }
    }

    /// Añade, en el orden en que ocurrieron.
    pub fn push(&mut self, entries: impl IntoIterator<Item = Entry>, cx: &mut Context<Self>) {
        let time = chrono::Local::now().format("%H:%M").to_string();
        let added: Vec<Entry> = entries.into_iter().collect();
        for entry in &added {
            self.entries.push_front((time.clone(), entry.clone()));
        }
        self.entries.truncate(MAX_ENTRIES);
        if !added.is_empty() {
            cx.emit(added);
            cx.notify();
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.entries.clear();
        cx.notify();
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub fn entries(&self) -> Vec<Entry> {
        self.entries.iter().map(|(_, e)| e.clone()).collect()
    }
}

/// Cuerpo del panel. `connected`: hay alguna cuenta de la que puedan llegar avisos.
pub fn body(activity: &Activity, connected: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    if activity.is_empty() {
        let hint = if connected {
            tr(
                "Aquí verás los seguidores, suscripciones, donaciones y raids que lleguen.",
                "New followers, subscriptions, donations and raids will show up here.",
            )
        } else {
            tr(
                "Conecta Twitch, YouTube, Kick o StreamElements en Ajustes → Emisión para ver aquí tu actividad.",
                "Connect Twitch, YouTube, Kick or StreamElements in Settings → Stream to see your activity here.",
            )
        };
        return div()
            .debug_selector(|| "activity-empty".into())
            .px_3()
            .py_2()
            .text_xs()
            .text_color(muted)
            .child(hint)
            .into_any_element();
    }
    v_flex()
        .size_full()
        .p_1()
        .overflow_y_scrollbar()
        .children(activity.entries.iter().map(|(time, entry)| {
            let color = entry.kind.color();
            let (title, detail) =
                if entry.who.is_empty() { (entry.what.clone(), None) } else { (entry.who.clone(), Some(entry.what.clone())) };
            h_flex()
                .flex_none()
                .w_full()
                .items_start()
                .gap_2()
                .px_2()
                .py_1()
                .child(div().flex_none().mt(px(2.)).child(match entry.platform {
                    Platform::Custom => entry.kind.icon().icon().with_size(px(14.)).text_color(color).into_any_element(),
                    platform => super::platform_logo_sized(platform, 14., muted),
                }))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .child(div().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                        .when_some(detail, |el, detail| {
                            el.child(
                                h_flex()
                                    .gap_1()
                                    .text_color(color)
                                    .child(entry.kind.icon().icon().with_size(px(12.)).flex_none().text_color(color))
                                    .child(div().flex_1().min_w_0().truncate().child(detail)),
                            )
                        })
                        .when(!entry.note.is_empty(), |el| {
                            el.child(div().text_color(muted).line_clamp(2).child(entry.note.clone()))
                        }),
                )
                .child(div().flex_none().mt(px(2.)).text_xs().text_color(muted.opacity(0.8)).child(time.clone()))
        }))
        .into_any_element()
}
