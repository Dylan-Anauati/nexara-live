//! Ajustes → Alertas: todo lo que se puede cambiar de las alertas del directo,
//! con una vista previa dibujada por el mismo código que las pinta en él. La
//! configuración es una sola (`Config::alerts`) para todas las escenas.

use super::activity::{Entry, Kind};
use super::chat::activity_alert;
use super::parse_hex_color;
use super::main_view::{MainView, on};
use super::settings::{choice, footnote, group, row, row_stacked};
use super::palette;
use crate::config::{AlertBadge, AlertEntrance, AlertRead, AlertShape, AlertSound, CountdownFont, Platform, TwitchAlertEvent, TwitchAlertStyle};
use crate::i18n::tr;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::sync::Arc;

/// Sitio de la tarjeta en la vista previa.
const PREVIEW: (f32, f32) = (540., 150.);

/// Campos de texto de un tipo de alerta.
struct LookInputs {
    title: Entity<InputState>,
    text: Entity<InputState>,
    icon: Entity<InputState>,
    rgb: Entity<InputState>,
}

struct Preview {
    event: TwitchAlertEvent,
    style: TwitchAlertStyle,
    image: Option<(Arc<RenderImage>, (f32, f32))>,
}

pub struct AlertsView {
    main: Entity<MainView>,
    /// El tipo que se está editando.
    event: TwitchAlertEvent,
    looks: Vec<LookInputs>,
    size: Entity<InputState>,
    radius: Entity<InputState>,
    picture: Entity<InputState>,
    muted: Entity<InputState>,
    /// Voces del equipo: su identificador y su nombre.
    voices: Vec<(String, String)>,
    rgb: Entity<InputState>,
    bg_rgb: Entity<InputState>,
    duration: Entity<InputState>,
    bg_opacity: Entity<SliderState>,
    volume: Entity<SliderState>,
    preview: Option<Preview>,
    /// Lo que había antes de elegir un estilo, para volver.
    before: Option<TwitchAlertStyle>,
    _subs: Vec<Subscription>,
}

fn event_label(event: TwitchAlertEvent) -> &'static str {
    match event {
        TwitchAlertEvent::Follow => tr("Seguidores", "Followers"),
        TwitchAlertEvent::Subscription => tr("Suscripciones", "Subscriptions"),
        TwitchAlertEvent::Resubscription => tr("Renovaciones", "Renewals"),
        TwitchAlertEvent::Gift => tr("Regalos", "Gifts"),
        TwitchAlertEvent::Bits => "Bits",
        TwitchAlertEvent::SuperChat => "Super Chat",
        TwitchAlertEvent::Kicks => "Kicks",
        TwitchAlertEvent::Money => tr("Donaciones", "Donations"),
        TwitchAlertEvent::Raid => "Raids",
    }
}

/// Aviso de ejemplo para la vista previa y las pruebas.
pub fn sample(event: TwitchAlertEvent) -> Entry {
    let (platform, kind, who, what, note) = match event {
        TwitchAlertEvent::Follow => (Platform::Twitch, Kind::Follow, "Lucía", tr("Nuevo seguidor", "New follower"), ""),
        TwitchAlertEvent::Subscription => {
            (Platform::Twitch, Kind::Subscription, "Mateo", tr("Suscripción de nivel 1", "Tier 1 subscription"), "")
        }
        TwitchAlertEvent::Resubscription => (
            Platform::Kick,
            Kind::Resubscription,
            "Julián",
            tr("Suscripción · 3 meses", "Subscription · 3 months"),
            tr("¡Gran directo!", "Great stream!"),
        ),
        TwitchAlertEvent::Gift => (Platform::Kick, Kind::Gift, "Sofía", tr("Regala 5 suscripciones", "Gifts 5 subscriptions"), ""),
        TwitchAlertEvent::Bits => (Platform::Twitch, Kind::Money, "Camila", "100 bits", tr("¡Buen clutch!", "Nice clutch!")),
        TwitchAlertEvent::Kicks => (Platform::Kick, Kind::Money, "Diego", "50 Kicks · Hype", tr("¡Vamos!", "Let's go!")),
        TwitchAlertEvent::Money => (Platform::Custom, Kind::Money, "Elena", "5.00 USD", tr("¡Por el ace!", "For the ace!")),
        TwitchAlertEvent::SuperChat => (
            Platform::YouTube,
            Kind::Money,
            "Bruno",
            "Super Chat · 5 US$",
            tr("¡Saludos desde Montevideo!", "Greetings from Montevideo!"),
        ),
        TwitchAlertEvent::Raid => (Platform::Twitch, Kind::Raid, "Valentina", tr("Raid con 25 espectadores", "Raid with 25 viewers"), ""),
    };
    Entry { platform, kind, who: who.into(), what: what.into(), note: note.into(), count: 1, money: None }
}

