//! Diálogos: añadir fuente, selector de pantalla/ventana/cámara, propiedades y renombrar.

use super::main_view::{Devices, MainView, format_count};
use super::{AppIcon, palette, parse_hex_color};
use crate::config::{
    AlertEntrance, BROWSER_FPS, BrowserSource, COUNTDOWN_MAX_SECS, ChatBackground, ChatFeed, ChatPlatforms, ChatPreset, Countdown,
    CountdownFont, CountdownFormat, CountdownState, CountdownWeight, Crop, Effects, FrameStyle, GoalKind, GoalLook, GoalStyle, GoalTitle, Mask, Platform, SongLook, SongStyle, SourceKind, show_platform,
    TwitchAlertStyle, now_ms,
};
use crate::widgets::{Ranking, WidgetKind, WidgetStyle};
use crate::engine::devices::{self, DeviceInfo, DisplayInfo};
use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub enum NewSource {
    Display,
    Window,
    Camera,
    Phone,
    Image,
    Video,
    Text,
    Color,
    Countdown,
    ChatFeed,
    Chat,
    Browser,
    Alerts,
    Song,
    Goal,
    Avatar,
    Spout,
    Widget(WidgetKind),
}

/// Pone una imagen del PNGtuber para la expresión `expression`.
fn set_look(style: &mut crate::config::AvatarStyle, expression: u64, talking: bool, path: String) {
    let look = match style.looks.iter().position(|l| l.expression == expression) {
        Some(at) => &mut style.looks[at],
        None => {
            style.looks.push(crate::config::AvatarLook { expression, ..Default::default() });
            style.looks.last_mut().unwrap()
        }
    };
    if talking {
        look.talking = path;
    } else {
        look.idle = path;
    }
}

/// Una de las cuatro imágenes del PNGtuber: callado, hablando, parpadeo y parpadeo hablando.
fn avatar_slot(style: &mut crate::config::AvatarStyle, slot: usize) -> &mut String {
    match slot {
        0 => &mut style.idle,
        1 => &mut style.talking,
        2 => &mut style.blink,
        _ => &mut style.blink_talking,
    }
}

/// Una opción del selector: título, detalle y la fuente que crearía.
#[derive(Clone)]
struct Choice {
    title: String,
    detail: String,
    name: String,
    kind: SourceKind,
}

pub fn add_source(m: &mut MainView, kind: NewSource, window: &mut Window, cx: &mut Context<MainView>) {
    match kind {
        NewSource::Text => {
            let text = SourceKind::Text { text: tr("Texto", "Text").into(), size: 96., rgb: 0xFFFFFF };
            let id = m.add_source(tr("Texto", "Text").into(), text, cx);
            edit_source(m, id, window, cx);
        }
        // Uno por escena: si ya está, enseña su código.
        NewSource::Phone => {
            let there = m.config.active_scene().sources.iter().find(|s| s.kind == SourceKind::Phone).map(|s| s.id);
            match there {
                Some(id) => m.focus_source(id, cx),
                None => {
                    m.add_source(tr("Celular", "Phone").into(), SourceKind::Phone, cx);
                }
            }
            super::phone_camera::open(m, window, cx);
        }
        NewSource::Color => {
            let id = m.add_source("Color".into(), SourceKind::Color { rgb: 0x378ADD }, cx);
            edit_source(m, id, window, cx);
        }
        NewSource::Countdown => {
            let id = m.add_source(tr("Cuenta atrás", "Countdown").into(), SourceKind::Countdown(Countdown::default()), cx);
            // La caja pasa de la estimación al tamaño real del texto, centrada.
            m.countdown_actual_size(id, cx);
            edit_source(m, id, window, cx);
        }
        NewSource::ChatFeed => {
            let id = m.add_source("Chat".into(), SourceKind::ChatFeed(ChatFeed::default()), cx);
            edit_source(m, id, window, cx);
        }
        // Se personalizan en Ajustes, para todas las escenas.
        NewSource::Alerts => {
            m.add_source(tr("Alertas", "Alerts").into(), SourceKind::TwitchAlerts(m.config.alerts.clone()), cx);
            super::settings::open_tab(m, super::settings::ALERTS_TAB, window, cx);
        }
        NewSource::Song => {
            // Si ya se dijo qué programa es la música, el primero: así no sale en
            // pantalla el título de un vídeo cualquiera del navegador.
            let app = m.config.audio.music_apps.first().map_or("", |a| a.trim_end_matches(".exe")).to_string();
            let id = m.add_source(tr("Canción", "Song").into(), SourceKind::NowPlaying(SongStyle { app, ..SongStyle::default() }), cx);
            edit_source(m, id, window, cx);
        }
        NewSource::Goal => {
            let id = m.add_source(tr("Meta", "Goal").into(), SourceKind::Goal(GoalStyle::default()), cx);
            edit_source(m, id, window, cx);
        }
        NewSource::Avatar => {
            let id = m.add_source("PNGtuber".into(), SourceKind::Avatar(Default::default()), cx);
            edit_source(m, id, window, cx);
        }
        NewSource::Spout => {
            // El que está activo; si sólo hay uno, ése por su nombre.
            let found = crate::engine::spout::senders();
            let sender = if found.len() == 1 { found[0].clone() } else { String::new() };
            let name = if sender.is_empty() { "Spout2".to_string() } else { sender.clone() };
            let id = m.add_source(name, SourceKind::Spout { sender }, cx);
            edit_source(m, id, window, cx);
        }
        NewSource::Widget(kind) => {
            let id = m.add_source(kind.label().into(), SourceKind::Widget(WidgetStyle::new(kind)), cx);
            edit_source(m, id, window, cx);
        }
        // Se ve al elegir un mensaje en el panel de chat.
        NewSource::Chat => {
            m.add_source(tr("Chat individual", "Chat message").into(), SourceKind::Chat(Default::default()), cx);
        }
        NewSource::Browser => {
            // La página, del tamaño del lienzo que se edita.
            let (width, height) = m.canvas();
            let browser = BrowserSource { width, height, ..BrowserSource::default() };
            let id = m.add_source(tr("Navegador", "Browser").into(), SourceKind::Browser(browser), cx);
            edit_source(m, id, window, cx);
        }
        NewSource::Image => {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(tr("Añadir imagen", "Add image").into()),
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = paths.await else { return };
                let Some(path) = paths.into_iter().next() else { return };
                let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(tr("Imagen", "Image").into());
                let kind = SourceKind::Image { path: path.to_string_lossy().to_string() };
                this.update(cx, |m, cx| {
                    m.add_source(name, kind, cx);
                })
                .ok();
            })
            .detach();
        }
        NewSource::Video => {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(tr("Añadir vídeo", "Add video").into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = paths.await else { return };
                let Some(path) = paths.into_iter().next() else { return };
                this.update_in(cx, |m, window, cx| {
                    if !is_supported_video(&path) {
                        window.push_notification(
                            Notification::warning(tr(
                                "macOS sólo reproduce MP4, MOV y M4V. Convierte el archivo a uno de esos formatos.",
                                "macOS only plays MP4, MOV and M4V. Convert the file to one of those formats.",
                            ))
                            .title(tr("Formato de vídeo no compatible", "Unsupported video format")),
                            cx,
                        );
                        return;
                    }
                    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(tr("Vídeo", "Video").into());
                    let kind = SourceKind::Video { path: path.to_string_lossy().to_string(), looping: true, muted: false };
                    m.add_source(name, kind, cx);
                })
                .ok();
            })
            .detach();
        }
        NewSource::Display | NewSource::Window | NewSource::Camera => {
            if kind != NewSource::Camera && !devices::screen_permission() {
                devices::request_screen_permission();
                window.push_notification(
                    Notification::warning(tr(
                        "Activa NEXARA LIVE en Ajustes del Sistema → Privacidad y seguridad → Grabación de pantalla y audio del sistema, y vuelve a abrir la app.",
                        "Turn on NEXARA LIVE in System Settings → Privacy & Security → Screen & System Audio Recording, then reopen the app.",
                    ))
                    .title(tr("Falta el permiso de grabación de pantalla", "Screen recording permission missing"))
                    .autohide(false),
                    cx,
                );
                return;
            }
            if m.enumerating_devices {
                return;
            }
            m.enumerating_devices = true;
            // La enumeración puede tardar: se hace fuera del hilo de UI.
            let load = cx.background_spawn(async move { Devices::load(kind) });
            cx.spawn_in(window, async move |this, cx| {
                let found = load.await;
                this.update_in(cx, |m, window, cx| {
                    m.enumerating_devices = false;
                    pick_device(m, kind, found, window, cx);
                })
                .ok();
            })
            .detach();
        }
    }
}

/// Contenedores que AVFoundation sabe abrir.
fn is_supported_video(path: &std::path::Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "qt" | "3gp" | "3g2")
}

/// Una pantalla tal y como se ofrece para elegirla.
#[derive(Clone, Debug, PartialEq)]
struct ScreenOption {
    id: u32,
    uuid: Option<String>,
    title: String,
    detail: String,
}

impl ScreenOption {
    /// Es la pantalla de una fuente: por su UUID si lo tiene (el id cambia al
    /// apagarse y volver) y, si no, por su id.
    fn is(&self, display_id: u32, uuid: Option<&str>) -> bool {
        match (uuid, &self.uuid) {
            (Some(wanted), Some(mine)) => wanted.eq_ignore_ascii_case(mine),
            _ => self.id == display_id,
        }
    }
}

/// Pantallas con el nombre que les da macOS. Llamar en el hilo de UI.
fn screen_options(displays: &[DisplayInfo]) -> Vec<ScreenOption> {
    label_screens(displays, &devices::display_names(), devices::main_display_id())
}

/// Sin nombre conocido se numeran; dos monitores del mismo modelo se distinguen por número.
fn label_screens(displays: &[DisplayInfo], names: &HashMap<u32, String>, main: u32) -> Vec<ScreenOption> {
    let titles: Vec<String> = displays
        .iter()
        .enumerate()
        .map(|(ix, d)| names.get(&d.id).cloned().unwrap_or_else(|| trf!("Pantalla {}", "Screen {}", ix + 1)))
        .collect();
    displays
        .iter()
        .enumerate()
        .map(|(ix, d)| {
            let title = &titles[ix];
            let title = if titles.iter().filter(|t| *t == title).count() > 1 {
                let n = titles[..ix].iter().filter(|t| *t == title).count() + 1;
                format!("{title} ({n})")
            } else {
                title.clone()
            };
            let (w, h) = (d.width, d.height);
            let detail = if d.id == main {
                trf!("{w}×{h} puntos · principal", "{w}×{h} points · main")
            } else {
                trf!("{w}×{h} puntos", "{w}×{h} points")
            };
            let uuid = (!d.uuid.is_empty()).then(|| d.uuid.clone());
            ScreenOption { id: d.id, uuid, title, detail }
        })
        .collect()
}

fn pick_device(m: &mut MainView, kind: NewSource, found: Devices, window: &mut Window, cx: &mut Context<MainView>) {
    let (title, empty, choices): (&'static str, &'static str, Vec<Choice>) = match kind {
        NewSource::Display => (
            tr("Captura de pantalla", "Screen capture"),
            tr("No se encontró ninguna pantalla activa.", "No active screen found."),
            screen_options(&found.shareable.displays)
                .into_iter()
                .map(|d| Choice {
                    name: d.title.clone(),
                    title: d.title,
                    detail: d.detail,
                    kind: SourceKind::Display { display_id: d.id, show_cursor: true, uuid: d.uuid },
                })
                .collect(),
        ),
        NewSource::Window => (
            tr("Captura de ventana", "Window capture"),
            tr("No hay ventanas disponibles para capturar.", "No windows available to capture."),
            found
                .shareable
                .windows
                .iter()
                .map(|w| Choice {
                    title: w.title.clone(),
                    detail: format!("{} · {}×{}", w.app, w.width, w.height),
                    name: format!("{} — {}", w.app, w.title),
                    kind: SourceKind::Window { window_id: w.id, title: w.title.clone() },
                })
                .collect(),
        ),
        _ => (
            tr("Cámara", "Camera"),
            tr("No se encontró ninguna cámara.", "No camera found."),
            found
                .cameras
                .iter()
                .map(|c| Choice {
                    title: c.name.clone(),
                    detail: tr("Dispositivo de vídeo", "Video device").into(),
                    name: c.name.clone(),
                    kind: SourceKind::Camera { device_id: c.id.clone() },
                })
                .collect(),
        ),
    };
    // Con una sola opción no hace falta preguntar.
    if kind == NewSource::Display && choices.len() == 1 {
        let Some(choice) = choices.into_iter().next() else { return };
        let id = m.add_source(choice.name, choice.kind, cx);
        m.fit_to_canvas(id, cx);
        return;
    }
    let main = cx.entity().downgrade();
    window.open_dialog(cx, move |dialog, _, cx| {
        let theme = cx.theme();
        let rows = choices.iter().enumerate().map(|(ix, choice)| {
            let (main, choice2) = (main.clone(), choice.clone());
            v_flex()
                .id(("choice", ix))
                .px_3()
                .py_2()
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(|s| s.bg(palette::row_hover()))
                .on_click(move |_, window, cx| {
                    let choice = choice2.clone();
                    main.update(cx, |m, cx| {
                        let fit = !matches!(choice.kind, SourceKind::Camera { .. });
                        let id = m.add_source(choice.name, choice.kind, cx);
                        if fit {
                            m.fit_to_canvas(id, cx);
                        }
                    })
                    .ok();
                    window.close_dialog(cx);
                })
                .child(div().text_sm().truncate().child(choice.title.clone()))
                .child(div().text_xs().truncate().text_color(theme.muted_foreground).child(choice.detail.clone()))
        });
        dialog.title(title).w(px(520.)).child(
            v_flex()
                .max_h(px(420.))
                .gap_0p5()
                .overflow_y_scrollbar()
                .when(choices.is_empty(), |el| {
                    el.child(div().p_3().text_sm().text_color(theme.muted_foreground).child(empty))
                })
                .children(rows),
        )
    });
}

pub fn rename_scene(m: &mut MainView, window: &mut Window, cx: &mut Context<MainView>) {
    let scene_id = m.config.active_scene().id;
    let current = m.config.active_scene().name.clone();
    let input = cx.new(|cx| InputState::new(window, cx).default_value(current).placeholder(tr("Nombre de la escena", "Scene name")));
    let main = cx.entity().downgrade();
    input.update(cx, |state, cx| state.focus(window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        let (input2, main) = (input.clone(), main.clone());
        dialog
            .title(tr("Renombrar escena", "Rename scene"))
            .w(px(420.))
            .child(Input::new(&input))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|b: Button| b.label(tr("Cancelar", "Cancel"))))
                    .child(DialogAction::new().child(Button::new("rename-ok").primary().label(tr("Renombrar", "Rename")))),
            )
            .on_ok(move |_, _, cx| {
                let name = input2.read(cx).value().to_string();
                main.update(cx, |m, cx| m.rename_scene_by_id(scene_id, name, cx)).ok();
                true
            })
    });
}

// ---------- Propiedades de una fuente ----------

struct SourceEditor {
    main: WeakEntity<MainView>,
    source_id: u64,
    name: Entity<InputState>,
    text: Option<Entity<InputState>>,
    font_size: Option<Entity<InputState>>,
    color: Option<Entity<InputState>>,
    path: Option<Entity<InputState>>,
    rect: [Entity<InputState>; 4],
    /// Izquierda, arriba, derecha, abajo (píxeles de la imagen original).
    crop: Option<[Entity<InputState>; 4]>,
    opacity: Entity<SliderState>,
    countdown: Option<CountdownFields>,
    browser: Option<BrowserFields>,
    effects: Option<EffectsFields>,
    /// Qué pasa con la imagen elegida para el marco, si no sirve.
    frame_problem: Option<&'static str>,
    /// Pantallas entre las que elegir (fuente de pantalla); `None` mientras se buscan.
    screens: Option<Vec<ScreenOption>>,
    _screens_task: Option<Task<()>>,
    cameras: Option<Rc<[DeviceInfo]>>,
    cameras_task: Option<Task<()>>,
    chat: Option<ChatFields>,
    alerts: Option<AlertFields>,
    song: Option<SongFields>,
    goal: Option<GoalFields>,
    widget: Option<WidgetFields>,
    /// Las opciones de la ruleta o el final de los créditos.
    widget_text: Option<Entity<TextareaState>>,
    /// Repinta el editor mientras está abierto para que el tiempo restante avance.
    _ticker: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// Campos de la fuente de navegador. Se aplican al pulsar Intro o salir del
/// campo: cada cambio recarga la página.
struct BrowserFields {
    url: Entity<InputState>,
    size: [Entity<InputState>; 2],
    css: Entity<InputState>,
}

/// Campos numéricos y de color de los efectos (el resto son interruptores).
struct EffectsFields {
    radius: Entity<InputState>,
    border_width: Entity<InputState>,
    border_color: Entity<InputState>,
    frame_color: Entity<InputState>,
    chroma_color: Entity<InputState>,
    /// En el orden de `FILTERS`.
    filters: [Entity<SliderState>; FILTERS.len()],
}

/// Deslizadores de los filtros: mínimo, máximo y el valor que mueven. Los dos
/// primeros son del croma.
type Filter = (f32, f32, fn(&mut Effects) -> &mut f32);
const FILTERS: [Filter; 10] = [
    (0.01, 1., |fx| &mut fx.chroma_similarity),
    (0.01, 1., |fx| &mut fx.chroma_smoothness),
    (-1., 1., |fx| &mut fx.brightness),
    (-1., 1., |fx| &mut fx.contrast),
    (-1., 1., |fx| &mut fx.saturation),
    (0.05, 1., |fx| &mut fx.background_blur),
    (0., 1., |fx| &mut fx.frame_glow),
    (0.5, 2., |fx| &mut fx.frame_scale),
    (-0.5, 0.5, |fx| &mut fx.frame_x),
    (-0.5, 0.5, |fx| &mut fx.frame_y),
];

/// Desenfoque del fondo al elegirlo.
const BACKGROUND_BLUR: f32 = 0.5;

fn filter_name(ix: usize) -> &'static str {
    [
        tr("Alcance", "Similarity"),
        tr("Suavidad del borde", "Edge softness"),
        tr("Brillo", "Brightness"),
        tr("Contraste", "Contrast"),
        tr("Saturación", "Saturation"),
        tr("Desenfoque", "Blur"),
        tr("Luz", "Glow"),
        tr("Tamaño del marco", "Frame size"),
        tr("Mover a los lados", "Move sideways"),
        tr("Mover arriba/abajo", "Move up/down"),
    ][ix]
}

