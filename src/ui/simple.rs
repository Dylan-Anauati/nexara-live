//! Modo simple: un solo panel para elegir qué se emite (pantalla, cámara,
//! micrófono y sonido del equipo). Los destinos y el botón de emisión son los
//! mismos que en el modo avanzado. Trabaja sobre la escena activa, así que se
//! puede pasar de un modo a otro sin perder nada.

use super::main_view::{MainView, on};
use super::{AppIcon, palette};
use crate::config::{Config, Feed, Scene, Source, SourceKind};
use crate::engine::devices::{DeviceInfo, DisplayInfo};
use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// Fuente que se elige con un desplegable del modo simple.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Screen,
    Camera,
}

impl Slot {
    pub fn holds(self, kind: &SourceKind) -> bool {
        match self {
            Slot::Screen => matches!(kind, SourceKind::Display { .. }),
            Slot::Camera => matches!(kind, SourceKind::Camera { .. } | SourceKind::Phone),
        }
    }

    /// La fuente de la escena que ocupa este hueco.
    pub fn find(self, scene: &Scene) -> Option<&Source> {
        scene.sources.iter().find(|s| self.holds(&s.kind))
    }

    /// Dónde se añade: la pantalla, detrás de todo salvo los fondos de color;
    /// la cámara, delante.
    pub fn insert_at(self, scene: &Scene) -> usize {
        match self {
            Slot::Screen => scene.sources.iter().take_while(|s| matches!(s.kind, SourceKind::Color { .. })).count(),
            Slot::Camera => scene.sources.len(),
        }
    }
}

/// Lo que costará emitir con los destinos activos.
#[derive(Debug, PartialEq, Eq)]
pub struct Cost {
    pub destinations: usize,
    /// Codificaciones de vídeo: una por lienzo en uso, la reciban los que la
    /// reciban, más la de YouTube si va aparte.
    pub encodes: usize,
    /// Subida total (vídeo y audio) en kbps.
    pub upload_kbps: u32,
    /// Algún destino usa Enhanced Broadcasting, que añade las suyas.
    pub enhanced: bool,
}

pub fn cost(config: &Config) -> Cost {
    let active: Vec<_> = config.destinations.iter().filter(|d| d.enabled && d.is_configured()).collect();
    let shared: Vec<Feed> = active.iter().filter(|d| !d.uses_enhanced(config)).map(|d| config.dest_feed(d)).collect();
    Cost {
        destinations: active.len(),
        encodes: Feed::ALL.iter().filter(|c| shared.contains(c)).count(),
        upload_kbps: shared.iter().map(|c| config.stream_bitrate(*c) + config.output.audio_bitrate_kbps).sum(),
        enhanced: active.len() > shared.len(),
    }
}

/// `cost` en una frase para debajo del botón de emisión.
pub fn cost_label(cost: &Cost) -> String {
    if cost.enhanced {
        return tr(
            "Enhanced Broadcasting añade codificaciones y subida",
            "Enhanced Broadcasting adds encodes and upload",
        )
        .into();
    }
    let mbps = format!("{:.1}", cost.upload_kbps as f32 / 1000.);
    match cost.encodes {
        0 => String::new(),
        1 => trf!("1 codificación · sube hasta {mbps} Mbps", "1 encode · uploads up to {mbps} Mbps"),
        n => trf!("{n} codificaciones · sube hasta {mbps} Mbps", "{n} encodes · uploads up to {mbps} Mbps"),
    }
}

fn screen_label(ix: usize, d: &DisplayInfo) -> String {
    trf!("Pantalla {} ({}×{})", "Screen {} ({}×{})", ix + 1, d.width, d.height)
}

/// Opciones del desplegable: texto, fuente que pone y si es la elegida.
fn options(slot: Slot, screens: &[DisplayInfo], cameras: &[DeviceInfo], current: Option<&SourceKind>) -> Vec<(String, SourceKind, bool)> {
    match slot {
        Slot::Screen => screens
            .iter()
            .enumerate()
            .map(|(ix, d)| {
                let uuid = (!d.uuid.is_empty()).then(|| d.uuid.clone());
                let chosen = matches!(current, Some(SourceKind::Display { display_id, .. }) if *display_id == d.id);
                (screen_label(ix, d), SourceKind::Display { display_id: d.id, show_cursor: true, uuid }, chosen)
            })
            .collect(),
        Slot::Camera => cameras
            .iter()
            .map(|c| {
                let chosen = matches!(current, Some(SourceKind::Camera { device_id }) if *device_id == c.id);
                (c.name.clone(), SourceKind::Camera { device_id: c.id.clone() }, chosen)
            })
            .chain(std::iter::once((tr("Celular", "Phone").into(), SourceKind::Phone, current == Some(&SourceKind::Phone))))
            .collect(),
    }
}