impl AlertsView {
    /// `style`: el de `Config::alerts` (Ajustes se abre con `MainView` en plena actualización).
    pub fn new(main: Entity<MainView>, style: TwitchAlertStyle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = vec![cx.observe(&main, |_, _, cx| cx.notify())];
        let mut field = |value: String,
                         placeholder: &'static str,
                         set: Box<dyn Fn(&mut TwitchAlertStyle, &str)>,
                         cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder));
            subs.push(cx.subscribe(&state, move |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let value = state.read(cx).value().trim().to_string();
                    this.main.update(cx, |m, cx| m.edit_alerts(|style| set(style, &value), cx));
                }
            }));
            state
        };
        let number = |range: std::ops::RangeInclusive<f32>, set: fn(&mut TwitchAlertStyle, f32)| {
            Box::new(move |style: &mut TwitchAlertStyle, text: &str| {
                if let Some(v) = text.replace(',', ".").parse().ok().filter(|v| range.contains(v)) {
                    set(style, v);
                }
            })
        };
        let looks = TwitchAlertEvent::KINDS
            .into_iter()
            .map(|event| {
                let look = style.look(event).clone();
                LookInputs {
                    title: field(look.title, "{nombre}", Box::new(move |s, v| s.look_mut(event).title = v.into()), cx),
                    text: field(look.text, "{detalle}", Box::new(move |s, v| s.look_mut(event).text = v.into()), cx),
                    icon: field(look.icon, "—", Box::new(move |s, v| s.look_mut(event).icon = v.into()), cx),
                    rgb: field(
                        format!("#{:06X}", look.rgb),
                        "#RRGGBB",
                        Box::new(move |s, v| {
                            if let Some(rgb) = parse_hex_color(v) {
                                s.look_mut(event).rgb = rgb;
                            }
                        }),
                        cx,
                    ),
                }
            })
            .collect();
        let size = field(format!("{:.0}", style.size), "40", number(8.0..=400.0, |s, v| s.size = v), cx);
        let radius =
            field(format!("{:.0}", style.radius.unwrap_or(18.)), "18", number(0.0..=400.0, |s, v| s.radius = Some(v)), cx);
        let muted = field(
            style.muted_words.clone(),
            tr("palabra, otra palabra", "word, another word"),
            Box::new(|s, v| s.muted_words = v.into()),
            cx,
        );
        let picture =
            field(format!("{:.0}", style.picture_scale * 100.), "100", number(50.0..=300.0, |s, v| s.picture_scale = v / 100.), cx);
        let duration = field(style.duration_secs.to_string(), "8", number(2.0..=60.0, |s, v| s.duration_secs = v as u32), cx);
        let color = |set: fn(&mut TwitchAlertStyle, u32)| {
            Box::new(move |style: &mut TwitchAlertStyle, text: &str| {
                if let Some(rgb) = parse_hex_color(text) {
                    set(style, rgb);
                }
            })
        };
        let rgb = field(format!("#{:06X}", style.rgb), "#RRGGBB", color(|s, v| s.rgb = v), cx);
        let bg_rgb = field(format!("#{:06X}", style.bg_rgb), "#RRGGBB", color(|s, v| s.bg_rgb = v), cx);
        let mut slider = |value: f32, set: fn(&mut TwitchAlertStyle, f32), cx: &mut Context<Self>| {
            let state = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.01).default_value(value));
            subs.push(cx.subscribe(&state, move |this: &mut Self, _, ev: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
                let v = v.start().clamp(0., 1.);
                this.main.update(cx, |m, cx| m.edit_alerts(|style| set(style, v), cx));
            }));
            state
        };
        let bg_opacity = slider(style.bg_opacity, |s, v| s.bg_opacity = v, cx);
        let volume = slider(style.volume, |s, v| s.volume = v, cx);
        Self {
            main,
            event: TwitchAlertEvent::Follow,
            looks,
            size,
            radius,
            picture,
            muted,
            voices: voices(),
            rgb,
            bg_rgb,
            duration,
            bg_opacity,
            volume,
            preview: None,
            before: None,
            _subs: subs,
        }
    }

    /// Vuelve a dibujar la tarjeta si algo ha cambiado.
    fn refresh_preview(&mut self, window: &mut Window, cx: &App) {
        let style = &self.main.read(cx).config.alerts;
        if self.preview.as_ref().is_some_and(|p| p.event == self.event && p.style == *style) {
            return;
        }
        let style = style.clone();
        let alert = activity_alert(&style, &sample(self.event), 0);
        let image = draw(&alert, &style);
        let old = self.preview.replace(Preview { event: self.event, style, image });
        if let Some((image, _)) = old.and_then(|p| p.image) {
            window.drop_image(image).ok();
        }
    }

    /// Cambia todo el diseño por `style`. Los campos se crean otra vez, con sus valores.
    fn set_style(&mut self, style: TwitchAlertStyle, before: Option<TwitchAlertStyle>, window: &mut Window, cx: &mut Context<Self>) {
        self.main.update(cx, |m, cx| m.edit_alerts(|s| *s = style.clone(), cx));
        if let Some((image, _)) = self.preview.take().and_then(|p| p.image) {
            window.drop_image(image).ok();
        }
        let event = self.event;
        *self = Self { event, before, ..Self::new(self.main.clone(), style, window, cx) };
        cx.notify();
    }

    /// Aplica un estilo de la app y recuerda el propio.
    fn start_from(&mut self, style: TwitchAlertStyle, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.main.read(cx).config.alerts.clone();
        let style = TwitchAlertStyle { volume: now.volume, ..style };
        if now == style {
            return;
        }
        // Al pasar de un estilo de la app a otro sin retocarlo, el propio sigue siendo el de antes.
        let untouched = [TwitchAlertStyle::tactical(), TwitchAlertStyle::everywhere()]
            .into_iter()
            .any(|preset| TwitchAlertStyle { volume: now.volume, ..preset } == now);
        let own = self.before.take().filter(|_| untouched).unwrap_or(now);
        self.set_style(style, Some(own), window, cx);
    }

    fn theme_group(&self, cx: &mut Context<Self>) -> Div {
        let theme = |id: &'static str, label: &'static str, style: fn() -> TwitchAlertStyle, cx: &mut Context<Self>| {
            div().debug_selector(move || id.into()).child(
                Button::new(id)
                    .small()
                    .outline()
                    .label(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_from(style(), window, cx))),
            )
        };
        let tactical = theme("alerts-tactical", tr("Táctico", "Tactical"), TwitchAlertStyle::tactical, cx);
        let classic = theme("alerts-classic", tr("Clásico", "Classic"), TwitchAlertStyle::everywhere, cx);
        let undo = self.before.is_some().then(|| {
            div().debug_selector(|| "alerts-undo".into()).child(
                Button::new("alerts-undo").small().outline().label(tr("Volver al mío", "Back to mine")).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        if let Some(style) = this.before.take() {
                            this.set_style(style, None, window, cx);
                        }
                    },
                )),
            )
        });
        let cx: &App = cx;
        group(
            tr("Estilo", "Style"),
            [row_stacked(
                tr("Empezar con un estilo", "Start from a style"),
                Some(tr(
                    "Cambia los textos, dibujos, colores y sonidos de todas. Después puedes retocar cada una.",
                    "Changes the texts, drawings, colors and sounds of all of them. You can tweak each one afterwards.",
                )),
                h_flex().gap_2().child(tactical).child(classic).children(undo),
                cx,
            )],
            cx,
        )
    }

    /// Elige un archivo y guarda su ruta con `set`.
    fn pick_file(&self, prompt: &'static str, set: fn(&mut TwitchAlertStyle, TwitchAlertEvent, String), cx: &mut Context<Self>) {
        let event = self.event;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let path = path.to_string_lossy().to_string();
            this.update(cx, |this, cx| this.main.update(cx, |m, cx| m.edit_alerts(|style| set(style, event, path), cx))).ok();
        })
        .detach();
    }

    fn preview_group(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.main.read(cx).config.has_alerts_source();
        let kinds = h_flex().flex_wrap().gap_2().children(TwitchAlertEvent::KINDS.into_iter().enumerate().map(|(i, event)| {
            div().debug_selector(move || format!("alert-kind-{i}")).child(
                Button::new(("alert-kind", i)).small().outline().label(event_label(event)).selected(event == self.event).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.event = event;
                        cx.notify();
                    }),
                ),
            )
        }));
        let test = Button::new("alerts-test").small().outline().label(tr("Probar", "Test")).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                let chat = this.main.read(cx).chat.clone();
                let event = this.event;
                chat.update(cx, |c, cx| c.test_alert(event, cx));
            },
        ));
        let theme = cx.theme();
        let card = match self.preview.as_ref().and_then(|p| p.image.as_ref()) {
            Some((image, (w, h))) => {
                let k = (PREVIEW.0 / w).min(PREVIEW.1 / h).min(1.);
                div().debug_selector(|| "alert-preview".into()).child(img(image.clone()).w(px(w * k)).h(px(h * k))).into_any_element()
            }
            None => div().text_xs().text_color(theme.muted_foreground).child(tr("Sin vista previa", "No preview")).into_any_element(),
        };
        v_flex()
            .gap_3()
            .child(kinds)
            .child(
                h_flex()
                    .h(px(PREVIEW.1 + 24.))
                    .justify_center()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.title_bar)
                    .child(card),
            )
            .child(h_flex().gap_3().child(test).child(footnote(
                if shown {
                    tr(
                        "La prueba suena y se ve en la ventana principal; no sale en el directo.",
                        "The test plays and shows in the main window; viewers don't get it.",
                    )
                } else {
                    tr("La prueba suena, pero no se verá hasta que actives las alertas.", "The test plays, but won't show until you turn alerts on.")
                },
                cx,
            )))
    }

    fn look_group(&self, cx: &mut Context<Self>) -> Div {
        let event = self.event;
        let index = TwitchAlertEvent::KINDS.iter().position(|e| *e == event).unwrap_or(0);
        let inputs = &self.looks[index];
        let look = self.main.read(cx).config.alerts.look(event).clone();
        let pick_image = Button::new("alert-image").small().outline().label(tr("Elegir…", "Choose…")).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.pick_file(tr("Usar imagen", "Use image"), |s, event, path| s.look_mut(event).image = path, cx);
            },
        ));
        let clear_image = Button::new("alert-image-clear").small().outline().label(tr("Quitar", "Remove")).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                this.main.update(cx, |m, cx| m.edit_alerts(|s| s.look_mut(event).image.clear(), cx));
            },
        ));
        let pick_background = Button::new("alert-background").small().outline().label(tr("Elegir…", "Choose…")).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.pick_file(tr("Usar imagen", "Use image"), |s, event, path| s.look_mut(event).background = path, cx);
            },
        ));
        let clear_background = Button::new("alert-background-clear").small().outline().label(tr("Quitar", "Remove")).on_click(
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.main.update(cx, |m, cx| m.edit_alerts(|s| s.look_mut(event).background.clear(), cx));
            }),
        );
        let pick_sound = Button::new("alert-sound-file").small().outline().label(tr("Archivo…", "File…")).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.pick_file(
                    tr("Usar sonido", "Use sound"),
                    |s, event, path| {
                        let look = s.look_mut(event);
                        (look.sound, look.sound_file) = (AlertSound::File, path);
                    },
                    cx,
                );
            },
        ));
        let sounds = AlertSound::ALL
            .into_iter()
            .filter(|s| *s != AlertSound::File || !look.sound_file.is_empty())
            .map(|s| if s == AlertSound::File { (file_name(&look.sound_file), s) } else { (s.label().to_string(), s) })
            .collect();
        let cx: &App = cx;
        let main = &self.main;
        group(
            event_label(event),
            [
                row(
                    tr("Mostrar esta alerta", "Show this alert"),
                    None,
                    Switch::new("alert-enabled").checked(look.enabled).on_change(on(main, move |m, on: &bool, _, cx| {
                        let on = *on;
                        m.edit_alerts(|s| s.look_mut(event).enabled = on, cx);
                    })),
                    cx,
                ),
                row_stacked(
                    tr("Texto principal", "Main text"),
                    None,
                    div().debug_selector(|| "alert-title".into()).child(Input::new(&inputs.title).small()),
                    cx,
                ),
                row_stacked(
                    tr("Segunda línea", "Second line"),
                    Some(tr(
                        "Puedes usar {nombre}, {detalle} y {plataforma}; se cambian por lo que corresponda.",
                        "You can use {name}, {detail} and {platform}; they are replaced with the actual values.",
                    )),
                    Input::new(&inputs.text).small(),
                    cx,
                ),
                row(
                    tr("Icono", "Icon"),
                    Some(tr("Un emoji, antes de la segunda línea.", "An emoji, before the second line.")),
                    div().w(px(80.)).child(Input::new(&inputs.icon).small()),
                    cx,
                ),
                row(tr("Color", "Color"), None, color_field(&inputs.rgb, cx), cx),
                row(
                    tr("Dibujo", "Drawing"),
                    None,
                    choice(
                        "alert-badge",
                        main,
                        AlertBadge::ALL.map(|b| (b.label().to_string(), b)).to_vec(),
                        look.badge,
                        false,
                        move |m, badge, cx| m.edit_alerts(|s| s.look_mut(event).badge = badge, cx),
                    ),
                    cx,
                ),
                row(
                    tr("Imagen", "Image"),
                    Some(tr(
                        "Sustituye al dibujo. De un GIF se usa el primer fotograma.",
                        "Replaces the drawing. GIFs use their first frame.",
                    )),
                    h_flex()
                        .gap_2()
                        .when(!look.image.is_empty(), |el| {
                            el.child(div().max_w(px(150.)).truncate().text_xs().child(file_name(&look.image))).child(clear_image)
                        })
                        .child(pick_image),
                    cx,
                ),
                row(
                    tr("Imagen de fondo", "Background image"),
                    Some(tr("Detrás del texto, a la derecha.", "Behind the text, on the right.")),
                    h_flex()
                        .gap_2()
                        .when(!look.background.is_empty(), |el| {
                            el.child(div().max_w(px(150.)).truncate().text_xs().child(file_name(&look.background)))
                                .child(clear_background)
                        })
                        .child(pick_background),
                    cx,
                ),
                row(
                    tr("Sonido", "Sound"),
                    None,
                    h_flex()
                        .gap_2()
                        .child(choice("alert-sound", main, sounds, look.sound, false, move |m, sound, cx| {
                            m.edit_alerts(|s| s.look_mut(event).sound = sound, cx);
                        }))
                        .child(pick_sound),
                    cx,
                ),
                row(
                    tr("Leer en voz alta", "Read aloud"),
                    Some(tr("Después del sonido; la alerta espera a que termine.", "After the sound; the alert waits for it to end.")),
                    choice(
                        "alert-read",
                        main,
                        AlertRead::ALL.map(|r| (r.label().to_string(), r)).to_vec(),
                        look.read,
                        false,
                        move |m, read, cx| m.edit_alerts(|s| s.look_mut(event).read = read, cx),
                    ),
                    cx,
                ),
            ],
            cx,
        )
    }

    fn voice_group(&self, cx: &App) -> Div {
        let style = &self.main.read(cx).config.alerts;
        let mut voices = vec![(tr("La de Windows", "Windows default").to_string(), String::new())];
        voices.extend(self.voices.iter().map(|(id, name)| (name.clone(), id.clone())));
        let rates = [(tr("Lenta", "Slow"), 0.8), (tr("Normal", "Normal"), 1.0), (tr("Rápida", "Fast"), 1.25), (tr("Muy rápida", "Very fast"), 1.6)];
        group(
            tr("Voz", "Voice"),
            [
                row(
                    tr("Quién lee", "Who reads"),
                    None,
                    choice("alerts-voice", &self.main, voices, style.voice.clone(), false, |m, voice, cx| {
                        m.edit_alerts(|s| s.voice = voice, cx);
                    }),
                    cx,
                ),
                row(
                    tr("Velocidad", "Speed"),
                    None,
                    choice(
                        "alerts-voice-rate",
                        &self.main,
                        rates.map(|(label, rate)| (label.to_string(), rate)).to_vec(),
                        style.voice_rate,
                        false,
                        |m, rate, cx| m.edit_alerts(|s| s.voice_rate = rate, cx),
                    ),
                    cx,
                ),
                row_stacked(
                    tr("Palabras que no se leen", "Words that are not read"),
                    Some(tr(
                        "Separadas por comas. Se siguen viendo en pantalla. Los enlaces nunca se leen.",
                        "Separated by commas. They still show on screen. Links are never read.",
                    )),
                    Input::new(&self.muted).small(),
                    cx,
                ),
            ],
            cx,
        )
    }

    fn style_group(&self, cx: &App) -> Div {
        let style = &self.main.read(cx).config.alerts;
        let main = &self.main;
        let unit = |label: &'static str| div().text_xs().text_color(cx.theme().muted_foreground).child(label);
        let number = |state: &Entity<InputState>, label| div().w(px(100.)).child(Input::new(state).small().suffix(unit(label)));
        let slider = |state: &Entity<SliderState>, value: f32| {
            h_flex()
                .w(px(220.))
                .gap_3()
                .child(div().flex_1().child(Slider::new(state)))
                .child(div().w(px(40.)).text_xs().child(trf!("{:.0} %", "{:.0}%", value * 100.)))
        };
        group(
            tr("Diseño de todas", "Design for all"),
            [
                row(
                    tr("Forma", "Shape"),
                    None,
                    choice(
                        "alerts-shape",
                        main,
                        AlertShape::ALL.map(|s| (s.label().to_string(), s)).to_vec(),
                        style.shape,
                        false,
                        |m, shape, cx| m.edit_alerts(|s| s.shape = shape, cx),
                    ),
                    cx,
                ),
                row(
                    tr("Letra", "Font"),
                    None,
                    h_flex()
                        .gap_2()
                        .child(choice(
                            "alerts-font",
                            main,
                            CountdownFont::ALL.map(|f| (f.label().to_string(), f)).to_vec(),
                            style.font,
                            false,
                            |m, font, cx| m.edit_alerts(|s| s.font = font, cx),
                        ))
                        .child(number(&self.size, "px")),
                    cx,
                ),
                row(tr("Tamaño del dibujo", "Drawing size"), None, number(&self.picture, "%"), cx),
                row(tr("Color del texto", "Text color"), None, color_field(&self.rgb, cx), cx),
                row(tr("Color del fondo", "Background color"), None, color_field(&self.bg_rgb, cx), cx),
                row(tr("Opacidad del fondo", "Background opacity"), None, slider(&self.bg_opacity, style.bg_opacity), cx),
                row(tr("Esquinas redondeadas", "Rounded corners"), None, number(&self.radius, "px"), cx),
                row(
                    tr("Entrada", "Entrance"),
                    None,
                    choice(
                        "alerts-entrance",
                        main,
                        AlertEntrance::ALL.map(|e| (e.label().to_string(), e)).to_vec(),
                        style.entrance,
                        false,
                        |m, entrance, cx| m.edit_alerts(|s| s.entrance = entrance, cx),
                    ),
                    cx,
                ),
                row(tr("Duración", "Duration"), None, number(&self.duration, "s"), cx),
                row(
                    tr("Mostrar el mensaje", "Show the message"),
                    Some(tr(
                        "Lo que escribe quien dona o se suscribe. Sale tal cual, sin filtrar.",
                        "What donors and subscribers write. It is shown as is, unfiltered.",
                    )),
                    Switch::new("alerts-message").checked(style.message).on_change(on(main, |m, on: &bool, _, cx| {
                        let on = *on;
                        m.edit_alerts(|s| s.message = on, cx);
                    })),
                    cx,
                ),
                row(tr("Volumen", "Volume"), None, slider(&self.volume, style.volume), cx),
            ],
            cx,
        )
    }
}

