//! Ventana de ajustes: destinos de emisión, codificador, vídeo, audio y grabación.

use super::main_view::{MainView, exclude_from_capture, native_window, on};
use super::twitch::lucide;
use super::{AppIcon, palette};
use crate::i18n::tr;
use crate::kick::Status as KickStatus;
use crate::tips::Status as TipsStatus;
use crate::config::{
    AUDIO_BITRATES, MicEffects, REPLAY_SECS, Canvas, Destination, EncoderKind, FRAME_RATES, H264Profile, MouseAction, Platform, RESOLUTIONS,
    RateControl, StreamQuality, ChatSound,
    Formats, RecordCodec, RecordQuality, VERTICAL_RESOLUTIONS, YouTubeClient, KickClient,
};
use crate::engine::devices::{self, DeviceInfo};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, TitleBar, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

struct DestInputs {
    id: u64,
    name: Entity<InputState>,
    server: Entity<InputState>,
    key: Entity<InputState>,
}

pub struct SettingsView {
    main: Entity<MainView>,
    tab: usize,
    /// Destino desplegado en Emisión (sólo uno a la vez).
    expanded: Option<u64>,
    dests: Vec<DestInputs>,
    bitrate: Entity<InputState>,
    youtube_bitrate: Entity<InputState>,
    vertical_bitrate: Entity<InputState>,
    record_dir: Entity<InputState>,
    /// Efectos del micrófono, en el orden de `MIC_SLIDERS`.
    mic_sliders: [Entity<SliderState>; 7],
    trying_voice: bool,
    /// Cliente OAuth de YouTube: Client ID y secreto.
    youtube_client: [Entity<InputState>; 2],
    /// Client ID de Twitch.
    twitch_client: Entity<InputState>,
    /// App de Kick: Client ID y secreto.
    kick_client: [Entity<InputState>; 2],
    /// Canal de Kick.
    kick_channel: Entity<InputState>,
    /// Token de StreamElements.
    streamelements: Entity<InputState>,
    donations: Entity<super::donations::DonationsForm>,
    /// Sección «Alertas».
    alerts: Entity<super::alerts::AlertsView>,
    /// Sección «Bot».
    bot: Entity<super::bot::BotForm>,
    /// Sección «Directo».
    show: Entity<super::show_form::ShowForm>,
    #[cfg(windows)]
    transitions: Entity<super::transitions::TransitionsView>,
    /// Idioma de los textos de ejemplo de los campos (se puede cambiar con Ajustes abierto).
    english: bool,
    _subs: Vec<Subscription>,
}

/// Deslizador de un efecto del micrófono: mínimo, máximo, paso y lo que mueve.
type MicSlider = (f32, f32, f32, fn(&mut MicEffects) -> &mut f32);
const MIC_SLIDERS: [MicSlider; 7] = [
    (-70., -15., 1., |fx| &mut fx.gate_db),
    (-12., 12., 0.5, |fx| &mut fx.bass),
    (-12., 12., 0.5, |fx| &mut fx.mid),
    (-12., 12., 0.5, |fx| &mut fx.treble),
    (0., 1., 0.05, |fx| &mut fx.de_esser),
    (-12., 12., 1., |fx| &mut fx.pitch),
    (0., 1., 0.05, |fx| &mut fx.room),
];

/// Lo que se graba en «Probar mi voz».
const VOICE_TEST: std::time::Duration = std::time::Duration::from_secs(5);

pub fn open(m: &mut MainView, window: &mut Window, cx: &mut Context<MainView>) {
    open_tab(m, 0, window, cx);
}

pub fn open_tab(m: &mut MainView, tab: usize, window: &mut Window, cx: &mut Context<MainView>) {
    open_with(m, tab, None, window, cx);
}

/// Abre Ajustes → Emisión con el destino `id` desplegado (para ponerle la clave).
pub fn open_destination(m: &mut MainView, id: u64, window: &mut Window, cx: &mut Context<MainView>) {
    // La señal vertical de YouTube se ajusta dentro de YouTube.
    let second = m.config.youtube_vertical().is_some_and(|d| d.id == id);
    let id = if second { m.config.primary_destination(Platform::YouTube).map_or(id, |d| d.id) } else { id };
    open_with(m, 0, Some(id), window, cx);
}

fn open_with(_: &mut MainView, tab: usize, expanded: Option<u64>, _: &mut Window, cx: &mut Context<MainView>) {
    // Al abrirse se pinta, y para eso `MainView` tiene que haber quedado libre.
    let main = cx.entity();
    cx.defer(move |cx| show(&main, tab, expanded, cx));
}

/// Abre la ventana de Ajustes o, si ya lo está, la trae al frente.
fn show(main: &Entity<MainView>, tab: usize, expanded: Option<u64>, cx: &mut App) {
    if let Some((handle, view)) = main.read(cx).settings_window.clone()
        && let Some(view) = view.upgrade()
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        view.update(cx, |view, cx| {
            view.tab = tab.min(SECTIONS - 1);
            view.expanded = expanded.or(view.expanded);
            cx.notify();
        });
        return;
    }
    let home = main.read(cx).window.and_then(|home| home.update(cx, |_, window, _| (native_window(window), window.bounds())).ok());
    let (owner, over) = home.map_or((None, None), |(owner, over)| (owner, Some(over)));
    let saved = main.read(cx).config.ui.settings_window.filter(|b| b.is_usable());
    let wanted = saved.map_or(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), |b| Bounds::from(b).size);
    let display = over.and_then(|b| cx.displays().into_iter().find(|d| d.bounds().contains(&b.center())));
    let bounds = match over {
        Some(over) => centered_over(over, wanted, display.as_ref().map(|d| d.visible_bounds())),
        None => Bounds::centered(None, wanted, cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display.map(|d| d.id()),
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        is_minimizable: false,
        titlebar: Some(TitlebarOptions { title: Some(tr("Ajustes", "Settings").into()), ..TitleBar::title_bar_options() }),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        // Por encima de la principal, y se oculta con ella al minimizarla.
        #[cfg(windows)]
        if let (Some(owner), Some(hwnd)) = (owner, native_window(window)) {
            crate::platform::process::set_window_owner(hwnd, owner);
        }
        #[cfg(not(windows))]
        let _ = owner;
        cx.new(|cx| SettingsWindow::new(main.clone(), tab, expanded, window, cx))
    });
    match opened {
        Ok((handle, root)) => {
            let view = root.read(cx).view.downgrade();
            main.update(cx, |m, _| m.settings_window = Some((handle, view)));
        }
        Err(e) => log::error!("No se pudo abrir la ventana de Ajustes: {e:#}"),
    }
}

/// `wanted` centrada en la ventana principal, sin salirse de su pantalla.
fn centered_over(home: Bounds<Pixels>, wanted: Size<Pixels>, screen: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let wanted = wanted.max(&size(px(MIN_WIDTH), px(MIN_HEIGHT)));
    let Some(screen) = screen else { return Bounds::centered_at(home.center(), wanted) };
    let fits = wanted.min(&screen.size);
    let centered = Bounds::centered_at(home.center(), fits).origin;
    let last = screen.bottom_right() - point(fits.width, fits.height);
    Bounds { origin: centered.min(&last).max(&screen.origin), size: fits }
}

fn build(main: &Entity<MainView>, tab: usize, expanded: Option<u64>, window: &mut Window, cx: &mut App) -> Entity<SettingsView> {
    let m = main.read(cx);
    let config = m.config.clone();
    let twitch = m.twitch.clone();
    let youtube = m.youtube.clone();
    let kick = m.kick.clone();
    let kick_account = m.kick_account.clone();
    let tips = m.tips.clone();
    let donations = m.donations.clone();
    let bot = m.bot.clone();
    let live = m.live_signal.clone();
    let main = main.clone();
    cx.new(|cx| {
        let mut view = SettingsView::new(main, twitch, youtube, kick, kick_account, tips, &donations, &bot, live, &config, window, cx);
        view.tab = tab.min(SECTIONS - 1);
        view.expanded = expanded;
        view
    })
}

/// La ventana de Ajustes: se mueve y se agranda como cualquiera, y recuerda lo que mide.
struct SettingsWindow {
    view: Entity<SettingsView>,
    nav: Entity<SettingsNav>,
    focus: FocusHandle,
    /// Fuera de las capturas de pantalla, como la ventana principal.
    _subs: Vec<Subscription>,
}

impl SettingsWindow {
    fn new(main: Entity<MainView>, tab: usize, expanded: Option<u64>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = build(&main, tab, expanded, window, cx);
        let nav = cx.new(|cx| SettingsNav { _sub: cx.observe(&view, |_, _, cx| cx.notify()), view: view.clone() });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        if main.read(cx).config.ui.hide_window {
            exclude_from_capture(window, true);
        }
        let closing = view.clone();
        window.on_window_should_close(cx, move |_, cx| closing.update(cx, |view, cx| view.can_close(cx)));
        let _subs = vec![
            cx.observe_window_bounds(window, move |_, window, cx| {
                let bounds = window.window_bounds().get_bounds();
                main.update(cx, |m, _| m.settings_moved(bounds));
            }),
        ];
        Self { view, nav, focus, _subs }
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" && this.view.update(cx, |view, cx| view.can_close(cx)) {
                    window.remove_window();
                }
            }))
            .child(
                TitleBar::new()
                    .h(px(32.))
                    .bg(theme.title_bar)
                    .border_color(theme.border)
                    .child(div().text_xs().font_semibold().child(tr("Ajustes", "Settings"))),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    // Cacheados: cada uno sólo se rehace cuando cambia.
                    .child(AnyView::from(self.nav.clone()).cached(StyleRefinement::default().flex_none().w(px(NAV_WIDTH)).h_full()))
                    .child(AnyView::from(self.view.clone()).cached(StyleRefinement::default().flex_1().min_w_0().h_full())),
            )
    }
}

pub const SECTIONS: usize = 10;
pub const AUDIO_TAB: usize = 3;
/// Índice de la sección «Alertas».
pub const ALERTS_TAB: usize = 5;
const BOT_TAB: usize = 6;
pub const SHOW_TAB: usize = 7;
pub const TRANSITIONS_TAB: usize = 8;
/// Tamaño de la ventana la primera vez.
const WINDOW_WIDTH: f32 = 940.;
const WINDOW_HEIGHT: f32 = 720.;
const MIN_WIDTH: f32 = 660.;
const MIN_HEIGHT: f32 = 420.;
/// El cuerpo no se ensancha más: los controles quedarían lejos de su nombre.
pub(super) const BODY_WIDTH: f32 = 980.;
const NAV_WIDTH: f32 = 208.;

/// Secciones de Ajustes, en el idioma actual y en el orden de la barra lateral
/// (`open_tab` recibe su índice).
fn tabs() -> [&'static str; SECTIONS] {
    [
        tr("Emisión", "Stream"),
        tr("Salida", "Output"),
        tr("Vídeo", "Video"),
        tr("Audio", "Audio"),
        tr("Grabación", "Recording"),
        tr("Alertas", "Alerts"),
        "Bot",
        tr("Directo", "Live"),
        tr("Transiciones", "Transitions"),
        tr("General", "General"),
    ]
}

/// Lo que se ajusta en cada sección, bajo su título.
fn section_lead(ix: usize) -> &'static str {
    match ix {
        0 => tr("Adónde va el directo y con qué clave.", "Where your stream goes, and with which key."),
        1 => tr("Cómo se codifican el vídeo y el audio de la emisión.", "How the stream's video and audio are encoded."),
        2 => tr("Resolución, fotogramas y lienzo vertical.", "Resolution, frame rate and the vertical canvas."),
        3 if cfg!(windows) => tr("Micrófono y sonido del equipo.", "Microphone and PC sound."),
        3 => tr("Micrófono y sonido del Mac.", "Microphone and Mac sound."),
        4 => tr("Dónde y con qué calidad se guardan las grabaciones.", "Where recordings go, and at what quality."),
        ALERTS_TAB => tr("Avisos de seguidores, suscripciones y donaciones en el directo.", "On-stream alerts for followers, subscriptions and donations."),
        BOT_TAB => tr("Comandos, mensajes automáticos, filtro de spam, puntos y sorteos.", "Commands, timed messages, spam filter, points and giveaways."),
        SHOW_TAB => tr("Control desde el celular, sonidos, raids, clips automáticos y subtítulos.", "Phone control, sounds, raids, automatic clips and captions."),
        TRANSITIONS_TAB => tr("Crea y retoca las animaciones que salen al cambiar de escena.", "Create and tweak the animations shown between scenes."),
        _ if cfg!(windows) => tr("Idioma, privacidad y atajos.", "Language, privacy and shortcuts."),
        _ => tr("Idioma, notificaciones y botones del ratón.", "Language, notifications and mouse buttons."),
    }
}

fn section_icon(ix: usize) -> Icon {
    match ix {
        0 => AppIcon::Radio.icon(),
        1 => lucide("settings-2"),
        2 => AppIcon::Monitor.icon(),
        3 => AppIcon::Volume.icon(),
        4 => AppIcon::Record.icon(),
        ALERTS_TAB => AppIcon::Sparkles.icon(),
        BOT_TAB => AppIcon::MessageSquare.icon(),
        SHOW_TAB => AppIcon::Smartphone.icon(),
        TRANSITIONS_TAB => AppIcon::Blend.icon(),
        _ => lucide("settings"),
    }
}

/// Barra lateral de Ajustes (cacheada aparte del cuerpo).
struct SettingsNav {
    view: Entity<SettingsView>,
    _sub: Subscription,
}

impl Render for SettingsNav {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.view.read(cx);
        let selected = view.tab;
        let config = &view.main.read(cx).config;
        let second = config.youtube_vertical().map(|d| d.id);
        let active = config.destinations.iter().filter(|d| d.enabled && Some(d.id) != second).count();
        let theme = cx.theme();
        v_flex()
            .size_full()
            .px_3()
            .pt_5()
            .pb_4()
            .gap_0p5()
            .bg(theme.title_bar)
            .border_r_1()
            .border_color(theme.border)
            .children((0..SECTIONS).map(|ix| {
                let on = ix == selected;
                let view = self.view.clone();
                h_flex()
                    .id(("settings-section", ix))
                    .debug_selector(move || format!("settings-section-{ix}"))
                    .h(px(34.))
                    .px_2p5()
                    .gap_2p5()
                    .rounded(theme.radius)
                    .text_sm()
                    .cursor_pointer()
                    .map(|el| {
                        if on {
                            el.bg(palette::row_selected()).text_color(theme.foreground).font_medium()
                        } else {
                            el.text_color(theme.muted_foreground).hover(|s| s.bg(palette::row_hover()).text_color(theme.foreground))
                        }
                    })
                    .child(section_icon(ix).size(px(16.)).text_color(if on { palette::accent() } else { theme.muted_foreground }))
                    .child(div().flex_1().child(tabs()[ix]))
                    // Destinos activos: se ve de un vistazo adónde saldría el directo.
                    .when(ix == 0 && active > 0, |el| {
                        el.child(
                            div()
                                .px_1p5()
                                .rounded_full()
                                .bg(palette::ok().opacity(0.14))
                                .text_xs()
                                .font_medium()
                                .text_color(palette::ok())
                                .child(active.to_string()),
                        )
                    })
                    .on_click(move |_, _, cx| view.update(cx, |this, cx| this.set_tab(ix, cx)))
            }))
            .child(div().flex_1())
            .child(div().px_2().text_xs().text_color(theme.muted_foreground).child(concat!("NEXARA LIVE ", env!("CARGO_PKG_VERSION"))))
    }
}