/// Campos de la fuente «Chat» (el resto son menús e interruptores).
struct ChatFields {
    size: Entity<InputState>,
    rgb: Entity<InputState>,
    name_rgb: Entity<InputState>,
    gap: Entity<InputState>,
    bg_rgb: Entity<InputState>,
    bg_radius: Entity<InputState>,
    bg_opacity: Entity<SliderState>,
}

impl ChatFields {
    /// Vuelca los campos válidos; los inválidos no tocan el valor actual.
    fn apply_to(&self, feed: &mut ChatFeed, cx: &App) {
        let number = |state: &Entity<InputState>, value: &mut f32, range: std::ops::RangeInclusive<f32>| {
            let text = state.read(cx).value().trim().replace(',', ".");
            if let Some(v) = text.parse().ok().filter(|v| range.contains(v)) {
                *value = v;
            }
        };
        number(&self.size, &mut feed.size, 8.0..=400.0);
        number(&self.gap, &mut feed.gap, 0.0..=500.0);
        number(&self.bg_radius, &mut feed.bg_radius, 0.0..=1000.0);
        let color = |state: &Entity<InputState>, value: &mut u32| {
            if let Some(v) = parse_hex_color(&state.read(cx).value()) {
                *value = v;
            }
        };
        color(&self.rgb, &mut feed.rgb);
        color(&self.bg_rgb, &mut feed.bg_rgb);
        if let Some(rgb) = &mut feed.name_rgb {
            color(&self.name_rgb, rgb);
        }
        feed.bg_opacity = self.bg_opacity.read(cx).value().start().clamp(0., 1.);
    }
}

/// Campos de la fuente «Alertas de Twitch» (el resto son menús e interruptores).
struct AlertFields {
    size: Entity<InputState>,
    rgb: Entity<InputState>,
    bg_rgb: Entity<InputState>,
    bg_opacity: Entity<SliderState>,
    duration: Entity<InputState>,
}

impl AlertFields {
    /// Vuelca los campos válidos; los inválidos no tocan el valor actual.
    fn apply_to(&self, style: &mut TwitchAlertStyle, cx: &App) {
        let read = |state: &Entity<InputState>| state.read(cx).value().trim().replace(',', ".");
        if let Some(v) = read(&self.size).parse::<f32>().ok().filter(|v| (8.0..=400.0).contains(v)) {
            style.size = v;
        }
        if let Some(v) = read(&self.duration).parse::<u32>().ok().filter(|v| TwitchAlertStyle::DURATION_SECS.contains(v)) {
            style.duration_secs = v;
        }
        if let Some(v) = parse_hex_color(&read(&self.rgb)) {
            style.rgb = v;
        }
        if let Some(v) = parse_hex_color(&read(&self.bg_rgb)) {
            style.bg_rgb = v;
        }
        style.bg_opacity = self.bg_opacity.read(cx).value().start().clamp(0., 1.);
    }
}

/// Campos propios de la fuente «Canción».
struct SongFields {
    size: Entity<InputState>,
    rgb: Entity<InputState>,
    accent: Entity<InputState>,
    bg_rgb: Entity<InputState>,
    radius: Entity<InputState>,
    label: Entity<InputState>,
    seconds: Entity<InputState>,
    bg_opacity: Entity<SliderState>,
}

impl SongFields {
    /// Vuelca los campos válidos; los inválidos no tocan el valor actual.
    fn apply_to(&self, style: &mut SongStyle, cx: &App) {
        let read = |state: &Entity<InputState>| state.read(cx).value().trim().replace(',', ".");
        let number = |state, min: f32, max: f32| read(state).parse::<f32>().ok().filter(|v| (min..=max).contains(v));
        if let Some(v) = number(&self.size, 8.0, 200.0) {
            style.size = v;
        }
        if let Some(v) = number(&self.radius, 0.0, 400.0) {
            style.radius = v;
        }
        if let Some(v) = read(&self.seconds).parse::<u32>().ok().filter(|v| *v <= SongStyle::MAX_SECONDS) {
            style.seconds = v;
        }
        for (state, value) in [(&self.rgb, &mut style.rgb), (&self.accent, &mut style.accent), (&self.bg_rgb, &mut style.bg_rgb)] {
            if let Some(v) = parse_hex_color(&read(state)) {
                *value = v;
            }
        }
        style.label = self.label.read(cx).value().trim().to_string();
        style.bg_opacity = self.bg_opacity.read(cx).value().start().clamp(0., 1.);
    }
}

/// Campos propios de la cuenta atrás (tamaño y color de letra usan los comunes).
struct CountdownFields {
    /// Horas, minutos y segundos.
    duration: [Entity<InputState>; 3],
    prefix: Entity<InputState>,
    end_text: Entity<InputState>,
    bg_color: Entity<InputState>,
    bg_radius: Entity<InputState>,
    bg_padding: Entity<InputState>,
    bg_opacity: Entity<SliderState>,
}

/// Valores leídos de los campos; los inválidos (`None`) no tocan el valor actual.
struct CountdownInput {
    duration: Option<u64>,
    size: Option<f32>,
    rgb: Option<u32>,
    prefix: String,
    end_text: String,
    bg_rgb: Option<u32>,
    bg_radius: Option<f32>,
    bg_padding: Option<f32>,
    bg_opacity: f32,
}

/// Campos propios de una animación.
struct WidgetFields {
    title: Entity<InputState>,
    size: Entity<InputState>,
    radius: Entity<InputState>,
    rgb: Entity<InputState>,
    accent: Entity<InputState>,
    bg_rgb: Entity<InputState>,
    bg_opacity: Entity<SliderState>,
}

impl WidgetFields {
    /// Vuelca los campos válidos; los inválidos no tocan el valor actual.
    fn apply_to(&self, style: &mut WidgetStyle, cx: &App) {
        let read = |state: &Entity<InputState>| state.read(cx).value().trim().replace(',', ".");
        let number = |state, min: f32, max: f32| read(state).parse::<f32>().ok().filter(|v| (min..=max).contains(v));
        if let Some(v) = number(&self.size, 8.0, 200.0) {
            style.size = v;
        }
        if let Some(v) = number(&self.radius, 0.0, 400.0) {
            style.radius = v;
        }
        for (state, value) in [(&self.rgb, &mut style.rgb), (&self.accent, &mut style.accent), (&self.bg_rgb, &mut style.bg_rgb)] {
            if let Some(v) = parse_hex_color(&read(state)) {
                *value = v;
            }
        }
        style.title = self.title.read(cx).value().trim().to_string();
        style.bg_opacity = self.bg_opacity.read(cx).value().start();
    }
}

/// Campos propios de la fuente «Meta».
struct GoalFields {
    label: Entity<InputState>,
    done: Entity<InputState>,
    goal: Entity<InputState>,
    /// La meta de cada plataforma; vacía, la siguiente cifra redonda.
    each: [(Platform, Entity<InputState>); 3],
    /// Los suscriptores de YouTube sin redondear; vale para todas las metas.
    exact: Entity<InputState>,
    /// Lo último que puso ahí: la cuenta sigue sola y el campo no la pisa.
    exact_seen: std::cell::Cell<Option<u64>>,
    reached: Entity<InputState>,
    currency: Entity<InputState>,
    size: Entity<InputState>,
    radius: Entity<InputState>,
    rgb: Entity<InputState>,
    accent: Entity<InputState>,
    bg_rgb: Entity<InputState>,
    bg_opacity: Entity<SliderState>,
    /// Lo que pone en «Ya llevas»: una meta que sigue lo cambia sola, y
    /// entonces el campo no manda.
    seen: std::cell::Cell<f64>,
}

impl GoalFields {
    /// Los suscriptores exactos, sólo si cuadran con lo que dice YouTube: a
    /// medio escribir, no.
    fn apply_exact(&self, config: &mut crate::config::Config, cx: &App) {
        let text: String = self.exact.read(cx).value().chars().filter(|c| !matches!(c, '.' | ',' | ' ')).collect();
        let exact = text.parse::<u64>().ok().filter(|n| config.youtube_says().is_none_or(|says| says.contains(n)));
        if exact != self.exact_seen.get() && (exact.is_some() || text.is_empty()) {
            self.exact_seen.set(exact);
            config.youtube_exact = exact;
        }
    }

    /// Vuelca los campos válidos; los inválidos no tocan el valor actual.
    fn apply_to(&self, style: &mut GoalStyle, cx: &App) {
        let read = |state: &Entity<InputState>| state.read(cx).value().trim().replace(',', ".");
        let number = |state, min: f64, max: f64| read(state).parse::<f64>().ok().filter(|v| (min..=max).contains(v));
        if let Some(v) = number(&self.goal, 1.0, GoalStyle::MAX) {
            style.goal = v;
        }
        for (platform, state) in &self.each {
            if read(state).is_empty() {
                style.each.remove(platform.label());
            } else if let Some(v) = number(state, 1.0, GoalStyle::MAX) {
                style.each.insert(platform.label().into(), v);
            }
        }
        if let Some(v) = number(&self.reached, 0.0, GoalStyle::MAX).filter(|v| *v != self.seen.get()) {
            self.seen.set(v);
            style.reached = v;
        }
        if let Some(v) = number(&self.size, 8.0, 200.0) {
            style.size = v as f32;
        }
        if let Some(v) = number(&self.radius, 0.0, 400.0) {
            style.radius = v as f32;
        }
        for (state, value) in [(&self.rgb, &mut style.rgb), (&self.accent, &mut style.accent), (&self.bg_rgb, &mut style.bg_rgb)] {
            if let Some(v) = parse_hex_color(&read(state)) {
                *value = v;
            }
        }
        style.label = self.label.read(cx).value().trim().to_string();
        style.done = self.done.read(cx).value().trim().to_string();
        style.currency = self.currency.read(cx).value().trim().to_uppercase();
        style.bg_opacity = self.bg_opacity.read(cx).value().start().clamp(0., 1.);
    }
}

impl CountdownInput {
    fn apply_to(self, c: &mut Countdown) {
        if let Some(secs) = self.duration {
            c.duration_secs = secs;
        }
        let style = &mut c.style;
        if let Some(v) = self.size.filter(|v| (4.0..=2000.0).contains(v)) {
            style.size = v;
        }
        if let Some(v) = self.rgb {
            style.rgb = v;
        }
        style.prefix = self.prefix;
        style.end_text = self.end_text;
        if let Some(v) = self.bg_rgb {
            style.bg_rgb = v;
        }
        if let Some(v) = self.bg_radius.filter(|v| (0.0..=1000.0).contains(v)) {
            style.bg_radius = v;
        }
        if let Some(v) = self.bg_padding.filter(|v| (0.0..=1000.0).contains(v)) {
            style.bg_padding = v;
        }
        style.bg_opacity = self.bg_opacity.clamp(0., 1.);
    }
}

/// Horas, minutos y segundos (vacío = 0). `None` si algo no es un número o la
/// duración queda fuera de 1 s … 99:59:59.
fn parse_duration(fields: [String; 3]) -> Option<u64> {
    let mut total = 0u64;
    for (text, unit) in fields.iter().zip([3600u64, 60, 1]) {
        let text = text.trim();
        let value: u64 = if text.is_empty() { 0 } else { text.parse().ok()? };
        total = total.checked_add(value.checked_mul(unit)?)?;
    }
    (1..=COUNTDOWN_MAX_SECS).contains(&total).then_some(total)
}

fn filters_of(fx: &Effects, cx: &mut Context<SourceEditor>) -> [Entity<SliderState>; FILTERS.len()] {
    let mut fx = fx.clone();
    FILTERS.map(|(min, max, value)| {
        let value = *value(&mut fx);
        cx.new(|_| SliderState::new().min(min).max(max).step(0.01).default_value(value))
    })
}