#[cfg(windows)]
fn voices() -> Vec<(String, String)> {
    // `gpui_kit::*` trae otro `platform`.
    crate::platform::speech::voices()
}

#[cfg(not(windows))]
fn voices() -> Vec<(String, String)> {
    Vec::new()
}

pub(super) fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |name| name.to_string_lossy().to_string())
}

/// Campo de color con su muestra.
pub(super) fn color_field(state: &Entity<InputState>, cx: &App) -> Div {
    let swatch: Option<Hsla> = parse_hex_color(&state.read(cx).value()).map(|v| rgb(v).into());
    let theme = cx.theme();
    h_flex()
        .gap_2()
        .child(
            div()
                .size(px(24.))
                .flex_none()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .when_some(swatch, |el, color| el.bg(color)),
        )
        .child(div().w(px(110.)).child(Input::new(state).small()))
}

#[cfg(windows)]
fn draw(alert: &crate::config::TwitchAlert, style: &TwitchAlertStyle) -> Option<(Arc<RenderImage>, (f32, f32))> {
    let (w, h, mut bgra) = crate::engine::compositor::alert_image(alert, style, 800.)?;
    // GPUI espera el color sin multiplicar por la opacidad.
    for pixel in bgra.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for c in &mut pixel[..3] {
                *c = (u32::from(*c) * 255 / alpha).min(255) as u8;
            }
        }
    }
    let buffer = image::RgbaImage::from_raw(w, h, bgra)?;
    Some((Arc::new(RenderImage::new([image::Frame::new(buffer)])), (w as f32, h as f32)))
}