impl SettingsView {
    fn new(
        main: Entity<MainView>,
        twitch: Entity<super::twitch::Twitch>,
        youtube: Entity<super::youtube::YouTube>,
        kick: Entity<super::kick::Kick>,
        kick_account: Entity<super::kick_account::KickAccount>,
        tips: Entity<super::tips::Tips>,
        donations: &Entity<super::donations::Donations>,
        bot: &Entity<super::bot::Bot>,
        live: Entity<super::main_view::Ticker>,
        config: &crate::config::Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subs = vec![
            // Al conectar Twitch la clave cambia fuera de este formulario: se refleja aquí.
            cx.observe_in(&main, window, |this: &mut Self, main, window, cx| {
                this.sync_dest_inputs(&main, window, cx);
                this.sync_voice(window, cx);
                this.sync_placeholders(window, cx);
                cx.notify();
            }),
            cx.observe(&twitch, |_, _, cx| cx.notify()),
            cx.observe(&youtube, |_, _, cx| cx.notify()),
            cx.observe(&kick, |_, _, cx| cx.notify()),
            cx.observe(&kick_account, |_, _, cx| cx.notify()),
            cx.observe(&tips, |_, _, cx| cx.notify()),
            // Estado de Enhanced Broadcasting durante el directo.
            cx.observe(&live, |_, _, cx| cx.notify()),
            // Al cerrar Ajustes deja de esperar el botón del ratón que se iba a asignar.
            cx.on_release(|this: &mut Self, cx| {
                this.main.update(cx, |m, cx| {
                    if m.mouse_learning {
                        m.learn_mouse_button(false, cx);
                    }
                })
            }),
        ];
        let bitrate = cx.new(|cx| {
            InputState::new(window, cx).default_value(config.output.video_bitrate_kbps.to_string()).placeholder("6000")
        });
        subs.push(cx.subscribe(&bitrate, |this: &mut Self, state, ev: &InputEvent, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            if let Ok(kbps) = state.read(cx).value().trim().parse::<u32>() {
                if (200..=100_000).contains(&kbps) {
                    this.main.update(cx, |m, cx| {
                        m.config.output.video_bitrate_kbps = kbps;
                        m.settings_changed(cx);
                    });
                }
            }
        }));
        let youtube_bitrate = cx.new(|cx| {
            InputState::new(window, cx).default_value(config.output.youtube_bitrate_kbps.to_string()).placeholder("17000")
        });
        subs.push(cx.subscribe(&youtube_bitrate, |this: &mut Self, state, ev: &InputEvent, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            if let Ok(kbps) = state.read(cx).value().trim().parse::<u32>()
                && (200..=Platform::YouTube.max_bitrate_kbps()).contains(&kbps)
            {
                this.main.update(cx, |m, cx| {
                    m.config.output.youtube_bitrate_kbps = kbps;
                    m.settings_changed(cx);
                });
            }
        }));
        let vertical_bitrate = cx.new(|cx| {
            InputState::new(window, cx).default_value(config.vertical.bitrate_kbps.to_string()).placeholder("6000")
        });
        subs.push(cx.subscribe(&vertical_bitrate, |this: &mut Self, state, ev: &InputEvent, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            if let Ok(kbps) = state.read(cx).value().trim().parse::<u32>()
                && (200..=100_000).contains(&kbps)
            {
                this.main.update(cx, |m, cx| {
                    m.config.vertical.bitrate_kbps = kbps;
                    m.settings_changed(cx);
                });
            }
        }));
        let record_dir = cx.new(|cx| InputState::new(window, cx).default_value(config.output.record_dir.clone()));
        subs.push(cx.subscribe(&record_dir, |this: &mut Self, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let dir = state.read(cx).value().trim().to_string();
                if !dir.is_empty() {
                    this.main.update(cx, |m, cx| {
                        m.config.output.record_dir = dir;
                        m.settings_changed(cx);
                    });
                }
            }
        }));
        let mut mic = config.audio.mic_effects;
        let mic_sliders = MIC_SLIDERS.map(|(min, max, step, value)| {
            let start = *value(&mut mic);
            let slider = cx.new(|_| SliderState::new().min(min).max(max).step(step).default_value(start));
            subs.push(cx.subscribe(&slider, move |this: &mut Self, slider, _: &SliderEvent, cx| {
                let v = slider.read(cx).value().start();
                this.main.update(cx, |m, cx| {
                    *value(&mut m.config.audio.mic_effects) = v;
                    m.audio_changed(cx);
                });
                cx.notify();
            }));
            slider
        });
        let saved = &config.youtube_client;
        let set_id: fn(&mut YouTubeClient, String) = |c, v| c.id = v;
        let set_secret: fn(&mut YouTubeClient, String) = |c, v| c.secret = v;
        let [id_placeholder, secret_placeholder] = youtube_client_placeholders();
        let youtube_client = [
            (&saved.id, id_placeholder, false, set_id),
            (&saved.secret, secret_placeholder, true, set_secret),
        ]
        .map(|(value, placeholder, masked, set)| {
            let state =
                cx.new(|cx| InputState::new(window, cx).default_value(value.clone()).placeholder(placeholder).masked(masked));
            subs.push(cx.subscribe(&state, move |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let value = state.read(cx).value().trim().to_string();
                    this.main.update(cx, |m, cx| {
                        set(&mut m.config.youtube_client, value);
                        m.settings_changed(cx);
                    });
                }
            }));
            state
        });
        let saved = &config.kick_client;
        let set_id: fn(&mut KickClient, String) = |c, v| c.id = v;
        let set_secret: fn(&mut KickClient, String) = |c, v| c.secret = v;
        let [id_placeholder, secret_placeholder] = kick_client_placeholders();
        let kick_client = [
            (&saved.id, id_placeholder, false, set_id),
            (&saved.secret, secret_placeholder, true, set_secret),
        ]
        .map(|(value, placeholder, masked, set)| {
            let state =
                cx.new(|cx| InputState::new(window, cx).default_value(value.clone()).placeholder(placeholder).masked(masked));
            subs.push(cx.subscribe(&state, move |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let value = state.read(cx).value().trim().to_string();
                    this.main.update(cx, |m, cx| {
                        set(&mut m.config.kick_client, value);
                        m.settings_changed(cx);
                    });
                }
            }));
            state
        });
        let kick_channel =
            cx.new(|cx| InputState::new(window, cx).default_value(config.kick_channel.clone()).placeholder("kick.com/…"));
        subs.push(cx.subscribe(&kick_channel, |this: &mut Self, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let value = state.read(cx).value().trim().to_string();
                // Fuera de `main.update`: quitar el chat anterior puede tocar `MainView`.
                let kick = this.main.read(cx).kick.clone();
                kick.update(cx, |k, cx| k.follow(&value, true, cx));
                this.main.update(cx, |m, cx| {
                    if m.config.kick_channel.is_empty() && !value.is_empty() {
                        m.config.ui.twitch_panel = true;
                    }
                    m.config.kick_channel = value;
                    m.settings_changed(cx);
                });
            }
        }));
        let alerts = cx.new(|cx| super::alerts::AlertsView::new(main.clone(), config.alerts.clone(), window, cx));
        let bot = cx.new(|cx| super::bot::BotForm::new(main.clone(), bot, config.bot.clone(), window, cx));
        let show = {
            let show = main.read(cx).show.clone();
            cx.new(|cx| super::show_form::ShowForm::new(main.clone(), &show, config, window, cx))
        };
        #[cfg(windows)]
        let transitions = cx.new(|cx| super::transitions::TransitionsView::new(main.clone(), cx));
        let donations =
            cx.new(|cx| super::donations::DonationsForm::new(main.clone(), donations, config.donations.clone(), window, cx));
        let streamelements = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(config.streamelements_token.clone())
                .placeholder("JWT Token")
                .masked(true)
        });
        subs.push(cx.subscribe(&streamelements, |this: &mut Self, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let value = state.read(cx).value().trim().to_string();
                this.main.update(cx, |m, cx| {
                    m.tips.update(cx, |t, cx| t.follow(&value, true, cx));
                    m.config.streamelements_token = value;
                    m.settings_changed(cx);
                });
            }
        }));
        let twitch_client =
            cx.new(|cx| InputState::new(window, cx).default_value(config.twitch_client.clone()).placeholder("Client ID"));
        subs.push(cx.subscribe(&twitch_client, |this: &mut Self, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let value = state.read(cx).value().trim().to_string();
                this.main.update(cx, |m, cx| {
                    m.config.twitch_client = value;
                    m.settings_changed(cx);
                });
            }
        }));
        let mut this = Self {
            main,
            tab: 0,
            expanded: None,
            dests: Vec::new(),
            bitrate,
            youtube_bitrate,
            vertical_bitrate,
            record_dir,
            mic_sliders,
            trying_voice: false,
            youtube_client,
            twitch_client,
            kick_client,
            kick_channel,
            streamelements,
            donations,
            alerts,
            bot,
            show,
            #[cfg(windows)]
            transitions,
            english: crate::i18n::is_english(),
            _subs: subs,
        };
        for dest in &config.destinations {
            this.add_dest_inputs(dest, window, cx);
        }
        this
    }

    /// Con una transición a medias, la enseña y pregunta antes de cerrar.
    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        #[cfg(windows)]
        if self.transitions.update(cx, |t, cx| t.keep_open(cx)) {
            self.tab = TRANSITIONS_TAB;
            cx.notify();
            return false;
        }
        let _ = cx;
        true
    }

    fn add_dest_inputs(&mut self, dest: &Destination, window: &mut Window, cx: &mut Context<Self>) {
        let id = dest.id;
        let mut field = |value: &str,
                         placeholder: &'static str,
                         masked: bool,
                         set: fn(&mut Destination, String),
                         cx: &mut Context<Self>| {
            let state = cx.new(|cx| {
                InputState::new(window, cx).default_value(value.to_string()).placeholder(placeholder).masked(masked)
            });
            self._subs.push(cx.subscribe(&state, move |this: &mut Self, state, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let value = state.read(cx).value().trim().to_string();
                this.main.update(cx, |m, cx| {
                    if let Some(dest) = m.config.destinations.iter_mut().find(|d| d.id == id) {
                        let was_ready = dest.is_configured();
                        set(dest, value);
                        let now_ready = !was_ready && dest.is_configured();
                        // Un destino sin clave o servidor no puede quedar activo.
                        if !dest.is_configured() {
                            dest.enabled = false;
                        }
                        // Al ponerle la clave, el vertical de YouTube se activa con YouTube.
                        let second = m.config.youtube_vertical().is_some_and(|d| d.id == id);
                        let youtube_on = m.config.primary_destination(Platform::YouTube).is_some_and(|d| d.enabled);
                        if now_ready && second && youtube_on && !m.engine.is_streaming() {
                            m.config.destinations.iter_mut().filter(|d| d.id == id).for_each(|d| d.enabled = true);
                        }
                        m.settings_changed(cx);
                    }
                });
            }));
            state
        };
        let [name_placeholder, server_placeholder, key_placeholder] = dest_placeholders();
        let name = field(&dest.name, name_placeholder, false, |d, v| d.name = if v.is_empty() { d.platform.label().into() } else { v }, cx);
        let server = field(&dest.server, server_placeholder, false, |d, v| d.server = v, cx);
        let key = field(&dest.key, key_placeholder, true, |d, v| d.key = v, cx);
        self.dests.push(DestInputs { id, name, server, key });
    }

    /// Pone en el idioma actual los textos de ejemplo de los campos.
    fn sync_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let english = crate::i18n::is_english();
        if english == self.english {
            return;
        }
        self.english = english;
        let mut set = |input: &Entity<InputState>, text: &'static str| {
            input.update(cx, |s, cx| s.set_placeholder(text, window, cx));
        };
        for dest in &self.dests {
            for (input, text) in [&dest.name, &dest.server, &dest.key].into_iter().zip(dest_placeholders()) {
                set(input, text);
            }
        }
        for (input, text) in self.youtube_client.iter().zip(youtube_client_placeholders()) {
            set(input, text);
        }
        for (input, text) in self.kick_client.iter().zip(kick_client_placeholders()) {
            set(input, text);
        }
    }

    /// Crea los campos de destinos nuevos y actualiza las claves o servidores cambiados desde fuera.
    fn sync_dest_inputs(&mut self, main: &Entity<MainView>, window: &mut Window, cx: &mut Context<Self>) {
        // Se llama con cada cambio de la app: sólo se copia lo que hay que tocar.
        let (mut missing, mut updates) = (Vec::new(), Vec::new());
        for dest in &main.read(cx).config.destinations {
            match self.dests.iter().find(|d| d.id == dest.id) {
                None => missing.push(dest.clone()),
                Some(inputs) => {
                    if inputs.server.read(cx).value().trim() != dest.server {
                        updates.push((inputs.server.clone(), dest.server.clone()));
                    }
                    if inputs.key.read(cx).value().trim() != dest.key {
                        updates.push((inputs.key.clone(), dest.key.clone()));
                    }
                }
            }
        }
        for dest in &missing {
            self.add_dest_inputs(dest, window, cx);
        }
        for (input, value) in updates {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }

    fn set_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            cx.notify();
        }
    }

    /// Despliega el destino `id` o, si ya lo estaba, lo pliega.
    fn toggle_dest(&mut self, id: u64, cx: &mut Context<Self>) {
        self.expanded = if self.expanded == Some(id) { None } else { Some(id) };
        cx.notify();
    }

    fn add_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dest = Destination::new(Platform::Custom);
        self.add_dest_inputs(&dest, window, cx);
        self.expanded = Some(dest.id);
        self.main.update(cx, |m, cx| {
            m.config.destinations.push(dest);
            m.settings_changed(cx);
        });
    }

    fn remove_dest(&mut self, id: u64, cx: &mut Context<Self>) {
        self.dests.retain(|d| d.id != id);
        self.main.update(cx, |m, cx| {
            m.config.destinations.retain(|d| d.id != id);
            m.settings_changed(cx);
        });
    }
}

/// Textos de ejemplo de los campos de un destino: nombre, servidor y clave.
fn dest_placeholders() -> [&'static str; 3] {
    [tr("Nombre", "Name"), tr("rtmps://servidor/app", "rtmps://server/app"), tr("Clave de emisión", "Stream key")]
}

/// Textos de ejemplo del cliente OAuth de YouTube: Client ID y secreto.
fn youtube_client_placeholders() -> [&'static str; 2] {
    ["Client ID (….apps.googleusercontent.com)", tr("Secreto del cliente", "Client secret")]
}

/// Textos de ejemplo de la app de Kick: Client ID y secreto.
fn kick_client_placeholders() -> [&'static str; 2] {
    ["Client ID", tr("Secreto del cliente", "Client secret")]
}

/// Opciones del selector de micrófono: el predeterminado del sistema (con el
/// nombre del que es ahora), los conectados y, si el elegido no está conectado,
/// ese mismo marcado como tal para que se vea cuál era.
pub fn mic_choices(
    mics: &[DeviceInfo],
    default: Option<&DeviceInfo>,
    current: &Option<String>,
) -> Vec<(String, Option<String>)> {
    let default = match default {
        Some(d) => trf!("Predeterminado del sistema ({})", "System default ({})", d.name),
        None => tr("Predeterminado del sistema", "System default").into(),
    };
    let mut out = vec![(default, None)];
    out.extend(mics.iter().map(|d| (d.name.clone(), Some(d.id.clone()))));
    if !out.iter().any(|(_, id)| id == current) {
        let name = current
            .as_deref()
            .and_then(devices::name_from_unique_id)
            .unwrap_or_else(|| tr("Micrófono", "Microphone").into());
        out.push((trf!("{name} (no conectado)", "{name} (not connected)"), current.clone()));
    }
    out
}