impl SourceEditor {
    fn new(m: &MainView, id: u64, source: crate::config::Source, main: WeakEntity<MainView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        // Va cacheado (ver `measured`): se rehace al cambiar la app y una vez por
        // segundo, por el tamaño nativo de la fuente que informa el motor.
        if let Some(main) = main.upgrade() {
            subs.push(cx.observe(&main, |_, _, cx| cx.notify()));
        }
        subs.push(cx.observe(&m.ticker, |_, _, cx| cx.notify()));
        let mut bg_opacity = match &source.kind {
            SourceKind::Countdown(c) => Some(c.style.bg_opacity),
            SourceKind::ChatFeed(feed) => Some(feed.bg_opacity),
            SourceKind::TwitchAlerts(style) if !style.everywhere => Some(style.bg_opacity),
            SourceKind::NowPlaying(style) => Some(style.bg_opacity),
            SourceKind::Goal(style) => Some(style.bg_opacity),
            SourceKind::Widget(style) => Some(style.bg_opacity),
            _ => None,
        }
        .map(|value| {
            let slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.01).default_value(value));
            subs.push(cx.subscribe_in(&slider, window, |this: &mut Self, _, _: &SliderEvent, window, cx| {
                this.apply(window, cx)
            }));
            slider
        });
        let widget_text = match &source.kind {
            SourceKind::Widget(style) if matches!(style.kind, WidgetKind::Wheel | WidgetKind::Credits) => {
                let text = style.text.clone();
                let state = cx.new(|cx| TextareaState::new(window, cx).rows(6).default_value(text));
                subs.push(cx.subscribe_in(&state, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.apply(window, cx);
                    }
                }));
                Some(state)
            }
            _ => None,
        };
        let mut field = |value: String, placeholder: &'static str, cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder));
            subs.push(cx.subscribe_in(&state, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.apply(window, cx);
                }
            }));
            state
        };
        let name = field(source.name.clone(), tr("Nombre", "Name"), cx);
        let (mut text, mut font_size, mut color, mut path) = (None, None, None, None);
        let (mut countdown, mut chat, mut alerts, mut song, mut goal) = (None, None, None, None, None);
        let mut widget = None;
        let filters = filters_of(&source.effects, cx);
        let effects = source.kind.supports_effects().then(|| {
            let fx = &source.effects;
            EffectsFields {
                radius: field(format!("{:.0}", fx.radius), "32", cx),
                border_width: field(format!("{:.0}", fx.border_width), "0", cx),
                border_color: field(format!("#{:06X}", fx.border_rgb), "#RRGGBB", cx),
                frame_color: field(format!("#{:06X}", fx.frame_rgb2), "#RRGGBB", cx),
                chroma_color: field(format!("#{:06X}", fx.chroma_rgb), "#RRGGBB", cx),
                filters: filters.clone(),
            }
        });
        match &source.kind {
            SourceKind::Text { text: t, size, rgb } => {
                text = Some(field(t.clone(), tr("Texto", "Text"), cx));
                font_size = Some(field(format!("{size:.0}"), tr("Tamaño", "Size"), cx));
                color = Some(field(format!("#{rgb:06X}"), "#RRGGBB", cx));
            }
            SourceKind::Color { rgb } => color = Some(field(format!("#{rgb:06X}"), "#RRGGBB", cx)),
            SourceKind::Image { path: p } | SourceKind::Video { path: p, .. } => {
                path = Some(field(p.clone(), tr("Ruta del archivo", "File path"), cx))
            }
            SourceKind::Countdown(c) => {
                let style = &c.style;
                font_size = Some(field(format!("{:.0}", style.size), tr("Tamaño", "Size"), cx));
                color = Some(field(format!("#{:06X}", style.rgb), "#RRGGBB", cx));
                let d = c.duration_secs;
                countdown = bg_opacity.take().map(|bg_opacity| CountdownFields {
                    duration: [
                        field((d / 3600).to_string(), "0", cx),
                        field(((d / 60) % 60).to_string(), "0", cx),
                        field((d % 60).to_string(), "0", cx),
                    ],
                    prefix: field(style.prefix.clone(), tr("Empezamos en", "Starting in"), cx),
                    end_text: field(style.end_text.clone(), tr("¡Empezamos! (vacío = se queda a cero)", "Starting now! (empty = stays at zero)"), cx),
                    bg_color: field(format!("#{:06X}", style.bg_rgb), "#RRGGBB", cx),
                    bg_radius: field(format!("{:.0}", style.bg_radius), "0", cx),
                    bg_padding: field(format!("{:.0}", style.bg_padding), "0", cx),
                    bg_opacity,
                });
            }
            SourceKind::ChatFeed(feed) => {
                chat = bg_opacity.take().map(|bg_opacity| ChatFields {
                    size: field(format!("{:.0}", feed.size), "28", cx),
                    rgb: field(format!("#{:06X}", feed.rgb), "#RRGGBB", cx),
                    name_rgb: field(format!("#{:06X}", feed.name_rgb.unwrap_or(feed.rgb)), "#RRGGBB", cx),
                    gap: field(format!("{:.0}", feed.gap), "0", cx),
                    bg_rgb: field(format!("#{:06X}", feed.bg_rgb), "#RRGGBB", cx),
                    bg_radius: field(format!("{:.0}", feed.bg_radius), "0", cx),
                    bg_opacity,
                });
            }
            SourceKind::TwitchAlerts(style) => {
                alerts = bg_opacity.take().map(|bg_opacity| AlertFields {
                    size: field(format!("{:.0}", style.size), "40", cx),
                    rgb: field(format!("#{:06X}", style.rgb), "#RRGGBB", cx),
                    bg_rgb: field(format!("#{:06X}", style.bg_rgb), "#RRGGBB", cx),
                    bg_opacity,
                    duration: field(style.duration_secs.to_string(), "8", cx),
                });
            }
            SourceKind::NowPlaying(style) => {
                song = bg_opacity.take().map(|bg_opacity| SongFields {
                    size: field(format!("{:.0}", style.size), "28", cx),
                    rgb: field(format!("#{:06X}", style.rgb), "#RRGGBB", cx),
                    accent: field(format!("#{:06X}", style.accent), "#RRGGBB", cx),
                    bg_rgb: field(format!("#{:06X}", style.bg_rgb), "#RRGGBB", cx),
                    radius: field(format!("{:.0}", style.radius), "18", cx),
                    label: field(style.label.clone(), tr("Nada", "Nothing"), cx),
                    seconds: field(style.seconds.to_string(), "0", cx),
                    bg_opacity,
                });
            }
            SourceKind::Widget(style) => {
                widget = bg_opacity.take().map(|bg_opacity| WidgetFields {
                    title: field(style.title.clone(), tr("Opcional", "Optional"), cx),
                    size: field(format!("{:.0}", style.size), "30", cx),
                    radius: field(format!("{:.0}", style.radius), "18", cx),
                    rgb: field(format!("#{:06X}", style.rgb), "#RRGGBB", cx),
                    accent: field(format!("#{:06X}", style.accent), "#RRGGBB", cx),
                    bg_rgb: field(format!("#{:06X}", style.bg_rgb), "#RRGGBB", cx),
                    bg_opacity,
                });
            }
            SourceKind::Goal(style) => {
                let exact = m.config.youtube_exact;
                goal = bg_opacity.take().map(|bg_opacity| GoalFields {
                    label: field(style.label.clone(), style.counts.label(), cx),
                    done: field(style.done.clone(), tr("Nada", "Nothing"), cx),
                    goal: field(style.goal.to_string(), "50", cx),
                    each: [Platform::Twitch, Platform::YouTube, Platform::Kick].map(|platform| {
                        let own = style.each.get(platform.label()).map(|goal| goal.to_string()).unwrap_or_default();
                        (platform, field(own, tr("Automática", "Automatic"), cx))
                    }),
                    exact: field(exact.map(format_count).unwrap_or_default(), tr("Redondeado", "Rounded"), cx),
                    exact_seen: std::cell::Cell::new(exact),
                    reached: field(style.reached.to_string(), "0", cx),
                    currency: field(style.currency.clone(), "ARS", cx),
                    size: field(format!("{:.0}", style.size), "30", cx),
                    radius: field(format!("{:.0}", style.radius), "18", cx),
                    rgb: field(format!("#{:06X}", style.rgb), "#RRGGBB", cx),
                    accent: field(format!("#{:06X}", style.accent), "#RRGGBB", cx),
                    bg_rgb: field(format!("#{:06X}", style.bg_rgb), "#RRGGBB", cx),
                    bg_opacity,
                    seen: std::cell::Cell::new(style.reached),
                });
            }
            _ => {}
        }
        let rect = [
            field(format!("{:.0}", source.x), "X", cx),
            field(format!("{:.0}", source.y), "Y", cx),
            field(format!("{:.0}", source.w), tr("Ancho", "Width"), cx),
            field(format!("{:.0}", source.h), tr("Alto", "Height"), cx),
        ];
        let c = source.crop;
        let crop = source.kind.supports_crop().then(|| {
            [
                field(format!("{:.0}", c.left), tr("Izquierda", "Left"), cx),
                field(format!("{:.0}", c.top), tr("Arriba", "Top"), cx),
                field(format!("{:.0}", c.right), tr("Derecha", "Right"), cx),
                field(format!("{:.0}", c.bottom), tr("Abajo", "Bottom"), cx),
            ]
        });
        let browser = match &source.kind {
            SourceKind::Browser(b) => {
                let mut page_field = |value: String, placeholder: &'static str, cx: &mut Context<Self>| {
                    let state = cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder));
                    subs.push(cx.subscribe_in(&state, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
                        if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            this.apply_browser(window, cx);
                        }
                    }));
                    state
                };
                Some(BrowserFields {
                    url: page_field(b.url.clone(), tr("https://… o /ruta/al/overlay.html", "https://… or /path/to/overlay.html"), cx),
                    size: [page_field(b.width.to_string(), "1920", cx), page_field(b.height.to_string(), "1080", cx)],
                    css: page_field(b.css.clone(), tr("CSS personalizado", "Custom CSS"), cx),
                })
            }
            _ => None,
        };
        let opacity = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.01).default_value(source.opacity));
        subs.push(cx.subscribe_in(&opacity, window, |this: &mut Self, _, _: &SliderEvent, window, cx| {
            this.apply(window, cx)
        }));
        for (slider, (_, _, value)) in filters.iter().zip(FILTERS) {
            subs.push(cx.subscribe(slider, move |this: &mut Self, slider, _: &SliderEvent, cx| {
                let v = slider.read(cx).value().start();
                this.update_effects(|fx| *value(fx) = v, cx);
            }));
        }
        // La cuenta atrás y los fps de la cámara cambian solos.
        let camera = matches!(source.kind, SourceKind::Camera { .. });
        let ticker = (countdown.is_some() || camera).then(|| {
            let every = Duration::from_millis(if camera { 1000 } else { 250 });
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(every).await;
                    let alive = this.update(cx, |this, cx| {
                        let running = this
                            .main
                            .upgrade()
                            .and_then(|m| m.read(cx).source(this.source_id))
                            .is_some_and(|s| matches!(&s.kind, SourceKind::Countdown(c) if c.is_running(now_ms())));
                        if running || camera {
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
        });
        // La enumeración puede tardar: se hace fuera del hilo de UI.
        let screens_task = matches!(source.kind, SourceKind::Display { .. }).then(|| {
            let load = cx.background_spawn(async { devices::list_shareable().displays });
            cx.spawn(async move |this, cx| {
                let displays = load.await;
                this.update(cx, |this, cx| {
                    this.screens = Some(screen_options(&displays));
                    cx.notify();
                })
                .ok();
            })
        });
        Self {
            main,
            source_id: id,
            name,
            text,
            font_size,
            color,
            path,
            rect,
            crop,
            opacity,
            countdown,
            browser,
            effects,
            frame_problem: None,
            screens: None,
            _screens_task: screens_task,
            cameras: None,
            cameras_task: matches!(source.kind, SourceKind::Camera { .. }).then(|| Self::load_cameras(cx)),
            chat,
            alerts,
            song,
            goal,
            widget,
            widget_text,
            _ticker: ticker,
            _subs: subs,
        }
    }

    /// Vuelca los campos válidos a la fuente; los inválidos se ignoran sin tocar el valor actual.
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = |state: &Entity<InputState>, cx: &App| state.read(cx).value().to_string();
        let number = |state: &Entity<InputState>, cx: &App| {
            read(state, cx).trim().replace(',', ".").parse::<f32>().ok().filter(|v| v.is_finite())
        };
        let name = read(&self.name, cx);
        let text = self.text.as_ref().map(|s| read(s, cx));
        let font_size = self.font_size.as_ref().and_then(|s| number(s, cx));
        let color = self.color.as_ref().and_then(|s| parse_hex_color(&read(s, cx)));
        let path = self.path.as_ref().map(|s| read(s, cx));
        let rect: Vec<Option<f32>> = self.rect.iter().map(|s| number(s, cx)).collect();
        let crop: Option<Vec<Option<f32>>> = self.crop.as_ref().map(|fields| {
            fields.iter().map(|s| number(s, cx).filter(|v| (0.0..=32768.0).contains(v))).collect()
        });
        let opacity = self.opacity.read(cx).value().start();
        let effect_fields = self.effects.as_ref().map(|f| {
            let color = |state| parse_hex_color(&read(state, cx));
            (number(&f.radius, cx), number(&f.border_width, cx), color(&f.border_color), color(&f.frame_color), color(&f.chroma_color))
        });
        let countdown = self.countdown.as_ref().map(|f| CountdownInput {
            duration: parse_duration(f.duration.each_ref().map(|s| read(s, cx))),
            size: font_size,
            rgb: color,
            prefix: read(&f.prefix, cx),
            end_text: read(&f.end_text, cx),
            bg_rgb: parse_hex_color(&read(&f.bg_color, cx)),
            bg_radius: number(&f.bg_radius, cx),
            bg_padding: number(&f.bg_padding, cx),
            bg_opacity: f.bg_opacity.read(cx).value().start(),
        });
        let id = self.source_id;
        let chat = self.chat.as_ref();
        let alerts = self.alerts.as_ref();
        let song = self.song.as_ref();
        let goal = self.goal.as_ref();
        let widget = self.widget.as_ref();
        let widget_text = self.widget_text.as_ref().map(|s| s.read(cx).value().trim().to_string());
        let recropped = self
            .main
            .update(cx, |m, cx| {
                if let Some(fields) = goal {
                    fields.apply_exact(&mut m.config, cx);
                }
                // Posición y recorte del lienzo que se edita.
                let Some(current) = m.edit_source(id, |source| {
                    if !name.trim().is_empty() {
                        source.name = name.trim().to_string();
                    }
                    match &mut source.kind {
                        SourceKind::Text { text: t, size, rgb } => {
                            if let Some(text) = text {
                                *t = text;
                            }
                            if let Some(v) = font_size.filter(|v| (4.0..=2000.0).contains(v)) {
                                *size = v;
                            }
                            if let Some(c) = color {
                                *rgb = c;
                            }
                        }
                        SourceKind::Color { rgb } => {
                            if let Some(c) = color {
                                *rgb = c;
                            }
                        }
                        SourceKind::Image { path: p } | SourceKind::Video { path: p, .. } => {
                            if let Some(path) = path {
                                *p = path;
                            }
                        }
                        SourceKind::ChatFeed(feed) => {
                            if let Some(fields) = chat {
                                fields.apply_to(feed, cx);
                            }
                        }
                        SourceKind::TwitchAlerts(style) => {
                            if let Some(fields) = alerts {
                                fields.apply_to(style, cx);
                            }
                        }
                        SourceKind::NowPlaying(style) => {
                            if let Some(fields) = song {
                                fields.apply_to(style, cx);
                            }
                        }
                        SourceKind::Widget(style) => {
                            if let Some(fields) = widget {
                                fields.apply_to(style, cx);
                            }
                            if let Some(text) = widget_text {
                                style.text = text;
                            }
                        }
                        SourceKind::Goal(style) => {
                            if let Some(fields) = goal {
                                fields.apply_to(style, cx);
                            }
                        }
                        _ => {}
                    }
                    if let Some(v) = rect[0].filter(|v| (-32768.0..=32768.0).contains(v)) {
                        source.x = v;
                    }
                    if let Some(v) = rect[1].filter(|v| (-32768.0..=32768.0).contains(v)) {
                        source.y = v;
                    }
                    if let Some(v) = rect[2].filter(|v| (1.0..=32768.0).contains(v)) {
                        source.w = v;
                    }
                    if let Some(v) = rect[3].filter(|v| (1.0..=32768.0).contains(v)) {
                        source.h = v;
                    }
                    source.opacity = opacity.clamp(0., 1.);
                    if let Some((radius, border, border_rgb, frame_rgb2, chroma_rgb)) = effect_fields {
                        let fx = &mut source.effects;
                        if let Some(v) = radius.filter(|v| (0.0..=2000.0).contains(v)) {
                            fx.radius = v;
                        }
                        if let Some(v) = border.filter(|v| (0.0..=500.0).contains(v)) {
                            fx.border_width = v;
                        }
                        if let Some(c) = border_rgb {
                            fx.border_rgb = c;
                        }
                        if let Some(c) = frame_rgb2 {
                            fx.frame_rgb2 = c;
                        }
                        if let Some(c) = chroma_rgb {
                            fx.chroma_rgb = c;
                        }
                    }
                    source.crop
                }) else {
                    return false;
                };
                // Los campos vacíos o inválidos conservan el valor actual.
                let crop = crop.map(|v| Crop {
                    left: v[0].unwrap_or(current.left),
                    top: v[1].unwrap_or(current.top),
                    right: v[2].unwrap_or(current.right),
                    bottom: v[3].unwrap_or(current.bottom),
                });
                // Cambiar el texto de una cuenta atrás puede redimensionar su caja.
                let (countdown_changed, resized) = match countdown {
                    Some(input) => m.edit_countdown_silent(id, |c| input.apply_to(c)),
                    None => (false, false),
                };
                let recropped = match crop.filter(|c| *c != current) {
                    Some(crop) => {
                        m.set_crop(id, crop, cx);
                        true
                    }
                    None => false,
                };
                if !recropped {
                    let _ = countdown_changed;
                    m.scene_changed(cx);
                }
                recropped || resized
            })
            .unwrap_or(false);
        // Recortar (o reajustar una cuenta atrás) mueve y redimensiona la caja:
        // los campos de geometría deben reflejarlo.
        if recropped {
            self.reload_rect(window, cx);
        }
        cx.notify();
    }

    /// Vuelca URL, tamaño y CSS a la fuente de navegador (recarga la página).
    fn apply_browser(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.browser else { return };
        let read = |state: &Entity<InputState>, cx: &App| state.read(cx).value().trim().to_string();
        let size = |state: &Entity<InputState>, cx: &App| read(state, cx).parse::<u32>().ok().filter(|v| (16..=4096).contains(v));
        let (url, width, height, css) =
            (read(&fields.url, cx), size(&fields.size[0], cx), size(&fields.size[1], cx), read(&fields.css, cx));
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                let Some(SourceKind::Browser(b)) = m.source_mut(id).map(|s| &mut s.kind) else { return };
                let before = b.clone();
                b.url = url;
                b.width = width.unwrap_or(b.width);
                b.height = height.unwrap_or(b.height);
                b.css = css;
                if *b != before {
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    fn set_browser_fps(&mut self, fps: u32, cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::Browser(b)) = m.source_mut(id).map(|s| &mut s.kind)
                    && b.fps != fps
                {
                    b.fps = fps;
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    /// Interruptores y menús de los efectos (los campos van por `apply`).
    fn update_effects(&mut self, edit: impl FnOnce(&mut Effects), cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(source) = m.source_mut(id) {
                    edit(&mut source.effects);
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    fn set_frame(&mut self, style: Option<FrameStyle>, window: &mut Window, cx: &mut Context<Self>) {
        self.update_effects(|fx| fx.set_frame(style), cx);
        let width = self.main.upgrade().and_then(|m| m.read(cx).source(self.source_id).map(|s| s.effects.border_width));
        if let (Some(fields), Some(width)) = (&self.effects, width) {
            fields.border_width.update(cx, |s, cx| s.set_value(format!("{width:.0}"), window, cx));
        }
    }

    /// Elige la imagen del marco y mira si deja ver lo que rodea.
    fn pick_frame_image(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Elegir marco", "Choose frame").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let path = path.to_string_lossy().to_string();
            let file = path.clone();
            let problem = cx.background_spawn(async move { frame_problem(&file) }).await;
            this.update(cx, |this, cx| {
                this.frame_problem = problem;
                this.update_effects(|fx| fx.frame_path = path, cx);
            })
            .ok();
        })
        .detach();
    }

    /// El marco: su estilo y lo que se puede cambiar de cada uno.
    fn frame_rows(&self, fields: &EffectsFields, fx: &Effects, slider: &mut dyn FnMut(usize) -> Div, cx: &Context<Self>) -> Vec<Div> {
        let app: &App = cx;
        let current = fx.has_frame().then_some(fx.frame);
        // Los demás sólo los dibuja el compositor de Windows.
        let styles: &'static [FrameStyle] = if cfg!(windows) { &FrameStyle::ALL } else { &FrameStyle::ALL[..1] };
        let name = |style: Option<FrameStyle>| style.map_or(tr("Ninguno", "None"), FrameStyle::label);
        let editor = cx.entity().downgrade();
        let choice = Button::new("fx-frame").outline().small().label(name(current)).dropdown_caret(true).dropdown_menu(
            move |mut menu, _, _| {
                for style in std::iter::once(None).chain(styles.iter().copied().map(Some)) {
                    let editor = editor.clone();
                    menu = menu.item(PopupMenuItem::new(name(style)).checked(style == current).on_click(move |_, window, cx| {
                        editor.update(cx, |this, cx| this.set_frame(style, window, cx)).ok();
                    }));
                }
                menu
            },
        );
        let width = div().w(px(110.)).child(Input::new(&fields.border_width).prefix(div().text_xs().child("Px")));
        let drawn = current.is_some_and(|style| style != FrameStyle::Image);
        let mut rows = vec![row(
            tr("Marco", "Frame"),
            h_flex().gap_2().child(div().debug_selector(|| "fx-frame".into()).child(choice)).when(drawn, |el| el.child(width)),
            app,
        )];
        let Some(style) = current else { return rows };
        if style == FrameStyle::Image {
            let file = std::path::Path::new(&fx.frame_path);
            let chosen = file.file_name().map(|n| n.to_string_lossy().to_string());
            let problem = if chosen.is_some() && !file.is_file() {
                Some(tr("No se encuentra el archivo: elígelo otra vez.", "The file is missing: choose it again."))
            } else {
                self.frame_problem
            };
            let hint = tr(
                "PNG o WebP con el centro transparente. Se estira a la forma de la fuente.",
                "PNG or WebP with a transparent center. It stretches to the shape of the source.",
            );
            rows.push(row(
                tr("Imagen", "Image"),
                v_flex()
                    .gap_1()
                    .items_start()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("fx-frame-image")
                                    .outline()
                                    .small()
                                    .label(chosen.clone().unwrap_or_else(|| tr("Elegir…", "Choose…").into()))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_frame_image(cx))),
                            )
                            .when(chosen.is_some(), |el| {
                                el.child(Button::new("fx-frame-clear").outline().small().label(tr("Quitar", "Remove")).on_click(cx.listener(
                                    |this, _: &ClickEvent, _, cx| {
                                        this.frame_problem = None;
                                        this.update_effects(|fx| fx.frame_path.clear(), cx);
                                    },
                                )))
                            }),
                    )
                    .child(match problem {
                        Some(problem) => div().text_xs().text_color(palette::warn()).child(problem),
                        None => div().text_xs().text_color(app.theme().muted_foreground).child(hint),
                    }),
                app,
            ));
            if chosen.is_some() {
                rows.extend([slider(7), slider(8), slider(9)]);
            }
            return rows;
        }
        rows.push(row(
            if style == FrameStyle::Solid { tr("Color", "Color") } else { tr("Colores", "Colors") },
            v_flex()
                .gap_1()
                .child(color_input(&fields.border_color, app))
                .when(style != FrameStyle::Solid, |el| el.child(color_input(&fields.frame_color, app))),
            app,
        ));
        if style == FrameStyle::Neon {
            rows.push(slider(6));
        }
        if matches!(style, FrameStyle::Gradient | FrameStyle::Neon) {
            rows.push(row(
                "",
                Switch::new("fx-frame-animated").small().label(tr("Los colores giran", "Moving colors")).checked(fx.frame_animated).on_change(
                    cx.listener(|this, on: &bool, _, cx| {
                        let on = *on;
                        this.update_effects(|fx| fx.frame_animated = on, cx);
                    }),
                ),
                app,
            ));
        }
        rows
    }

    /// Cambios de la fuente «Chat» que no pasan por un campo de texto.
    fn update_chat(&mut self, edit: impl FnOnce(&mut ChatFeed), cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::ChatFeed(feed)) = m.source_mut(id).map(|s| &mut s.kind) {
                    edit(feed);
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    /// Cambios de la fuente «Alertas de Twitch» que no pasan por un campo de texto.
    fn update_alerts(&mut self, edit: impl FnOnce(&mut TwitchAlertStyle), cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::TwitchAlerts(style)) = m.source_mut(id).map(|s| &mut s.kind) {
                    edit(style);
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    fn alert_rows(&self, style: &TwitchAlertStyle, cx: &Context<Self>) -> Vec<Div> {
        let app: &App = cx;
        if style.everywhere {
            let text = tr(
                "Salen en todos los destinos y en la grabación. Sus textos, colores y sonidos se cambian en Ajustes → Alertas.",
                "They go to every destination and the recording. Change their texts, colors and sounds in Settings → Alerts.",
            );
            return vec![row(tr("Aspecto", "Look"), div().text_xs().text_color(app.theme().muted_foreground).child(text), app)];
        }
        let Some(f) = &self.alerts else { return Vec::new() };
        let muted = app.theme().muted_foreground;
        let unit = |label: &'static str| div().text_xs().text_color(muted).child(label);
        let main = self.main.upgrade();
        let twitch = main.as_ref().and_then(|m| m.read(app).config.primary_destination(Platform::Twitch).cloned());
        // Sin codificador propio, Twitch recibe la misma señal que los demás.
        let warning = match &twitch {
            None => Some(tr("Añade un destino de Twitch en Ajustes → Emisión.", "Add a Twitch destination in Settings → Stream.")),
            Some(dest) if !dest.enhanced => {
                Some(tr(
                    "Activa Enhanced Broadcasting en el destino de Twitch: sin él, Twitch comparte la señal con los demás destinos y la alerta no llega.",
                    "Turn on Enhanced Broadcasting in the Twitch destination: without it, Twitch shares the same feed as the other destinations and the alert never reaches it.",
                ))
            }
            Some(_) => None,
        };
        let editor = cx.entity().downgrade();
        let font = picker("alert-font", CountdownFont::ALL.map(|v| (v.label(), v)).to_vec(), style.font, move |font, _, cx| {
            editor.update(cx, |this, cx| this.update_alerts(|style| style.font = font, cx)).ok();
        });
        let event = |id: &'static str, label: &'static str, on: bool, set: fn(&mut TwitchAlertStyle, bool)| {
            Switch::new(id).small().label(label).checked(on).on_change(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.update_alerts(|style| set(style, on), cx);
            }))
        };
        let test = Button::new("alert-test").small().outline().label(tr("Probar alerta", "Test alert")).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                if let Some(main) = this.main.upgrade() {
                    let chat = main.read(cx).chat.clone();
                    chat.update(cx, |c, cx| c.test_twitch_alert(cx));
                }
            },
        ));
        vec![
            row(
                tr("Dónde", "Where"),
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child(
                        tr(
                            "Sólo en la emisión de Twitch. En el preview se ve con un marco morado; el resto de destinos y la grabación no la reciben. Va siempre por encima de las demás fuentes.",
                            "Only on the Twitch stream. The preview shows it with a purple frame; other destinations and the recording don't get it. It always stays above the other sources.",
                        ),
                    ))
                    .when_some(warning, |el, warning| el.child(div().text_xs().text_color(palette::warn()).child(warning))),
                app,
            ),
            row(
                tr("Avisar de", "Alert on"),
                h_flex()
                    .gap_4()
                    .child(event("alert-subs", tr("Suscripciones", "Subscriptions"), style.subscriptions, |s, on| s.subscriptions = on))
                    .child(event("alert-resubs", tr("Renovaciones", "Resubscriptions"), style.resubscriptions, |s, on| s.resubscriptions = on))
                    .child(event("alert-gifts", tr("Regalos", "Gifts"), style.gifts, |s, on| s.gifts = on)),
                app,
            ),
            row(
                tr("Letra", "Font"),
                h_flex().gap_2().child(font).child(div().w(px(110.)).flex_none().child(Input::new(&f.size).suffix(unit("px")))),
                app,
            ),
            color_row(tr("Texto", "Text"), &f.rgb, app),
            row(
                tr("Fondo", "Background"),
                v_flex().gap_2().child(color_input(&f.bg_rgb, app)).child(
                    h_flex()
                        .gap_3()
                        .child(div().flex_1().child(Slider::new(&f.bg_opacity)))
                        .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", style.bg_opacity * 100.))),
                ),
                app,
            ),
            row(
                tr("Mensaje", "Message"),
                Switch::new("alert-message").small().label(tr("Lo que escribe al suscribirse", "What they write when subscribing")).checked(style.message).on_change(
                    cx.listener(|this, on: &bool, _, cx| {
                        let on = *on;
                        this.update_alerts(|style| style.message = on, cx);
                    }),
                ),
                app,
            ),
            row(tr("Duración", "Duration"), div().w(px(110.)).child(Input::new(&f.duration).suffix(unit("s"))), app),
            row(
                tr("Prueba", "Test"),
                h_flex().gap_3().child(test).child(unit(tr("Se ve en el preview; no se emite.", "Shown in the preview; not streamed."))),
                app,
            ),
        ]
    }

    /// Cambios de la fuente «Canción» que no pasan por un campo de texto.
    fn update_song(&mut self, edit: impl FnOnce(&mut SongStyle), cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::NowPlaying(style)) = m.source_mut(id).map(|s| &mut s.kind) {
                    edit(style);
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    fn update_avatar(&mut self, edit: impl FnOnce(&mut crate::config::AvatarStyle), cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::Avatar(style)) = m.source_mut(id).map(|s| &mut s.kind) {
                    edit(style);
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    /// Elige el archivo de una de las imágenes del PNGtuber.
    fn pick_avatar_image(&mut self, slot: usize, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Elegir imagen", "Choose image").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let path = path.to_string_lossy().to_string();
            this.update(cx, |this, cx| this.update_avatar(move |style| *avatar_slot(style, slot) = path, cx)).ok();
        })
        .detach();
    }

    fn set_spout_sender(&mut self, sender: String, cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::Spout { sender: current }) = m.source_mut(id).map(|s| &mut s.kind) {
                    *current = sender;
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    fn spout_rows(&self, sender: &str, cx: &Context<Self>) -> Vec<Div> {
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let note = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let any = tr("El activo en Spout", "The one active in Spout");
        let found = crate::engine::spout::senders();
        let mut names = found.clone();
        if !sender.is_empty() && !names.iter().any(|n| n == sender) {
            names.push(sender.to_string());
        }
        let current = sender.to_string();
        let editor = cx.entity().downgrade();
        let choice = Button::new("spout-sender")
            .outline()
            .small()
            .label(if sender.is_empty() { any.to_string() } else { sender.to_string() })
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for name in std::iter::once(String::new()).chain(names.iter().cloned()) {
                    let editor = editor.clone();
                    let label = if name.is_empty() { any.to_string() } else { name.clone() };
                    menu = menu.item(PopupMenuItem::new(label).checked(name == current).on_click(move |_, _, cx| {
                        let name = name.clone();
                        editor.update(cx, |this, cx| this.set_spout_sender(name, cx)).ok();
                    }));
                }
                menu
            });
        let sending = if sender.is_empty() { !found.is_empty() } else { found.iter().any(|n| n == sender) };
        let state = if sending {
            note(tr(
                "Llega con su fondo transparente: no hace falta pantalla verde ni capturar la ventana.",
                "It arrives with its transparent background: no green screen or window capture needed.",
            ))
        } else {
            note(tr(
                "Ahora no envía nada. En VTube Studio: Ajustes → activa «Spout2». En VSeeFace: Ajustes → «Spout2 output». Deja el fondo transparente en ese programa.",
                "Nothing is being sent now. In VTube Studio: Settings → turn on \"Spout2\". In VSeeFace: Settings → \"Spout2 output\". Leave that program's background transparent.",
            ))
        };
        let mut rows = vec![row(
            tr("Programa", "Program"),
            v_flex().gap_1().items_start().child(div().debug_selector(|| "spout-sender".into()).child(choice)).child(state),
            app,
        )];
        rows.extend(self.vertical_row(cx));
        rows
    }

    /// Elige una imagen del PNGtuber para la expresión `expression`.
    fn pick_look_image(&mut self, expression: u64, talking: bool, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Elegir imagen", "Choose image").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let path = path.to_string_lossy().to_string();
            this.update(cx, |this, cx| this.update_avatar(move |style| set_look(style, expression, talking, path), cx)).ok();
        })
        .detach();
    }

    /// Una fila por expresión: sus imágenes de callado y hablando.
    fn look_rows(&self, style: &crate::config::AvatarStyle, cx: &Context<Self>) -> Vec<Div> {
        let app: &App = cx;
        let expressions = self.main.upgrade().map(|m| m.read(app).config.show.expressions.clone()).unwrap_or_default();
        let file = |path: &str| std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string());
        expressions
            .iter()
            .map(|expression| {
                let id = expression.id;
                let look = style.looks.iter().find(|l| l.expression == id).cloned().unwrap_or_default();
                let button = |talking: bool, path: &str, empty: &'static str| {
                    Button::new(("avatar-look", id * 2 + talking as u64))
                        .small()
                        .outline()
                        .label(file(path).unwrap_or_else(|| empty.to_string()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_look_image(id, talking, cx)))
                };
                let clear = (!look.idle.is_empty() || !look.talking.is_empty()).then(|| {
                    Button::new(("avatar-look-clear", id)).small().ghost().icon(gpui_kit::component::IconName::Close).tooltip(tr("Quitar", "Remove")).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.update_avatar(move |style| style.looks.retain(|l| l.expression != id), cx)),
                    )
                });
                let control = h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(button(false, &look.idle, tr("Callado…", "Quiet…")))
                    .child(button(true, &look.talking, tr("Hablando…", "Talking…")))
                    .children(clear);
                h_flex()
                    .gap_3()
                    .child(div().w(px(96.)).flex_none().text_sm().text_color(app.theme().muted_foreground).truncate().child(format!("«{}»", expression.name)))
                    .child(div().flex_1().min_w_0().child(control))
            })
            .collect()
    }

    /// Con el lienzo vertical, un botón para poner ahí el personaje grande,
    /// abajo y centrado. Es la misma fuente: no se recibe dos veces.
    fn vertical_row(&self, cx: &Context<Self>) -> Option<Div> {
        let app: &App = cx;
        let main = self.main.upgrade()?;
        if !main.read(app).config.vertical.enabled {
            return None;
        }
        let place = Button::new("avatar-vertical")
            .small()
            .outline()
            .label(tr("Colocar en el vertical", "Place in vertical"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let id = this.source_id;
                this.main
                    .update(cx, |m, cx| {
                        let size = m.config.canvas_size(crate::config::Canvas::Vertical);
                        if let Some(source) = m.source_mut(id) {
                            source.place_in_vertical(size);
                            m.scene_changed(cx);
                        }
                    })
                    .ok();
                cx.notify();
            }));
        let note = div().text_xs().text_color(app.theme().muted_foreground).child(tr(
            "Grande, abajo y en el centro. Sale en los dos lienzos a la vez sin gastar el doble.",
            "Big, at the bottom and centered. It shows on both canvases at once without costing twice.",
        ));
        Some(row(
            tr("Lienzo vertical", "Vertical canvas"),
            v_flex().gap_1().items_start().child(div().debug_selector(|| "avatar-vertical".into()).child(place)).child(note),
            app,
        ))
    }

    fn avatar_rows(&self, style: &crate::config::AvatarStyle, cx: &Context<Self>) -> Vec<Div> {
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let note = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let labels = [
            (tr("Callado", "Quiet"), tr("Elegir imagen…", "Choose image…")),
            (tr("Hablando", "Talking"), tr("La misma que callado", "Same as quiet")),
            (tr("Parpadeo", "Blink"), tr("Sin parpadeo", "No blinking")),
            (tr("Parpadeo hablando", "Blink talking"), tr("Sin parpadeo al hablar", "No blinking while talking")),
        ];
        let mut style = style.clone();
        let mut rows: Vec<Div> = labels
            .into_iter()
            .enumerate()
            .map(|(slot, (label, empty))| {
                let path = avatar_slot(&mut style, slot).clone();
                let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string());
                let choose = Button::new(("avatar-pick", slot))
                    .small()
                    .outline()
                    .label(name.unwrap_or_else(|| empty.to_string()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_avatar_image(slot, cx)));
                let clear = (!path.is_empty()).then(|| {
                    Button::new(("avatar-clear", slot)).small().ghost().icon(gpui_kit::component::IconName::Close).tooltip(tr("Quitar", "Remove")).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.update_avatar(move |style| avatar_slot(style, slot).clear(), cx)),
                    )
                });
                let clear = clear.map(|b| div().debug_selector(move || format!("avatar-clear-{slot}")).child(b));
                let control = h_flex().gap_1().child(div().debug_selector(move || format!("avatar-pick-{slot}")).child(choose)).children(clear);
                row(label, control, app)
            })
            .collect();
        rows.insert(
            0,
            div().child(note(tr(
                "PNG con el fondo transparente, todas del mismo tamaño. Sólo hace falta la de callado; la boca se abre con tu micrófono.",
                "Transparent PNGs, all the same size. Only the quiet one is needed; the mouth opens with your microphone.",
            ))),
        );
        let levels = [(0.2, tr("Baja", "Low")), (0.5, tr("Media", "Medium")), (0.8, tr("Alta", "High"))];
        let current = style.sensitivity;
        let sensitivity = h_flex().gap_1().children(levels.into_iter().enumerate().map(|(i, (value, label))| {
            let closest = levels.iter().map(|l| (l.0 - current).abs()).fold(f32::MAX, f32::min);
            let button = Button::new(("avatar-sensitivity", i)).small().outline().label(label).selected((value - current).abs() <= closest + 1e-4).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.update_avatar(move |style| style.sensitivity = value, cx)),
            );
            div().debug_selector(move || format!("avatar-sensitivity-{i}")).child(button)
        }));
        rows.push(row(
            tr("Sensibilidad", "Sensitivity"),
            v_flex().gap_1().items_start().child(sensitivity).child(note(tr(
                "Si abre la boca con el ruido de fondo, bájala; si no la abre al hablar bajito, súbela.",
                "If background noise opens the mouth, lower it; if speaking softly does not, raise it.",
            ))),
            app,
        ));
        let bounce = Switch::new("avatar-bounce").small().label(tr("Saltito al hablar", "Little hop when talking")).checked(style.bounce).on_change(
            cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.update_avatar(move |style| style.bounce = on, cx);
            }),
        );
        rows.push(row(tr("Movimiento", "Motion"), bounce, app));
        rows.extend(self.vertical_row(cx));
        let looks = self.look_rows(&style, cx);
        if looks.is_empty() {
            rows.push(div().child(note(tr(
                "Para cambiar de cara con un atajo, el celular o un canje de Twitch, crea expresiones en Ajustes → Directo.",
                "To change faces with a shortcut, the phone or a Twitch reward, create expressions in Settings → Live.",
            ))));
        } else {
            rows.push(div().child(note(tr("Con cada expresión puesta:", "With each expression on:"))));
            rows.extend(looks);
        }
        rows
    }

    /// Cambia el aspecto de la canción, con la caja y los campos a juego.
    fn set_song_look(&mut self, look: SongLook, window: &mut Window, cx: &mut Context<Self>) {
        let mut chosen = None;
        self.update_song(
            |style| {
                *style = style.with_look(look);
                chosen = Some(style.clone());
            },
            cx,
        );
        let (Some(f), Some(style)) = (&self.song, chosen) else { return };
        for (state, value) in [
            (&f.rgb, format!("#{:06X}", style.rgb)),
            (&f.accent, format!("#{:06X}", style.accent)),
            (&f.bg_rgb, format!("#{:06X}", style.bg_rgb)),
            (&f.radius, format!("{:.0}", style.radius)),
        ] {
            state.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        f.bg_opacity.update(cx, |s, cx| s.set_value(style.bg_opacity, window, cx));
        self.fit_song(window, cx);
    }

    /// Da a la canción la caja de su aspecto y su letra.
    fn fit_song(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                let canvas = m.canvas();
                m.edit_source(id, |source| source.fit_song(canvas));
                m.scene_changed(cx);
            })
            .ok();
        self.reload_rect(window, cx);
        cx.notify();
    }

    #[cfg(windows)]
    fn playing_apps(&self, cx: &App) -> Vec<String> {
        self.main.upgrade().map(|m| m.read(cx).engine.playing_apps()).unwrap_or_default()
    }

    #[cfg(not(windows))]
    fn playing_apps(&self, _: &App) -> Vec<String> {
        Vec::new()
    }

    fn song_rows(&self, style: &SongStyle, cx: &Context<Self>) -> Vec<Div> {
        let Some(f) = &self.song else { return Vec::new() };
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let unit = |label: &'static str| div().text_xs().text_color(muted).child(label);
        let looks = SongLook::ALL.into_iter().enumerate().map(|(i, look)| {
            let button = Button::new(("song-look", i)).small().outline().label(look.label()).selected(style.look == look).on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| this.set_song_look(look, window, cx)),
            );
            div().debug_selector(move || format!("song-look-{i}")).child(button)
        });
        let editor = cx.entity().downgrade();
        let font = picker("song-font", CountdownFont::ALL.map(|v| (v.label(), v)).to_vec(), style.font, move |font, _, cx| {
            editor.update(cx, |this, cx| this.update_song(|style| style.font = font, cx)).ok();
        });
        let editor = cx.entity().downgrade();
        let entrance = picker("song-entrance", AlertEntrance::ALL.map(|v| (v.label(), v)).to_vec(), style.entrance, move |entrance, _, cx| {
            editor.update(cx, |this, cx| this.update_song(|style| style.entrance = entrance, cx)).ok();
        });
        let switch = |id: &'static str, label: &'static str, on: bool, set: fn(&mut SongStyle, bool)| {
            Switch::new(id).small().label(label).checked(on).on_change(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.update_song(|style| set(style, on), cx);
            }))
        };
        // Spotify se puede elegir aunque ahora no esté abierto.
        let any = tr("Cualquiera que suene", "Whatever is playing");
        let mut apps = vec![String::new(), "Spotify".to_string()];
        for name in self.playing_apps(app).into_iter().chain([style.app.clone()]) {
            if !apps.iter().any(|a| a.eq_ignore_ascii_case(&name)) {
                apps.push(name);
            }
        }
        let current = style.app.clone();
        let editor = cx.entity().downgrade();
        let program = Button::new("song-app")
            .outline()
            .small()
            .label(if style.app.is_empty() { any.to_string() } else { style.app.clone() })
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for name in &apps {
                    let (editor, value) = (editor.clone(), name.clone());
                    let label = if name.is_empty() { any.to_string() } else { name.clone() };
                    menu = menu.item(PopupMenuItem::new(label).checked(name.eq_ignore_ascii_case(&current)).on_click(move |_, _, cx| {
                        let value = value.clone();
                        editor.update(cx, |this, cx| this.update_song(|style| style.app = value, cx)).ok();
                    }));
                }
                menu
            });
        vec![
            row(
                tr("Música de", "Music from"),
                v_flex().gap_1().items_start().child(program).when(style.app.is_empty(), |el| {
                    el.child(unit(tr(
                        "Ojo: también saldrá el título de cualquier vídeo que abras en el navegador.",
                        "Note: the title of any video you open in the browser will show too.",
                    )))
                }),
                app,
            ),
            row(tr("Aspecto", "Look"), h_flex().flex_wrap().gap_1().children(looks), app),
            row(
                tr("Letra", "Font"),
                h_flex().gap_2().child(font).child(div().w(px(110.)).flex_none().child(Input::new(&f.size).suffix(unit("px")))).child(
                    Button::new("song-fit").small().ghost().label(tr("Ajustar la caja", "Fit the box")).on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.fit_song(window, cx)),
                    ),
                ),
                app,
            ),
            color_row(tr("Texto", "Text"), &f.rgb, app),
            row(
                tr("Detalle", "Accent"),
                v_flex()
                    .gap_2()
                    .child(switch("song-cover-accent", tr("El color de la carátula", "The cover's color"), style.cover_accent, |s, on| s.cover_accent = on))
                    .when(!style.cover_accent, |el| el.child(color_input(&f.accent, app))),
                app,
            ),
            row(
                tr("Fondo", "Background"),
                v_flex()
                    .gap_2()
                    .child(color_input(&f.bg_rgb, app))
                    .child(
                        h_flex()
                            .gap_3()
                            .child(div().flex_1().child(Slider::new(&f.bg_opacity)))
                            .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", style.bg_opacity * 100.))),
                    )
                    .child(Input::new(&f.radius).prefix(unit(tr("Radio", "Radius"))).suffix(unit("px")))
                    .child(switch("song-cover-bg", tr("La carátula borrosa detrás", "Blurred cover behind"), style.cover_background, |s, on| s.cover_background = on)),
                app,
            ),
            row(tr("Rótulo", "Label"), Input::new(&f.label), app),
            row(
                tr("Mostrar", "Show"),
                h_flex()
                    .flex_wrap()
                    .gap_4()
                    .child(switch("song-cover", tr("Carátula", "Cover"), style.cover, |s, on| s.cover = on))
                    .child(switch("song-artist", tr("Artista", "Artist"), style.artist, |s, on| s.artist = on))
                    .child(switch("song-progress", tr("Progreso", "Progress"), style.progress, |s, on| s.progress = on))
                    .child(switch("song-bars", tr("Rayas animadas", "Moving bars"), style.bars, |s, on| s.bars = on))
                    .child(switch("song-clean", tr("Quitar «(Video Oficial)»", "Drop \"(Official Video)\""), style.clean, |s, on| s.clean = on)),
                app,
            ),
            row(
                tr("Cuánto", "How long"),
                h_flex()
                    .gap_3()
                    .child(div().w(px(110.)).flex_none().child(Input::new(&f.seconds).suffix(unit("s"))))
                    .child(unit(tr("al empezar cada canción; 0, siempre.", "when each song starts; 0, always."))),
                app,
            ),
            row(tr("Entrada", "Entrance"), entrance, app),
        ]
    }

    fn update_widget(&mut self, edit: impl FnOnce(&mut WidgetStyle), cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::Widget(style)) = m.source_mut(id).map(|s| &mut s.kind) {
                    edit(style);
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    /// Da a la animación el tamaño que pide su letra, sin moverla de su centro.
    fn fit_widget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                let (cw, ch) = m.canvas();
                m.edit_source(id, |source| {
                    if let SourceKind::Widget(style) = &source.kind {
                        let (_, _, w, h) = style.rect(cw as f32, ch as f32);
                        source.x = (source.x + (source.w - w) / 2.).round();
                        source.y = (source.y + (source.h - h) / 2.).round();
                        (source.w, source.h) = (w, h);
                    }
                });
                m.scene_changed(cx);
            })
            .ok();
        self.reload_rect(window, cx);
        cx.notify();
    }

    fn widget_rows(&self, style: &WidgetStyle, cx: &Context<Self>) -> Vec<Div> {
        let Some(f) = &self.widget else { return Vec::new() };
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let unit = |label: &'static str| div().text_xs().text_color(muted).child(label);
        let editor = cx.entity().downgrade();
        let font = picker("widget-font", CountdownFont::ALL.map(|v| (v.label(), v)).to_vec(), style.font, move |font, _, cx| {
            editor.update(cx, |this, cx| this.update_widget(|style| style.font = font, cx)).ok();
        });
        let mut rows = Vec::new();
        let about = match style.kind {
            WidgetKind::Wheel => tr(
                "Se gira con el botón del panel Controles, un atajo, un canje de Twitch, el celular o «!ruleta» (moderadores).",
                "Spin it with the button in the Controls panel, a shortcut, a Twitch reward, your phone or “!wheel” (moderators).",
            ),
            WidgetKind::Boss => tr("Su vida y quién ataca se eligen en Ajustes → Directo.", "Its health and who attacks are set in Settings → Live."),
            WidgetKind::Leaders => tr("Cuenta lo de este directo; los puntos del bot son los de siempre.", "Counts this stream; bot points are all-time."),
            WidgetKind::Vote => tr("Sale sola con las encuestas y predicciones de Twitch, y se va al terminar.", "Shows up by itself with Twitch polls and predictions, and leaves when they end."),
            WidgetKind::Credits => tr("Ponla en tu escena de despedida: empieza al cambiar a ella.", "Put it in your ending scene: it starts when you switch to it."),
            WidgetKind::Captions => tr("Escucha tu micrófono. Antes hay que descargar el reconocimiento de voz en Ajustes → Directo.", "Listens to your microphone. First download the speech recognition in Settings → Live."),
            WidgetKind::Reaction => tr("La imagen de cada sonido se elige en Ajustes → Directo.", "Each sound's image is chosen in Settings → Live."),
            WidgetKind::Viewers => tr(
                "En directo, los de cada plataforma con la cuenta conectada; antes se ve un ejemplo.",
                "While live, those of each platform with a connected account; before that, an example shows.",
            ),
        };
        rows.push(row("", unit(about), app));
        match style.kind {
            WidgetKind::Leaders => {
                let editor = cx.entity().downgrade();
                let rank = picker("widget-rank", Ranking::ALL.map(|v| (v.label(), v)).to_vec(), style.rank, move |rank, _, cx| {
                    editor.update(cx, |this, cx| this.update_widget(|style| style.rank = rank, cx)).ok();
                });
                let editor = cx.entity().downgrade();
                let count = picker("widget-rows", vec![("3", 3u32), ("5", 5), ("10", 10)], style.rows, move |rows, window, cx| {
                    editor
                        .update(cx, |this, cx| {
                            this.update_widget(|style| style.rows = rows, cx);
                            this.fit_widget(window, cx);
                        })
                        .ok();
                });
                rows.push(row(tr("Ordenar por", "Order by"), rank, app));
                rows.push(row(tr("Puestos", "Places"), count, app));
            }
            WidgetKind::Viewers => {
                rows.push(row(
                    tr("Plataformas", "Platforms"),
                    self.platform_switches(
                        "viewers-on",
                        &style.hidden,
                        |this, platform, on, _, cx| this.update_widget(|style| show_platform(&mut style.hidden, platform, on), cx),
                        cx,
                    ),
                    app,
                ));
                rows.push(row(
                    "",
                    Switch::new("viewers-total").small().label(tr("Mostrar la suma", "Show the sum")).checked(style.total).on_change(cx.listener(
                        |this, on: &bool, _, cx| {
                            let on = *on;
                            this.update_widget(|style| style.total = on, cx);
                        },
                    )),
                    app,
                ));
            }
            WidgetKind::Credits => {
                let editor = cx.entity().downgrade();
                let options = vec![("20 s", 20u32), ("40 s", 40), ("1 min", 60), ("2 min", 120)];
                let secs = picker("widget-secs", options, style.secs, move |secs, _, cx| {
                    editor.update(cx, |this, cx| this.update_widget(|style| style.secs = secs, cx)).ok();
                });
                rows.push(row(tr("Duración", "Duration"), secs, app));
            }
            WidgetKind::Wheel => rows.push(row(
                "",
                Switch::new("widget-hide")
                    .small()
                    .label(tr("Verla sólo cuando gira", "Show it only while it spins"))
                    .checked(style.hide)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        let on = *on;
                        this.update_widget(|style| style.hide = on, cx);
                    })),
                app,
            )),
            _ => {}
        }
        if matches!(style.kind, WidgetKind::Wheel | WidgetKind::Credits)
            && let Some(text) = &self.widget_text
        {
            let label = if style.kind == WidgetKind::Wheel { tr("Opciones", "Options") } else { tr("Al final", "At the end") };
            let hint = if style.kind == WidgetKind::Wheel { tr("Una por línea, hasta 24.", "One per line, up to 24.") } else { "" };
            rows.push(row(label, v_flex().gap_1().child(Textarea::new(text).h(px(130.))).when(!hint.is_empty(), |el| el.child(unit(hint))), app));
        }
        if style.kind == WidgetKind::Reaction {
            return rows;
        }
        if !matches!(style.kind, WidgetKind::Wheel | WidgetKind::Captions) {
            rows.push(row(tr("Título", "Title"), Input::new(&f.title), app));
        }
        rows.push(row(
            tr("Letra", "Font"),
            h_flex().gap_2().child(font).child(div().w(px(110.)).flex_none().child(Input::new(&f.size).suffix(unit("px")))).child(
                Button::new("widget-fit").small().ghost().label(tr("Ajustar la caja", "Fit the box")).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.fit_widget(window, cx)),
                ),
            ),
            app,
        ));
        rows.push(color_row(tr("Texto", "Text"), &f.rgb, app));
        if !matches!(style.kind, WidgetKind::Wheel | WidgetKind::Captions) {
            rows.push(color_row(tr("Detalles", "Accent"), &f.accent, app));
        }
        rows.push(row(
            tr("Fondo", "Background"),
            v_flex()
                .gap_2()
                .child(color_input(&f.bg_rgb, app))
                .child(
                    h_flex()
                        .gap_3()
                        .child(div().flex_1().child(Slider::new(&f.bg_opacity)))
                        .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", style.bg_opacity * 100.))),
                )
                .when(style.kind != WidgetKind::Credits, |el| {
                    el.child(Input::new(&f.radius).prefix(unit(tr("Radio", "Radius"))).suffix(unit("px")))
                }),
            app,
        ));
        rows
    }

    /// Un interruptor por plataforma, con su logo: cuáles salen en la fuente.
    fn platform_switches(
        &self,
        id: &'static str,
        hidden: &[Platform],
        set: fn(&mut Self, Platform, bool, &mut Window, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        h_flex().flex_wrap().gap_4().children([Platform::Twitch, Platform::YouTube, Platform::Kick].into_iter().enumerate().map(|(i, platform)| {
            let switch = Switch::new((id, i))
                .small()
                .label(platform.label())
                .checked(!hidden.contains(&platform))
                .on_change(cx.listener(move |this, on: &bool, window, cx| set(this, platform, *on, window, cx)));
            h_flex()
                .debug_selector(move || format!("{id}-{i}"))
                .gap_1()
                .child(super::platform_logo_sized(platform, 14., muted))
                .child(switch)
        }))
    }

    fn update_goal(&mut self, edit: impl FnOnce(&mut GoalStyle), cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::Goal(style)) = m.source_mut(id).map(|s| &mut s.kind) {
                    edit(style);
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    /// Da a la meta el alto de su aspecto y su letra; el ancho es el que tenga.
    fn fit_goal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                let Some(SourceKind::Goal(mut style)) = m.source_mut(id).map(|s| s.kind.clone()) else { return };
                m.config.count_goal(&mut style);
                // En los dos lienzos: el dibujo es el mismo.
                let tall = crate::config::Canvas::ALL.map(|canvas| m.config.canvas_size(canvas).1 as f32);
                if let Some(source) = m.source_mut(id) {
                    source.h = style.box_size().1;
                    // Si creciendo se sale por abajo, sube lo justo.
                    source.y = source.y.min(tall[0] - source.h).max(0.0);
                    if let Some(vertical) = &mut source.vertical {
                        vertical.h = source.h;
                        vertical.y = vertical.y.min(tall[1] - source.h).max(0.0);
                    }
                }
                m.scene_changed(cx);
            })
            .ok();
        self.reload_rect(window, cx);
        cx.notify();
    }

    fn goal_rows(&self, style: &GoalStyle, cx: &Context<Self>) -> Vec<Div> {
        let Some(f) = &self.goal else { return Vec::new() };
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let unit = |label: &'static str| div().text_xs().text_color(muted).child(label);
        // Su alto depende de cuántas plataformas salen.
        let by_platform = style.look.by_platform();
        let only_each = style.only_each();
        // La meta general, la de cada plataforma o las dos.
        let shows = [(tr("General", "Overall"), GoalLook::Card), (GoalLook::Each.label(), GoalLook::Each), (GoalLook::Platforms.label(), GoalLook::Platforms)];
        let shows = shows.into_iter().enumerate().map(|(i, (label, look))| {
            let selected = if look == GoalLook::Card { !by_platform } else { style.look == look };
            let button = Button::new(("goal-show", i)).small().outline().label(label).selected(selected).on_click(cx.listener(
                move |this, _: &ClickEvent, window, cx| {
                    // Ya en la general, se queda con su aspecto.
                    if !selected {
                        this.update_goal(|style| style.look = look, cx);
                        this.fit_goal(window, cx);
                    }
                },
            ));
            div().debug_selector(move || format!("goal-show-{i}")).child(button)
        });
        let hidden = style.title == GoalTitle::Hidden;
        let titles = GoalTitle::ALL.into_iter().enumerate().map(|(i, side)| {
            let button = Button::new(("goal-title", i)).small().outline().label(side.label()).selected(style.title == side).on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.update_goal(|style| style.title = side, cx);
                    // Sin la general, el título tiene su propia línea: sin él sobra.
                    if only_each {
                        this.fit_goal(window, cx);
                    }
                }),
            );
            div().debug_selector(move || format!("goal-title-{i}")).child(button)
        });
        let kinds = GoalKind::ALL.into_iter().enumerate().map(|(i, kind)| {
            let button = Button::new(("goal-kind", i)).small().outline().label(kind.label()).selected(style.counts == kind).on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.update_goal(|style| style.counts = kind, cx);
                    if by_platform {
                        this.fit_goal(window, cx);
                    }
                }),
            );
            div().debug_selector(move || format!("goal-kind-{i}")).child(button)
        });
        let looks = GoalLook::GENERAL.into_iter().enumerate().map(|(i, look)| {
            let selected = style.look == look || (by_platform && look == GoalLook::Card);
            let button = Button::new(("goal-look", i)).small().outline().label(look.label()).selected(selected).on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.update_goal(|style| style.look = look, cx);
                    this.fit_goal(window, cx);
                }),
            );
            div().debug_selector(move || format!("goal-look-{i}")).child(button)
        });
        let editor = cx.entity().downgrade();
        let font = picker("goal-font", CountdownFont::ALL.map(|v| (v.label(), v)).to_vec(), style.font, move |font, _, cx| {
            editor.update(cx, |this, cx| this.update_goal(|style| style.font = font, cx)).ok();
        });
        let money = style.counts == GoalKind::Money;
        let total = style.counts == GoalKind::Total;
        // Cuántos hay ya, para saber qué meta poner.
        let now = self.main.upgrade().filter(|_| total).map(|main| {
            let config = &main.read(app).config;
            let counts = config.follower_counts();
            let mut parts: Vec<String> = counts
                .iter()
                .map(|(platform, n)| {
                    let n = n.map_or(tr("sin dato todavía", "no data yet").to_string(), format_count);
                    format!("{}: {n}", platform.label())
                })
                .collect();
            if counts.len() > 1 {
                parts.push(format!("{}: {}", tr("Todas", "All"), format_count(config.followers_on(None))));
            }
            let text = match parts.is_empty() {
                true => tr("Conecta una cuenta para ver cuántos seguidores tienes.", "Connect an account to see how many followers you have.").into(),
                false => trf!("Ahora tienes: {}", "You have now: {}", parts.join(" · ")),
            };
            let mut counted = style.clone();
            config.count_goal(&mut counted);
            (text, counted.now as u64)
        });
        // YouTube redondea a partir de 1.000: sólo entonces hace falta.
        let youtube = self.main.upgrade().filter(|_| total && !style.hides(Platform::YouTube)).and_then(|main| {
            let config = &main.read(app).config;
            config.youtube.as_ref()?;
            config.youtube_says().filter(|says| says.start() != says.end())
        });
        let which = total && (only_each || style.from.is_none());
        let narrow = |state| div().w(px(130.)).flex_none().child(Input::new(state));
        let editor = cx.entity().downgrade();
        let sources = [None, Some(Platform::Twitch), Some(Platform::YouTube), Some(Platform::Kick)]
            .map(|from| (from.map_or(tr("Todas las conectadas", "All connected"), Platform::label), from));
        let from = picker("goal-from", sources.to_vec(), style.from, move |from, window, cx| {
            editor
                .update(cx, |this, cx| {
                    this.update_goal(|style| style.from = from, cx);
                    if by_platform {
                        this.fit_goal(window, cx);
                    }
                })
                .ok();
        });
        vec![
            row(tr("Cuenta", "Counts"), h_flex().flex_wrap().gap_1().children(kinds), app),
            row(tr("Muestra", "Shows"), h_flex().gap_1().children(shows), app).when(!total, |el| el.hidden()),
            row(
                if by_platform { tr("General", "Overall") } else { tr("Meta", "Goal") },
                h_flex()
                    .gap_3()
                    .child(narrow(&f.goal))
                    .when(!total, |el| el.child(unit(tr("Ya llevas", "So far"))).child(narrow(&f.reached)))
                    .when(total, |el| el.child(unit(tr("De", "From"))).child(from))
                    .when(money, |el| el.child(div().w(px(80.)).flex_none().child(Input::new(&f.currency)))),
                app,
            )
            .when(only_each, |el| el.hidden()),
            match total {
                true => row(
                    "",
                    v_flex()
                        .gap_1()
                        .when_some(now, |el, (text, now)| {
                            el.child(div().debug_selector(|| "goal-now".into()).text_sm().child(text)).when(!only_each && now > 0 && style.goal <= now as f64, |el| {
                                el.child(div().text_xs().text_color(super::palette::warn()).child(trf!(
                                    "Ya llegaste a esta meta: pon más de {}.",
                                    "You've already reached this goal: set more than {}.",
                                    format_count(now)
                                )))
                            })
                        })
                        .child(unit(tr(
                            "Twitch y Kick se actualizan en menos de un minuto; YouTube, cada 3 minutos en directo y cada 10 sin él.",
                            "Twitch and Kick update in under a minute; YouTube, every 3 minutes while live and every 10 otherwise.",
                        ))),
                    app,
                ),
                false => row(
                "",
                v_flex()
                    .gap_1()
                    .child(
                        Switch::new("goal-per-stream")
                            .small()
                            .label(tr("Empezar de nuevo en cada directo", "Start again on every stream"))
                            .checked(style.per_stream)
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                let on = *on;
                                this.update_goal(|style| style.per_stream = on, cx);
                            })),
                    )
                    .child(unit(if style.per_stream {
                        tr(
                            "Cuenta lo que llega en este directo, y le suma «Ya llevas».",
                            "Counts what arrives during this stream, plus “So far”.",
                        )
                    } else {
                        tr(
                            "Lo que llega se queda sumado y sigue en el próximo directo. Cuenta sólo con NEXARA LIVE abierto.",
                            "What arrives stays added for the next stream. It only counts while NEXARA LIVE is open.",
                        )
                    }))
                    .when(money, |el| {
                        el.child(unit(tr(
                            "Sólo suma lo donado en esa moneda: ARS, USD, EUR… o BITS.",
                            "Only adds donations in that currency: ARS, USD, EUR… or BITS.",
                        )))
                    }),
                app,
                ),
            },
            row(
                tr("Plataformas", "Platforms"),
                v_flex()
                    .gap_1()
                    .child(self.platform_switches(
                        "goal-on",
                        &style.hidden,
                        |this, platform, on, window, cx| {
                            this.update_goal(|style| show_platform(&mut style.hidden, platform, on), cx);
                            this.fit_goal(window, cx);
                        },
                        cx,
                    ))
                    .child(unit(tr("Las que apagas no salen ni suman en el total.", "The ones you turn off don't show or add to the total."))),
                app,
            )
            .when(!which, |el| el.hidden()),
            row(
                tr("Suscriptores exactos", "Exact subscribers"),
                v_flex().gap_1().child(narrow(&f.exact)).when_some(youtube.clone(), |el, says| {
                    el.child(div().text_xs().text_color(muted).child(trf!(
                        "YouTube sólo dice que tienes entre {} y {}. Copia aquí el número de YouTube Studio: en directo suma los suscriptores nuevos que detecta. No ve a los privados ni las bajas, así que vuelve a copiarlo de vez en cuando.",
                        "YouTube only says you have between {} and {}. Copy the number from YouTube Studio here: while live it adds the new subscribers it detects. It can't see private ones or people leaving, so copy it again now and then.",
                        format_count(*says.start()),
                        format_count(*says.end())
                    )))
                }),
                app,
            )
            .when(youtube.is_none(), |el| el.hidden()),
            row(
                tr("Cada una", "Each one"),
                v_flex()
                    .gap_1()
                    .child(h_flex().gap_2().children(f.each.iter().filter(|(platform, _)| !style.hides(*platform)).map(|(platform, state)| {
                        div().flex_1().min_w_0().child(Input::new(state).prefix(super::platform_logo_sized(*platform, 16., muted)))
                    })))
                    .child(unit(tr(
                        "A cuántos quieres llegar en cada plataforma. Vacía, sube sola a la siguiente cifra redonda: 50, 100, 250…",
                        "How many you want to reach on each platform. If empty, it moves up by itself to the next round number: 50, 100, 250…",
                    ))),
                app,
            )
            .when(!(total && by_platform && (only_each || style.from.is_none())), |el| el.hidden()),
            row(
                tr("Título", "Title"),
                v_flex().gap_2().child(h_flex().gap_1().children(titles)).when(!hidden, |el| el.child(Input::new(&f.label))),
                app,
            ),
            row(tr("Al llegar", "When reached"), Input::new(&f.done), app).when(hidden, |el| el.hidden()),
            row(tr("Aspecto", "Look"), h_flex().gap_1().children(looks), app).when(total && by_platform, |el| el.hidden()),
            row(
                tr("Letra", "Font"),
                h_flex().gap_2().child(font).child(div().w(px(110.)).flex_none().child(Input::new(&f.size).suffix(unit("px")))).child(
                    Button::new("goal-fit").small().ghost().label(tr("Ajustar la caja", "Fit the box")).on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.fit_goal(window, cx)),
                    ),
                ),
                app,
            ),
            color_row(tr("Texto", "Text"), &f.rgb, app),
            color_row(tr("Barra", "Bar"), &f.accent, app),
            row(
                tr("Fondo", "Background"),
                v_flex()
                    .gap_2()
                    .child(color_input(&f.bg_rgb, app))
                    .child(
                        h_flex()
                            .gap_3()
                            .child(div().flex_1().child(Slider::new(&f.bg_opacity)))
                            .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", style.bg_opacity * 100.))),
                    )
                    .child(Input::new(&f.radius).prefix(unit(tr("Radio", "Radius"))).suffix(unit("px"))),
                app,
            ),
        ]
    }

    fn set_chat_preset(&mut self, preset: ChatPreset, window: &mut Window, cx: &mut Context<Self>) {
        let mut feed = None;
        self.update_chat(
            |f| {
                *f = f.with_preset(preset);
                feed = Some(f.clone());
            },
            cx,
        );
        let (Some(fields), Some(feed)) = (&self.chat, feed) else { return };
        for (state, value) in [
            (&fields.rgb, format!("#{:06X}", feed.rgb)),
            (&fields.name_rgb, format!("#{:06X}", feed.name_rgb.unwrap_or(feed.rgb))),
            (&fields.gap, format!("{:.0}", feed.gap)),
            (&fields.bg_rgb, format!("#{:06X}", feed.bg_rgb)),
            (&fields.bg_radius, format!("{:.0}", feed.bg_radius)),
        ] {
            state.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        fields.bg_opacity.update(cx, |s, cx| s.set_value(feed.bg_opacity, window, cx));
    }

    fn chat_rows(&self, feed: &ChatFeed, cx: &Context<Self>) -> Vec<Div> {
        let Some(f) = &self.chat else { return Vec::new() };
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let unit = |label: &'static str| div().text_xs().text_color(muted).child(label);
        let connected = self.main.upgrade().is_some_and(|m| m.read(app).has_chat_accounts());
        let presets = ChatFeed::PRESETS.into_iter().enumerate().map(|(i, (name, preset))| {
            let button = Button::new(("chat-preset", i))
                .small()
                .outline()
                .label(chat_preset_label(name))
                .selected(*feed == feed.with_preset(preset))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.set_chat_preset(preset, window, cx)));
            div().debug_selector(move || format!("chat-preset-{name}")).child(button)
        });
        let editor = cx.entity().downgrade();
        let font = picker("chat-font", CountdownFont::ALL.map(|v| (v.label(), v)).to_vec(), feed.font, move |font, _, cx| {
            editor.update(cx, |this, cx| this.update_chat(|feed| feed.font = font, cx)).ok();
        });
        let name_rgb = feed.name_rgb;
        vec![
            row(
                tr("Mostrar", "Show"),
                v_flex()
                    .gap_1()
                    .child(
                        TabBar::new("chat-platforms")
                            .segmented()
                            .small()
                            .selected_index(ChatPlatforms::ALL.iter().position(|p| *p == feed.platforms).unwrap_or(0))
                            .children(ChatPlatforms::ALL.map(|p| Tab::new().label(p.label())))
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                let platforms = ChatPlatforms::ALL[*ix];
                                this.update_chat(|feed| feed.platforms = platforms, cx);
                            })),
                    )
                    .when(!connected, |el| el.child(unit(tr("Conecta Twitch o YouTube en Ajustes → Emisión.", "Connect Twitch or YouTube in Settings → Stream.")))),
                app,
            ),
            row(tr("Estilo", "Style"), h_flex().debug_selector(|| "chat-presets".into()).gap_1().children(presets), app),
            row(
                tr("Letra", "Font"),
                h_flex().gap_2().child(font).child(div().w(px(110.)).flex_none().child(Input::new(&f.size).suffix(unit("px")))),
                app,
            ),
            color_row(tr("Texto", "Text"), &f.rgb, app),
            row(
                tr("Nombres", "Names"),
                v_flex()
                    .gap_2()
                    .child(
                        Switch::new("chat-author-colors")
                            .small()
                            .label(tr("El color de cada autor", "Each author's color"))
                            .checked(name_rgb.is_none())
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                let color = this.chat.as_ref().and_then(|f| parse_hex_color(&f.name_rgb.read(cx).value()));
                                let name_rgb = (!*on).then(|| color.unwrap_or(0xFFFFFF));
                                this.update_chat(|feed| feed.name_rgb = name_rgb, cx);
                            })),
                    )
                    .when(name_rgb.is_some(), |el| el.child(color_input(&f.name_rgb, app))),
                app,
            ),
            row(
                tr("Fondo", "Background"),
                v_flex()
                    .gap_2()
                    .child(
                        TabBar::new("chat-background")
                            .segmented()
                            .small()
                            .selected_index(ChatBackground::ALL.iter().position(|b| *b == feed.background).unwrap_or(0))
                            .children(ChatBackground::ALL.map(|b| Tab::new().label(b.label())))
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                let background = ChatBackground::ALL[*ix];
                                this.update_chat(|feed| feed.background = background, cx);
                            })),
                    )
                    .when(feed.background != ChatBackground::None, |el| {
                        el.child(color_input(&f.bg_rgb, app))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(div().flex_1().child(Slider::new(&f.bg_opacity)))
                                    .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", feed.bg_opacity * 100.))),
                            )
                            .child(Input::new(&f.bg_radius).prefix(unit(tr("Radio", "Radius"))).suffix(unit("px")))
                    }),
                app,
            ),
            row(tr("Separación", "Spacing"), div().w(px(110.)).child(Input::new(&f.gap).suffix(unit("px"))), app),
            row(
                tr("Detalles", "Details"),
                h_flex()
                    .gap_4()
                    .child(Switch::new("chat-logos").small().label(tr("Logo de la plataforma", "Platform logo")).checked(feed.logos).on_change(
                        cx.listener(|this, on: &bool, _, cx| {
                            let on = *on;
                            this.update_chat(|feed| feed.logos = on, cx);
                        }),
                    ))
                    .child(Switch::new("chat-shadow").small().label(tr("Sombra del texto", "Text shadow")).checked(feed.shadow).on_change(
                        cx.listener(|this, on: &bool, _, cx| {
                            let on = *on;
                            this.update_chat(|feed| feed.shadow = on, cx);
                        }),
                    )),
                app,
            ),
        ]
    }

    fn browser_rows(&self, browser: &BrowserSource, cx: &Context<Self>) -> Vec<Div> {
        let Some(fields) = &self.browser else { return Vec::new() };
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let id = self.source_id;
        let editor = cx.entity().downgrade();
        let (current, sound) = (browser.fps, browser.sound);
        let fps = Button::new("browser-fps")
            .outline()
            .small()
            .label(format!("{current} fps"))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for fps in BROWSER_FPS {
                    let editor = editor.clone();
                    menu = menu.item(PopupMenuItem::new(format!("{fps} fps")).checked(fps == current).on_click(
                        move |_, _, cx| {
                            editor.update(cx, |this, cx| this.set_browser_fps(fps, cx)).ok();
                        },
                    ));
                }
                menu
            });
        let reload = Button::new("browser-reload").small().outline().label(tr("Recargar", "Reload")).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                this.main.update(cx, |m, _| m.reload_source(id)).ok();
            },
        ));
        vec![
            row("URL", h_flex().gap_2().child(div().flex_1().child(Input::new(&fields.url))).child(reload), app),
            row(
                tr("Página", "Page"),
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Input::new(&fields.size[0]).prefix(div().text_xs().child(tr("An", "W"))))
                            .child(Input::new(&fields.size[1]).prefix(div().text_xs().child(tr("Al", "H"))))
                            .child(fps),
                    )
                    .child(div().text_xs().text_color(muted).child(
                        tr(
                            "Sólo se carga mientras la fuente se ve y sólo se captura si hay preview o emisión. Intro aplica los cambios.",
                            "Only loaded while the source is visible, and only captured when there is a preview or stream. Enter applies changes.",
                        ),
                    )),
                app,
            ),
            row(
                tr("Sonido", "Sound"),
                Switch::new("browser-sound")
                    .small()
                    .label(tr("Se oye en el directo y en las grabaciones", "Heard on stream and in recordings"))
                    .checked(sound)
                    .on_change(cx.listener(move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.main
                            .update(cx, |m, cx| {
                                if let Some(SourceKind::Browser(b)) = m.source_mut(id).map(|s| &mut s.kind) {
                                    b.sound = on;
                                    m.scene_changed(cx);
                                }
                            })
                            .ok();
                        cx.notify();
                    })),
                app,
            ),
            row("CSS", Input::new(&fields.css), app),
        ]
    }

    fn effect_rows(&self, kind: &SourceKind, fx: &Effects, cx: &Context<Self>) -> Vec<Div> {
        let Some(fields) = &self.effects else { return Vec::new() };
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let editor = cx.entity().downgrade();
        let current = fx.mask;
        let shape = Button::new("fx-mask")
            .outline()
            .small()
            .label(current.label())
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for mask in Mask::ALL {
                    let editor = editor.clone();
                    menu = menu.item(PopupMenuItem::new(mask.label()).checked(mask == current).on_click(
                        move |_, _, cx| {
                            editor.update(cx, |this, cx| this.update_effects(|fx| fx.mask = mask, cx)).ok();
                        },
                    ));
                }
                menu
            });
        let mut values = fx.clone();
        let mut slider = |ix: usize| {
            let value = *FILTERS[ix].2(&mut values);
            row(
                filter_name(ix),
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Slider::new(&fields.filters[ix])))
                    .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", value * 100.))),
                app,
            )
        };
        let mut rows = vec![
            row(
                tr("Forma", "Shape"),
                h_flex().gap_2().child(shape).when(fx.mask == Mask::Rounded, |el| {
                    el.child(div().w(px(110.)).child(Input::new(&fields.radius).prefix(div().text_xs().child(tr("Radio", "Radius")))))
                }),
                app,
            ),
        ];
        rows.extend(self.frame_rows(fields, fx, &mut slider, cx));
        rows.push(
            row(
                tr("Sombra", "Shadow"),
                Switch::new("fx-shadow").small().label(tr("Sombra suave debajo", "Soft shadow underneath")).checked(fx.shadow).on_change(cx.listener(
                    |this, on: &bool, _, cx| {
                        let on = *on;
                        this.update_effects(|fx| fx.shadow = on, cx);
                    },
                )),
                app,
            ),
        );
        rows.push(row(
            tr("Pantalla verde", "Green screen"),
            h_flex()
                .gap_2()
                .child(Switch::new("fx-chroma").small().label(tr("Quitar un color", "Remove a color")).checked(fx.chroma_key).on_change(
                    cx.listener(|this, on: &bool, _, cx| {
                        let on = *on;
                        this.update_effects(|fx| fx.chroma_key = on, cx);
                    }),
                ))
                .when(fx.chroma_key, |el| el.child(div().flex_1().child(color_input(&fields.chroma_color, app)))),
            app,
        ));
        if fx.chroma_key {
            rows.extend([slider(0), slider(1)]);
        }
        rows.extend([slider(2), slider(3), slider(4)]);
        if (fx.brightness, fx.contrast, fx.saturation) != (0., 0., 0.) {
            rows.push(row(
                "",
                Button::new("fx-reset-color").outline().small().label(tr("Restablecer el color", "Reset color")).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        if let Some(fields) = &this.effects {
                            for slider in &fields.filters[2..5] {
                                slider.update(cx, |s, cx| s.set_value(0., window, cx));
                            }
                        }
                        this.update_effects(|fx| (fx.brightness, fx.contrast, fx.saturation) = (0., 0., 0.), cx);
                    },
                )),
                app,
            ));
        }
        if kind.supports_background_removal() {
            let blurred = cfg!(windows) && fx.background_blur > 0.;
            let mut modes = vec![
                (tr("Dejarlo como está", "Leave it as it is"), false, 0.),
                (tr("Quitarlo (sin pantalla verde)", "Remove it (no green screen)"), true, 0.),
            ];
            if cfg!(windows) {
                modes.insert(1, (tr("Desenfocarlo", "Blur it"), true, BACKGROUND_BLUR));
            }
            let current = match (fx.remove_background, blurred) {
                (false, _) => modes[0].0,
                (true, true) => modes[1].0,
                (true, false) => modes[modes.len() - 1].0,
            };
            let editor = cx.entity().downgrade();
            let mode = Button::new("fx-background").outline().small().label(current).dropdown_caret(true).dropdown_menu(
                move |mut menu, _, _| {
                    for (label, remove, blur) in modes.clone() {
                        let editor = editor.clone();
                        menu = menu.item(PopupMenuItem::new(label).checked(label == current).on_click(move |_, window, cx| {
                            editor
                                .update(cx, |this, cx| {
                                    if let Some(fields) = &this.effects {
                                        fields.filters[5].update(cx, |s, cx| s.set_value(blur, window, cx));
                                    }
                                    this.update_effects(|fx| (fx.remove_background, fx.background_blur) = (remove, blur), cx);
                                })
                                .ok();
                        }));
                    }
                    menu
                },
            );
            rows.push(row(
                tr("Fondo", "Background"),
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_4()
                            .child(mode)
                            // En Windows sólo hay un modelo.
                            .when(!cfg!(windows), |el| el.child(
                                Switch::new("fx-fast-cutout")
                                    .small()
                                    .label(tr("Recorte rápido", "Fast cutout"))
                                    .checked(fx.fast_cutout)
                                    .disabled(!fx.remove_background)
                                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                                        let on = *on;
                                        this.update_effects(|fx| fx.fast_cutout = on, cx);
                                    })),
                            )),
                    )
                    .child(div().text_xs().text_color(muted).child(
                        if cfg!(windows) { tr(
                            "NEXARA recorta a la persona con la tarjeta gráfica, sin otros programas. Con NVIDIA Broadcast, quita allí su efecto de fondo.",
                            "NEXARA cuts out the person on the graphics card, with no other programs. With NVIDIA Broadcast, turn off its background effect.",
                        ) } else { tr(
                            "Vision recorta a la persona en el Neural Engine. El recorte rápido gasta la mitad de CPU con bordes algo peores.",
                            "Vision cuts out the person on the Neural Engine. Fast cutout uses half the CPU, with slightly rougher edges.",
                        ) },
                    )),
                app,
            ));
            if fx.remove_background && blurred {
                rows.push(slider(5));
            }
        }
        rows
    }

    /// Cambia el bucle o el silencio de un vídeo (no reinicia la reproducción).
    fn update_video(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut bool, &mut bool)) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::Video { looping, muted, .. }) = m.source_mut(id).map(|s| &mut s.kind) {
                    edit(looping, muted);
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    /// Cambia la pantalla capturada. Si la fuente se llamaba como la pantalla
    /// anterior, pasa a llamarse como la nueva.
    fn set_screen(&mut self, screen_id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let screens = self.screens.clone().unwrap_or_default();
        let title_of = |id: u32| screens.iter().find(|s| s.id == id).map(|s| s.title.clone());
        let id = self.source_id;
        let renamed = self
            .main
            .update(cx, |m, cx| {
                let source = m.source_mut(id)?;
                let SourceKind::Display { display_id, uuid, .. } = &mut source.kind else { return None };
                let chosen = screens.iter().find(|s| s.id == screen_id).and_then(|s| s.uuid.clone());
                if *display_id == screen_id && *uuid == chosen {
                    return None;
                }
                let previous = screens.iter().find(|s| s.is(*display_id, uuid.as_deref())).map(|s| s.title.clone());
                *display_id = screen_id;
                *uuid = chosen;
                let renamed = title_of(screen_id).filter(|_| previous.as_deref() == Some(source.name.as_str()));
                if let Some(name) = &renamed {
                    source.name = name.clone();
                }
                m.scene_changed(cx);
                renamed
            })
            .ok()
            .flatten();
        if let Some(name) = renamed {
            self.name.update(cx, |s, cx| s.set_value(name, window, cx));
        }
        cx.notify();
    }

    fn set_cursor(&mut self, on: bool, cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main
            .update(cx, |m, cx| {
                if let Some(SourceKind::Display { show_cursor, .. }) = m.source_mut(id).map(|s| &mut s.kind) {
                    *show_cursor = on;
                    m.scene_changed(cx);
                }
            })
            .ok();
        cx.notify();
    }

    fn load_cameras(cx: &mut Context<Self>) -> Task<()> {
        let load = cx.background_spawn(async { devices::list_cameras() });
        cx.spawn(async move |this, cx| {
            let cameras = load.await;
            this.update(cx, |this, cx| {
                this.cameras = Some(cameras.into());
                cx.notify();
            }).ok();
        })
    }

    fn set_camera(&mut self, id: &str, cx: &mut Context<Self>) {
        self.main.update(cx, |m, cx| {
            if let Some(SourceKind::Camera { device_id }) = m.source_mut(self.source_id).map(|s| &mut s.kind)
                && device_id != id
            {
                id.clone_into(device_id);
                m.scene_changed(cx);
            }
        }).ok();
        cx.notify();
    }

    fn camera_row(&self, device_id: &str, cx: &Context<Self>) -> Div {
        let default = tr("Predeterminado del sistema", "System default");
        let cameras = self.cameras.as_deref().unwrap_or_default();
        let label = if self.cameras.is_none() {
            tr("Buscando dispositivos…", "Looking for devices…")
        } else if device_id.is_empty() {
            default
        } else {
            cameras
                .iter()
                .find(|d| d.id == device_id)
                .map(|d| d.name.as_str())
                .unwrap_or(tr("Dispositivo desconectado", "Device disconnected"))
        };
        let devices = self.cameras.clone();
        let current = device_id.to_owned();
        let editor = cx.entity().downgrade();
        let picker = Button::new("camera-picker")
            .outline()
            .small()
            .label(label.to_owned())
            .dropdown_caret(true)
            .disabled(self.cameras.is_none())
            .dropdown_menu(move |mut menu, _, _| {
                let cameras = devices.as_deref().unwrap_or_default();
                let options = std::iter::once(("", default)).chain(cameras.iter().map(|d| (d.id.as_str(), d.name.as_str())));
                for (id, name) in options {
                    let (editor, id) = (editor.clone(), id.to_owned());
                    menu = menu.item(PopupMenuItem::new(name.to_owned()).checked(id == current).on_click(move |_, _, cx| {
                        editor.update(cx, |this, cx| this.set_camera(&id, cx)).ok();
                    }));
                }
                let editor = editor.clone();
                menu.separator().item(PopupMenuItem::new(tr("Actualizar dispositivos", "Refresh devices")).on_click(move |_, _, cx| {
                    editor.update(cx, |this, cx| {
                        this.cameras = None;
                        this.cameras_task = Some(Self::load_cameras(cx));
                        cx.notify();
                    }).ok();
                }))
            });
        row(tr("Dispositivo de vídeo", "Video device"), v_flex().gap_1()
            .child(h_flex().debug_selector(|| "camera-picker".into()).child(picker))
            .when(self.cameras.is_some() && cameras.is_empty(), |el| {
                el.child(div().text_xs().text_color(cx.theme().muted_foreground).child(tr("No se detectan cámaras ni capturadoras.", "No cameras or capture cards detected.")))
            }), cx)
    }

    /// Los fps que llegan de verdad de la cámara y, si son menos que los del
    /// vídeo, por qué puede ser.
    fn camera_rate_row(&self, device_id: &str, cx: &Context<Self>) -> Option<Div> {
        let canvas = self.main.upgrade()?.read(cx).config.video.fps;
        let rate = devices::camera_rate(device_id);
        let muted = cx.theme().muted_foreground;
        let (text, tip) = match rate {
            None => (tr("Midiendo…", "Measuring…").to_string(), None),
            Some(rate) => (
                format!("{}×{} · {} fps", rate.width, rate.height, rate.shown()),
                if rate.drops() {
                    let announced = rate.announced.round() as u32;
                    Some(trf!(
                        "La cámara ofrece {announced} fps, pero llegan menos. Suele ser por poca luz: prueba con más luz o desactiva la exposición automática.",
                        "The camera offers {announced} fps, but fewer arrive. It's usually low light: try more light or turn off auto exposure."
                    ))
                } else if rate.below(canvas) {
                    Some(trf!(
                        "Tu vídeo va a {canvas} fps. Es normal: muchas cámaras no pasan de 30 en alta resolución. Con NVIDIA Broadcast y una RTX 40 o superior, su efecto «RTX Video Frame Generation» puede subirlos a 60.",
                        "Your video runs at {canvas} fps. That's normal: many cameras top out at 30 in high resolution. With NVIDIA Broadcast and an RTX 40 or newer, its “RTX Video Frame Generation” effect can raise it to 60."
                    ))
                } else {
                    None
                },
            ),
        };
        Some(row(
            tr("Llega a", "Arrives at"),
            v_flex()
                .gap_1()
                .debug_selector(|| "camera-rate".into())
                .child(div().text_sm().child(text))
                .when_some(tip, |el, tip| el.child(div().text_xs().text_color(muted).child(tip))),
            cx,
        ))
    }

    /// Selector de pantalla y cursor de una captura de pantalla.
    fn screen_row(&self, display_id: u32, uuid: Option<&str>, cursor: bool, cx: &Context<Self>) -> Div {
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let current = self.screens.as_ref().map(|screens| screens.iter().find(|s| s.is(display_id, uuid)));
        let current_id = current.flatten().map(|s| s.id);
        let (label, detail): (String, Option<String>) = match current {
            None => (tr("Buscando pantallas…", "Looking for screens…").into(), None),
            Some(Some(screen)) => (screen.title.clone(), Some(screen.detail.clone())),
            Some(None) => (
                tr("Pantalla no conectada", "Screen not connected").into(),
                Some(
                    tr(
                        "No se captura otra en su lugar: aparece en cuanto vuelva.",
                        "No other screen is captured instead: it shows up as soon as it's back.",
                    )
                    .into(),
                ),
            ),
        };
        let options = self.screens.clone().unwrap_or_default();
        let editor = cx.entity().downgrade();
        let picker = Button::new("screen-picker")
            .outline()
            .small()
            .label(label)
            .dropdown_caret(true)
            .disabled(options.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                for screen in &options {
                    let (editor, screen_id) = (editor.clone(), screen.id);
                    let item = PopupMenuItem::new(format!("{} · {}", screen.title, screen.detail))
                        .checked(Some(screen.id) == current_id)
                        .on_click(move |_, window, cx| {
                            editor.update(cx, |this, cx| this.set_screen(screen_id, window, cx)).ok();
                        });
                    menu = menu.item(item);
                }
                menu
            });
        let cursor = Switch::new("screen-cursor")
            .small()
            .label(tr("Mostrar cursor", "Show cursor"))
            .checked(cursor)
            .on_change(cx.listener(|this, on: &bool, _, cx| this.set_cursor(*on, cx)));
        row(
            "Monitor",
            v_flex()
                .gap_1()
                .child(h_flex().gap_4().child(picker).child(cursor))
                .when_some(detail, |el, detail| el.child(div().text_xs().text_color(muted).child(detail))),
            app,
        )
    }

    /// Quita el recorte y refleja la nueva geometría en todos los campos.
    fn reset_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.source_id;
        self.main.update(cx, |m, cx| m.set_crop(id, Crop::default(), cx)).ok();
        for state in self.crop.iter().flatten() {
            state.update(cx, |s, cx| s.set_value("0", window, cx));
        }
        self.reload_rect(window, cx);
    }

    /// Tras «ajustar» o «centrar», refleja en los campos la geometría resultante.
    fn reload_rect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let Some(source) = main.read(cx).source(self.source_id) else { return };
        for (state, value) in self.rect.iter().zip([source.x, source.y, source.w, source.h]) {
            state.update(cx, |s, cx| s.set_value(format!("{value:.0}"), window, cx));
        }
    }

    /// Cambios de la cuenta atrás que no pasan por un campo de texto (botones, menús).
    fn update_countdown(&mut self, edit: impl FnOnce(&mut Countdown), window: &mut Window, cx: &mut Context<Self>) {
        let id = self.source_id;
        let resized = self.main.update(cx, |m, cx| m.edit_countdown(id, edit, cx)).unwrap_or(false);
        if resized {
            self.reload_rect(window, cx);
        }
        cx.notify();
    }

    fn set_duration(&mut self, secs: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(fields) = &self.countdown {
            for (state, value) in fields.duration.iter().zip([secs / 3600, (secs / 60) % 60, secs % 60]) {
                state.update(cx, |s, cx| s.set_value(value.to_string(), window, cx));
            }
        }
        self.update_countdown(move |c| c.duration_secs = secs, window, cx);
    }

    fn countdown_rows(&self, c: &Countdown, cx: &Context<Self>) -> Vec<Div> {
        let (Some(f), Some(size), Some(color)) = (&self.countdown, &self.font_size, &self.color) else {
            return Vec::new();
        };
        let app: &App = cx;
        let muted = app.theme().muted_foreground;
        let editor = cx.entity().downgrade();
        let now = now_ms();
        let clock = c.clock_text(now);
        let (status, toggle_label, toggle_icon) = match c.state {
            CountdownState::Stopped => (trf!("Parada · {clock}", "Stopped · {clock}"), tr("Iniciar", "Start"), AppIcon::Play),
            _ if c.is_finished(now) => (tr("Terminada", "Finished").to_string(), tr("Volver a empezar", "Start over"), AppIcon::Play),
            CountdownState::Running { .. } => (trf!("En marcha · {clock}", "Running · {clock}"), tr("Pausar", "Pause"), AppIcon::Pause),
            CountdownState::Paused { .. } => (trf!("En pausa · {clock}", "Paused · {clock}"), tr("Reanudar", "Resume"), AppIcon::Play),
        };
        let stopped = c.state == CountdownState::Stopped;
        let unit = |label: &'static str| div().text_xs().text_color(muted).child(label);
        let presets = [1u64, 5, 10, 15, 30].map(|min| {
            Button::new(("countdown-preset", min as usize)).xsmall().ghost().label(format!("{min} min")).on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| this.set_duration(min * 60, window, cx)),
            )
        });
        let style = &c.style;
        vec![
            row(
                tr("Duración", "Duration"),
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Input::new(&f.duration[0]).suffix(unit("h")))
                            .child(Input::new(&f.duration[1]).suffix(unit("min")))
                            .child(Input::new(&f.duration[2]).suffix(unit("s"))),
                    )
                    .child(h_flex().gap_1().children(presets))
                    .when(!stopped, |el| {
                        el.child(div().text_xs().text_color(muted).child(tr("La nueva duración se aplica al reiniciar.", "The new duration applies on reset.")))
                    }),
                app,
            ),
            row(
                "Control",
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("countdown-toggle").small().primary().icon(toggle_icon.icon()).label(toggle_label).on_click(
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                let now = now_ms();
                                this.update_countdown(move |c| c.toggle(now), window, cx);
                            }),
                        ),
                    )
                    .child(
                        Button::new("countdown-reset")
                            .small()
                            .outline()
                            .icon(AppIcon::RotateCcw.icon())
                            .label(tr("Reiniciar", "Reset"))
                            .disabled(stopped)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.update_countdown(Countdown::reset, window, cx)
                            })),
                    )
                    .child(div().flex_1().text_sm().text_right().child(status)),
                app,
            ),
            row(
                tr("Al mostrar", "When shown"),
                v_flex()
                    .gap_2()
                    .child(
                        Switch::new("countdown-auto-start")
                            .small()
                            .label(tr("Iniciar automáticamente al mostrar", "Start automatically when shown"))
                            .checked(c.auto_start)
                            .on_change(cx.listener(|this, on: &bool, window, cx| {
                                let on = *on;
                                this.update_countdown(move |c| c.auto_start = on, window, cx);
                            })),
                    )
                    .child(
                        Switch::new("countdown-auto-reset")
                            .small()
                            .label(tr("Reiniciar automáticamente al mostrar", "Reset automatically when shown"))
                            .checked(c.auto_reset)
                            .on_change(cx.listener(|this, on: &bool, window, cx| {
                                let on = *on;
                                this.update_countdown(move |c| c.auto_reset = on, window, cx);
                            })),
                    ),
                app,
            ),
            row(tr("Texto antes", "Text before"), Input::new(&f.prefix), app),
            row(tr("Al terminar", "When finished"), Input::new(&f.end_text), app),
            row(
                tr("Formato", "Format"),
                countdown_picker(
                    "countdown-format",
                    editor.clone(),
                    CountdownFormat::ALL.map(|v| (v.label(), v)).to_vec(),
                    style.format,
                    |c, v| c.style.format = v,
                ),
                app,
            ),
            row(
                tr("Letra", "Font"),
                h_flex()
                    .gap_2()
                    .child(countdown_picker(
                        "countdown-font",
                        editor.clone(),
                        CountdownFont::ALL.map(|v| (v.label(), v)).to_vec(),
                        style.font,
                        |c, v| c.style.font = v,
                    ))
                    .child(countdown_picker(
                        "countdown-weight",
                        editor,
                        CountdownWeight::ALL.map(|v| (v.label(), v)).to_vec(),
                        style.weight,
                        |c, v| c.style.weight = v,
                    ))
                    .child(div().w(px(110.)).flex_none().child(Input::new(size).suffix(unit("px")))),
                app,
            ),
            color_row("Color", color, app),
            row(
                tr("Fondo", "Background"),
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Switch::new("countdown-bg").small().checked(style.background).on_change(cx.listener(
                                |this, on: &bool, window, cx| {
                                    let on = *on;
                                    this.update_countdown(move |c| c.style.background = on, window, cx);
                                },
                            )))
                            .child(div().text_xs().text_color(muted).child(if style.background {
                                tr("Caja redondeada detrás del texto", "Rounded box behind the text")
                            } else {
                                tr("Sin fondo", "No background")
                            })),
                    )
                    .when(style.background, |el| {
                        el.child(color_input(&f.bg_color, app))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(div().flex_1().child(Slider::new(&f.bg_opacity)))
                                    .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", style.bg_opacity * 100.))),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(Input::new(&f.bg_radius).prefix(unit(tr("Radio", "Radius"))).suffix(unit("px")))
                                    .child(Input::new(&f.bg_padding).prefix(unit(tr("Margen", "Padding"))).suffix(unit("px"))),
                            )
                    }),
                app,
            ),
        ]
    }
}