#[cfg(not(windows))]
fn draw(_: &crate::config::TwitchAlert, _: &TwitchAlertStyle) -> Option<(Arc<RenderImage>, (f32, f32))> {
    None
}

impl Render for AlertsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_preview(window, cx);
        let shown = self.main.read(cx).config.has_alerts_source();
        let on_stream = {
            let cx: &App = cx;
            group(
                tr("En el directo", "On stream"),
                [row(
                    tr("Mostrar alertas", "Show alerts"),
                    Some(tr(
                        "En todas las escenas, para todos los destinos. Muévelas y cambia su tamaño en la vista principal, como cualquier fuente.",
                        "In every scene, for every destination. Move and resize them in the main view, like any source.",
                    )),
                    div().debug_selector(|| "alerts-show".into()).child(Switch::new("alerts-show").checked(shown).on_change(on(
                        &self.main,
                        |m, on: &bool, _, cx| m.show_alerts(*on, cx),
                    ))),
                    cx,
                )],
                cx,
            )
            .when(!shown, |el| {
                el.child(footnote(tr("Las alertas están apagadas.", "Alerts are off."), cx).text_color(palette::warn()))
            })
        };
        let theme = self.theme_group(cx);
        let preview = self.preview_group(cx);
        let look = self.look_group(cx);
        v_flex().gap_6().child(on_stream).child(theme).child(preview).child(look).child(self.voice_group(cx)).child(self.style_group(cx))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{TwitchAlertEvent, TwitchAlertStyle, activity_alert, sample};

    /// Dibuja las alertas de una configuración guardada: `ALERT_CONFIG=config.json ALERT_PNG=carpeta`.
    #[test]
    #[ignore]
    fn alerts_of_a_saved_config() {
        let text = std::fs::read_to_string(std::env::var("ALERT_CONFIG").unwrap()).unwrap();
        let style = serde_json::from_str::<crate::config::Config>(&text).unwrap().alerts;
        for (i, event) in TwitchAlertEvent::KINDS.into_iter().enumerate() {
            let look = style.look(event);
            for file in [&look.image, &look.background, &look.sound_file] {
                assert!(file.is_empty() || std::path::Path::new(file).is_file(), "{file}");
            }
            let (w, h, bgra) = crate::engine::compositor::alert_image(&activity_alert(&style, &sample(event), 0), &style, 800.).unwrap();
            platform::wic::write_png(&format!("{}/propia{i}.png", std::env::var("ALERT_PNG").unwrap()), w, h, &bgra).unwrap();
        }
    }

    /// Cada tipo se dibuja. Con `ALERT_PNG=carpeta` deja las imágenes para verlas.
    #[test]
    fn every_alert_is_drawn() {
        for (name, style) in [("clasica", TwitchAlertStyle::everywhere()), ("tactica", TwitchAlertStyle::tactical())] {
            for (i, event) in TwitchAlertEvent::KINDS.into_iter().enumerate() {
                let alert = activity_alert(&style, &sample(event), 0);
                // Cada ejemplo es del tipo que dice, y usa su propio diseño.
                assert_eq!((alert.event, alert.color), (event, style.look(event).rgb));
                if let Some(png) = style.look(event).badge.image() {
                    assert!(platform::wic::decode(png).is_ok(), "dibujo de {event:?}");
                }
                let (w, h, bgra) = crate::engine::compositor::alert_image(&alert, &style, 800.).expect("tarjeta");
                assert!(w > 100 && h > 50 && bgra.len() == (w * h * 4) as usize);
                if let Ok(dir) = std::env::var("ALERT_PNG") {
                    platform::wic::write_png(&format!("{dir}/{name}{i}.png"), w, h, &bgra).unwrap();
                }
            }
        }
    }
}