/// Selector desplegable de una opción entre varias.
pub(super) fn choice<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    main: &Entity<MainView>,
    options: Vec<(String, T)>,
    current: T,
    disabled: bool,
    apply: impl Fn(&mut MainView, T, &mut Context<MainView>) + Clone + 'static,
) -> AnyElement {
    let label = options.iter().find(|(_, v)| *v == current).map(|(l, _)| l.clone()).unwrap_or_else(|| "—".into());
    let button = Button::new(id).outline().small().label(label).dropdown_caret(true);
    if disabled {
        return button.disabled(true).into_any_element();
    }
    let weak = main.downgrade();
    button
        .dropdown_menu(move |mut menu, _, _| {
            for (label, value) in options.iter().cloned() {
                let (weak, apply) = (weak.clone(), apply.clone());
                let checked = value == current;
                menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(move |_, _, cx| {
                    weak.update(cx, |m, cx| apply(m, value.clone(), cx)).ok();
                }));
            }
            menu
        })
        .into_any_element()
}

/// Título de un grupo de ajustes, en mayúsculas sobre su tarjeta.
fn group_title(title: &'static str, cx: &App) -> Div {
    div()
        .px_1()
        .text_xs()
        .font_family(super::HEADING_FONT)
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(title.to_uppercase())
}

/// Tarjeta con una fila por ajuste, separadas por una línea.
fn card(rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex().rounded(theme.radius_lg).border_1().border_color(theme.border).bg(palette::panel()).children(
        rows.into_iter()
            .enumerate()
            .map(|(i, row)| div().when(i > 0, |el| el.border_t_1().border_color(theme.border)).child(row)),
    )
}

/// Grupo de ajustes: su título y la tarjeta con sus filas.
pub(super) fn group(title: &'static str, rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    v_flex().gap_2().child(group_title(title, cx)).child(card(rows, cx))
}

/// Fila de un ajuste: el nombre y su explicación a la izquierda, el control a la derecha.
pub(super) fn row(label: impl Into<SharedString>, hint: Option<&'static str>, control: impl IntoElement, cx: &App) -> AnyElement {
    h_flex()
        .gap_6()
        .px_4()
        .py_3()
        .min_h(px(52.))
        .child(row_label(label, hint, cx).flex_1())
        .child(h_flex().flex_none().max_w(px(340.)).justify_end().child(control))
        .into_any_element()
}

/// Fila de un ajuste con un control ancho (una ruta, por ejemplo): va debajo del nombre.
pub(super) fn row_stacked(label: impl Into<SharedString>, hint: Option<&'static str>, control: impl IntoElement, cx: &App) -> AnyElement {
    v_flex().gap_2p5().px_4().py_3().child(row_label(label, hint, cx)).child(control).into_any_element()
}

fn row_label(label: impl Into<SharedString>, hint: Option<&'static str>, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap_0p5()
        .child(div().text_sm().child(label.into()))
        .when_some(hint, |el, hint| el.child(div().text_xs().text_color(cx.theme().muted_foreground).child(hint)))
}

/// Campo con su nombre encima, dentro de un destino desplegado.
fn labeled(label: &'static str, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap_1p5()
        .child(div().text_xs().font_medium().text_color(cx.theme().muted_foreground).child(label))
        .child(control)
}

/// Nota bajo un grupo.
pub(super) fn footnote(text: impl Into<SharedString>, cx: &App) -> Div {
    div().px_1().text_xs().text_color(cx.theme().muted_foreground).child(text.into())
}

/// Estado de un destino: listo, le falta la clave o está sin configurar.
fn dest_status(dest: &Destination, cx: &App) -> (&'static str, Hsla) {
    if dest.is_configured() {
        (tr("Listo", "Ready"), palette::ok())
    } else if dest.server.trim().is_empty() {
        (tr("Sin configurar", "Not set up"), cx.theme().muted_foreground)
    } else {
        (tr("Falta la clave", "Missing key"), palette::warn())
    }
}

/// Etiqueta pequeña de una opción activa en un destino (modo prueba, Enhanced Broadcasting).
fn tag(text: &'static str, color: Hsla) -> Div {
    div().px_1p5().py_0p5().rounded(px(4.)).bg(color.opacity(0.14)).text_xs().font_medium().text_color(color).child(text)
}

/// Lienzo que recibe un destino, con su icono.
fn canvas_chip(canvas: Canvas, both: bool, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let icon = match canvas {
        _ if both => AppIcon::Layers.icon(),
        Canvas::Main => AppIcon::Monitor.icon(),
        Canvas::Vertical => AppIcon::Smartphone.icon(),
    };
    h_flex()
        .flex_none()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.))
        .bg(cx.theme().muted)
        .text_xs()
        .text_color(muted)
        .child(icon.size(px(12.)).text_color(muted))
        .child(if both { both_label() } else { canvas.label() })
}

fn both_label() -> &'static str {
    tr("Horizontal y vertical", "Horizontal and vertical")
}

#[derive(Clone, Copy)]
enum TwitchOption {
    Enhanced,
    DualFormat,
    Qhd,
    TestMode,
}

/// Cambia una opción de Twitch del destino `id`.
fn set_twitch(main: &Entity<MainView>, id: u64, option: TwitchOption) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    on(main, move |m: &mut MainView, on: &bool, _, cx| {
        if let Some(d) = m.config.destinations.iter_mut().find(|d| d.id == id) {
            match option {
                TwitchOption::Enhanced => d.enhanced = *on,
                TwitchOption::DualFormat => d.enhanced_vertical = *on,
                TwitchOption::Qhd => d.enhanced_qhd = *on,
                TwitchOption::TestMode => d.bandwidth_test = *on,
            }
            m.settings_changed(cx);
        }
    })
}

/// Opciones propias de Twitch: Enhanced Broadcasting (con Dual Format y su
/// estado en directo) y el modo prueba.
fn twitch_block(ix: usize, dest: &Destination, main: &Entity<MainView>, m: &MainView, cx: &App) -> Div {
    use crate::engine::enhanced::EnhancedState;
    let theme = cx.theme();
    let main = main.clone();
    let id = dest.id;
    let vertical_on = m.config.vertical.enabled;
    let status = (dest.enhanced && m.stats.streaming).then(|| m.stats.enhanced.clone()).flatten().map(|state| match state {
        EnhancedState::Preparing => {
            (tr("Pidiendo las calidades a Twitch…", "Requesting qualities from Twitch…").to_string(), theme.muted_foreground)
        }
        EnhancedState::Active { summary, warning } => (
            match warning {
                Some(w) => trf!("En directo: {summary}. Aviso de Twitch: {w}", "Live: {summary}. Twitch warning: {w}"),
                None => trf!("En directo: {summary}", "Live: {summary}"),
            },
            palette::ok(),
        ),
        EnhancedState::Fallback(reason) => (
            trf!(
                "No disponible ({reason}). Twitch recibe la emisión normal.",
                "Unavailable ({reason}). Twitch gets the regular stream."
            ),
            palette::warn(),
        ),
    });
    let hint = |text: &'static str| div().text_xs().text_color(theme.muted_foreground).child(text);
    v_flex()
        .gap_1p5()
        .pt_1()
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_1().text_sm().child("Enhanced Broadcasting"))
                .child(Switch::new(("enhanced", ix)).small().checked(dest.enhanced).on_change(set_twitch(&main, id, TwitchOption::Enhanced))),
        )
        .child(hint(tr(
            "NEXARA LIVE codifica aquí las calidades que pide Twitch (en el Media Engine, sin CPU) y las envía juntas: \
             tus espectadores eligen calidad sin depender de la transcodificación de Twitch.",
            "NEXARA LIVE encodes the qualities Twitch asks for here (on the Media Engine, no CPU) and sends them \
             together: your viewers pick a quality without relying on Twitch transcoding.",
        )))
        .when(dest.enhanced, |el| {
            el.child(
                h_flex()
                    .gap_2()
                    .pt_1()
                    .child(div().flex_1().text_sm().child(tr("Dual Format: también en vertical", "Dual Format: vertical too")))
                    .child(
                        Switch::new(("enhanced-vertical", ix))
                            .small()
                            .checked(dest.enhanced_vertical && vertical_on)
                            .disabled(!vertical_on)
                            .on_change(set_twitch(&main, id, TwitchOption::DualFormat)),
                    ),
            )
            .child(hint(if vertical_on {
                tr(
                    "Envía también el lienzo vertical: Twitch lo muestra a quien ve el directo en el móvil.",
                    "Also sends the vertical canvas: Twitch shows it to viewers watching on mobile.",
                )
            } else {
                tr(
                    "Activa el lienzo vertical en Ajustes → Vídeo para enviarlo también.",
                    "Turn on the vertical canvas in Settings → Video to send it too.",
                )
            }))
        })
        .when(dest.enhanced, |el| {
            el.child(
                h_flex()
                    .gap_2()
                    .pt_1()
                    .child(div().flex_1().text_sm().child(tr("Ofrecer 1440p a Twitch", "Offer 1440p to Twitch")))
                    .child(
                        Switch::new(("enhanced-qhd", ix))
                            .small()
                            .checked(dest.enhanced_qhd)
                            .on_change(set_twitch(&main, id, TwitchOption::Qhd)),
                    ),
            )
            .child(hint(tr(
                "Sólo para Afiliados y Partners: Twitch decide si lo acepta y con qué bitrate. Los demás destinos no cambian.",
                "Affiliates and Partners only: Twitch decides whether to take it and at what bitrate. Other destinations don't change.",
            )))
        })
        .when(dest.enhanced && vertical_on && dest.canvas == Canvas::Vertical, |el| {
            el.child(hint(tr(
                "Sólo funciona con Twitch en el lienzo principal; en el vertical emite como siempre.",
                "Only works with Twitch on the main canvas; on the vertical one it streams as usual.",
            )))
        })
        .when(dest.enhanced && m.engine.is_streaming() && status.is_none(), |el| {
            el.child(hint(tr("Se aplicará en la próxima emisión.", "Applies from the next stream.")))
        })
        .when_some(status, |el, (text, color)| el.child(div().text_xs().text_color(color).child(text)))
        .child(
            h_flex()
                .gap_2()
                .pt_2()
                .child(div().flex_1().text_sm().child(tr("Modo prueba: no sale en directo", "Test mode: doesn't go live")))
                .child(
                    Switch::new(("twitch-test", ix))
                        .small()
                        .checked(dest.bandwidth_test)
                        .on_change(set_twitch(&main, id, TwitchOption::TestMode)),
                ),
        )
        .child(hint(tr(
            "Twitch recibe la emisión pero no la publica ni avisa a tus seguidores (bandwidthtest). \
             Sirve para probar la conexión y Enhanced Broadcasting.",
            "Twitch receives the stream but doesn't publish it or notify your followers (bandwidthtest). \
             Useful for testing the connection and Enhanced Broadcasting.",
        )))
        .when(dest.bandwidth_test, |el| {
            el.child(
                h_flex().child(
                    Button::new(("twitch-inspector", ix))
                        .xsmall()
                        .ghost()
                        .icon(IconName::ExternalLink)
                        .label(tr("Ver la prueba en Twitch Inspector", "View the test in Twitch Inspector"))
                        .on_click(|_, _, cx| cx.open_url("https://inspector.twitch.tv")),
                ),
            )
        })
}

fn notice(text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .gap_2()
        .px_3()
        .py_2p5()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(palette::warn().opacity(0.25))
        .bg(palette::warn().opacity(0.08))
        .text_color(palette::warn())
        .text_xs()
        .child(Icon::new(IconName::TriangleAlert).size(px(14.)).flex_none())
        .child(div().flex_1().child(text.into()))
}

