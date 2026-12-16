//! La cuenta de Kick: iniciar sesión con la app propia y cambiar título y
//! categoría. El chat va aparte y no la necesita (ver `ui::kick`).

use super::main_view::MainView;
use super::twitch::{blocking, lucide, status_box};
use super::{AppIcon, palette};
use crate::config::KickAccount as Saved;
use crate::i18n::tr;
use crate::kick::api;
use crate::twitch::api::Category;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, PartialEq)]
pub enum Login {
    Idle,
    /// Esperando a que el usuario autorice en el navegador.
    Waiting { url: String },
    Failed(String),
}

pub struct KickAccount {
    main: WeakEntity<MainView>,
    client: Option<Arc<api::Client>>,
    pub channel: Option<api::Channel>,
    pub expired: bool,
    pub login: Login,
    /// Cambia al conectar o desconectar: descarta lo que llegue de antes.
    session: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl KickAccount {
    pub fn new(main: WeakEntity<MainView>) -> Self {
        Self { main, client: None, channel: None, expired: false, login: Login::Idle, session: 0, cancel: None }
    }

    /// Client ID y secreto de la app pegados en Ajustes.
    fn credentials(&self, cx: &App) -> Option<(String, String)> {
        let main = self.main.upgrade()?;
        let saved = &main.read(cx).config.kick_client;
        let (id, secret) = (saved.id.trim(), saved.secret.trim());
        (!id.is_empty() && !secret.is_empty()).then(|| (id.to_string(), secret.to_string()))
    }

    pub fn connected(&self) -> bool {
        self.channel.is_some() && !self.expired
    }

    /// Al abrir la ventana: retoma la sesión guardada, si la hay.
    pub fn start(&mut self, account: Option<Saved>, cx: &mut Context<Self>) {
        let Some(account) = account else { return };
        self.channel = Some(api::Channel { slug: account.slug, ..Default::default() });
        // Los tests no usan la red.
        let Some((id, secret)) = self.credentials(cx).filter(|_| !cfg!(test)) else {
            self.expired = true;
            cx.notify();
            return;
        };
        let tokens = api::Tokens { access_token: account.access_token, refresh_token: account.refresh_token };
        self.session += 1;
        self.client = Some(Arc::new(self.client(id, secret, tokens, cx)));
        self.reload(cx);
        cx.notify();
    }

    #[cfg(test)]
    pub fn fake_session(&mut self, cx: &mut Context<Self>) {
        self.channel = Some(api::Channel { slug: "jr".into(), title: "Ranked".into(), category: None });
        self.expired = false;
        cx.notify();
    }

    /// Cliente que guarda los tokens cada vez que Kick los renueva.
    fn client(&self, id: String, secret: String, tokens: api::Tokens, cx: &mut Context<Self>) -> api::Client {
        let session = self.session;
        let (tx, rx) = async_channel::unbounded::<(String, String)>();
        cx.spawn(async move |this, cx| {
            while let Ok((access, refresh)) = rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    if this.session != session {
                        return false;
                    }
                    this.update_main(cx, |m| {
                        if let Some(account) = m.config.kick.as_mut() {
                            (account.access_token, account.refresh_token) = (access, refresh);
                        }
                    });
                    true
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        api::Client::new(id, secret, tokens, move |access, refresh| {
            let _ = tx.try_send((access, refresh));
        })
    }

    /// Lee el título y la categoría que tiene el canal.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else { return };
        let session = self.session;
        cx.spawn(async move |this, cx| {
            let result = blocking(move || client.channel()).await;
            this.update(cx, |this, cx| {
                if this.session != session {
                    return;
                }
                match result {
                    Ok(channel) => this.channel = Some(channel),
                    Err(e) => this.failed(&e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn failed(&mut self, error: &anyhow::Error) {
        log::warn!("Kick: {error:#}");
        self.expired |= api::needs_login(error);
    }

    pub fn begin_login(&mut self, cx: &mut Context<Self>) {
        self.stop_waiting();
        let Some((id, secret)) = self.credentials(cx) else {
            self.login = Login::Failed(tr("Faltan el Client ID y el secreto de tu app de Kick.", "Your Kick app's Client ID and secret are missing.").into());
            cx.notify();
            return;
        };
        let auth = match api::Authorization::start(&id) {
            Ok(auth) => auth,
            Err(e) => {
                self.login = Login::Failed(format!("{e:#}"));
                cx.notify();
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.login = Login::Waiting { url: auth.url.clone() };
        cx.open_url(&auth.url);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let flag = cancel.clone();
            let (login_id, login_secret) = (id.clone(), secret.clone());
            let tokens = blocking(move || auth.finish(&login_id, &login_secret, &flag)).await;
            let client = this.update(cx, |this, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                match tokens {
                    Ok(tokens) => {
                        this.session += 1;
                        Some((Arc::new(this.client(id, secret, tokens, cx)), this.session))
                    }
                    Err(e) => {
                        this.login = Login::Failed(format!("{e:#}"));
                        cx.notify();
                        None
                    }
                }
            });
            let Ok(Some((client, session))) = client else { return };
            let reader = client.clone();
            let channel = blocking(move || reader.channel()).await;
            this.update(cx, |this, cx| {
                if this.session != session || cancel.load(Ordering::Relaxed) {
                    return;
                }
                this.cancel = None;
                match channel {
                    Ok(channel) => this.finish_login(client, channel, cx),
                    Err(e) => this.login = Login::Failed(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn finish_login(&mut self, client: Arc<api::Client>, channel: api::Channel, cx: &mut Context<Self>) {
        let (access_token, refresh_token) = client.tokens();
        let account = Saved { slug: channel.slug.clone(), access_token, refresh_token };
        self.update_main(cx, |m| m.config.kick = Some(account));
        self.client = Some(client);
        self.channel = Some(channel);
        self.expired = false;
        self.login = Login::Idle;
    }

    fn stop_waiting(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn cancel_login(&mut self, cx: &mut Context<Self>) {
        self.stop_waiting();
        self.login = Login::Idle;
        cx.notify();
    }

    pub fn logout(&mut self, cx: &mut Context<Self>) {
        self.stop_waiting();
        self.session += 1;
        (self.client, self.channel, self.expired, self.login) = (None, None, false, Login::Idle);
        self.update_main(cx, |m| m.config.kick = None);
        cx.notify();
    }

    fn update_main(&self, cx: &mut App, f: impl FnOnce(&mut MainView)) {
        if let Some(main) = self.main.upgrade() {
            main.update(cx, |m, cx| {
                f(m);
                m.settings_changed(cx);
            });
        }
    }

    /// Pone título y categoría. `None` sin sesión.
    pub fn apply_info(
        &mut self,
        title: String,
        category: Option<Category>,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<(), String>>> {
        let client = self.client.clone()?;
        let session = self.session;
        Some(cx.spawn(async move |this, cx| {
            let (sent_title, sent_category) = (title.clone(), category.clone());
            let result = blocking(move || client.update_channel(&sent_title, sent_category.as_ref())).await;
            let message = result.as_ref().err().map(|e| format!("{e:#}"));
            this.update(cx, |this, cx| {
                if this.session != session {
                    return;
                }
                match result {
                    Ok(()) => {
                        if let Some(channel) = this.channel.as_mut() {
                            channel.title = title;
                            channel.category = category.or(channel.category.take());
                        }
                    }
                    Err(e) => this.failed(&e),
                }
                cx.notify();
            })
            .ok();
            message.map_or(Ok(()), Err)
        }))
    }

    pub fn search_categories(
        &self,
        query: String,
    ) -> Option<impl Future<Output = anyhow::Result<Vec<Category>>> + use<>> {
        let client = self.client.clone()?;
        Some(blocking(move || client.search_categories(&query)))
    }
}

/// Ajustes → Emisión → Kick: conectar la cuenta.
pub fn settings_block(account: &Entity<KickAccount>, cx: &App) -> AnyElement {
    let k = account.read(cx);
    let muted = cx.theme().muted_foreground;
    let act = |f: fn(&mut KickAccount, &mut Context<KickAccount>)| {
        let account = account.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| account.update(cx, |k, cx| f(k, cx))
    };
    if let Login::Waiting { url } = &k.login {
        let url = url.clone();
        return status_box(palette::accent(), cx)
            .child(div().flex_1().min_w_0().text_sm().child(tr(
                "Autoriza NEXARA LIVE con tu cuenta de Kick en el navegador.",
                "Authorize NEXARA LIVE with your Kick account in the browser.",
            )))
            .child(
                Button::new("kick-open")
                    .outline()
                    .small()
                    .icon(lucide("external-link"))
                    .label(tr("Abrir de nuevo", "Open again"))
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
            .child(
                Button::new("kick-cancel").ghost().small().label(tr("Cancelar", "Cancel")).on_click(act(KickAccount::cancel_login)),
            )
            .into_any_element();
    }
    let ready = k.credentials(cx).is_some();
    let row = if let Some(channel) = &k.channel {
        let (color, title) = if k.expired {
            (palette::warn(), trf!("La sesión de {} ha caducado", "{}'s session has expired", channel.slug))
        } else {
            (palette::ok(), trf!("Conectado como {}", "Connected as {}", channel.slug))
        };
        status_box(color, cx)
            .child(div().flex_none().size(px(8.)).rounded_full().bg(color))
            .child(div().flex_1().min_w_0().text_sm().font_semibold().child(title))
            .when(k.expired, |el| {
                el.child(
                    Button::new("kick-relogin")
                        .primary()
                        .small()
                        .label(tr("Volver a conectar", "Reconnect"))
                        .on_click(act(KickAccount::begin_login)),
                )
            })
            .child(
                Button::new("kick-logout").ghost().small().label(tr("Desconectar", "Disconnect")).on_click(act(KickAccount::logout)),
            )
    } else if ready {
        h_flex()
            .gap_3()
            .child(
                Button::new("kick-login")
                    .primary()
                    .small()
                    .icon(AppIcon::LogIn.icon())
                    .label(tr("Conectar con Kick", "Connect to Kick"))
                    .on_click(act(KickAccount::begin_login)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("Para cambiar el título y la categoría desde aquí.", "To change the title and category from here.")),
            )
    } else {
        let redirect = api::REDIRECT;
        h_flex()
            .gap_3()
            .child(
                Button::new("kick-developer")
                    .outline()
                    .small()
                    .icon(lucide("external-link"))
                    .label(tr("Abrir Kick", "Open Kick"))
                    .on_click(|_, _, cx| cx.open_url(api::DEVELOPER_PAGE)),
            )
            .child(div().flex_1().min_w_0().text_xs().text_color(muted).child(trf!(
                "Para cambiar el título y la categoría: crea una app en Kick con {redirect} como Redirect URL y pega arriba su Client ID y su secreto.",
                "To change the title and category: create an app on Kick with {redirect} as the Redirect URL and paste its Client ID and secret above."
            )))
    };
    let error = match &k.login {
        Login::Failed(error) => Some(error.clone()),
        _ => None,
    };
    v_flex()
        .gap_1p5()
        .child(row)
        .when_some(error, |el, error| el.child(div().text_xs().text_color(palette::live()).child(error)))
        .into_any_element()
}
