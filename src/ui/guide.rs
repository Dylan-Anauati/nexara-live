//! La guía de la primera vez: qué se ve, cómo suenas y dónde emites. Sale sola
//! al estrenar la app y se puede volver a abrir desde Ajustes → General.

use super::main_view::{MainView, on};
use super::simple::{Slot, row, source_menu};
use super::{AppIcon, palette, settings};
use crate::config::Platform;
use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

const STEPS: usize = 4;
/// Las que se ofrecen: el resto está en Ajustes.
const PLATFORMS: [Platform; 4] = [Platform::Twitch, Platform::YouTube, Platform::Kick, Platform::TikTok];

pub struct Guide {
    main: Entity<MainView>,
    step: usize,
    _sub: Subscription,
}

pub fn open(main: &Entity<MainView>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Guide::new(main.clone(), cx));
    let main = main.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let main = main.clone();
        // Cerrarla de cualquier forma la da por vista.
        ParentElement::child(dialog.w(px(540.)).title(tr("Prepara tu primer directo", "Set up your first stream")), view.clone())
            .on_close(move |_, _, cx| main.update(cx, |m, cx| seen(m, cx)))
    });
}

fn seen(m: &mut MainView, cx: &mut Context<MainView>) {
    if m.config.ui.guide {
        m.config.ui.guide = false;
        m.settings_changed(cx);
    }
}

impl Guide {
    pub fn new(main: Entity<MainView>, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(&main, |_, _, cx| cx.notify());
        Self { main, step: 0, _sub }
    }

    pub fn go(&mut self, step: usize, cx: &mut Context<Self>) {
        self.step = step.min(STEPS - 1);
        cx.notify();
    }

    /// La cierra y no vuelve a salir sola.
    pub fn finish(&self, window: &mut Window, cx: &mut App) {
        self.main.update(cx, |m, cx| seen(m, cx));
        window.close_dialog(cx);
    }

    fn image(&self, cx: &Context<Self>) -> Div {
        let m = self.main.read(cx);
        v_flex()
            .gap_1()
            .child(row(AppIcon::Monitor.icon(), tr("Pantalla", "Screen"), source_menu(&self.main, m, Slot::Screen), cx))
            .child(row(AppIcon::Camera.icon(), tr("Cámara", "Camera"), source_menu(&self.main, m, Slot::Camera), cx))
            .child(
                h_flex()
                    .px_3()
                    .pt_2()
                    .gap_3()
                    .child(div().flex_1().text_xs().text_color(cx.theme().muted_foreground).child(tr(
                        "¿Ya usas OBS Studio? Trae tus escenas y destinos. OBS no se toca.",
                        "Already use OBS Studio? Bring your scenes and destinations. OBS isn't changed.",
                    )))
                    .child(Button::new("guide-obs").outline().small().label(tr("Importar de OBS", "Import from OBS")).on_click({
                        let main = self.main.clone();
                        move |_, window, cx| {
                            // Al importar, la app se reinicia: la guía ya no hace falta.
                            main.update(cx, |m, cx| seen(m, cx));
                            super::backup::import_obs(&main, window, cx)
                        }
                    })),
            )
    }