impl SettingsView {
    fn stream_tab(&self, cx: &mut Context<Self>) -> Div {
        let main = self.main.clone();
        let m = main.read(cx);
        let auto_reconnect = m.config.output.auto_reconnect;
        let dests: Vec<Destination> = m.config.destinations.clone();
        // La señal vertical de YouTube va dentro de YouTube, no en una fila propia.
        let second = m.config.youtube_vertical().map(|d| d.id);
        let shown: Vec<(usize, &Destination)> = dests.iter().enumerate().filter(|(_, d)| Some(d.id) != second).collect();
        let (active, total) = (shown.iter().filter(|(_, d)| d.enabled).count(), shown.len());
        let last = shown.last().map_or(0, |(ix, _)| *ix);
        let rows: Vec<AnyElement> =
            shown.into_iter().filter_map(|(ix, dest)| self.dest_row(ix, ix == 0, ix == last, dest, cx)).collect();
        let add_custom = Button::new("add-custom")
            .outline()
            .small()
            .icon(IconName::Plus)
            .label(tr("Añadir RTMP personalizado", "Add custom RTMP"))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.add_custom(window, cx)));
        let tips = main.read(cx).tips.read(cx);
        let muted = cx.theme().muted_foreground;
        let (tips_text, tips_color) = match &tips.status {
            _ if !tips.is_set() => (
                tr(
                    "En streamelements.com, pulsa tu avatar, elige tu canal y copia el «JWT Token». No lo compartas: da acceso a tu cuenta.",
                    "On streamelements.com, click your avatar, choose your channel and copy the “JWT Token”. Don't share it: it gives access to your account.",
                )
                .to_string(),
                muted,
            ),
            TipsStatus::Connecting => (tr("Conectando…", "Connecting…").into(), muted),
            TipsStatus::Connected => (tr("Conectado", "Connected").into(), palette::ok()),
            TipsStatus::Error(error) => (error.clone(), palette::warn()),
        };
        let cx: &App = cx;
        v_flex()
            .gap_6()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .child(group_title(tr("Destinos", "Destinations"), cx))
                            .child(div().flex_1())
                            .child(footnote(trf!("{active} de {total} activos", "{active} of {total} on"), cx)),
                    )
                    .child(card(rows, cx))
                    .child(h_flex().gap_2().pt_1().child(add_custom)),
            )
            .child(self.donations.clone())
            .child(
                group(
                    tr("Donaciones con StreamElements", "Donations with StreamElements"),
                    [row_stacked(
                        "StreamElements",
                        Some(tr("Las donaciones aparecen en el panel Actividad.", "Donations show up in the Activity panel.")),
                        div()
                            .debug_selector(|| "streamelements-token".into())
                            .child(Input::new(&self.streamelements).small().mask_toggle()),
                        cx,
                    )],
                    cx,
                )
                .child(footnote(tips_text, cx).text_color(tips_color)),
            )
            .child(
                group(
                    tr("General", "General"),
                    [row(
                        tr("Reconexión automática", "Auto reconnect"),
                        Some(tr(
                            "Si un destino se cae, se reintenta sin detener los demás.",
                            "If a destination drops, it retries without stopping the others.",
                        )),
                        Switch::new("auto-reconnect").checked(auto_reconnect).on_change(on(&main, |m, on: &bool, _, cx| {
                            m.config.output.auto_reconnect = *on;
                            m.settings_changed(cx);
                        })),
                        cx,
                    )],
                    cx,
                )
                .child(footnote(
                    if cfg!(windows) {
                        tr(
                            "Las claves se guardan sólo en este equipo, dentro de tu perfil de usuario.",
                            "Keys are stored only on this PC, inside your user profile.",
                        )
                    } else {
                        tr(
                            "Las claves se guardan sólo en este Mac (archivo con permisos 600).",
                            "Keys are stored only on this Mac (file with 600 permissions).",
                        )
                    },
                    cx,
                )),
            )
    }

    /// Fila de un destino: logo, nombre, lienzo, estado e interruptor. Al pulsarla
    /// se despliegan su cuenta, su servidor, su clave y sus opciones.
    fn dest_row(&self, ix: usize, first: bool, last: bool, dest: &Destination, cx: &mut Context<Self>) -> Option<AnyElement> {
        let inputs = self.dests.iter().find(|d| d.id == dest.id)?;
        let id = dest.id;
        let expanded = self.expanded == Some(id);
        let configured = dest.is_configured();
        let platform = dest.platform;
        let toggle = cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_dest(id, cx));
        let switch_changed = cx.listener(move |this, on: &bool, window, cx| {
            if configured {
                this.main.update(cx, |m, cx| m.set_destination_enabled(id, *on, window, cx));
            } else {
                // Sin clave no se puede activar: se despliega para ponérsela.
                if *on {
                    MainView::warn_requirement(platform, window, cx);
                }
                this.expanded = Some(id);
                cx.notify();
            }
        });
        let remove = cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_dest(id, cx));
        let cx: &App = cx;
        let main = self.main.clone();
        let m = main.read(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let custom = dest.platform == Platform::Custom;
        // Las cuentas se vinculan al destino principal de su plataforma.
        let primary = m.config.primary_destination(dest.platform).map(|d| d.id) == Some(id);
        let linked = primary && dest.platform == Platform::Twitch;
        let linked_kick = primary && dest.platform == Platform::Kick;
        let linked_youtube = primary && dest.platform == Platform::YouTube;
        // Señal extra de una plataforma (p. ej. YouTube vertical): con nombre propio y se puede borrar.
        let extra = !custom && !primary;
        let named = custom || extra;
        let twitch_options = dest.platform == Platform::Twitch && !extra;
        // En YouTube la clave elige el directo programado: se puede cambiar siempre.
        let key_from_account = linked && m.config.twitch.is_some();
        let vertical_on = m.config.vertical.enabled;
        // YouTube en los dos lienzos: la segunda señal, con su clave.
        let second = m.config.youtube_vertical().filter(|_| linked_youtube).cloned();
        let second_key = second.as_ref().and_then(|s| self.dests.iter().find(|d| d.id == s.id)).map(|d| d.key.clone());
        let both = second.is_some() || (vertical_on && dest.both_canvases());
        let offers_both = twitch_options || linked_youtube;
        let second_live = m.engine.is_streaming() && second.as_ref().is_some_and(|s| s.enabled);
        let twitch = m.twitch.clone();
        let youtube = m.youtube.clone();
        let kick_account = m.kick_account.clone();
        let account = if linked {
            twitch.read(cx).user.as_ref().map(|u| u.display_name.clone())
        } else if linked_kick {
            kick_account.read(cx).channel.as_ref().map(|c| c.slug.clone())
        } else if linked_youtube {
            youtube.read(cx).channel.as_ref().map(|c| c.title.clone())
        } else {
            None
        };
        let title = if named { dest.name.clone() } else { dest.platform.label().to_string() };
        let (status, status_color) = if configured && second.as_ref().is_some_and(|s| !s.is_configured()) {
            (tr("Falta la clave del vertical", "Missing vertical key"), palette::warn())
        } else {
            dest_status(dest, cx)
        };
        // Las esquinas de la tarjeta (radio menos su borde) recortan el fondo al pasar el ratón.
        let radius = theme.radius_lg - px(1.);
        let header = h_flex()
            .id(("settings-dest", ix))
            .debug_selector(move || format!("settings-dest-{ix}"))
            .h(px(56.))
            .px_4()
            .gap_3()
            .cursor_pointer()
            .hover(|s| s.bg(palette::row_hover()))
            .when(first, |el| el.rounded_tl(radius).rounded_tr(radius))
            .when(last && !expanded, |el| el.rounded_bl(radius).rounded_br(radius))
            .on_click(toggle)
            .child(super::platform_logo_sized(dest.platform, 20., muted))
            .child(
                v_flex()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().min_w_0().text_sm().font_medium().truncate().child(title))
                            .child(canvas_chip(dest.canvas, both, cx)),
                    )
                    .when_some(account, |el, name| {
                        el.child(div().text_xs().text_color(muted).truncate().child(trf!("Conectado como {name}", "Connected as {name}")))
                    }),
            )
            .child(div().flex_1())
            .when(twitch_options && dest.bandwidth_test, |el| el.child(tag(tr("Modo prueba", "Test mode"), palette::warn())))
            .when(twitch_options && dest.enhanced, |el| el.child(tag("Enhanced", palette::accent())))
            .child(
                h_flex()
                    .flex_none()
                    .gap_1p5()
                    .child(div().size(px(6.)).rounded_full().bg(status_color))
                    .child(div().text_xs().text_color(status_color).child(status)),
            )
            // El interruptor no despliega la fila.
            .child(
                div()
                    .debug_selector(move || format!("settings-dest-on-{ix}"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(Switch::new(("settings-dest-on", ix)).small().checked(dest.enabled).on_change(switch_changed)),
            )
            .child(lucide(if expanded { "chevron-down" } else { "chevron-right" }).size(px(16.)).text_color(muted));
        let details = expanded.then(|| {
            v_flex()
                .gap_3()
                // Alineado con el nombre: margen, logo y hueco de la fila.
                .pl(px(48.))
                .pr_4()
                .pt_1()
                .pb_4()
                .when(linked && twitch.read(cx).asks_client(), |el| {
                    el.child(labeled(
                        tr("Client ID de Twitch", "Twitch Client ID"),
                        div().debug_selector(|| "twitch-client-id".into()).child(Input::new(&self.twitch_client).small()),
                        cx,
                    ))
                })
                .when(linked, |el| el.child(super::twitch::settings_block(&twitch, &main, cx)))
                .when(linked_youtube && youtube.read(cx).asks_client(), |el| {
                    let [client_id, secret] = &self.youtube_client;
                    el.child(labeled(
                        tr("Cliente OAuth de YouTube", "YouTube OAuth client"),
                        v_flex()
                            .gap_2()
                            .child(div().debug_selector(|| "youtube-client-id".into()).child(Input::new(client_id).small()))
                            .child(Input::new(secret).small().mask_toggle()),
                        cx,
                    ))
                })
                .when(linked_youtube, |el| el.child(super::youtube::settings_block(&youtube, &main, cx)))
                .when(linked_kick, |el| {
                    let k = m.kick.read(cx);
                    let (text, color) = match &k.status {
                        _ if k.channel.is_empty() => (
                            tr(
                                "Escribe tu canal para ver su chat y su actividad, sin iniciar sesión. Desde aquí no se puede responder.",
                                "Enter your channel to see its chat and activity, no sign-in needed. You can't reply from here.",
                            )
                            .to_string(),
                            muted,
                        ),
                        KickStatus::Connecting => (tr("Conectando al chat…", "Connecting to chat…").into(), muted),
                        KickStatus::Connected => (tr("Chat conectado", "Chat connected").into(), palette::ok()),
                        KickStatus::Error(error) => (error.clone(), palette::warn()),
                    };
                    el.child(labeled(
                        tr("Canal de Kick", "Kick channel"),
                        v_flex()
                            .gap_1p5()
                            .child(div().debug_selector(|| "kick-channel".into()).child(Input::new(&self.kick_channel).small()))
                            .child(div().text_xs().text_color(color).child(text)),
                        cx,
                    ))
                })
                .when(linked_kick && !kick_account.read(cx).connected(), |el| {
                    let [client_id, secret] = &self.kick_client;
                    el.child(labeled(
                        tr("App de Kick", "Kick app"),
                        v_flex()
                            .gap_2()
                            .child(div().debug_selector(|| "kick-client-id".into()).child(Input::new(client_id).small()))
                            .child(Input::new(secret).small().mask_toggle()),
                        cx,
                    ))
                })
                .when(linked_kick, |el| el.child(super::kick_account::settings_block(&kick_account, cx)))
                .when(named, |el| el.child(labeled(tr("Nombre", "Name"), Input::new(&inputs.name).small(), cx)))
                .child(labeled(tr("Servidor", "Server"), Input::new(&inputs.server).small(), cx))
                .when(!key_from_account, |el| {
                    el.child(labeled(tr("Clave de emisión", "Stream key"), Input::new(&inputs.key).small().mask_toggle(), cx))
                        .child(
                            h_flex()
                                .gap_1p5()
                                .text_xs()
                                .text_color(muted)
                                .child(lucide("info").size(px(12.)).flex_none().text_color(muted))
                                .child(dest.platform.hint()),
                        )
                })
                .when(vertical_on || offers_both, |el| {
                    let current = if both { None } else { Some(dest.canvas) };
                    let weak = main.downgrade();
                    el.child(labeled(
                        tr("Lienzo", "Canvas"),
                        h_flex().child(
                            Button::new(("settings-dest-canvas", ix))
                                .outline()
                                .small()
                                .label(current.map_or_else(both_label, Canvas::label))
                                // Quitar la segunda señal en pleno directo la dejaría sin control.
                                .disabled(second_live)
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu, _, _| {
                                    for canvas in Canvas::ALL.map(Some).into_iter().chain(offers_both.then_some(None)) {
                                        let weak = weak.clone();
                                        menu = menu.item(PopupMenuItem::new(canvas.map_or_else(both_label, Canvas::label)).checked(canvas == current).on_click(
                                            move |_, _, cx| {
                                                weak.update(cx, |m, cx| {
                                                    m.choose_canvas(id, canvas, cx);
                                                })
                                                .ok();
                                            },
                                        ));
                                    }
                                    menu
                                }),
                        ),
                        cx,
                    ))
                })
                .when_some(second.zip(second_key), |el, (second, key)| {
                    let second_id = second.id;
                    let ready = second.is_configured();
                    el.child(labeled(
                        tr("Clave del vertical", "Vertical stream key"),
                        v_flex()
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .debug_selector(|| "youtube-vertical-key".into())
                                            .child(Input::new(&key).small().mask_toggle()),
                                    )
                                    .child(Switch::new("youtube-vertical-on").small().checked(second.enabled).disabled(!ready).on_change(
                                        on(&main, move |m, on: &bool, window, cx| m.set_destination_enabled(second_id, *on, window, cx)),
                                    )),
                            )
                            .child(div().text_xs().text_color(if ready { muted } else { palette::warn() }).child(tr(
                                "Es otra clave, distinta de la de arriba: en YouTube Studio activa «Transmisión doble», elige «Codificador» para el vertical y copia la suya. Si usas la misma, no funciona.",
                                "It's a different key from the one above: in YouTube Studio turn on “Dual stream”, choose “Encoder” for the vertical one and copy its key. Using the same key won't work.",
                            ))),
                        cx,
                    ))
                })
                .when(vertical_on && dest.both_canvases(), |el| {
                    el.child(div().text_xs().text_color(muted).child(if dest.no_music {
                        tr(
                            "Este destino va sin música y así Twitch sólo recibe el horizontal. Para enviar los dos, activa «Se oye en Twitch» en Ajustes → Audio.",
                            "This destination has no music, so Twitch only gets the horizontal one. To send both, turn on “Heard on Twitch” in Settings → Audio.",
                        )
                    } else {
                        tr(
                            "En el móvil se ve el vertical y en el ordenador, el horizontal. Pide más internet de subida y más trabajo a la tarjeta gráfica; si Twitch no lo acepta, sale sólo el horizontal.",
                            "Mobile viewers see the vertical one and desktop viewers, the horizontal one. It needs more upload speed and more work from your graphics card; if Twitch doesn't accept it, only the horizontal one goes out.",
                        )
                    }))
                })
                .when(dest.needs_vertical() && !vertical_on, |el| {
                    el.child(div().text_xs().text_color(muted).child(tr(
                        "Emite el lienzo vertical: al activar este destino se activa también el lienzo.",
                        "Streams the vertical canvas: turning on this destination turns on the canvas too.",
                    )))
                })
                .when(twitch_options, |el| {
                    el.child(div().pt_3().border_t_1().border_color(theme.border).child(twitch_block(ix, dest, &main, m, cx)))
                })
                .when(named, |el| {
                    el.child(
                        h_flex().justify_end().child(
                            Button::new(("settings-dest-del", ix))
                                .ghost()
                                .small()
                                .icon(IconName::Delete)
                                .label(tr("Eliminar destino", "Remove destination"))
                                .on_click(remove),
                        ),
                    )
                })
        });
        Some(v_flex().debug_selector(move || format!("settings-dest-block-{ix}")).child(header).children(details).into_any_element())
    }

    fn output_tab(&self, cx: &mut Context<Self>) -> Div {
        let main = &self.main;
        let m = main.read(cx);
        let out = m.config.output.clone();
        let live = m.is_live();
        let cx: &App = cx;
        v_flex()
            .gap_6()
            .when(live, |el| {
                el.child(notice(
                    tr(
                        "Hay una emisión o grabación en curso: los cambios se aplicarán en la siguiente.",
                        "A stream or recording is in progress: changes will apply to the next one.",
                    ),
                    cx,
                ))
            })
            .child(group(
                tr("Vídeo", "Video"),
                [
                    row(
                        tr("Codificador", "Encoder"),
                        Some(tr(
                            "Hardware = mínimo uso de CPU. HEVC sólo en plataformas con Enhanced RTMP (YouTube).",
                            "Hardware = minimal CPU use. HEVC only on platforms with Enhanced RTMP (YouTube).",
                        )),
                        choice(
                            "encoder",
                            main,
                            EncoderKind::ALL.iter().map(|e| (e.label().to_string(), *e)).collect(),
                            out.encoder,
                            false,
                            |m, v, cx| {
                                m.config.output.encoder = v;
                                m.settings_changed(cx);
                            },
                        ),
                        cx,
                    ),
                    row(
                        tr("Control de bitrate", "Rate control"),
                        Some(tr("CBR es lo que piden las plataformas de directo.", "CBR is what streaming platforms ask for.")),
                        choice(
                            "rate-control",
                            main,
                            RateControl::ALL.iter().map(|e| (e.label().to_string(), *e)).collect(),
                            out.rate_control,
                            false,
                            |m, v, cx| {
                                m.config.output.rate_control = v;
                                m.settings_changed(cx);
                            },
                        ),
                        cx,
                    ),
                    row(
                        tr("Bitrate (kbps)", "Bitrate (kbps)"),
                        Some("1080p30: 4500–6000 · 1080p60: 6000–9000 · 720p30: 2500–4000"),
                        Input::new(&self.bitrate).small().w(px(120.)),
                        cx,
                    ),
                    row(
                        tr("YouTube aparte (kbps)", "Separate YouTube (kbps)"),
                        Some(tr(
                            "YouTube recibe su propio vídeo con este bitrate y los demás comparten el de arriba. Suma una codificación y más subida. 1080p60: 17000.",
                            "YouTube gets its own video at this bitrate and the rest share the one above. Adds one encode and more upload. 1080p60: 17000.",
                        )),
                        h_flex()
                            .gap_2()
                            .when(out.youtube_separate, |el| el.child(Input::new(&self.youtube_bitrate).small().w(px(120.))))
                            .child(Switch::new("youtube-separate").checked(out.youtube_separate).on_change(on(main, |m, on: &bool, _, cx| {
                                m.config.output.youtube_separate = *on;
                                m.settings_changed(cx);
                            }))),
                        cx,
                    ),
                    row(
                        tr("Resolución de YouTube", "YouTube resolution"),
                        Some(tr(
                            "Necesita «YouTube aparte». A 1440p YouTube recomienda 34000 kbps en H.264 (24000 en HEVC) y tiene algo más de retraso. Los demás siguen igual. Se aplica en la próxima emisión.",
                            "Needs \"Separate YouTube\". At 1440p YouTube recommends 34000 kbps in H.264 (24000 in HEVC) and has a bit more delay. The rest don't change. Applies from the next stream.",
                        )),
                        {
                            let (input, weak) = (self.youtube_bitrate.clone(), main.downgrade());
                            let canvas = m.config.canvas_size(Canvas::Main);
                            let (current, hevc) = (out.youtube_quality, out.encoder.is_hevc());
                            let options = [
                                (StreamQuality::Canvas, format!("{}p", canvas.1), 17_000),
                                (StreamQuality::Qhd, "1440p".to_string(), if hevc { 24_000 } else { 34_000 }),
                            ];
                            Button::new("youtube-quality")
                                .outline()
                                .small()
                                .label(options.iter().find(|o| o.0 == current).map(|o| o.1.clone()).unwrap_or_default())
                                .dropdown_caret(true)
                                .disabled(!out.youtube_separate || StreamQuality::Qhd.size(canvas) == canvas)
                                .dropdown_menu(move |mut menu, _, _| {
                                    for (quality, label, kbps) in options.iter().cloned() {
                                        let (input, weak) = (input.clone(), weak.clone());
                                        menu = menu.item(PopupMenuItem::new(label).checked(quality == current).on_click(
                                            move |_, window, cx| {
                                                if quality == current {
                                                    return;
                                                }
                                                weak.update(cx, |m, cx| {
                                                    m.config.output.youtube_quality = quality;
                                                    m.config.output.youtube_bitrate_kbps = kbps;
                                                    m.settings_changed(cx);
                                                })
                                                .ok();
                                                input.update(cx, |s, cx| s.set_value(kbps.to_string(), window, cx));
                                            },
                                        ));
                                    }
                                    menu
                                })
                        },
                        cx,
                    ),
                    row(
                        tr("Perfil H.264", "H.264 profile"),
                        out.encoder.is_hevc().then_some(tr("Sólo se aplica con H.264.", "Only applies to H.264.")),
                        choice(
                            "profile",
                            main,
                            H264Profile::ALL.iter().map(|e| (e.label().to_string(), *e)).collect(),
                            out.profile,
                            out.encoder.is_hevc(),
                            |m, v, cx| {
                                m.config.output.profile = v;
                                m.settings_changed(cx);
                            },
                        ),
                        cx,
                    ),
                    row(
                        tr("Intervalo de keyframes", "Keyframe interval"),
                        Some(tr(
                            "2 s es el valor recomendado por Twitch, YouTube y Kick.",
                            "2 s is the value Twitch, YouTube and Kick recommend.",
                        )),
                        choice(
                            "keyframe",
                            main,
                            (1..=4u32).map(|s| (format!("{s} s"), s)).collect(),
                            out.keyframe_interval_sec,
                            false,
                            |m, v, cx| {
                                m.config.output.keyframe_interval_sec = v;
                                m.settings_changed(cx);
                            },
                        ),
                        cx,
                    ),
                ],
                cx,
            ))
            .child(group(
                tr("Red", "Network"),
                [row(
                    tr("Bitrate dinámico", "Dynamic bitrate"),
                    Some(tr(
                        "Si un destino se satura, baja el bitrate de vídeo de su lienzo hasta que la red se recupera (y luego lo sube poco a poco).",
                        "If a destination gets congested, lowers its canvas's video bitrate until the network recovers (then raises it gradually).",
                    )),
                    Switch::new("dynamic-bitrate").checked(out.dynamic_bitrate).on_change(on(main, |m, on: &bool, _, cx| {
                        m.config.output.dynamic_bitrate = *on;
                        m.settings_changed(cx);
                    })),
                    cx,
                )],
                cx,
            ))
            .child(group(
                "Audio",
                [row(
                    tr("Bitrate de audio (AAC)", "Audio bitrate (AAC)"),
                    None,
                    choice(
                        "audio-bitrate",
                        main,
                        AUDIO_BITRATES.iter().map(|b| (format!("{b} kbps"), *b)).collect(),
                        out.audio_bitrate_kbps,
                        false,
                        |m, v, cx| {
                            m.config.output.audio_bitrate_kbps = v;
                            m.settings_changed(cx);
                        },
                    ),
                    cx,
                )],
                cx,
            ))
    }

    fn video_tab(&self, cx: &mut Context<Self>) -> Div {
        let main = &self.main;
        let m = main.read(cx);
        let video = m.config.video.clone();
        let vertical = m.config.vertical.clone();
        let live = m.is_live();
        let cx: &App = cx;
        let mut vertical_resolutions: Vec<(String, (u32, u32))> =
            VERTICAL_RESOLUTIONS.iter().map(|(w, h, label)| (label.to_string(), (*w, *h))).collect();
        if !vertical_resolutions.iter().any(|(_, r)| *r == (vertical.width, vertical.height)) {
            vertical_resolutions.push((format!("{}×{}", vertical.width, vertical.height), (vertical.width, vertical.height)));
        }
        let mut resolutions: Vec<(String, (u32, u32))> =
            RESOLUTIONS.iter().map(|(w, h, label)| (label.to_string(), (*w, *h))).collect();
        if !resolutions.iter().any(|(_, r)| *r == (video.width, video.height)) {
            resolutions.push((format!("{}×{}", video.width, video.height), (video.width, video.height)));
        }
        let mut vertical_rows = vec![row(
            tr("Emitir también en vertical", "Also stream vertically"),
            Some(tr(
                "Un segundo lienzo, con sus propias posiciones, que se codifica aparte para TikTok, Instagram o Shorts mientras emites en horizontal. Elige qué destinos lo reciben en Emisión.",
                "A second canvas, with its own layout, encoded separately for TikTok, Instagram or Shorts while you stream in landscape. Choose which destinations get it in Stream.",
            )),
            Switch::new("vertical-enabled")
                .checked(vertical.enabled)
                .disabled(live)
                .on_change(on(main, |m, on: &bool, _, cx| m.set_vertical_enabled(*on, cx))),
            cx,
        )];
        if vertical.enabled {
            vertical_rows.push(row(
                tr("Resolución", "Resolution"),
                None,
                choice("vertical-resolution", main, vertical_resolutions, (vertical.width, vertical.height), live, |m, (w, h), cx| {
                    m.config.vertical.width = w;
                    m.config.vertical.height = h;
                    m.vertical_changed(cx);
                }),
                cx,
            ));
            vertical_rows.push(row(
                tr("Bitrate (kbps)", "Bitrate (kbps)"),
                Some(tr(
                    "Se suma al del lienzo principal: asegúrate de que tu subida aguanta los dos.",
                    "Adds to the main canvas bitrate: make sure your upload can handle both.",
                )),
                Input::new(&self.vertical_bitrate).small().w(px(120.)),
                cx,
            ));
        }
        v_flex()
            .gap_6()
            .when(live, |el| {
                el.child(notice(
                    tr(
                        "Detén la emisión y la grabación para cambiar la resolución o los fps.",
                        "Stop streaming and recording to change the resolution or fps.",
                    ),
                    cx,
                ))
            })
            .child(group(
                tr("Lienzo principal", "Main canvas"),
                [
                    row(
                        tr("Resolución", "Resolution"),
                        Some(tr(
                            "Es también la resolución de salida. Para TikTok o Instagram a la vez, activa el lienzo vertical.",
                            "It's also the output resolution. For TikTok or Instagram at the same time, turn on the vertical canvas.",
                        )),
                        choice("resolution", main, resolutions, (video.width, video.height), live, |m, (w, h), cx| {
                            m.config.video.width = w;
                            m.config.video.height = h;
                            m.video_changed(cx);
                        }),
                        cx,
                    ),
                    row(
                        tr("Fotogramas por segundo", "Frames per second"),
                        None,
                        choice(
                            "fps",
                            main,
                            FRAME_RATES.iter().map(|f| (format!("{f} fps"), *f)).collect(),
                            video.fps,
                            live,
                            |m, v, cx| {
                                m.config.video.fps = v;
                                m.video_changed(cx);
                            },
                        ),
                        cx,
                    ),
                ],
                cx,
            ))
            .child(group(tr("Lienzo vertical", "Vertical canvas"), vertical_rows, cx))
            .child(group(
                tr("Vista previa", "Preview"),
                [row(
                    tr("Modo ahorro", "Eco mode"),
                    Some(tr(
                        "Limita el preview a 30 fps mientras no emites ni grabas.",
                        "Limits the preview to 30 fps while you're not streaming or recording.",
                    )),
                    Switch::new("eco").checked(video.eco_preview).on_change(on(main, |m, on: &bool, _, cx| {
                        m.config.video.eco_preview = *on;
                        m.video_changed(cx);
                    })),
                    cx,
                )],
                cx,
            ))
    }

    fn set_voice(&mut self, voice: MicEffects, window: &mut Window, cx: &mut Context<Self>) {
        self.main.update(cx, |m, cx| m.set_voice(voice, cx));
        self.sync_voice(window, cx);
        cx.notify();
    }

    /// Los deslizadores, donde diga la configuración: la voz también se cambia
    /// desde la barra superior.
    fn sync_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut fx = self.main.read(cx).config.audio.mic_effects;
        for (slider, (_, _, _, value)) in self.mic_sliders.iter().zip(MIC_SLIDERS) {
            let v = *value(&mut fx);
            if slider.read(cx).value().start() != v {
                slider.update(cx, |s, cx| s.set_value(v, window, cx));
            }
        }
    }

    /// Graba unos segundos y los reproduce, para oírse con los efectos puestos.
    fn try_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.trying_voice, true) {
            return;
        }
        cx.notify();
        let mixer = self.main.read(cx).engine.mixer().clone();
        let work = cx.background_executor().spawn(async move { crate::engine::Engine::try_voice(&mixer, VOICE_TEST) });
        cx.spawn_in(window, async move |this, cx| {
            let heard = work.await;
            this.update_in(cx, |this, window, cx| {
                this.trying_voice = false;
                if !heard {
                    window.push_notification(
                        tr(
                            "No llegó sonido del micrófono. Mira que no esté silenciado.",
                            "No sound came from the microphone. Check that it isn't muted.",
                        ),
                        cx,
                    );
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn mic_effects_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let audio = &self.main.read(cx).config.audio;
        let (mut fx, off) = (audio.mic_effects, !audio.mic_enabled);
        let (voices, current) = (audio.voices(), audio.voice());
        let view = cx.entity().downgrade();
        let preset = Button::new("mic-preset").outline().small().label(voices[current].0).dropdown_caret(true).disabled(off).dropdown_menu(
            move |mut menu, _, _| {
                for (ix, (name, voice)) in voices.iter().copied().enumerate() {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(name).checked(ix == current).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.set_voice(voice, window, cx)).ok();
                    }));
                }
                menu
            },
        );
        let test = Button::new("mic-test")
            .outline()
            .small()
            .label(if self.trying_voice { tr("Habla 5 segundos…", "Talk for 5 seconds…") } else { tr("Probar mi voz", "Try my voice") })
            .disabled(off || self.trying_voice)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.try_voice(window, cx)));
        let gate = fx.gate;
        let toggle = |id: &'static str, on: bool, set: fn(&mut MicEffects) -> &mut bool, cx: &mut Context<Self>| {
            Switch::new(id).checked(on).disabled(off).on_change(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.main.update(cx, |m, cx| {
                    *set(&mut m.config.audio.mic_effects) = on;
                    m.audio_changed(cx);
                });
                cx.notify();
            }))
        };
        let gate_switch = toggle("mic-gate", gate, |fx| &mut fx.gate, cx);
        let radio_switch = toggle("mic-radio", fx.radio, |fx| &mut fx.radio, cx);
        let cx: &App = cx;
        let mut slider = |ix: usize, label: &'static str, hint: Option<&'static str>, unit: &str| {
            let value = *MIC_SLIDERS[ix].3(&mut fx);
            let text = match unit {
                "%" => format!("{:.0} %", value * 100.),
                _ if value == 0. => format!("0 {unit}"),
                "dB" if ix > 0 => format!("{value:+.1} dB"),
                "dB" => format!("{value:.0} dB"),
                _ => format!("{value:+.0} {unit}"),
            };
            row(
                label,
                hint,
                h_flex()
                    .gap_2()
                    .child(div().w(px(180.)).child(Slider::new(&self.mic_sliders[ix]).disabled(off)))
                    .child(div().w(px(64.)).text_xs().child(text)),
                cx,
            )
        };
        let mut rows = vec![
            row(
                tr("Tipo de voz", "Voice type"),
                Some(tr(
                    "«Probar mi voz» te graba 5 segundos y te los reproduce con los efectos. No sale en el directo.",
                    "“Try my voice” records you for 5 seconds and plays it back with the effects. It doesn't go on stream.",
                )),
                h_flex().gap_2().child(preset).child(test),
                cx,
            ),
            row(
                tr("Puerta de ruido", "Noise gate"),
                Some(tr("Calla el micrófono mientras no hablas.", "Mutes the mic while you aren't talking.")),
                gate_switch,
                cx,
            ),
        ];
        if gate {
            rows.push(slider(
                0,
                tr("Se abre a partir de", "Opens above"),
                Some(tr(
                    "Más a la derecha calla más. Si se come el principio de las palabras, bájalo.",
                    "Further right mutes more. If it cuts the start of words, lower it.",
                )),
                "dB",
            ));
        }
        rows.extend([
            slider(1, tr("Graves", "Bass"), None, "dB"),
            slider(2, tr("Medios", "Mids"), None, "dB"),
            slider(3, tr("Agudos", "Treble"), None, "dB"),
            slider(4, tr("Suavizar las eses", "Soften esses"), None, "%"),
            slider(5, tr("Tono", "Pitch"), None, tr("semitonos", "semitones")),
            slider(6, tr("Eco de sala", "Room echo"), None, "%"),
            row(tr("Voz de radio", "Radio voice"), None, radio_switch, cx),
        ]);
        rows
    }

    fn audio_tab(&self, cx: &mut Context<Self>) -> Div {
        let effects = self.mic_effects_rows(cx);
        let main = &self.main;
        let audio = main.read(cx).config.audio.clone();
        let m = main.read(cx);
        let mics = mic_choices(&m.mics, m.default_mic.as_ref(), &audio.mic_device);
        let cx: &App = cx;
        v_flex()
            .gap_6()
            .child(group(
                tr("Micrófono", "Microphone"),
                [
                    row(
                        tr("Usar el micrófono", "Use the microphone"),
                        None,
                        Switch::new("mic-enabled").checked(audio.mic_enabled).on_change(on(main, |m, on: &bool, _, cx| {
                            m.config.audio.mic_enabled = *on;
                            m.audio_changed(cx);
                        })),
                        cx,
                    ),
                    row(
                        tr("Dispositivo de entrada", "Input device"),
                        None,
                        choice("mic-device", main, mics, audio.mic_device.clone(), !audio.mic_enabled, |m, v, cx| {
                            m.config.audio.mic_device = v;
                            m.audio_changed(cx);
                        }),
                        cx,
                    ),
                    row(
                        tr("Procesado de voz", "Voice processing"),
                        Some(tr(
                            "Filtro de graves (80 Hz) y compresor en el micrófono: evitan los golpes de aire y que la voz \
                             sature al acercarte o subir el tono. La salida siempre pasa por un limitador a −1 dBFS.",
                            "Low-cut filter (80 Hz) and compressor on the mic: they prevent plosives and stop your voice \
                             clipping when you get closer or louder. The output always goes through a −1 dBFS limiter.",
                        )),
                        Switch::new("voice-processing").checked(audio.voice_processing).disabled(!audio.mic_enabled).on_change(
                            on(main, |m, on: &bool, _, cx| {
                                m.config.audio.voice_processing = *on;
                                m.audio_changed(cx);
                            }),
                        ),
                        cx,
                    ),
                    row(
                        tr("Reducción de ruido", "Noise reduction"),
                        Some(tr(
                            "Quita el ventilador, el teclado y el ruido de fondo. Usa el procesador, no la tarjeta gráfica. \
                             No la juntes con la de NVIDIA Broadcast: la voz saldría robótica.",
                            "Removes fans, keyboard and background noise. It uses the processor, not the graphics card. \
                             Don't combine it with NVIDIA Broadcast's: your voice would sound robotic.",
                        )),
                        Switch::new("noise-reduction").checked(audio.noise_reduction).disabled(!audio.mic_enabled).on_change(
                            on(main, |m, on: &bool, _, cx| {
                                m.config.audio.noise_reduction = *on;
                                m.audio_changed(cx);
                            }),
                        ),
                        cx,
                    ),
                ],
                cx,
            ))
            .child(group(tr("Efectos de voz", "Voice effects"), effects, cx))
            .child(group(
                if cfg!(windows) { tr("Sonido del equipo", "PC sound") } else { tr("Sonido del Mac", "Mac sound") },
                [row(
                    tr("Audio del sistema", "System audio"),
                    Some(if cfg!(windows) {
                        tr(
                            "Captura lo que suena en el equipo. El audio de NEXARA LIVE se excluye.",
                            "Captures what plays on this PC. NEXARA LIVE's own audio is left out.",
                        )
                    } else {
                        tr(
                            "Captura lo que suena en el Mac (requiere el permiso de grabación de pantalla). El audio de NEXARA LIVE se excluye.",
                            "Captures what plays on the Mac (needs the screen recording permission). NEXARA LIVE's own audio is left out.",
                        )
                    }),
                    Switch::new("system-enabled").checked(audio.system_enabled).on_change(on(main, |m, on: &bool, _, cx| {
                        m.config.audio.system_enabled = *on;
                        m.audio_changed(cx);
                    })),
                    cx,
                )],
                cx,
            ))
            .when(cfg!(windows), |el| el.child(self.music_group(cx)).child(self.duck_group(cx)).child(self.volumes_group(cx)))
    }

    /// Qué programas son la música y en qué destinos se oye.
    fn music_group(&self, cx: &App) -> AnyElement {
        let main = &self.main;
        let m = main.read(cx);
        let apps = m.config.audio.music_apps.clone();
        let system_on = m.config.audio.system_enabled;
        let streaming = m.engine.is_streaming();
        let name = app_name;
        let label = if apps.is_empty() {
            tr("No separar", "Don't separate").to_string()
        } else {
            apps.iter().map(|a| name(a)).collect::<Vec<_>>().join(", ")
        };
        let (weak, current) = (main.downgrade(), apps.clone());
        let picker = Button::new("music-app").outline().small().label(label).dropdown_caret(true).disabled(!system_on).dropdown_menu(
            move |mut menu, _, _| {
                // Se leen al abrir: los programas con sonido cambian a cada rato.
                let mut found = crate::engine::list_audio_apps();
                for exe in std::iter::once("Spotify.exe").chain(current.iter().map(String::as_str)) {
                    if !found.iter().any(|a| a.eq_ignore_ascii_case(exe)) {
                        found.insert(0, exe.to_string());
                    }
                }
                let weak_none = weak.clone();
                menu = menu.item(PopupMenuItem::new(tr("No separar", "Don't separate")).checked(current.is_empty()).on_click(
                    move |_, _, cx| {
                        weak_none
                            .update(cx, |m, cx| {
                                m.config.clear_music_apps();
                                m.audio_changed(cx);
                            })
                            .ok();
                    },
                ));
                // Cada uno se marca o desmarca: puede haber varios (Spotify y el navegador).
                for exe in found {
                    let weak = weak.clone();
                    let checked = current.iter().any(|c| c.eq_ignore_ascii_case(&exe));
                    menu = menu.item(PopupMenuItem::new(name(&exe)).checked(checked).on_click(move |_, _, cx| {
                        weak.update(cx, |m, cx| {
                            m.config.toggle_music_app(&exe);
                            m.audio_changed(cx);
                        })
                        .ok();
                    }));
                }
                menu
            },
        );
        let mut rows = vec![row(
            tr("Programas de la música", "Music programs"),
            Some(if system_on {
                tr(
                    "Marca uno o varios y elige en qué plataformas se oyen. Las grabaciones la llevan siempre.",
                    "Tick one or more and choose which platforms hear them. Recordings always include it.",
                )
            } else {
                tr("Activa el audio del sistema para separarla.", "Turn on system audio to separate it.")
            }),
            picker,
            cx,
        )];
        if !apps.is_empty() {
            for (ix, dest) in m.config.destinations.iter().enumerate().filter(|(_, d)| d.enabled) {
                let id = dest.id;
                let twitch = dest.platform == Platform::Twitch;
                let hint = match () {
                    _ if streaming => Some(tr("Se puede cambiar al terminar el directo.", "You can change it once the stream ends.")),
                    _ if dest.no_music && dest.enhanced => Some(tr(
                        "Sin música, Twitch recibe la emisión normal: sin Enhanced Broadcasting ni vertical.",
                        "Without music, Twitch gets the regular stream: no Enhanced Broadcasting or vertical.",
                    )),
                    _ if twitch && !dest.no_music && !dest.vod_music => Some(tr(
                        "Se oye en el directo, pero el vídeo guardado y los clips van sin ella.",
                        "Heard live, but the saved video and clips go without it.",
                    )),
                    _ => None,
                };
                let control = if twitch {
                    music_choice(main, ix, id, dest, streaming).into_any_element()
                } else {
                    Switch::new(("music-on", ix))
                        .checked(!dest.no_music)
                        .disabled(streaming)
                        .on_change(on(main, move |m, on: &bool, _, cx| {
                            if let Some(d) = m.config.destinations.iter_mut().find(|d| d.id == id) {
                                d.no_music = !*on;
                                m.settings_changed(cx);
                            }
                        }))
                        .into_any_element()
                };
                rows.push(row(trf!("Se oye en {}", "Heard on {}", dest.name), hint, control, cx));
            }
        }
        group(tr("Música", "Music"), rows, cx).into_any_element()
    }

    /// Lo que baja solo mientras hablas.
    fn duck_group(&self, cx: &App) -> AnyElement {
        use crate::config::DUCK_ALL;
        let main = &self.main;
        let audio = &main.read(cx).config.audio;
        let system_on = audio.system_enabled;
        let current = audio.duck_app.clone();
        let name = |exe: &str| match exe {
            "" => tr("Nada", "Nothing").to_string(),
            DUCK_ALL => tr("Todo el sonido del equipo", "All computer sound").to_string(),
            exe => app_name(exe),
        };
        let music = audio.music_apps.first().cloned().unwrap_or_else(|| "Spotify.exe".to_string());
        let weak = main.downgrade();
        let picker = Button::new("duck-app").outline().small().label(name(&current)).dropdown_caret(true).disabled(!system_on).dropdown_menu({
            let current = current.clone();
            move |mut menu, _, _| {
                let mut apps = vec![String::new(), DUCK_ALL.to_string(), music.clone()];
                for exe in crate::engine::list_audio_apps().into_iter().chain([current.clone()]) {
                    if !apps.iter().any(|a| a.eq_ignore_ascii_case(&exe)) {
                        apps.push(exe);
                    }
                }
                for exe in apps {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(name(&exe)).checked(exe.eq_ignore_ascii_case(&current)).on_click(move |_, _, cx| {
                        weak.update(cx, |m, cx| {
                            m.config.audio.duck_app.clone_from(&exe);
                            m.audio_changed(cx);
                        })
                        .ok();
                    }));
                }
                menu
            }
        });
        let mut rows = vec![row(
            tr("Bajar cuando hablas", "Lower while you talk"),
            Some(if system_on {
                tr(
                    "Baja solo mientras se oye tu micrófono y vuelve al callarte. No cambia lo que oyes tú.",
                    "Goes down by itself while your microphone is heard and comes back after. Doesn't change what you hear.",
                )
            } else {
                tr("Activa el audio del sistema para usarlo.", "Turn on system audio to use this.")
            }),
            picker,
            cx,
        )];
        if !current.is_empty() {
            rows.push(row(
                tr("Cuánto baja", "How much"),
                None,
                choice(
                    "duck-to",
                    main,
                    vec![
                        (tr("Un poco", "A little").to_string(), 50u32),
                        (tr("Bastante", "Quite a bit").into(), 25),
                        (tr("Casi del todo", "Almost all").into(), 10),
                    ],
                    (audio.duck_to * 100.0).round() as u32,
                    !system_on,
                    |m, percent, cx| {
                        m.config.audio.duck_to = percent as f32 / 100.0;
                        m.audio_changed(cx);
                    },
                ),
                cx,
            ));
        }
        group(tr("Tu voz por encima", "Your voice on top"), rows, cx).into_any_element()
    }

    /// Programas con su propio volumen.
    fn volumes_group(&self, cx: &App) -> AnyElement {
        let main = &self.main;
        let m = main.read(cx);
        let system_on = m.config.audio.system_enabled;
        let volumes = m.config.audio.app_volumes.clone();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (ix, v) in volumes.iter().enumerate() {
            // Un valor que no está en la lista (escrito a mano) también se enseña.
            let percent = (v.volume * 100.0).round() as u32;
            let mut steps = vec![0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 125, 150, 200];
            if let Err(at) = steps.binary_search(&percent) {
                steps.insert(at, percent);
            }
            let (app, removed) = (v.app.clone(), v.app.clone());
            rows.push(
                row(
                    app_name(&v.app),
                    None,
                    h_flex()
                        .gap_2()
                        .child(choice(
                            ("app-volume", ix),
                            main,
                            steps.into_iter().map(|p| (format!("{p} %"), p)).collect(),
                            percent,
                            !system_on,
                            move |m, p, cx| m.set_app_volume(&app, Some(p as f32 / 100.0), cx),
                        ))
                        .child(
                            Button::new(("app-volume-remove", ix))
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .tooltip(tr("Quitar", "Remove"))
                                .on_click(on(main, move |m, _: &ClickEvent, _, cx| m.set_app_volume(&removed, None, cx))),
                        ),
                    cx,
                )
                .into_any_element(),
            );
        }
        let (weak, taken) = (main.downgrade(), volumes);
        let add = Button::new("app-volume-add")
            .outline()
            .small()
            .icon(IconName::Plus)
            .label(tr("Agregar programa", "Add program"))
            .disabled(!system_on)
            .dropdown_menu(app_menu(weak, taken));
        rows.push(
            row(
                tr("Otro programa", "Another program"),
                Some(if system_on {
                    tr("Abre el programa y haz que suene para verlo en la lista.", "Open the program and play something to see it in the list.")
                } else {
                    tr("Activa el audio del sistema para usarlo.", "Turn on system audio to use this.")
                }),
                add,
                cx,
            )
            .into_any_element(),
        );
        v_flex()
            .gap_2()
            .child(group(tr("Volumen por programa", "Volume per program"), rows, cx))
            .child(footnote(
                tr(
                    "Cambia lo que se oye en el directo y en las grabaciones, no lo que oyes tú. Con algún programa en la lista, los que abras después pueden tardar medio segundo en oírse.",
                    "Changes what your stream and recordings hear, not what you hear. With any program on the list, ones you open later can take half a second to be heard.",
                ),
                cx,
            ))
            .into_any_element()
    }

    fn record_tab(&self, cx: &mut Context<Self>) -> Div {
        let main = self.main.clone();
        let m = main.read(cx);
        let quality = m.config.output.record_quality;
        let codec = m.config.output.record_codec;
        let replay = m.config.output.replay_secs;
        let vertical_on = m.config.vertical.enabled;
        // Sin lienzo vertical se ve lo que de verdad pasa: sólo horizontal.
        let shown = |f: Formats| if vertical_on { f } else { Formats::Horizontal };
        let (record_formats, replay_formats) = (shown(m.config.output.record_formats), shown(m.config.output.replay_formats));
        let tracks = m.config.output.record_tracks;
        let recording = m.stats.recording;
        let dir_state = self.record_dir.clone();
        let browse = Button::new("browse-dir").outline().small().label(tr("Elegir…", "Choose…")).on_click(cx.listener(
            move |_, _: &ClickEvent, window, cx| {
                let paths = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(tr("Elegir carpeta", "Choose folder").into()),
                });
                let dir_state = dir_state.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(Some(paths))) = paths.await else { return };
                    let Some(dir) = paths.into_iter().next().map(|p| p.to_string_lossy().to_string()) else { return };
                    this.update_in(cx, |this, window, cx| {
                        dir_state.update(cx, |s, cx| s.set_value(dir.clone(), window, cx));
                        this.main.update(cx, |m, cx| {
                            m.config.output.record_dir = dir;
                            m.settings_changed(cx);
                        });
                    })
                    .ok();
                })
                .detach();
            },
        ));
        let reveal = Button::new("reveal-dir").ghost().small().icon(IconName::FolderOpen).tooltip(tr("Abrir en Finder", "Open in Finder")).on_click(
            on(&main, |m, _: &ClickEvent, _, cx| cx.open_with_system(std::path::Path::new(&m.config.output.record_dir))),
        );
        let app: &App = cx;
        let codec_name = match codec {
            RecordCodec::Hevc => "HEVC",
            RecordCodec::H264 => "H.264",
        };
        let summary = match quality {
            RecordQuality::High => trf!(
                "Usa un codificador {codec_name} por hardware propio con calidad constante alta ({}×{} {} fps): texto y detalles nítidos sin depender del bitrate de emisión.",
                "Uses its own {codec_name} hardware encoder at high constant quality ({}×{} {} fps): sharp text and detail regardless of the stream bitrate.",
                m.config.video.width, m.config.video.height, m.config.video.fps,
            ),
            RecordQuality::Indistinguishable => trf!(
                "Usa un codificador {codec_name} por hardware propio con calidad casi sin pérdidas ({}×{} {} fps): máxima nitidez para edición y texto pequeño.",
                "Uses its own {codec_name} hardware encoder at near-lossless quality ({}×{} {} fps): maximum sharpness for editing and small text.",
                m.config.video.width, m.config.video.height, m.config.video.fps,
            ),
            RecordQuality::SameAsStream => tr(
                "La grabación reutiliza el vídeo ya codificado para el directo: no añade carga al codificador.",
                "The recording reuses the video already encoded for the stream: no extra encoder load.",
            )
            .into(),
        };
        v_flex()
            .gap_6()
            .when(recording, |el| {
                el.child(notice(
                    tr(
                        "Hay una grabación en curso: los cambios se aplicarán en la siguiente.",
                        "A recording is in progress: changes will apply to the next one.",
                    ),
                    app,
                ))
            })
            .child(group(
                tr("Archivos", "Files"),
                [row_stacked(
                    tr("Carpeta de grabaciones", "Recordings folder"),
                    None,
                    h_flex().gap_2().child(div().flex_1().min_w_0().child(Input::new(&self.record_dir).small())).child(browse).child(reveal),
                    app,
                )],
                app,
            ))
            .child(
                group(
                    tr("Calidad", "Quality"),
                    [
                        row(
                            tr("Calidad", "Quality"),
                            Some(tr(
                                "Alta calidad graba con mayor nitidez y color fiel sin depender del bitrate de emisión.",
                                "High quality records sharper, with accurate color, regardless of the stream bitrate.",
                            )),
                            choice(
                                "record-quality",
                                &main,
                                RecordQuality::ALL.iter().map(|q| (q.label().to_string(), *q)).collect(),
                                quality,
                                false,
                                |m, v, cx| {
                                    m.config.output.record_quality = v;
                                    m.settings_changed(cx);
                                },
                            ),
                            app,
                        ),
                        row(
                            tr("Códec", "Codec"),
                            Some(tr(
                                "HEVC da mejor nitidez en texto y archivos más ligeros. H.264 ofrece la máxima compatibilidad.",
                                "HEVC gives sharper text and smaller files. H.264 offers the widest compatibility.",
                            )),
                            choice(
                                "record-codec",
                                &main,
                                RecordCodec::ALL.iter().map(|c| (c.label().to_string(), *c)).collect(),
                                codec,
                                quality == RecordQuality::SameAsStream,
                                |m, v, cx| {
                                    m.config.output.record_codec = v;
                                    m.settings_changed(cx);
                                },
                            ),
                            app,
                        ),
                        row(
                            tr("Lienzos", "Canvases"),
                            Some(if vertical_on {
                                tr(
                                    "Con los dos, cada grabación deja un archivo horizontal y otro vertical (para TikTok, Reels o Shorts).",
                                    "With both, each recording leaves a horizontal file and a vertical one (for TikTok, Reels or Shorts).",
                                )
                            } else {
                                tr(
                                    "Para grabar también en vertical, activa el lienzo vertical en Ajustes → Vídeo.",
                                    "To also record in vertical, turn on the vertical canvas in Settings → Video.",
                                )
                            }),
                            choice(
                                "record-formats",
                                &main,
                                Formats::ALL.iter().map(|f| (f.label().to_string(), *f)).collect(),
                                record_formats,
                                recording || !vertical_on,
                                |m, v, cx| {
                                    m.config.output.record_formats = v;
                                    m.settings_changed(cx);
                                },
                            ),
                            app,
                        ),
                        row(
                            tr("Pistas de audio separadas", "Separate audio tracks"),
                            Some(tr(
                                "Además de la mezcla, graba el micrófono y el sonido del equipo en pistas aparte, para ajustarlos al editar. La música va en la suya si la separas en Ajustes → Audio. No afecta al directo.",
                                "Besides the mix, records the microphone and computer sound on their own tracks, to adjust them when editing. Music gets its own if you separate it in Settings → Audio. Doesn't affect the stream.",
                            )),
                            Switch::new("record-tracks").checked(tracks).disabled(recording).on_change(on(
                                &main,
                                |m, on: &bool, _, cx| {
                                    m.config.output.record_tracks = *on;
                                    m.settings_changed(cx);
                                },
                            )),
                            app,
                        ),
                        row(
                            tr("Repetición", "Replay"),
                            Some(tr(
                                "En directo o grabando, guarda en memoria lo último y lo pasa a un archivo cuando lo pidas, con el botón de Controles o un atajo. Usa la calidad del directo.",
                                "While live or recording, keeps the latest footage in memory and saves it to a file when you ask, from Controls or with a shortcut. Uses the stream's quality.",
                            )),
                            choice(
                                "replay-secs",
                                &main,
                                std::iter::once((tr("Apagada", "Off").to_string(), 0))
                                    .chain(REPLAY_SECS.iter().map(|s| (duration_label(*s), *s)))
                                    .collect(),
                                replay,
                                false,
                                |m, v, cx| m.set_replay_secs(v, cx),
                            ),
                            app,
                        ),
                        row(
                            tr("Lienzos de la repetición", "Replay canvases"),
                            Some(if vertical_on {
                                tr(
                                    "Con los dos, el botón de repetición guarda un clip horizontal y otro vertical a la vez. El vertical suma un codificador mientras estás en directo o grabando.",
                                    "With both, the replay button saves a horizontal clip and a vertical one at once. The vertical one adds an encoder while you're live or recording.",
                                )
                            } else {
                                tr(
                                    "Para guardar también clips verticales, activa el lienzo vertical en Ajustes → Vídeo.",
                                    "To also save vertical clips, turn on the vertical canvas in Settings → Video.",
                                )
                            }),
                            choice(
                                "replay-formats",
                                &main,
                                Formats::ALL.iter().map(|f| (f.label().to_string(), *f)).collect(),
                                replay_formats,
                                replay == 0 || !vertical_on,
                                |m, v, cx| m.set_replay_formats(v, cx),
                            ),
                            app,
                        ),
                    ],
                    app,
                )
                .child(footnote(summary, app)),
            )
    }

    fn mouse_tab(&self, cx: &mut Context<Self>) -> Div {
        let main = &self.main;
        let m = main.read(cx);
        let bindings = m.config.mouse_buttons.clone();
        let learning = m.mouse_learning;
        let scenes: Vec<(u64, String)> = m.config.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
        let sounds = m.config.show.sounds.clone();
        let expressions = m.config.show.expressions.clone();
        let cx: &App = cx;
        let theme = cx.theme();
        let mut rows: Vec<AnyElement> = bindings
            .iter()
            .map(|binding| {
                let button = binding.button;
                let mut options: Vec<(String, (i64, MouseAction))> =
                    mouse_actions(&scenes, &sounds, &expressions).into_iter().map(|(label, action)| (label, (button, action))).collect();
                if !options.iter().any(|(_, (_, a))| *a == binding.action) {
                    options.push((tr("Escena borrada (no hace nada)", "Deleted scene (does nothing)").into(), (button, binding.action)));
                }
                row(
                    mouse_button_name(button),
                    m.shortcut_is_taken(button).then(|| {
                        tr("Otro programa ya usa esta combinación: elige otra.", "Another program already uses this combination: pick another.")
                    }),
                    h_flex()
                        .gap_1()
                        .child(choice(("mouse-action", button as usize), main, options, (button, binding.action), false, |m, (b, a), cx| {
                            m.set_mouse_action(b, a, cx)
                        }))
                        .child(
                            Button::new(("mouse-remove", button as usize))
                                .ghost()
                                .small()
                                .icon(IconName::Delete)
                                .tooltip(tr("Quitar este botón", "Remove this button"))
                                .on_click(on(main, move |m, _: &ClickEvent, _, cx| m.remove_mouse_button(button, cx))),
                        ),
                    cx,
                )
            })
            .collect();
        if learning {
            rows.push(
                h_flex()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(theme.primary)
                            .child(if cfg!(windows) {
                                tr(
                                    "Pulsa la tecla (sola, o con Ctrl, Alt o Mayús) o el botón del ratón que quieras asignar…",
                                    "Press the key (alone, or with Ctrl, Alt or Shift) or mouse button you want to assign…",
                                )
                            } else {
                                tr("Pulsa el botón del ratón que quieras asignar…", "Press the mouse button you want to assign…")
                            }),
                    )
                    .child(
                        Button::new("mouse-learn-cancel")
                            .outline()
                            .small()
                            .label(tr("Cancelar", "Cancel"))
                            .on_click(on(main, |m, _: &ClickEvent, _, cx| m.learn_mouse_button(false, cx))),
                    )
                    .into_any_element(),
            );
        } else if rows.is_empty() {
            rows.push(
                div()
                    .px_4()
                    .py_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(if cfg!(windows) {
                        tr("Todavía no hay atajos.", "No shortcuts yet.")
                    } else {
                        tr("Todavía no hay botones asignados.", "No buttons assigned yet.")
                    })
                    .into_any_element(),
            );
        }
        let missing_permission = (learning || !bindings.is_empty()) && !::platform::input::has_permission();
        let language = m.config.ui.language;
        let languages = crate::i18n::Language::ALL.iter().map(|l| (l.label().to_string(), *l)).collect();
        let hide_notifications = m.config.hide_notifications;
        let hide_window = m.config.ui.hide_window;
        let check_updates = m.config.check_updates;
        v_flex()
            .gap_6()
            .child(group(
                tr("Aplicación", "App"),
                [
                    Some(row(
                        tr("Idioma", "Language"),
                        None,
                        choice("language", main, languages, language, false, |m, l, cx| m.set_language(l, cx)),
                        cx,
                    )),
                    cfg!(target_os = "macos").then(|| row(
                        tr("Ocultar las notificaciones", "Hide notifications"),
                        Some(tr(
                            "Los avisos de macOS no salen en el directo ni en las grabaciones al capturar la pantalla. Tú los sigues viendo.",
                            "macOS notifications stay out of your stream and recordings when you capture the screen. You still see them.",
                        )),
                        Switch::new("hide-notifications")
                            .checked(hide_notifications)
                            .on_change(on(main, |m, on: &bool, _, cx| m.set_hide_notifications(*on, cx))),
                        cx,
                    )),
                    cfg!(windows).then(|| row(
                        tr("Ocultar esta app de las capturas", "Hide this app from captures"),
                        Some(tr(
                            "La ventana no sale en el directo ni en las grabaciones, y tampoco en las capturas de otros programas. Tú la sigues viendo.",
                            "The window stays out of your stream and recordings, and out of other apps' captures too. You still see it.",
                        )),
                        Switch::new("hide-window")
                            .checked(hide_window)
                            .on_change(on(main, |m, on: &bool, _, cx| m.set_hide_window(*on, cx))),
                        cx,
                    )),
                    // Windows has no notification filter for screen captures: point to Do Not Disturb instead.
                    cfg!(windows).then(|| row(
                        tr("No molestar", "Do not disturb"),
                        Some(tr(
                            "Windows no puede sacar sus avisos de una captura de pantalla. Activa «No molestar» antes de transmitir para que no salgan en el directo.",
                            "Windows can't keep its notifications out of a screen capture. Turn on Do not disturb before you go live so they stay off your stream.",
                        )),
                        Button::new("do-not-disturb")
                            .outline()
                            .small()
                            .icon(IconName::ExternalLink)
                            .label(tr("Abrir ajustes", "Open settings"))
                            .on_click(|_, _, cx| cx.open_url("ms-settings:notifications")),
                        cx,
                    )),
                    crate::update::announces().then(|| row(
                        tr("Buscar actualizaciones", "Check for updates"),
                        Some(tr(
                            "Al abrir la app y cada 6 horas. Si hay una versión nueva, sale un botón arriba a la derecha; nunca se instala sola.",
                            "When the app opens and every 6 hours. If there's a new version, a button shows up at the top right; it never installs on its own.",
                        )),
                        Switch::new("check-updates")
                            .checked(check_updates)
                            .on_change(on(main, |m, on: &bool, _, cx| m.set_check_updates(*on, cx))),
                        cx,
                    )),
                ]
                .into_iter()
                .flatten(),
                cx,
            ))
            .child(
                v_flex()
                    .gap_2()
                    .child(group_title(
                        if cfg!(windows) { tr("Atajos", "Shortcuts") } else { tr("Botones del ratón", "Mouse buttons") },
                        cx,
                    ))
                    .when(missing_permission, |el| {
                        // El aviso se va solo al volver a la app con el permiso
                        // dado: la ventana se repinta al activarse.
                        el.child(
                            notice(
                                tr(
                                    "Falta el permiso de Accesibilidad: actívalo para NEXARA LIVE en Ajustes del Sistema.",
                                    "Accessibility permission missing: turn it on for NEXARA LIVE in System Settings.",
                                ),
                                cx,
                            )
                            .child(
                                Button::new("mouse-permission")
                                    .xsmall()
                                    .outline()
                                    .flex_none()
                                    .icon(IconName::ExternalLink)
                                    .label(tr("Dar permiso", "Grant permission"))
                                    .on_click(|_, _, cx| {
                                        ::platform::input::request_permission();
                                        cx.open_url(::platform::input::PERMISSION_SETTINGS_URL);
                                    }),
                            ),
                        )
                    })
                    .child(card(rows, cx))
                    .child(footnote(
                        if cfg!(windows) {
                            tr(
                                "Funcionan aunque estés en otra app o en un juego. Esa tecla deja de llegarle al juego: elige una que no uses en él, como F8. Las letras y los números necesitan Ctrl o Alt. Los botones del ratón no se oyen mientras está delante un programa abierto como administrador (algunos juegos lo están); ahí usa una tecla.",
                                "They work while you're in another app or a game. The game no longer gets that key, so pick one you don't use in it, like F8. Letters and numbers need Ctrl or Alt. Mouse buttons can't be heard while a program run as administrator is in front (some games are); use a key there.",
                            )
                        } else { tr(
                            "Los botones extra del ratón (la rueda y los laterales; nunca el izquierdo ni el derecho) funcionan aunque estés en otra app, y allí dejan de hacer lo que hacían: por ejemplo, atrás y adelante en el navegador.",
                            "Extra mouse buttons (the wheel and side buttons; never left or right) work even while you're in another app, and stop doing what they did there: back and forward in the browser, for example.",
                        ) },
                        cx,
                    ))
                    .when(!learning, |el| {
                        el.child(
                            h_flex().pt_1().child(
                                Button::new("mouse-learn")
                                    .outline()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label(if cfg!(windows) { tr("Asignar atajo", "Assign shortcut") } else { tr("Asignar botón", "Assign button") })
                                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.learn_mouse_button(true, cx))),
                            ),
                        )
                    }),
            )
            .child(control_group(main, m, &scenes, cx))
            .child(streams_group(main, m, cx))
            .child(super::backup::settings_group(main, cx))
            .child(help_group(main, cx))
    }
}