/// Desplegable para elegir un valor de estilo de la cuenta atrás.
fn countdown_picker<T: Copy + PartialEq + 'static>(
    id: &'static str,
    editor: WeakEntity<SourceEditor>,
    options: Vec<(&'static str, T)>,
    current: T,
    set: fn(&mut Countdown, T),
) -> AnyElement {
    picker(id, options, current, move |value, window, cx| {
        editor.update(cx, |this, cx| this.update_countdown(|c| set(c, value), window, cx)).ok();
    })
}

/// Nombre visible de un estilo de `ChatFeed::PRESETS` (el original, en
/// español, sigue sirviendo de identificador).
fn chat_preset_label(name: &'static str) -> &'static str {
    match name {
        "Burbujas" => tr("Burbujas", "Bubbles"),
        "Transparente" => tr("Transparente", "Transparent"),
        "Claro" => tr("Claro", "Light"),
        other => other,
    }
}

/// Desplegable para elegir un valor.
fn picker<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: Vec<(&'static str, T)>,
    current: T,
    set: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let label = options.iter().find(|(_, v)| *v == current).map(|(l, _)| *l).unwrap_or("—");
    let set = Rc::new(set);
    Button::new(id)
        .outline()
        .small()
        .label(label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for (label, value) in options.iter().copied() {
                let set = set.clone();
                menu = menu.item(
                    PopupMenuItem::new(label).checked(value == current).on_click(move |_, window, cx| set(value, window, cx)),
                );
            }
            menu
        })
        .into_any_element()
}

