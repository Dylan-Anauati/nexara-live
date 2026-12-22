//! El celular como cámara: la ventana con su código QR, su estado y lo que se
//! elige en las propiedades de la fuente.

use super::main_view::{MainView, exclude_from_capture, on};
use super::palette;
use super::phone::qr;
use crate::config::{PhoneCamera, SourceKind};
use crate::engine::phone::{Route, Status};
use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use phone_camera::pairing::{VIDEO_PORT, new_key, other_app_password, qr_text};

/// Cómo está el celular, en pocas palabras, y si hay que fijarse en ello.
pub fn state(status: Status, route: Route) -> (String, bool) {
    match status {
        Status::Waiting => (tr("Esperando al celular…", "Waiting for the phone…").into(), false),
        Status::Connected { .. } if route == Route::Direct => (tr("Conectado · directo", "Connected · direct").into(), false),
        Status::Connected { .. } => (tr("Conectado · wifi", "Connected · Wi-Fi").into(), false),
        Status::Lost { .. } => (tr("Sin señal", "No signal").into(), true),
        Status::Left { .. } => (tr("Desconectado", "Disconnected").into(), false),
        Status::PortBusy => (trf!("Otro programa usa el puerto {VIDEO_PORT}", "Another program is using port {VIDEO_PORT}"), true),
    }
}

fn color(status: Status, cx: &App) -> Hsla {
    match status {
        Status::Connected { .. } => palette::ok(),
        _ if state(status, Route::Local).1 => palette::warn(),
        _ => cx.theme().muted_foreground,
    }
}

/// El estado del celular, con su color.
pub fn label(phone: &crate::engine::phone::Phone, cx: &App) -> Div {
    let status = phone.status();
    div().text_xs().text_color(color(status, cx)).child(state(status, phone.route()).0)
}

impl MainView {
    pub fn has_phone(&self) -> bool {
        self.config.scenes.iter().any(|s| s.sources.iter().any(|s| s.kind == SourceKind::Phone))
    }

    /// Crea el código la primera vez y empieza a esperar al celular.
    pub fn pair_phone(&mut self, cx: &mut Context<Self>) {
        if self.config.phone_camera.key.is_empty() {
            self.config.phone_camera.key = new_key().unwrap_or_default();
        }
        self.engine.set_phone_link(self.config.phone_camera.link());
        self.apply_phone_remote();
        self.settings_changed(cx);
    }

    /// Corta al celular que hubiera y crea otro código.
    pub fn unpair_phone(&mut self, cx: &mut Context<Self>) {
        self.config.phone_camera.key.clear();
        self.pair_phone(cx);
    }

    pub fn phone_sound_changed(&mut self, cx: &mut Context<Self>) {
        let (volume, muted) = (self.config.phone_camera.volume, self.config.phone_camera.muted);
        if self.phone_slider.read(cx).value().start() != volume {
            (self.phone_slider, self.phone_slider_sub) = slider(volume, cx);
        }
        self.engine.phone().set_sound(volume, muted);
        self.engine.phone().set_clean(self.config.phone_camera.clean);
        self.settings_changed(cx);
    }

    pub fn mute_phone(&mut self, muted: bool, cx: &mut Context<Self>) {
        self.config.phone_camera.muted = muted;
        self.phone_sound_changed(cx);
    }

    fn phone_dragging(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.config.phone_camera.volume = volume;
        self.engine.phone().set_sound(volume, self.config.phone_camera.muted);
        self.dirty = true;
        self.audio_signal.update(cx, |_, cx| cx.notify());
    }
}

/// El volumen del celular en el mezclador.
pub fn slider(volume: f32, cx: &mut Context<MainView>) -> (Entity<SliderState>, Subscription) {
    let slider = cx.new(|_| SliderState::new().min(0.).max(1.5).step(0.01).default_value(volume));
    let sub = cx.subscribe(&slider, |m: &mut MainView, _, ev: &SliderEvent, cx| match ev {
        SliderEvent::Change(v) => m.phone_dragging(v.start(), cx),
        SliderEvent::Release(v) => {
            m.config.phone_camera.volume = v.start();
            m.phone_sound_changed(cx);
        }
    });
    (slider, sub)
}