/// Ajustes → General → Tus directos: el historial y el resumen al terminar.
fn streams_group(main: &Entity<MainView>, m: &MainView, cx: &App) -> Div {
    let streams = m.streams.clone();
    group(
        tr("Tus directos", "Your streams"),
        [
            row(
                trf!("Este año: {}", "This year: {}", m.streams.read(cx).this_year()),
                Some(tr(
                    "Horas, espectadores, chat y donaciones de cada directo. Se guarda solo en este equipo.",
                    "Hours, viewers, chat and donations of each stream. Saved only on this PC.",
                )),
                div().debug_selector(|| "streams-open".into()).child(
                    Button::new("streams-open")
                        .outline()
                        .small()
                        .label(tr("Ver historial", "See history"))
                        .on_click(move |_, window, cx| super::streams::open(streams.clone(), None, window, cx)),
                ),
                cx,
            ),
            row(
                tr("Mostrar el resumen al terminar", "Show the summary when you finish"),
                None,
                Switch::new("stream-summary")
                    .checked(m.config.stream_summary)
                    .on_change(on(main, |m, on: &bool, _, cx| m.set_stream_summary(*on, cx))),
                cx,
            ),
        ],
        cx,
    )
}

/// Ajustes → General → Ayuda: el informe para pedir ayuda y a quién enviarlo.
fn help_group(main: &Entity<MainView>, cx: &App) -> Div {
    use crate::report;
    group(
        tr("Ayuda", "Help"),
        [
            row(
                tr("Guía de inicio", "Getting started guide"),
                Some(tr("Los pasos para preparar un directo, uno a uno.", "The steps to set up a stream, one by one.")),
                div().debug_selector(|| "guide-open".into()).child(
                    Button::new("guide-open").outline().small().label(tr("Abrir la guía", "Open the guide")).on_click({
                        let main = main.clone();
                        move |_, window, cx| {
                            // Sale en la ventana principal: Ajustes la taparía.
                            let Some(home) = main.read(cx).window else { return };
                            let main = main.clone();
                            window.remove_window();
                            cx.defer(move |cx| {
                                let _ = home.update(cx, |_, window, cx| {
                                    window.activate_window();
                                    super::guide::open(&main, window, cx);
                                });
                            });
                        }
                    }),
                ),
                cx,
            ),
            row(
                tr("Informar un problema", "Report a problem"),
                Some(tr(
                    "Crea un archivo en el escritorio con los datos de tu equipo y el registro de la app, sin tus claves. No se envía solo: revísalo y adjúntalo en un correo a soporte@nexara.lat.",
                    "Creates a file on your desktop with your PC's details and the app's log, without your keys. It isn't sent on its own: look it over and attach it to an email to soporte@nexara.lat.",
                )),
                h_flex()
                    .gap_2()
                    .child(div().debug_selector(|| "report-create".into()).child(
                        Button::new("report-create").outline().small().label(tr("Crear informe", "Create report")).on_click(on(
                            main,
                            |m, _: &ClickEvent, window, cx| m.create_report(window, cx),
                        )),
                    ))
                    .child(
                        Button::new("report-mail")
                            .outline()
                            .small()
                            .icon(IconName::ExternalLink)
                            .label(tr("Escribir correo", "Write email"))
                            .on_click(|_, _, cx| {
                                cx.open_url(&format!("mailto:{}?subject=NEXARA%20LIVE%20{}", report::EMAIL, env!("CARGO_PKG_VERSION")))
                            }),
                    ),
                cx,
            ),
        ],
        cx,
    )
}

