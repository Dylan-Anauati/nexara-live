//! La página de donaciones propia en el panel «Actividad», y su parte de
//! Ajustes → Emisión → Donaciones.

use super::activity::{Activity, Entry, Kind};
use super::main_view::MainView;
use super::settings::{footnote, group, row, row_stacked};
use crate::config::{DonationSettings, Platform};
use crate::donations::{self, Event, parse_code};
use crate::i18n::tr;
use crate::tips::Status;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub struct Donations {
    main: WeakEntity<MainView>,
    activity: Entity<Activity>,
    code: String,
    pub status: Status,
    handle: Option<donations::Handle>,
    /// Lee la conexión actual; al cambiar de código se cancela.
    task: Option<Task<()>>,
}

impl Donations {
    pub fn new(main: WeakEntity<MainView>, activity: Entity<Activity>) -> Self {
        Self { main, activity, code: String::new(), status: Status::Connecting, handle: None, task: None }
    }

    pub fn is_set(&self) -> bool {
        !self.code.is_empty()
    }

    /// Se conecta con el código, si está entero; si no, se desconecta.
    pub fn follow(&mut self, settings: &DonationSettings, cx: &mut Context<Self>) {
        let code = if parse_code(&settings.code).is_some() { settings.code.clone() } else { String::new() };
        if code == self.code {
            return;
        }
        (self.handle, self.task) = (None, None);
        self.code = code;
        self.status = Status::Connecting;
        cx.notify();
        // Los tests no usan la red.
        if self.code.is_empty() || cfg!(test) {
            return;
        }
        let (tx, rx) = async_channel::bounded(100);
        self.handle = donations::connect(&self.code, settings.seen, tx);
        self.task = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    pub fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        // Recién conectada: la página toma sola el aspecto del canal.
        if matches!(event, Event::Seen(_)) {
            let (code, page) = (self.code.clone(), donations::page(&main.read(cx).config));
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = donations::publish(&code, &page) {
                        log::warn!("Donaciones: no se pudo poner al día la página: {e:#}");
                    }
                })
                .detach();
        }
        let seen = match event {
            Event::Status(status) => {
                if status != self.status {
                    self.status = status;
                    cx.notify();
                }
                return;
            }
            Event::Seen(n) => n,
            Event::Tip(tip, n) => {
                // Lo escribe cualquiera y se lee en voz alta: pasa por el filtro del bot.
                let bot = &main.read(cx).config.bot;
                let clean = |text: String| if crate::bot::is_allowed(bot, &text) { text } else { String::new() };
                let money = tip.money();
                let name = clean(tip.name);
                let entry = Entry {
                    platform: Platform::Custom,
                    kind: Kind::Money,
                    count: 1,
                    money,
                    who: if name.is_empty() { tr("Anónimo", "Anonymous").into() } else { name },
                    what: trf!("Donación · {}", "Donation · {}", tip.amount),
                    note: clean(tip.message),
                };
                self.activity.update(cx, |a, cx| a.push([entry], cx));
                n
            }
        };
        main.update(cx, |m, cx| {
            m.config.donations.seen = Some(seen);
            m.settings_changed(cx);
        });
    }
}

/// Ajustes → Emisión → Donaciones.
pub struct DonationsForm {
    main: Entity<MainView>,
    code: Entity<InputState>,
    /// Título, texto, montos en ARS y en USD.
    page: [Entity<InputState>; 4],
    saving: bool,
    saved: Option<Result<(), String>>,
    _subs: Vec<Subscription>,
}