    fn sound(&self, cx: &Context<Self>) -> Div {
        let m = self.main.read(cx);
        let audio = &m.config.audio;
        let choices = settings::mic_choices(&m.mics, m.default_mic.as_ref(), &audio.mic_device);
        let current = audio.mic_device.clone();
        let label = choices.iter().find(|(_, id)| *id == current).map(|(label, _)| label.clone()).unwrap_or_default();
        // NVIDIA Broadcast ya lo quita: las dos a la vez dejan la voz robótica.
        let cleaned = label.contains("NVIDIA Broadcast");
        let weak = self.main.downgrade();
        let mic = Button::new("guide-mic").outline().small().max_w_full().label(label).dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
            for (label, id) in &choices {
                let (weak, id) = (weak.clone(), id.clone());
                menu = menu.item(PopupMenuItem::new(label.clone()).checked(id == current).on_click(move |_, _, cx| {
                    weak.update(cx, |m, cx| {
                        (m.config.audio.mic_device, m.config.audio.mic_enabled) = (id.clone(), true);
                        m.audio_changed(cx);
                    })
                    .ok();
                }));
            }
            menu
        });
        let main = &self.main;
        v_flex()
            .gap_1()
            .child(row(
                Icon::new(IconName::Mic),
                tr("Micrófono", "Microphone"),
                h_flex().min_w_0().gap_2().child(div().min_w_0().child(mic)).child(
                    Switch::new("guide-mic-on").small().checked(audio.mic_enabled && !audio.mic_muted).on_change(on(main, |m, on: &bool, _, cx| {
                        m.config.audio.mic_muted = !*on;
                        m.config.audio.mic_enabled |= *on;
                        m.audio_changed(cx);
                    })),
                ),
                cx,
            ))
            .child(row(
                AppIcon::Volume.icon(),
                tr("Sonido del equipo", "Computer sound"),
                Switch::new("guide-system").small().checked(audio.system_enabled && !audio.system_muted).on_change(on(
                    main,
                    |m, on: &bool, _, cx| {
                        m.config.audio.system_muted = !*on;
                        m.config.audio.system_enabled |= *on;
                        m.audio_changed(cx);
                    },
                )),
                cx,
            ))
            .when(!cleaned, |el| {
                el.child(row(
                    Icon::default().path("midulive/audio-lines.svg"),
                    tr("Quitar el ruido", "Remove noise"),
                    Switch::new("guide-noise").small().checked(audio.noise_reduction).on_change(on(main, |m, on: &bool, _, cx| {
                        m.config.audio.noise_reduction = *on;
                        m.audio_changed(cx);
                    })),
                    cx,
                ))
            })
            .child(div().px_3().pt_2().text_xs().text_color(cx.theme().muted_foreground).child(tr(
                "Con el sonido del equipo se oyen el juego, la música y la llamada. Usa auriculares para que no haya eco.",
                "Computer sound brings the game, the music and the call. Use headphones to avoid echo.",
            )))
    }

    fn places(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let m = self.main.read(cx);
        let rows = PLATFORMS.iter().enumerate().filter_map(|(ix, platform)| {
            let dest = m.config.primary_destination(*platform)?;
            let (id, ready) = (dest.id, dest.enabled && dest.is_configured());
            let main = self.main.clone();
            Some(
                h_flex()
                    .px_3()
                    .min_h(px(34.))
                    .gap_3()
                    .child(super::platform_logo(*platform, muted))
                    .child(div().flex_1().text_sm().child(platform.label()))
                    .when(ready, |el| el.child(div().text_xs().text_color(palette::ok()).child(tr("Lista", "Ready"))))
                    .child(
                        Button::new(("guide-place", ix))
                            .outline()
                            .small()
                            .label(if ready { tr("Cambiar", "Change") } else { tr("Conectar", "Connect") })
                            .on_click(move |_, window, cx| main.update(cx, |m, cx| settings::open_destination(m, id, window, cx))),
                    ),
            )
        });
        v_flex().gap_1().children(rows).child(div().px_3().pt_2().text_xs().text_color(muted).child(tr(
            "Puedes emitir en varias a la vez. Hay más en Ajustes → Emisión.",
            "You can stream to several at once. There are more in Settings → Stream.",
        )))
    }

    fn ready(&self, cx: &Context<Self>) -> Div {
        let m = self.main.read(cx);
        let scene = m.config.active_scene();
        let places = m.config.destinations.iter().filter(|d| d.enabled && d.is_configured()).count();
        let checks = [
            (!scene.sources.is_empty(), tr("Hay algo que se ve: pantalla o cámara", "There's something to see: screen or camera")),
            (
                (m.config.audio.mic_enabled && !m.config.audio.mic_muted) || m.config.audio.system_enabled,
                tr("Hay algo que se oye: micrófono o sonido del equipo", "There's something to hear: microphone or computer sound"),
            ),
            (places > 0, tr("Hay al menos una plataforma conectada", "At least one platform is connected")),
        ];
        v_flex()
            .px_3()
            .gap_2()
            .children(checks.into_iter().map(|(ok, text)| {
                let (icon, color) = if ok { (IconName::CircleCheck, palette::ok()) } else { (IconName::CircleX, palette::warn()) };
                h_flex().gap_2().text_sm().child(Icon::new(icon).small().text_color(color)).child(text)
            }))
            .child(div().pt_2().text_xs().text_color(cx.theme().muted_foreground).child(tr(
                "Antes del primer directo, pulsa «Iniciar grabación» unos segundos y mira el vídeo: así compruebas la imagen y el sonido sin emitir. Puedes volver a esta guía en Ajustes → General.",
                "Before your first stream, press “Start recording” for a few seconds and watch the video: that checks picture and sound without going live. You can come back to this guide in Settings → General.",
            )))
    }
}

impl Render for Guide {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let (title, body) = match self.step {
            0 => (tr("¿Qué quieres mostrar?", "What do you want to show?"), self.image(cx)),
            1 => (tr("¿Qué se va a oír?", "What will be heard?"), self.sound(cx)),
            2 => (tr("¿Dónde vas a emitir?", "Where will you stream?"), self.places(cx)),
            _ => (tr("Todo listo", "All set"), self.ready(cx)),
        };
        let (step, last) = (self.step, self.step == STEPS - 1);
        v_flex()
            .debug_selector(|| "guide".into())
            .gap_4()
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_lg().font_semibold().child(title))
                    .child(div().text_xs().text_color(muted).child(trf!("Paso {} de {}", "Step {} of {}", step + 1, STEPS))),
            )
            .child(body.min_h(px(190.)))
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("guide-skip")
                            .ghost()
                            .small()
                            .when(last, |b| b.invisible())
                            .label(tr("Ahora no", "Not now"))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.finish(window, cx))),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .when(step > 0, |el| {
                                el.child(Button::new("guide-back").outline().small().label(tr("Atrás", "Back")).on_click(
                                    cx.listener(move |this, _: &ClickEvent, _, cx| this.go(step - 1, cx)),
                                ))
                            })
                            .child(
                                div().debug_selector(|| "guide-next".into()).child(
                                    Button::new("guide-next")
                                        .primary()
                                        .small()
                                        .label(if last { tr("Terminar", "Finish") } else { tr("Siguiente", "Next") })
                                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                            if last { this.finish(window, cx) } else { this.go(step + 1, cx) }
                                        })),
                                ),
                            ),
                    ),
            )
    }
}