/// Ajustes → General → Control externo, y las direcciones para copiar.
fn control_group(main: &Entity<MainView>, m: &MainView, scenes: &[(u64, String)], cx: &App) -> Div {
    use crate::control::{Order, address, scene_path};
    let control = &m.config.control;
    let mut rows = vec![row(
        tr("Permitir órdenes de otros programas", "Let other programs send commands"),
        Some(tr(
            "Para un Stream Deck, AutoHotkey o un script de este equipo. Nadie puede entrar desde fuera.",
            "For a Stream Deck, AutoHotkey or a script on this PC. Nobody can get in from outside.",
        )),
        Switch::new("control-enabled").checked(control.enabled).on_change(on(main, |m, on: &bool, _, cx| m.set_control(*on, cx))),
        cx,
    )];
    if control.enabled {
        let name = |order: &Order| match order {
            Order::NextScene => tr("Escena siguiente", "Next scene"),
            Order::PreviousScene => tr("Escena anterior", "Previous scene"),
            Order::OnAir => tr("Pasar la escena al directo (modo estudio)", "Put the scene on air (studio mode)"),
            Order::Mic => tr("Silenciar o activar el micrófono", "Mute or unmute the mic"),
            Order::System => tr("Silenciar o activar el audio del sistema", "Mute or unmute system audio"),
            Order::Countdowns => tr("Iniciar o pausar las cuentas atrás", "Start or pause the countdowns"),
            Order::Replay => tr("Guardar la repetición", "Save the replay"),
            Order::TwitchClip => tr("Crear un clip en Twitch", "Create a Twitch clip"),
            Order::Marker => tr("Marcar este momento", "Mark this moment"),
            Order::Wheel => tr("Girar la ruleta", "Spin the wheel"),
            Order::Transition => tr("Lanzar la transición", "Play the transition"),
            Order::Record(true) => tr("Empezar a grabar", "Start recording"),
            Order::Record(false) => tr("Dejar de grabar", "Stop recording"),
            Order::Stream(true) => tr("Empezar el directo", "Start the stream"),
            Order::Stream(false) => tr("Terminar el directo", "End the stream"),
            Order::PhoneMute => tr("Silenciar o activar el celular", "Mute or unmute the phone"),
            Order::BeRightBack(true) => tr("Poner «Ya vuelvo» en el celular", "Show “Be right back” on the phone"),
            Order::BeRightBack(false) => tr("Quitar «Ya vuelvo» del celular", "Remove “Be right back” from the phone"),
            Order::Scene(_) | Order::SceneOnAir(_) | Order::Effect(_) | Order::Expression(_) | Order::GoLive | Order::Status => tr("Saber cómo está todo (JSON)", "Read the current status (JSON)"),
        };
        let mut addresses: Vec<(String, String)> =
            scenes.iter().map(|(_, scene)| (trf!("Ir a «{scene}»", "Go to “{scene}”"), scene_path(scene))).collect();
        addresses.extend(Order::PATHS.iter().map(|(path, order)| (name(order).to_string(), path.to_string())));
        for (_, path) in &mut addresses {
            *path = address(control.port, &control.key, path);
        }
        rows.push(row(
            tr("Dirección de cada orden", "Address of each command"),
            None,
            Button::new("control-copy")
                .outline()
                .small()
                .icon(IconName::Copy)
                .label(tr("Copiar dirección", "Copy address"))
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (label, address) in &addresses {
                        let address = address.clone();
                        menu = menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                            window.push_notification(gpui_kit::component::notification::Notification::info(tr("Dirección copiada", "Address copied")), cx);
                        }));
                    }
                    menu.scrollable(true).max_h(px(360.))
                }),
            cx,
        ));
    }
    let group = group(tr("Control externo", "External control"), rows, cx);
    match &m.control_error {
        Some(error) => group.child(notice(error.clone(), cx)),
        None => group.child(footnote(
            tr(
                "En el Stream Deck: acción «Sitio web», pega la dirección y marca «Petición GET en segundo plano». La dirección lleva tu clave: no la enseñes en el directo.",
                "On the Stream Deck: use the “Website” action, paste the address and tick “GET request in background”. The address contains your key: don't show it on stream.",
            ),
            cx,
        )),
    }
}