/// Muestra del color + campo hexadecimal (avisa si no es válido).
/// Por qué la imagen de `path` no sirve de marco: no se abre o tapa el centro.
fn frame_problem(path: &str) -> Option<&'static str> {
    let Ok(picture) = crate::engine::compositor::load_picture(path) else {
        return Some(tr("No se pudo abrir esta imagen: prueba con un PNG.", "This image could not be opened: try a PNG."));
    };
    let (w, h, pixels) = picture.pixels();
    let alpha = pixels.get((h / 2 * w + w / 2) * 4 + 3).copied().unwrap_or(255);
    (alpha >= 128).then(|| {
        tr("El centro de esta imagen no es transparente: tapa la cámara.", "The center of this image is not transparent: it covers the camera.")
    })
}

fn color_input(state: &Entity<InputState>, cx: &App) -> Div {
    let valid = parse_hex_color(&state.read(cx).value());
    h_flex()
        .gap_2()
        .child(super::color::ColorSwatch::new(state, 28.))
        .child(Input::new(state))
        .when(valid.is_none(), |el| el.child(div().text_xs().text_color(palette::warn()).child(tr("Usa #RRGGBB", "Use #RRGGBB"))))
}

fn color_row(label: &'static str, state: &Entity<InputState>, cx: &App) -> Div {
    row(label, color_input(state, cx), cx)
}

