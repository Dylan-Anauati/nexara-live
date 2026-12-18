//! Donaciones de StreamElements en el panel «Actividad». El token se pone en
//! Ajustes → Emisión → Donaciones.

use super::activity::{Activity, Entry, Kind};
use crate::config::Platform;
use crate::i18n::tr;
use crate::tips::{self, Event, Status};
use gpui_kit::*;
use std::time::Duration;

/// Al escribir el token en Ajustes se espera a que se termine.
const TYPING: Duration = Duration::from_millis(900);

pub struct Tips {
    activity: Entity<Activity>,
    token: String,
    pub status: Status,
    handle: Option<tips::Handle>,
    /// Lee los eventos de la conexión actual; al cambiar de token se cancela.
    task: Option<Task<()>>,
}

impl Tips {
    pub fn new(activity: Entity<Activity>) -> Self {
        Self { activity, token: String::new(), status: Status::Connecting, handle: None, task: None }
    }

    pub fn is_set(&self) -> bool {
        !self.token.is_empty()
    }

    /// Se conecta con `token` (vacío: se desconecta). `typing`: puede que falten letras.
    pub fn follow(&mut self, token: &str, typing: bool, cx: &mut Context<Self>) {
        let token = token.trim().to_string();
        if token == self.token {
            return;
        }
        self.token = token.clone();
        self.handle = None;
        self.task = None;
        self.status = Status::Connecting;
        cx.notify();
        // Los tests no usan la red.
        if token.is_empty() || cfg!(test) {
            return;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            if typing {
                cx.background_executor().timer(TYPING).await;
            }
            let (tx, rx) = async_channel::bounded(100);
            if this.update(cx, |this, _| this.handle = Some(tips::connect(token, tx))).is_err() {
                return;
            }
            while let Ok(event) = rx.recv().await {
                if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    pub fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Status(status) => {
                self.status = status;
                cx.notify();
            }
            Event::Tip(tip) => {
                let entry = Entry {
                    platform: Platform::Custom,
                    kind: Kind::Money,
                    count: 1,
                    money: tip.money(),
                    who: if tip.name.is_empty() { tr("Anónimo", "Anonymous").into() } else { tip.name },
                    what: trf!("Donación · {}", "Donation · {}", tip.amount),
                    note: tip.message,
                };
                self.activity.update(cx, |a, cx| a.push([entry], cx));
            }
        }
    }
}