/// Los programas con sonido a los que todavía no se les puso volumen propio.
pub(super) fn app_menu(
    weak: WeakEntity<MainView>,
    taken: Vec<crate::config::AppVolume>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |mut menu, _, _| {
        let free: Vec<String> = crate::engine::list_audio_apps()
            .into_iter()
            .filter(|a| !taken.iter().any(|v| v.app.eq_ignore_ascii_case(a)))
            .collect();
        if free.is_empty() {
            menu = menu.item(
                PopupMenuItem::new(tr("Ningún otro programa tiene sonido ahora", "No other program has sound right now"))
                    .disabled(true),
            );
        }
        for exe in free {
            let weak = weak.clone();
            menu = menu.item(PopupMenuItem::new(app_name(&exe)).on_click(move |_, _, cx| {
                weak.update(cx, |m, cx| m.set_app_volume(&exe, Some(1.0), cx)).ok();
            }));
        }
        menu
    }
}

/// Twitch: la música siempre, sólo en el directo (el vídeo guardado y los
/// clips sin ella) o nunca.
fn music_choice(main: &Entity<MainView>, ix: usize, id: u64, dest: &Destination, streaming: bool) -> impl IntoElement {
    let label = |no_music: bool, vod_music: bool| match (no_music, vod_music) {
        (true, _) => tr("Nunca", "Never"),
        (false, true) => tr("Siempre", "Always"),
        (false, false) => tr("Sólo en directo", "Live only"),
    };
    let current = (dest.no_music, dest.vod_music);
    let weak = main.downgrade();
    Button::new(("music-twitch", ix))
        .outline()
        .small()
        .label(label(current.0, current.1))
        .dropdown_caret(true)
        .disabled(streaming)
        .dropdown_menu(move |mut menu, _, _| {
            for choice in [(false, false), (false, true), (true, false)] {
                let weak = weak.clone();
                let checked = choice == (current.0, current.1 && !current.0);
                menu = menu.item(PopupMenuItem::new(label(choice.0, choice.1)).checked(checked).on_click(move |_, _, cx| {
                    weak.update(cx, |m, cx| m.set_twitch_music(id, choice, cx)).ok();
                }));
            }
            menu
        })
}