/// Lo que hay que escribir en Moblin, IRL Pro y parecidas.
pub struct OtherApp {
    pub address: String,
    /// La de internet, si el router abrió el puerto.
    pub public: Option<String>,
    pub works: &'static str,
    pub password: String,
}

pub struct Pairing {
    main: Entity<MainView>,
    others: bool,
    _subs: [Subscription; 2],
}

impl Pairing {
    pub fn new(main: Entity<MainView>, ticker: &Entity<super::main_view::Ticker>, cx: &mut Context<Self>) -> Self {
        let subs = [cx.observe(&main, |_, _, cx| cx.notify()), cx.observe(ticker, |_, _, cx| cx.notify())];
        Self { main, others: false, _subs: subs }
    }

    pub fn toggle_others(&mut self, cx: &mut Context<Self>) {
        self.others = !self.others;
        cx.notify();
    }

    /// Sólo después de pedirlo.
    pub fn other_app(&self, cx: &App) -> Option<OtherApp> {
        let key = &self.main.read(cx).config.phone_camera.key;
        (self.others && !key.is_empty()).then(|| {
            let ip = crate::phone::address().map_or_else(|| "—".to_string(), |ip| ip.to_string());
            let public = self.main.read(cx).engine.phone().public().map(|at| format!("srt://{at}"));
            let works = if public.is_some() {
                tr("Sirve también en la calle", "Works out on the street too")
            } else {
                tr("Sólo en el wifi de casa", "Only on your home Wi-Fi")
            };
            OtherApp { address: format!("srt://{ip}:{VIDEO_PORT}"), public, works, password: other_app_password(key) }
        })
    }
}

fn copyable(id: &'static str, label: &'static str, value: String, cx: &App) -> Div {
    let copied = value.clone();
    h_flex()
        .gap_2()
        .child(div().w(px(84.)).flex_none().text_xs().text_color(cx.theme().muted_foreground).child(label))
        .child(div().flex_1().min_w_0().truncate().text_sm().child(value))
        .child(
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(IconName::Copy)
                .tooltip(tr("Copiar", "Copy"))
                .on_click(move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    window.push_notification(Notification::info(tr("Copiado", "Copied")), cx);
                }),
        )
}

impl Render for Pairing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.main.read(cx);
        let muted = cx.theme().muted_foreground;
        let key = &m.config.phone_camera.key;
        let code = crate::phone::address().filter(|_| !key.is_empty()).and_then(|ip| qr(&qr_text(key, ip, VIDEO_PORT), 220.));
        let note = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let body = match code {
            Some(code) => h_flex()
                .gap_6()
                .items_start()
                .child(code)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .text_sm()
                        .child(tr("1. Abre NEXARA LIVE en el celular", "1. Open NEXARA LIVE on your phone"))
                        .child(tr("2. Toca «Usar con mi PC»", "2. Tap “Use with my PC”"))
                        .child(tr("3. Escanea este código", "3. Scan this code"))
                        .child(label(m.engine.phone(), cx).pt_2().text_sm())
                        .child(note(tr("No enseñes este código en el directo.", "Don't show this code on stream.")).pt_2())
                        .child(note(tr(
                            "Windows o tu antivirus pueden pedir permiso: acéptalo.",
                            "Windows or your antivirus may ask for permission: accept it.",
                        ))),
                )
                .into_any_element(),
            None => note(tr(
                "Este PC no está conectado a ninguna red de casa. Conéctalo por cable o wifi y vuelve a abrir esta ventana.",
                "This PC isn't connected to a home network. Connect it by cable or Wi-Fi and open this window again.",
            ))
            .into_any_element(),
        };
        let others = self.other_app(cx).map(|app| {
            v_flex()
                .gap_1p5()
                .child(copyable("phone-srt-address", tr("Dirección", "Address"), app.address, cx))
                .children(app.public.map(|public| copyable("phone-srt-public", tr("En la calle", "Outside"), public, cx)))
                .child(copyable("phone-srt-password", tr("Contraseña", "Password"), app.password, cx))
                .child(note(tr("Elige «SRT», con H.264 y sonido AAC.", "Choose “SRT”, with H.264 video and AAC sound.")))
                .child(note(app.works))
        });
        v_flex()
            .gap_4()
            .child(body)
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(
                                Button::new("phone-others")
                                    .ghost()
                                    .small()
                                    .icon(if self.others { IconName::ChevronDown } else { IconName::ChevronRight })
                                    .label(tr("Usar otra app (Moblin, IRL Pro)", "Use another app (Moblin, IRL Pro)"))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_others(cx))),
                            )
                            .child(
                                Button::new("phone-unpair")
                                    .outline()
                                    .small()
                                    .label(tr("Desvincular", "Unpair"))
                                    .tooltip(tr(
                                        "Corta al celular y crea otro código: habrá que escanearlo otra vez",
                                        "Cuts off the phone and makes a new code: you'll need to scan it again",
                                    ))
                                    .on_click(on(&self.main, |m, _: &ClickEvent, _, cx| m.unpair_phone(cx))),
                            ),
                    )
                    .children(others),
            )
    }
}