fn row(label: &'static str, control: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(96.)).flex_none().text_sm().text_color(cx.theme().muted_foreground).child(label))
        .child(div().flex_1().min_w_0().child(control))
}

impl Render for SourceEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let opacity = self.opacity.read(cx).value().start();
        let id = self.source_id;
        // Una sola copia de la fuente por render (la ventana puede rehacer este
        // diálogo con cada frame del preview).
        let main = self.main.upgrade();
        let current = main.as_ref().and_then(|main| main.read(cx).source(id));
        // Tamaño original y recorte actual, para orientar al usuario.
        let native = main.as_ref().and_then(|main| main.read(cx).engine.native_size(id));
        let crop = current.as_ref().map(|s| s.crop).unwrap_or_default();
        let cropped = !crop.is_empty();
        let crop_hint = match native {
            Some(n) => {
                let (vw, vh) = crop.visible(n);
                format!("Original {:.0}×{:.0} · visible {vw:.0}×{vh:.0}", n.0, n.1)
            }
            None => tr("Esperando la primera imagen de la fuente…", "Waiting for the source's first frame…").to_string(),
        };
        let kind = current.as_ref().map(|s| &s.kind);
        // La cuenta atrás tiene su propia sección (incluye tamaño y color de letra).
        let countdown = match kind {
            Some(SourceKind::Countdown(c)) if self.countdown.is_some() => Some(c),
            _ => None,
        };
        let is_countdown = countdown.is_some();
        let video = match kind {
            Some(SourceKind::Video { looping, muted, .. }) => Some((*looping, *muted)),
            _ => None,
        };
        let countdown_rows = countdown.map(|c| self.countdown_rows(c, cx)).unwrap_or_default();
        let chat_rows = match kind {
            Some(SourceKind::ChatFeed(feed)) => self.chat_rows(feed, cx),
            _ => Vec::new(),
        };
        let browser_rows = match kind {
            Some(SourceKind::Browser(b)) => self.browser_rows(b, cx),
            _ => Vec::new(),
        };
        let song_rows = match kind {
            Some(SourceKind::NowPlaying(style)) => self.song_rows(style, cx),
            _ => Vec::new(),
        };
        let widget_rows = match kind {
            Some(SourceKind::Widget(style)) => self.widget_rows(style, cx),
            _ => Vec::new(),
        };
        let goal_rows = match kind {
            Some(SourceKind::Goal(style)) => self.goal_rows(style, cx),
            Some(SourceKind::Avatar(style)) => self.avatar_rows(style, cx),
            Some(SourceKind::Spout { sender }) => self.spout_rows(sender, cx),
            _ => Vec::new(),
        };
        let alert_rows = match kind {
            Some(SourceKind::TwitchAlerts(style)) => self.alert_rows(style, cx),
            _ => Vec::new(),
        };
        let effect_rows = current.as_ref().map(|s| self.effect_rows(&s.kind, &s.effects, cx)).unwrap_or_default();
        let device_row = match kind {
            Some(SourceKind::Camera { device_id }) => {
                let rate = if cfg!(windows) { self.camera_rate_row(device_id, cx) } else { None };
                Some(v_flex().gap_2().child(self.camera_row(device_id, cx)).children(rate))
            }
            Some(SourceKind::Display { display_id, show_cursor, uuid }) => {
                Some(self.screen_row(*display_id, uuid.as_deref(), *show_cursor, cx))
            }
            _ => None,
        };
        let app: &App = cx;
        let phone_rows = match (&main, kind) {
            (Some(main), Some(SourceKind::Phone)) => super::phone_camera::properties(main, main.read(app), app),
            _ => Vec::new(),
        };
        v_flex()
            .gap_3()
            .child(row(tr("Nombre", "Name"), Input::new(&self.name), app))
            .children(device_row)
            .children(phone_rows.into_iter().map(|(label, control)| row(label, control, app)))
            .children(countdown_rows)
            .children(chat_rows)
            .children(alert_rows)
            .children(song_rows)
            .children(goal_rows)
            .children(widget_rows)
            .when_some(self.text.as_ref(), |el, text| {
                el.child(row(tr("Texto", "Text"), Input::new(text), app)).child(div().text_xs().text_color(app.theme().muted_foreground).child(tr(
                    "Se pone al día solo con {ultimo_seguidor}, {ultimo_sub}, {ultima_donacion}, {seguidores}, {subs}, {espectadores} o una meta: «Faltan {faltan_seguidores:20} seguidores». Los seguidores y los subs cuentan desde que empieza el directo.",
                    "Updates itself with {ultimo_seguidor}, {ultimo_sub}, {ultima_donacion}, {seguidores}, {subs}, {espectadores} or a goal: \"{faltan_seguidores:20} followers to go\". Followers and subs count from the start of the stream.",
                )))
            })
            .when(!is_countdown, |el| {
                el.when_some(self.font_size.as_ref(), |el, size| el.child(row(tr("Tamaño (px)", "Size (px)"), Input::new(size), app)))
                    .when_some(self.color.as_ref(), |el, color| el.child(color_row("Color", color, app)))
            })
            .when_some(self.path.as_ref(), |el, path| el.child(row(tr("Archivo", "File"), Input::new(path), app)))
            .children(browser_rows)
            .when_some(video, |el, (looping, muted)| {
                el.child(row(
                    tr("Reproducción", "Playback"),
                    h_flex()
                        .gap_4()
                        .child(Switch::new("video-loop").small().label(tr("Repetir en bucle", "Loop")).checked(looping).on_change(
                            cx.listener(move |this, on: &bool, _, cx| {
                                let on = *on;
                                this.update_video(cx, |looping, _| *looping = on);
                            }),
                        ))
                        .child(Switch::new("video-mute").small().label(tr("Silenciar audio", "Mute audio")).checked(muted).on_change(
                            cx.listener(move |this, on: &bool, _, cx| {
                                let on = *on;
                                this.update_video(cx, |_, muted| *muted = on);
                            }),
                        )),
                    app,
                ))
            })
            .child(row(
                tr("Posición", "Position"),
                h_flex().gap_2().child(Input::new(&self.rect[0]).prefix(div().text_xs().child("X"))).child(
                    Input::new(&self.rect[1]).prefix(div().text_xs().child("Y")),
                ),
                app,
            ))
            .child(row(
                tr("Tamaño", "Size"),
                h_flex().gap_2().child(Input::new(&self.rect[2]).prefix(div().text_xs().child(tr("An", "W")))).child(
                    Input::new(&self.rect[3]).prefix(div().text_xs().child(tr("Al", "H"))),
                ),
                app,
            ))
            .when_some(self.crop.as_ref(), |el, [left, top, right, bottom]| {
                let muted = app.theme().muted_foreground;
                el.child(row(
                    tr("Recorte (px)", "Crop (px)"),
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(Input::new(left).prefix(div().text_xs().child(tr("Izq", "L"))))
                                .child(Input::new(top).prefix(div().text_xs().child(tr("Arr", "T"))))
                                .child(Input::new(right).prefix(div().text_xs().child(tr("Der", "R"))))
                                .child(Input::new(bottom).prefix(div().text_xs().child(tr("Abj", "B")))),
                        )
                        .child(div().text_xs().text_color(muted).child(crop_hint))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr(
                                    "En el preview: arrastra los tiradores laterales, o ⌥ + esquina.",
                                    "In the preview: drag the side handles, or ⌥ + corner.",
                                )),
                        ),
                    app,
                ))
            })
            .child(row(
                tr("Opacidad", "Opacity"),
                h_flex()
                    .gap_3()
                    .child(div().flex_1().child(Slider::new(&self.opacity)))
                    .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", opacity * 100.))),
                app,
            ))
            .children(effect_rows)
            .child(row(
                tr("Ajuste", "Arrange"),
                h_flex()
                    .gap_2()
                    .child(Button::new("fit").small().outline().label(tr("Ajustar al lienzo", "Fit to canvas")).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.main.update(cx, |m, cx| m.fit_to_canvas(id, cx)).ok();
                            this.reload_rect(window, cx);
                        },
                    )))
                    .child(Button::new("center").small().outline().label(tr("Centrar", "Center")).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.main.update(cx, |m, cx| m.center_source(id, cx)).ok();
                            this.reload_rect(window, cx);
                        },
                    )))
                    .when(is_countdown, |el| {
                        el.child(
                            Button::new("actual-size")
                                .small()
                                .outline()
                                .label(tr("Tamaño real", "Actual size"))
                                .tooltip(tr("Caja al tamaño de la letra (1:1), sin escalar", "Box at the font size (1:1), unscaled"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.main.update(cx, |m, cx| m.countdown_actual_size(id, cx)).ok();
                                    this.reload_rect(window, cx);
                                })),
                        )
                    })
                    .when(self.crop.is_some(), |el| {
                        el.child(
                            Button::new("reset-crop")
                                .small()
                                .outline()
                                .label(tr("Quitar recorte", "Remove crop"))
                                .disabled(!cropped)
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.reset_crop(window, cx))),
                        )
                    }),
                app,
            ))
    }
}