/// «Discord.exe» → «Discord».
pub(super) fn app_name(exe: &str) -> String {
    exe.rsplit_once('.').map_or(exe, |(name, _)| name).to_string()
}

/// «30 s», «2 min».
pub(super) fn duration_label(secs: u32) -> String {
    if secs >= 60 && secs.is_multiple_of(60) { format!("{} min", secs / 60) } else { format!("{secs} s") }
}

/// Nombre de un botón del ratón por su `buttonNumber` de macOS, o de una tecla.
fn mouse_button_name(button: i64) -> String {
    #[cfg(windows)]
    if let Some(key) = ::platform::input::key_name(button) {
        return key;
    }
    match button {
        2 => tr("Rueda (clic central)", "Wheel (middle click)").into(),
        3 => tr("Lateral trasero", "Back side button").into(),
        4 => tr("Lateral delantero", "Forward side button").into(),
        n => trf!("Botón {}", "Button {}", n + 1),
    }
}

/// Lo que puede hacer un botón del ratón. Emitir y grabar se quedan fuera: un
/// clic sin querer no debe cortar un directo.
pub(super) fn mouse_actions(
    scenes: &[(u64, String)],
    sounds: &[ChatSound],
    expressions: &[crate::config::Expression],
) -> Vec<(String, MouseAction)> {
    let mut out = vec![
        (tr("Escena siguiente", "Next scene").to_string(), MouseAction::NextScene),
        (tr("Escena anterior", "Previous scene").into(), MouseAction::PreviousScene),
        (tr("Volver a la escena de antes", "Back to the last scene").into(), MouseAction::LastScene),
    ];
    out.extend(scenes.iter().map(|(id, name)| (trf!("Ir a «{name}»", "Go to “{name}”"), MouseAction::Scene(*id))));
    out.extend([
        (tr("Silenciar o activar el micrófono", "Mute or unmute the mic").into(), MouseAction::ToggleMic),
        (tr("Silenciar o activar el audio del sistema", "Mute or unmute system audio").into(), MouseAction::ToggleSystemAudio),
        (
            tr("Iniciar o pausar las cuentas atrás de la escena", "Start or pause the scene's countdowns").into(),
            MouseAction::ToggleCountdowns,
        ),
        (tr("Quitar el mensaje destacado del chat", "Clear the highlighted chat message").into(), MouseAction::ClearChatHighlight),
        (tr("Guardar la repetición", "Save the replay").into(), MouseAction::SaveReplay),
        (tr("Crear un clip en Twitch", "Create a Twitch clip").into(), MouseAction::TwitchClip),
        (tr("Pasar la escena al directo (modo estudio)", "Put the scene on air (studio mode)").into(), MouseAction::GoOnAir),
        (tr("Marcar este momento", "Mark this moment").into(), MouseAction::Marker),
        (tr("Girar la ruleta", "Spin the wheel").into(), MouseAction::SpinWheel),
        (tr("Lanzar la transición (sin cambiar de escena)", "Play the transition (without changing scene)").into(), MouseAction::ReplayTransition),
    ]);
    out.extend(sounds.iter().map(|s| (trf!("Sonido !{}", "Sound !{}", s.name), MouseAction::Sound(s.id))));
    out.extend(expressions.iter().map(|e| (trf!("Expresión «{}»", "Expression “{}”", e.name), MouseAction::Expression(e.id))));
    out
}

/// Veces que se ha construido el cuerpo de Ajustes en este hilo.
#[cfg(test)]
pub fn renders() -> usize {
    RENDERS.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    static RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        RENDERS.with(|n| n.set(n.get() + 1));
        let tab = self.tab;
        let body = match tab {
            0 => self.stream_tab(cx),
            1 => self.output_tab(cx),
            2 => self.video_tab(cx),
            3 => self.audio_tab(cx),
            4 => self.record_tab(cx),
            ALERTS_TAB => div().child(self.alerts.clone()),
            BOT_TAB => div().child(self.bot.clone()),
            SHOW_TAB => div().child(self.show.clone()),
            #[cfg(windows)]
            TRANSITIONS_TAB => div().h_full().child(self.transitions.clone()),
            #[cfg(not(windows))]
            TRANSITIONS_TAB => div().child(footnote(tr("Sólo están en Windows.", "Only available on Windows."), cx)),
            _ => self.mouse_tab(cx),
        };
        let theme = cx.theme();
        // La barra lateral la pinta `SettingsNav` (ver `open_with`): aquí la cabecera y el cuerpo.
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .pl_8()
                    .pr_8()
                    .pt_6()
                    .pb_4()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().text_xl().font_semibold().child(tabs()[tab]))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(section_lead(tab))),
            )
            .child(
                div().flex_1().min_h_0().child(
                    if cfg!(windows) && tab == TRANSITIONS_TAB {
                        // Se desplaza por su cuenta: la vista previa se queda a la vista.
                        body.into_any_element()
                    } else {
                        v_flex()
                            .size_full()
                            .child(body.w_full().max_w(px(BODY_WIDTH)).px_8().pt_6().pb_8())
                            .overflow_y_scrollbar()
                            // Cada sección con su desplazamiento: al cambiar de una a otra se empieza arriba.
                            .id(("settings-body", tab))
                            .into_any_element()
                    },
                ),
            )
    }
}

#[cfg(test)]
mod voice_tests {
    use super::{MIC_SLIDERS, build};
    use crate::config::MicEffects;
    use gpui_kit::{AppContext as _, TestAppContext};

    #[gpui_kit::test]
    fn voice_types_move_the_sliders_and_keep_the_gate(cx: &mut TestAppContext) {
        let (handle, main) = crate::ui::ui_tests::open(cx);
        cx.update_window(handle, |_, window, cx| {
            main.update(cx, |m, _| {
                m.config.audio.mic_effects.gate = true;
                m.config.audio.mic_effects.gate_db = -30.;
            });
            let view = build(&main, 3, None, window, cx);
            for (name, preset) in MicEffects::presets() {
                view.update(cx, |v, cx| v.set_voice(preset, window, cx));
                window.refresh();
                let _ = window.draw(cx);
                let mut saved = main.read(cx).config.audio.mic_effects;
                assert_eq!(saved, MicEffects { gate: true, gate_db: -30., ..preset }, "{name}");
                for (slider, (_, _, _, value)) in view.read(cx).mic_sliders.clone().iter().zip(MIC_SLIDERS) {
                    assert_eq!(slider.read(cx).value().start(), *value(&mut saved), "{name}");
                }
            }
        })
        .unwrap();
        main.update(cx, |m, _| m.engine.shutdown());
    }

    /// Cambiar la voz desde la barra superior mueve los deslizadores de Ajustes.
    #[gpui_kit::test]
    fn settings_follow_the_voice_of_the_top_bar(cx: &mut TestAppContext) {
        let (handle, main) = crate::ui::ui_tests::open(cx);
        let view = cx.update_window(handle, |_, window, cx| build(&main, super::AUDIO_TAB, None, window, cx)).unwrap();
        let (_, mut deep) = MicEffects::presets()[5];
        main.update(cx, |m, cx| m.set_voice(deep, cx));
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            for (slider, (_, _, _, value)) in v.mic_sliders.iter().zip(MIC_SLIDERS) {
                assert_eq!(slider.read(cx).value().start(), *value(&mut deep));
            }
        });
        main.read_with(cx, |m, _| assert_eq!(m.config.audio.mic_effects, deep, "los deslizadores no la pisan"));
        main.update(cx, |m, _| m.engine.shutdown());
    }
}

#[cfg(test)]
mod window_tests {
    use super::centered_over;
    use gpui_kit::{Bounds, point, px, size};

    #[core::prelude::v1::test]
    fn settings_open_centred_over_the_app() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
        let (screen, wanted) = (rect(1920., 0., 1920., 1040.), size(px(940.), px(720.)));
        // Maximizada en la segunda pantalla, la ventana sobresale unos píxeles.
        let over = centered_over(rect(1912., -8., 1936., 1056.), wanted, Some(screen));
        assert_eq!(over, rect(2410., 160., 940., 720.));
        // Arrimada a una esquina, no se sale de la pantalla.
        assert_eq!(centered_over(rect(1800., -200., 400., 300.), wanted, Some(screen)).origin, point(px(1920.), px(0.)));
        // Más grande que la pantalla: lo que quepa.
        assert_eq!(centered_over(screen, size(px(3000.), px(3000.)), Some(screen)), screen);
        // Nunca como una miniatura.
        assert_eq!(centered_over(screen, size(px(10.), px(10.)), None).size, size(px(660.), px(420.)));
    }
}