/// Abre la ventana del código. Mientras está abierta, la app no sale en las
/// capturas de pantalla.
pub fn open(m: &mut MainView, window: &mut Window, cx: &mut Context<MainView>) {
    m.pair_phone(cx);
    m.secret_windows.push(window.window_handle().window_id());
    exclude_from_capture(window, true);
    let (main, ticker) = (cx.entity(), m.ticker.clone());
    let handle = window.window_handle();
    let body = cx.new(|cx| {
        let weak = main.downgrade();
        cx.on_release(move |_, cx| {
            cx.defer(move |cx| {
                let hide = weak.update(cx, |m, _| {
                    if let Some(ix) = m.secret_windows.iter().position(|id| *id == handle.window_id()) {
                        m.secret_windows.swap_remove(ix);
                    }
                    m.hides(handle.window_id())
                });
                let _ = handle.update(cx, |_, window, _| exclude_from_capture(window, hide.unwrap_or(false)));
            });
        })
        .detach();
        Pairing::new(main, &ticker, cx)
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(tr("Usa tu celular como cámara", "Use your phone as a camera"))
            .w(px(560.))
            .child(body.clone())
            .footer(DialogFooter::new().child(DialogClose::new().trigger(|b: Button| b.primary().label(tr("Hecho", "Done")))))
    });
}

/// «Voy a salir» y, mientras está puesto, lo que conviene tener listo.
fn going_out(main: &Entity<MainView>, m: &MainView, cx: &App) -> Div {
    let on = m.going_out;
    let button = Button::new("phone-going-out")
        .small()
        .label(if on { tr("Ya volví", "I'm back") } else { tr("Voy a salir", "I'm going out") })
        .tooltip(tr(
            "El PC no se suspende y sigue esperando al celular hasta que lo apagues aquí",
            "The PC won't sleep and keeps waiting for the phone until you turn it off here",
        ))
        .on_click(on_click_going_out(main, !on));
    let button = if on { button.outline() } else { button.primary() };
    let checks = on.then(|| {
        v_flex().gap_0p5().children(m.going_out_checklist().into_iter().map(|(text, ok)| {
            let (mark, color) = if ok { ("✓", palette::ok()) } else { ("✗", palette::warn()) };
            h_flex().gap_1p5().text_xs().child(div().text_color(color).child(mark)).child(text)
        }))
    });
    v_flex().gap_1p5().child(h_flex().child(button)).children(checks).text_color(cx.theme().foreground)
}

fn on_click_going_out(main: &Entity<MainView>, on: bool) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    super::main_view::on(main, move |m, _: &ClickEvent, _, cx| m.set_going_out(on, cx))
}