pub fn edit_source(m: &mut MainView, id: u64, window: &mut Window, cx: &mut Context<MainView>) {
    let main = cx.entity().downgrade();
    let Some(source) = m.source(id) else { return };
    let title = format!("{} · {}", source.kind.type_label(), source.name);
    let entity = cx.new(|cx| SourceEditor::new(m, id, source, main, window, cx));
    // Cacheado: la capa de diálogos se rehace con cada frame del preview.
    let body = cx.new(|_| super::measured::Measured::new(entity));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(title.clone())
            .w(px(520.))
            .child(div().max_h(px(560.)).overflow_y_scrollbar().child(super::measured::Measured::element(&body, cx)))
            .footer(DialogFooter::new().child(DialogClose::new().trigger(|b: Button| b.primary().label(tr("Hecho", "Done")))))
    });
}

#[cfg(test)]
mod tests {
    use super::{DisplayInfo, HashMap, label_screens};

    fn display(id: u32, width: u32, height: u32) -> DisplayInfo {
        DisplayInfo { id, uuid: String::new(), width, height }
    }

    #[test]
    fn screens_take_macos_names_and_number_duplicates() {
        let displays = [display(34, 1024, 600), display(4, 1920, 1080), display(5, 1920, 1080), display(9, 800, 600)];
        let names = HashMap::from([(34, "Elgato Prompter".to_string()), (4, "DELL P2419H".into()), (5, "DELL P2419H".into())]);
        let screens = label_screens(&displays, &names, 4);
        let titles: Vec<&str> = screens.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Elgato Prompter", "DELL P2419H (1)", "DELL P2419H (2)", "Pantalla 4"]);
        assert_eq!(screens[1].detail, "1920×1080 puntos · principal");
        assert_eq!(screens[0].detail, "1024×600 puntos");
    }
}