pub(super) fn source_menu(main: &Entity<MainView>, m: &MainView, slot: Slot) -> impl IntoElement {
    let current = slot.find(m.config.active_scene()).map(|s| s.kind.clone());
    let options = options(slot, &m.screens, &m.cameras, current.as_ref());
    let label = match (&current, options.iter().find(|(_, _, chosen)| *chosen)) {
        (_, Some((label, ..))) => label.clone(),
        (Some(_), None) => tr("No conectada", "Not connected").into(),
        (None, None) => tr("Ninguna", "None").into(),
    };
    let weak = main.downgrade();
    let id = match slot {
        Slot::Screen => "simple-screen",
        Slot::Camera => "simple-camera",
    };
    let none = current.is_none();
    div().min_w_0().debug_selector(move || id.into()).child(
        Button::new(id).outline().small().max_w_full().label(label).dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
            let pick = |choice: Option<(String, SourceKind)>| {
                let weak = weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    weak.update(cx, |m, cx| {
                        m.set_slot(slot, choice.clone(), cx);
                        if matches!(choice, Some((_, SourceKind::Phone))) {
                            super::phone_camera::open(m, window, cx);
                        }
                    })
                    .ok();
                }
            };
            menu = menu.item(PopupMenuItem::new(tr("Ninguna", "None")).checked(none).on_click(pick(None)));
            for (label, kind, chosen) in &options {
                let choice = Some((label.clone(), kind.clone()));
                menu = menu.item(PopupMenuItem::new(label.clone()).checked(*chosen).on_click(pick(choice)));
            }
            menu
        }),
    )
}

pub(super) fn row(icon: Icon, name: &'static str, control: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .min_h(px(34.))
        .px_3()
        .gap_2()
        .child(icon.small().text_color(cx.theme().muted_foreground))
        .child(div().flex_none().w(px(124.)).text_sm().child(name))
        .child(h_flex().flex_1().min_w_0().justify_end().gap_2().child(control))
}