/// Lo del celular en las propiedades de la fuente: nombre de la fila y control.
pub fn properties(main: &Entity<MainView>, m: &MainView, cx: &App) -> Vec<(&'static str, AnyElement)> {
    let settings = &m.config.phone_camera;
    let cut = settings.cut_scene.and_then(|id| m.config.scenes.iter().find(|s| s.id == id));
    let own = tr("Pantalla «Ya vuelvo»", "“Be right back” screen");
    let minutes = |n: u32| match n {
        0 => tr("Nunca", "Never").to_string(),
        n => trf!("A los {n} minutos", "After {n} minutes"),
    };
    let scenes: Vec<(String, Option<u64>)> = std::iter::once((own.to_string(), None))
        .chain(m.config.scenes.iter().filter(|s| s.sources.iter().all(|s| s.kind != SourceKind::Phone)).map(|s| (s.name.clone(), Some(s.id))))
        .collect();
    let (chosen, end_after) = (cut.map(|s| s.id), settings.end_after);
    let weak = main.downgrade();
    let cut_menu = Button::new("phone-cut-scene")
        .outline()
        .small()
        .label(cut.map_or(own.to_string(), |s| s.name.clone()))
        .dropdown_caret(true)
        .dropdown_menu({
            let weak = weak.clone();
            move |menu, _, _| {
                scenes.iter().fold(menu, |menu, (name, id)| {
                    let (weak, id) = (weak.clone(), *id);
                    menu.item(PopupMenuItem::new(name.clone()).checked(id == chosen).on_click(move |_, _, cx| {
                        weak.update(cx, |m, cx| {
                            m.config.phone_camera.cut_scene = id;
                            m.settings_changed(cx);
                        })
                        .ok();
                    }))
                })
            }
        });
    let end_menu = Button::new("phone-end-after").outline().small().label(minutes(end_after)).dropdown_caret(true).dropdown_menu(
        move |menu, _, _| {
            PhoneCamera::END_AFTER.into_iter().fold(menu, |menu, n| {
                let weak = weak.clone();
                menu.item(PopupMenuItem::new(minutes(n)).checked(n == end_after).on_click(move |_, _, cx| {
                    weak.update(cx, |m, cx| {
                        m.config.phone_camera.end_after = n;
                        m.settings_changed(cx);
                    })
                    .ok();
                }))
            })
        },
    );
    let code = Button::new("phone-show-code")
        .outline()
        .small()
        .label(tr("Ver el código", "Show the code"))
        .on_click(on(main, |m, _: &ClickEvent, window, cx| open(m, window, cx)));
    let hint = |text: &'static str| div().text_xs().text_color(cx.theme().muted_foreground).child(text);
    vec![
        (
            tr("Celular", "Phone"),
            h_flex().gap_3().child(code).child(label(m.engine.phone(), cx)).into_any_element(),
        ),
        (
            tr("Sonido", "Sound"),
            v_flex()
                .gap_1()
                .child(
                    Switch::new("phone-sound")
                        .small()
                        .label(tr("Se oye en el directo", "Heard on stream"))
                        .checked(!settings.muted)
                        .on_change(on(main, |m, heard: &bool, _, cx| m.mute_phone(!*heard, cx))),
                )
                .child(hint(tr("Su volumen está en el mezclador.", "Its volume is in the mixer.")))
                .into_any_element(),
        ),
        (
            tr("En la calle", "Outside"),
            v_flex()
                .gap_1()
                .child(
                    Switch::new("phone-mute-pc")
                        .small()
                        .label(tr("Silenciar el micrófono del PC", "Mute the PC mic"))
                        .checked(settings.mute_pc_outside)
                        .on_change(on(main, |m, on: &bool, _, cx| {
                            m.config.phone_camera.mute_pc_outside = *on;
                            m.settings_changed(cx);
                        })),
                )
                .child(hint(tr("Vuelve a como estaba al volver a casa.", "It goes back to how it was when you're home.")))
                .into_any_element(),
        ),
        (tr("Para salir", "Going out"), going_out(main, m, cx).into_any_element()),
        (tr("Si se corta", "If it drops"), h_flex().child(cut_menu).into_any_element()),
        (
            tr("Fin del directo", "End stream"),
            v_flex()
                .gap_1()
                .child(h_flex().child(end_menu))
                .child(hint(tr("Si el celular se corta y no vuelve.", "If the phone drops and doesn't come back.")))
                .into_any_element(),
        ),
    ]
}