impl DonationsForm {
    pub fn new(main: Entity<MainView>, donations: &Entity<Donations>, s: DonationSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |value: String, placeholder: &'static str, masked: bool| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder).masked(masked))
        };
        let code = input(s.code, "https://…#…", true);
        let page = [
            input(s.title, tr("Apoya el directo", "Support the stream"), false),
            input(s.text, tr("Gracias por ayudar a que el directo siga.", "Thanks for keeping the stream going."), false),
            input(s.ars, "1000, 3000, 5000, 10000", false),
            input(s.usd, "3, 5, 10, 25", false),
        ];
        let mut subs = vec![cx.observe(donations, |_, _, cx| cx.notify())];
        subs.push(cx.subscribe(&code, |this: &mut Self, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let code = state.read(cx).value().trim().to_string();
                this.main.update(cx, |m, cx| {
                    if m.config.donations.code != code {
                        // Otra página lleva otra cuenta.
                        (m.config.donations.code, m.config.donations.seen) = (code, None);
                        let settings = m.config.donations.clone();
                        m.donations.update(cx, |d, cx| d.follow(&settings, cx));
                        m.settings_changed(cx);
                    }
                });
                cx.notify();
            }
        }));
        let fields: [fn(&mut DonationSettings, String); 4] =
            [|s, v| s.title = v, |s, v| s.text = v, |s, v| s.ars = v, |s, v| s.usd = v];
        for (state, set) in page.iter().zip(fields) {
            subs.push(cx.subscribe(state, move |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let value = state.read(cx).value().trim().to_string();
                    this.main.update(cx, |m, cx| {
                        set(&mut m.config.donations, value);
                        m.settings_changed(cx);
                    });
                    this.saved = None;
                    cx.notify();
                }
            }));
        }
        Self { main, code, page, saving: false, saved: None, _subs: subs }
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        let config = &self.main.read(cx).config;
        let (code, page) = (config.donations.code.clone(), donations::page(config));
        self.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { donations::publish(&code, &page) }).await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                this.saved = Some(result.map_err(|e| format!("{e:#}")));
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for DonationsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.main.read(cx);
        let donations = m.donations.read(cx);
        let url = m.config.donations.url();
        let muted = cx.theme().muted_foreground;
        let (text, color) = match (&donations.status, donations.is_set()) {
            (_, false) if !m.config.donations.code.is_empty() => {
                (tr("El código no está completo: cópialo entero.", "The code is incomplete: copy all of it.").to_string(), super::palette::warn())
            }
            (_, false) => (
                tr(
                    "El dinero va directo a tu cuenta de Mercado Pago o PayPal. No enseñes el código en el directo.",
                    "The money goes straight to your Mercado Pago or PayPal account. Don't show the code on stream.",
                )
                .into(),
                muted,
            ),
            (Status::Connecting, _) => (tr("Conectando…", "Connecting…").into(), muted),
            (Status::Connected, _) => (tr("Conectada. !donar enseña el enlace si el bot está activado.", "Connected. !donate shows the link if the bot is on.").into(), super::palette::ok()),
            (Status::Error(error), _) => (error.clone(), super::palette::warn()),
        };
        // A la vista también con la página puesta: sirve para cambiar las claves o rehacerla.
        let guide = row(
            tr("Cómo crear tu página", "How to create your page"),
            Some(tr("Se hace una sola vez y es gratis. La guía lo explica paso a paso.", "You do it once, for free. The guide explains it step by step.")),
            div().debug_selector(|| "donations-guide".into()).child(
                Button::new("donations-guide")
                    .outline()
                    .small()
                    .icon(IconName::ExternalLink)
                    .label(tr("Ver la guía", "See the guide"))
                    .on_click(|_, _, cx| cx.open_url("https://www.nexara.lat/live/donaciones")),
            ),
            cx,
        );
        let mut rows = vec![guide];
        if url.is_none() {
            let steps = [
                tr("1. Descarga el paquete desde la guía y extráelo en una carpeta.", "1. Download the package from the guide and extract it into a folder."),
                tr(
                    "2. Consigue tu clave de Mercado Pago o de PayPal. La guía dice dónde está cada una.",
                    "2. Get your Mercado Pago or PayPal key. The guide says where to find each one.",
                ),
                tr(
                    "3. Abre «publicar.cmd» y sigue lo que pide: crea la página en tu cuenta gratuita de Cloudflare.",
                    "3. Open “publicar.cmd” and follow the prompts: it creates the page in your free Cloudflare account.",
                ),
                tr("4. Al terminar, el código queda copiado: pégalo aquí abajo.", "4. When it's done, the code is already copied: paste it below."),
            ];
            let steps = steps.into_iter().map(|step| div().text_xs().text_color(muted).child(step));
            rows.push(v_flex().px_4().py_3().gap_1p5().children(steps).into_any_element());
        }
        rows.push(
            row_stacked(
                tr("Código de tu página", "Your page's code"),
                None,
                div().debug_selector(|| "donations-code".into()).child(Input::new(&self.code).small().mask_toggle()),
                cx,
            )
            .into_any_element(),
        );
        if let Some(url) = url {
            let (copy, open) = (url.clone(), url.clone());
            let buttons = h_flex()
                .gap_2()
                .child(
                    Button::new("donations-copy")
                        .outline()
                        .small()
                        .icon(IconName::Copy)
                        .label(tr("Copiar enlace", "Copy link"))
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
                )
                .child(
                    Button::new("donations-open")
                        .outline()
                        .small()
                        .icon(IconName::ExternalLink)
                        .label(tr("Abrir", "Open"))
                        .on_click(move |_, _, cx| cx.open_url(&open)),
                );
            rows.push(row(tr("Tu página", "Your page"), None, buttons, cx).into_any_element());
            let labels = [
                tr("Título", "Title"),
                tr("Texto", "Text"),
                tr("Montos en pesos", "Amounts in ARS"),
                tr("Montos en dólares", "Amounts in USD"),
            ];
            for (label, input) in labels.into_iter().zip(&self.page) {
                rows.push(row(label, None, div().w(px(340.)).child(Input::new(input).small()), cx).into_any_element());
            }
            let save = Button::new("donations-save")
                .primary()
                .small()
                .label(tr("Guardar en la página", "Save to the page"))
                .disabled(self.saving)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.publish(cx)));
            let note = match &self.saved {
                _ if self.saving => tr("Guardando…", "Saving…").to_string(),
                Some(Ok(())) => tr("Guardado", "Saved").into(),
                Some(Err(e)) => e.clone(),
                None => String::new(),
            };
            rows.push(
                h_flex().px_4().py_3().gap_3().justify_end().child(div().text_xs().text_color(muted).child(note)).child(save).into_any_element(),
            );
        }
        v_flex().child(group(tr("Donaciones", "Donations"), rows, cx).child(footnote(text, cx).text_color(color)))
    }
}