/// «Qué emitir». `mic_menu` y `mic_meter` son los del mezclador.
pub fn setup_body(main: &Entity<MainView>, m: &MainView, mic_menu: AnyElement, mic_meter: AnyElement, cx: &App) -> AnyElement {
    let audio = &m.config.audio;
    let mic_on = audio.mic_enabled && !audio.mic_muted;
    let system_on = audio.system_enabled && !audio.system_muted;
    let empty = m.config.active_scene().sources.is_empty();
    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .when(empty, |el| {
            el.child(
                div().px_3().pb_1().text_xs().text_color(palette::warn()).child(tr(
                    "Elige una pantalla o una cámara para empezar",
                    "Choose a screen or a camera to start",
                )),
            )
        })
        .child(row(AppIcon::Monitor.icon(), tr("Pantalla", "Screen"), source_menu(main, m, Slot::Screen), cx))
        .child(row(AppIcon::Camera.icon(), tr("Cámara", "Camera"), source_menu(main, m, Slot::Camera), cx))
        .when(Slot::Camera.find(m.config.active_scene()).is_some_and(|s| s.kind == SourceKind::Phone), |el| {
            el.child(
                h_flex()
                    .px_3()
                    .pb_1()
                    .gap_2()
                    .justify_end()
                    .child(super::phone_camera::label(m.engine.phone().status(), cx))
                    .child(
                        Button::new("simple-phone-code")
                            .ghost()
                            .xsmall()
                            .label(tr("Ver el código", "Show the code"))
                            .on_click(on(main, |m, _: &ClickEvent, window, cx| super::phone_camera::open(m, window, cx))),
                    ),
            )
        })
        .when(m.camera_silent, |el| {
            el.child(div().px_3().pb_1().text_xs().text_color(palette::warn()).child(tr(
                "La cámara no da imagen: puede estar en uso en otro programa",
                "The camera gives no image: another app may be using it",
            )))
        })
        .child(row(
            Icon::new(IconName::Mic),
            tr("Micrófono", "Microphone"),
            h_flex().min_w_0().gap_2().child(div().min_w_0().child(mic_menu)).child(
                div().flex_none().debug_selector(|| "simple-mic".into()).child(
                    Switch::new("simple-mic").small().checked(mic_on).on_change(on(main, |m, on: &bool, _, cx| {
                        m.config.audio.mic_muted = !*on;
                        m.config.audio.mic_enabled |= *on;
                        m.audio_changed(cx);
                    })),
                ),
            ),
            cx,
        ))
        .child(div().px_3().pb_1().child(mic_meter))
        .child(row(
            AppIcon::Volume.icon(),
            tr("Sonido del equipo", "Computer sound"),
            div().debug_selector(|| "simple-system".into()).child(
                Switch::new("simple-system").small().checked(system_on).on_change(on(main, |m, on: &bool, _, cx| {
                    m.config.audio.system_muted = !*on;
                    m.config.audio.system_enabled |= *on;
                    m.audio_changed(cx);
                })),
            ),
            cx,
        ))
        .child(row(
            AppIcon::Smartphone.icon(),
            tr("Versión vertical", "Vertical version"),
            h_flex()
                .gap_2()
                .child(
                    div().text_xs().text_color(cx.theme().muted_foreground).child(tr("TikTok, Instagram", "TikTok, Instagram")),
                )
                .child(
                    Switch::new("simple-vertical")
                        .small()
                        .checked(m.config.vertical.enabled)
                        // Como en Ajustes: el lienzo no se cambia en pleno directo.
                        .disabled(m.is_live())
                        .on_change(on(main, |m, on: &bool, _, cx| m.set_vertical_enabled(*on, cx))),
                ),
            cx,
        ))
        .when(cfg!(windows), |el| {
            el.child(row(
                Icon::new(IconName::EyeOff),
                tr("Ocultar esta app", "Hide this app"),
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr("No sale en ninguna captura", "Left out of every capture")),
                    )
                    .child(
                        div().flex_none().debug_selector(|| "simple-hide".into()).child(
                            Switch::new("simple-hide")
                                .small()
                                .checked(m.config.ui.hide_window)
                                .on_change(on(main, |m, on: &bool, _, cx| m.set_hide_window(*on, cx))),
                        ),
                    ),
                cx,
            ))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Cost, Slot, cost};
    use crate::config::{Config, Destination, Feed, Platform, Scene, Source, SourceKind};

    fn ready(platform: Platform) -> Destination {
        let mut dest = Destination::new(platform);
        dest.server = "rtmp://127.0.0.1/live".into();
        dest.key = "k".into();
        dest.enabled = true;
        dest
    }

    #[test]
    fn several_horizontal_destinations_share_one_encode() {
        let mut config = Config { destinations: vec![ready(Platform::YouTube), ready(Platform::Twitch), ready(Platform::Kick)], ..Config::default() };
        let each = config.stream_bitrate(Feed::Main) + config.output.audio_bitrate_kbps;
        assert_eq!(cost(&config), Cost { destinations: 3, encodes: 1, upload_kbps: each * 3, enhanced: false });
        // Uno sin clave o apagado no cuenta.
        config.destinations[1].key.clear();
        config.destinations[2].enabled = false;
        assert_eq!(cost(&config), Cost { destinations: 1, encodes: 1, upload_kbps: each, enhanced: false });
    }

    #[test]
    fn separate_youtube_adds_a_second_encode() {
        let mut config = Config { destinations: vec![ready(Platform::YouTube), ready(Platform::Twitch), ready(Platform::Kick)], ..Config::default() };
        config.output.youtube_separate = true;
        let audio = config.output.audio_bitrate_kbps;
        let upload = config.stream_bitrate(Feed::Main) * 2 + config.stream_bitrate(Feed::YouTube) + audio * 3;
        assert_eq!(cost(&config), Cost { destinations: 3, encodes: 2, upload_kbps: upload, enhanced: false });
    }

    #[test]
    fn the_vertical_canvas_adds_a_second_encode() {
        let mut config = Config { destinations: vec![ready(Platform::YouTube), ready(Platform::TikTok), ready(Platform::Instagram)], ..Config::default() };
        assert_eq!(cost(&config).encodes, 1, "sin lienzo vertical todos reciben el principal");
        config.vertical.enabled = true;
        assert_eq!(cost(&config).encodes, 2);
    }

    #[test]
    fn enhanced_broadcasting_is_reported_apart() {
        let mut config = Config { destinations: vec![ready(Platform::YouTube), ready(Platform::Twitch)], ..Config::default() };
        config.destinations[1].enhanced = true;
        let cost = cost(&config);
        assert!(cost.enhanced);
        assert_eq!((cost.destinations, cost.encodes), (2, 1));
    }

    #[test]
    fn the_screen_goes_behind_and_the_camera_in_front() {
        let mut scene = Scene::new("s");
        let canvas = (1920, 1080);
        scene.sources.push(Source::new("fondo", SourceKind::Color { rgb: 0 }, canvas));
        scene.sources.push(Source::new("texto", SourceKind::Text { text: "a".into(), size: 10., rgb: 0 }, canvas));
        assert_eq!(Slot::Screen.insert_at(&scene), 1);
        assert_eq!(Slot::Camera.insert_at(&scene), 2);
        assert!(Slot::Screen.find(&scene).is_none());
    }
}
