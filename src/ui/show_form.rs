//! Ajustes → Directo: celular, sonidos del chat, marcas, raids, clips
//! automáticos, subtítulos y jefe (ver `show`).

use super::main_view::MainView;
use super::settings::{choice, duration_label, footnote, group, row, row_stacked};
use crate::captions::{self, Model};
use crate::config::{ChatSound, Config, Expression, Platform, ShowSettings, new_id};
use crate::engine::chime;
use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, IconName, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::path::Path;

pub struct ShowForm {
    main: Entity<MainView>,
    sound: Entity<InputState>,
    /// Nombre de la expresión que se va a agregar.
    expression: Entity<InputState>,
    greeting: Entity<InputState>,
    /// Lo que falta para agregar un sonido.
    hint: Option<&'static str>,
    _subs: Vec<Subscription>,
}

/// El nombre de un sonido: lo que se escribe tras «!».
fn sound_name(text: &str) -> Option<String> {
    let name = text.trim().trim_start_matches('!').to_lowercase();
    (!name.is_empty() && !name.contains(char::is_whitespace) && name.chars().count() <= 25).then_some(name)
}

fn edit_sound(s: &mut ShowSettings, id: u64, change: impl FnOnce(&mut ChatSound)) {
    if let Some(own) = s.sounds.iter_mut().find(|own| own.id == id) {
        change(own);
    }
}

impl ShowForm {
    pub fn new(main: Entity<MainView>, show: &Entity<super::show::Show>, config: &Config, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sound = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Nombre del sonido: susto", "Sound name: scare")));
        let greeting = cx.new(|cx| InputState::new(window, cx).default_value(config.show.raid.text.clone()));
        let expression = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Nombre de la expresión: feliz", "Expression name: happy")));
        let subs = vec![
            cx.observe(&main, |_, _, cx| cx.notify()),
            cx.observe(show, |_, _, cx| cx.notify()),
            cx.subscribe(&greeting, |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let text = state.read(cx).value().trim().to_string();
                    this.change(cx, |s| s.raid.text = text);
                }
            }),
        ];
        Self { main, sound, expression, greeting, hint: None, _subs: subs }
    }

    fn change(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut ShowSettings)) {
        self.main.update(cx, |m, cx| {
            change(&mut m.config.show);
            m.settings_changed(cx);
        });
    }

    fn switch(&self, id: &'static str, value: bool, set: fn(&mut ShowSettings, bool), cx: &Context<Self>) -> Switch {
        Switch::new(id).checked(value).on_change(cx.listener(move |this, on: &bool, _, cx| {
            let on = *on;
            this.change(cx, |s| set(s, on))
        }))
    }

    /// Una lista de valores para un ajuste.
    fn pick<T: Clone + PartialEq + 'static>(
        &self,
        id: impl Into<ElementId>,
        options: Vec<(String, T)>,
        current: T,
        set: impl Fn(&mut ShowSettings, T) + Clone + 'static,
    ) -> AnyElement {
        choice(id, &self.main, options, current, false, move |m, value, cx| {
            set(&mut m.config.show, value);
            m.settings_changed(cx);
        })
    }

    /// Pide un archivo y se lo da a `done`.
    fn file(prompt: &'static str, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, String, &mut Context<Self>) + 'static) {
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(prompt.into()) };
        let paths = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| done(this, path.to_string_lossy().into_owned(), cx)).ok();
        })
        .detach();
    }

    fn add_sound(&mut self, cx: &mut Context<Self>) {
        let Some(name) = sound_name(&self.sound.read(cx).value()) else {
            self.hint = Some(tr("Escribe antes su nombre: una sola palabra.", "Type its name first: a single word."));
            return cx.notify();
        };
        self.hint = None;
        Self::file(tr("Usar sonido", "Use sound"), cx, move |this, file, cx| {
            // Lo que no se puede oír no se agrega.
            if chime::load(&file, 1.0).is_none_or(|s| s.is_empty()) {
                this.hint = Some(tr(
                    "Ese archivo no se puede reproducir: usa un MP3, WAV o M4A.",
                    "That file can't be played: use an MP3, WAV or M4A.",
                ));
                return cx.notify();
            }
            this.change(cx, |s| match s.sounds.iter_mut().find(|s| s.name == name) {
                // Con el mismo nombre, sólo cambia su sonido.
                Some(own) => own.file = file,
                None => s.sounds.push(ChatSound { id: new_id(), name, file, ..ChatSound::default() }),
            });
        });
    }

    fn sound_row(&self, sound: &ChatSound, points: bool, cx: &Context<Self>) -> AnyElement {
        let id = sound.id;
        let name = |path: &str| Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let volumes = [20u32, 40, 60, 70, 80, 100].map(|v| (format!("{v} %"), v)).to_vec();
        let percent = (sound.volume * 100.0).round() as u32;
        let mut costs = vec![(tr("Gratis", "Free").to_string(), 0u64)];
        costs.extend([50, 100, 250, 500, 1000, 5000].map(|c| (trf!("{c} puntos", "{c} points"), c)));
        let who = vec![(tr("Todos", "Everyone").to_string(), false), (tr("Mods y VIP", "Mods and VIPs").into(), true)];
        let has_image = !sound.image.is_empty();
        let detail = if has_image { format!("{} · {}", name(&sound.file), name(&sound.image)) } else { name(&sound.file) };
        let image = Button::new(("show-sound-image", id))
            .outline()
            .small()
            .label(if has_image { tr("Quitar imagen", "Remove image") } else { tr("Imagen o GIF…", "Image or GIF…") })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if has_image {
                    return this.change(cx, |s| edit_sound(s, id, |own| own.image.clear()));
                }
                Self::file(tr("Usar imagen", "Use image"), cx, move |this, path, cx| {
                    this.change(cx, |s| edit_sound(s, id, |own| own.image = path));
                });
            }));
        let top = h_flex()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(format!("!{}", sound.name)))
                    .child(footnote(detail, cx).px_0().truncate()),
            )
            .child(
                Button::new(("show-sound-try", id)).outline().small().icon(super::AppIcon::Play.icon()).tooltip(tr("Probar", "Try it")).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.main.read(cx).show.clone().update(cx, |s, cx| s.play_sound(id, cx));
                    }),
                ),
            )
            .child(
                Button::new(("show-sound-drop", id)).ghost().small().icon(IconName::Close).tooltip(tr("Quitar", "Remove")).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.change(cx, |s| s.sounds.retain(|s| s.id != id))),
                ),
            );
        let bottom = h_flex()
            .gap_2()
            .flex_wrap()
            .child(self.pick(("show-sound-volume", id), volumes, percent, move |s, v| {
                edit_sound(s, id, |own| own.volume = v as f32 / 100.0)
            }))
            .child(self.pick(("show-sound-who", id), who, sound.trusted, move |s, v| edit_sound(s, id, |own| own.trusted = v)))
            // Sin los puntos del bot no habría con qué pagar.
            .when(points || sound.cost > 0, |el| {
                el.child(self.pick(("show-sound-cost", id), costs, sound.cost, move |s, v| edit_sound(s, id, |own| own.cost = v)))
            })
            .child(image);
        v_flex().px_4().py_3().gap_2().child(top).child(bottom).into_any_element()
    }

    fn sounds_group(&self, s: &ShowSettings, points: bool, cx: &Context<Self>) -> Div {
        let mut rows = vec![row(
            tr("Dejar que el chat los active", "Let the chat trigger them"),
            Some(tr("Escribiendo «!» y el nombre.", "By typing “!” and the name.")),
            self.switch("show-sounds", s.sounds_on, |s, on| s.sounds_on = on, cx),
            cx,
        )];
        if s.sounds_on {
            let label = |n: u32| if n == 0 { tr("Nada", "Nothing").to_string() } else { duration_label(n) };
            let rests = [0u32, 5, 8, 15, 30, 60, 120, 300].map(|n| (label(n), n)).to_vec();
            rows.push(row(
                tr("Descanso de cada sonido", "Rest for each sound"),
                Some(tr("Lo que tarda en poder sonar otra vez.", "How long before it can play again.")),
                self.pick("show-sound-rest", rests, s.sound_rest, |s, v| s.sound_rest = v),
                cx,
            ));
        }
        rows.extend(s.sounds.iter().map(|sound| self.sound_row(sound, points, cx)));
        let add = Button::new("show-sound-add")
            .outline()
            .small()
            .icon(IconName::Plus)
            .label(tr("Elegir sonido…", "Choose sound…"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_sound(cx)));
        rows.push(
            h_flex()
                .px_4()
                .py_3()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&self.sound).small()))
                .child(add)
                .into_any_element(),
        );
        let note = self.hint.unwrap_or(tr(
            "Para ver la imagen, agrega la fuente «GIF de los sonidos» a la escena. También pueden ser un canje de puntos de Twitch o un atajo.",
            "To see the image, add the “Sound GIFs” source to the scene. They can also be a Twitch channel points reward or a shortcut.",
        ));
        group(tr("Sonidos del chat", "Chat sounds"), rows, cx).child(footnote(note, cx))
    }

    fn add_expression(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.expression.read(cx).value().trim().chars().take(30).collect::<String>();
        if name.is_empty() {
            return;
        }
        self.expression.update(cx, |input, cx| input.set_value("", window, cx));
        self.change(cx, |s| {
            if !s.expressions.iter().any(|e| e.name.to_lowercase() == name.to_lowercase()) {
                s.expressions.push(Expression { id: new_id(), name, ..Expression::default() });
            }
        });
    }

    fn expression_row(&self, expression: &Expression, hotkeys: &[crate::vtube_studio::Hotkey], vts: bool, on: bool, cx: &Context<Self>) -> AnyElement {
        let id = expression.id;
        let edit = move |s: &mut ShowSettings, change: &dyn Fn(&mut Expression)| {
            if let Some(own) = s.expressions.iter_mut().find(|e| e.id == id) {
                change(own);
            }
        };
        let label = |n: u32| if n == 0 { tr("Hasta lanzarla otra vez", "Until triggered again").to_string() } else { duration_label(n) };
        let times = [0u32, 3, 5, 10, 30, 60].map(|n| (label(n), n)).to_vec();
        let top = h_flex()
            .gap_3()
            .child(div().flex_1().min_w_0().text_sm().truncate().child(expression.name.clone()))
            .child(
                Button::new(("show-expression-try", id))
                    .outline()
                    .small()
                    .selected(on)
                    .label(if on { tr("Quitar", "Remove it") } else { tr("Probar", "Try it") })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.main.update(cx, |m, cx| m.toggle_expression(id, cx));
                    })),
            )
            .child(
                Button::new(("show-expression-drop", id)).ghost().small().icon(IconName::Close).tooltip(tr("Quitar", "Remove")).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.change(cx, |s| s.expressions.retain(|e| e.id != id))),
                ),
            );
        let mut bottom = h_flex().gap_2().flex_wrap().child(self.pick(("show-expression-secs", id), times, expression.secs, move |s, v| {
            edit(s, &|e| e.secs = v)
        }));
        if vts {
            let mut options = vec![(tr("Sin atajo de VTube Studio", "No VTube Studio hotkey").to_string(), (String::new(), String::new(), false))];
            options.extend(hotkeys.iter().map(|h| (h.name.clone(), (h.id.clone(), h.name.clone(), h.toggle))));
            let current = (expression.vts_hotkey.clone(), expression.vts_name.clone(), expression.vts_toggle);
            if !current.0.is_empty() && !hotkeys.iter().any(|h| h.id == current.0) {
                options.push((current.1.clone(), current.clone()));
            }
            bottom = bottom.child(self.pick(("show-expression-vts", id), options, current, move |s, (hotkey, name, toggle)| {
                edit(s, &|e| {
                    e.vts_hotkey.clone_from(&hotkey);
                    e.vts_name.clone_from(&name);
                    e.vts_toggle = toggle;
                })
            }));
        }
        v_flex().px_4().py_3().gap_2().child(top).child(bottom).into_any_element()
    }

    fn vtuber_group(&self, s: &ShowSettings, cx: &Context<Self>) -> Div {
        use crate::vtube_studio::Status;
        let m = self.main.read(cx);
        let (status, hotkeys) = m.vtube_studio.as_ref().map(|(_, v)| (v.status(), v.hotkeys())).unwrap_or_default();
        let on_now = m.engine.expression();
        let vts = s.vtube_studio.enabled;
        let mut rows = vec![row(
            tr("Conectar con VTube Studio", "Connect to VTube Studio"),
            Some(tr(
                "Para lanzar sus expresiones y animaciones desde aquí. En VTube Studio: Ajustes → activa «Start API». La primera vez acepta el aviso que sale allí.",
                "To trigger its expressions and animations from here. In VTube Studio: Settings → turn on “Start API”. The first time, accept the prompt it shows.",
            )),
            self.switch("show-vts", vts, |s, on| s.vtube_studio.enabled = on, cx),
            cx,
        )];
        if vts {
            let text = match status {
                Status::Ready => trf!("Conectado · {} atajos en el modelo", "Connected · {} hotkeys in the model", hotkeys.len()),
                Status::Asking => tr("Acepta el aviso que sale en VTube Studio.", "Accept the prompt shown in VTube Studio.").into(),
                Status::Denied => tr("Se dijo que no en VTube Studio.", "Access was denied in VTube Studio.").into(),
                Status::Closed | Status::Off => {
                    tr("VTube Studio no está abierto o tiene la API apagada.", "VTube Studio isn't open or its API is off.").into()
                }
            };
            let retry = (status == Status::Denied).then(|| {
                Button::new("show-vts-retry").outline().small().label(tr("Pedir permiso otra vez", "Ask again")).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        if let Some((_, vts)) = &this.main.read(cx).vtube_studio {
                            vts.retry();
                        }
                    },
                ))
            });
            rows.push(row(tr("Estado", "Status"), None, h_flex().gap_2().child(div().text_sm().child(text)).children(retry), cx));
        }
        rows.extend(s.expressions.iter().map(|e| self.expression_row(e, &hotkeys, vts, on_now == Some(e.id), cx)));
        let add = Button::new("show-expression-add")
            .outline()
            .small()
            .icon(IconName::Plus)
            .label(tr("Agregar expresión", "Add expression"))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.add_expression(window, cx)));
        rows.push(
            h_flex()
                .px_4()
                .py_3()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&self.expression).small()))
                .child(add)
                .into_any_element(),
        );
        group(tr("Vtuber: expresiones", "Vtuber: expressions"), rows, cx).child(footnote(
            tr(
                "Cada expresión se lanza con un atajo (Ajustes → General), desde el celular o con un canje de puntos de Twitch. En el PNGtuber elige sus imágenes para cada una.",
                "Each expression is triggered with a shortcut (Settings → General), from the phone or with a Twitch channel points reward. In the PNGtuber, choose its images for each one.",
            ),
            cx,
        ))
    }

    fn marks_group(&self, s: &ShowSettings, cx: &Context<Self>) -> Div {
        let label = |n: u32| if n == 0 { tr("Nada", "Nothing").to_string() } else { duration_label(n) };
        let backs = [0u32, 5, 10, 20, 30, 60].map(|n| (label(n), n)).to_vec();
        let rows = [
            row(
                tr("Restar al marcar", "Go back when marking"),
                Some(tr("Cuando pulsas, lo bueno ya ha pasado.", "By the time you press, the good part is over.")),
                self.pick("show-mark-back", backs, s.mark_back, |s, v| s.mark_back = v),
                cx,
            ),
            row(
                tr("Órdenes de los moderadores", "Moderator commands"),
                Some(tr("«!marca» y un nombre guarda el momento; «!ruleta» gira la ruleta.", "“!mark” and a name saves the moment; “!wheel” spins the wheel.")),
                self.switch("show-mods", s.mods, |s, on| s.mods = on, cx),
                cx,
            ),
        ];
        group(tr("Marcas", "Marks"), rows, cx).child(footnote(
            tr(
                "Con el botón «Marcar este momento» del panel Controles o un atajo. Las del directo salen en su resumen; las de la grabación, en un archivo de texto junto al vídeo. Si emites en Twitch, también se marca allí.",
                "With the “Mark this moment” button in the Controls panel or a shortcut. Stream marks show up in its summary; recording marks, in a text file next to the video. If you stream on Twitch, it's marked there too.",
            ),
            cx,
        ))
    }

    fn raid_group(&self, s: &ShowSettings, scenes: Vec<(String, Option<u64>)>, cx: &Context<Self>) -> Div {
        let raid = &s.raid;
        let mut options = vec![(tr("No cambiar", "Don't change").to_string(), None)];
        options.extend(scenes);
        let mut rows = vec![row(
            tr("Cambiar a la escena", "Change to the scene"),
            Some(tr(
                "Luego vuelve sola a la de antes, salvo que cambies tú. No funciona en modo estudio.",
                "Then it goes back by itself, unless you change it. Doesn't work in studio mode.",
            )),
            self.pick("show-raid-scene", options, raid.scene, |s, v| s.raid.scene = v),
            cx,
        )];
        if raid.scene.is_some() {
            let times = [10u32, 15, 20, 30, 60].map(|n| (duration_label(n), n)).to_vec();
            rows.push(row(tr("Volver a los", "Go back after"), None, self.pick("show-raid-secs", times, raid.secs, |s, v| s.raid.secs = v), cx));
        }
        rows.push(row(
            tr("Saludar en el chat", "Greet in the chat"),
            None,
            self.switch("show-raid-greet", raid.greet, |s, on| s.raid.greet = on, cx),
            cx,
        ));
        if raid.greet {
            rows.push(row_stacked(
                tr("Mensaje", "Message"),
                Some(tr(
                    "{nombre} es quien hace la raid y {espectadores}, cuántos vienen.",
                    "{nombre} is who raids and {espectadores}, how many come.",
                )),
                Input::new(&self.greeting).small(),
                cx,
            ));
        }
        rows.push(row(
            tr("Recomendar su canal en Twitch", "Give a Twitch shoutout"),
            Some(tr("El anuncio oficial, con su botón de seguir.", "The official one, with its follow button.")),
            self.switch("show-raid-shoutout", raid.shoutout, |s, on| s.raid.shoutout = on, cx),
            cx,
        ));
        let label = |n: u32| if n == 1 { tr("Cualquiera", "Any").to_string() } else { trf!("Desde {n}", "From {n}") };
        let least = [1u32, 2, 5, 10, 20, 50].map(|n| (label(n), n)).to_vec();
        rows.push(row(
            tr("Espectadores mínimos", "Minimum viewers"),
            None,
            self.pick("show-raid-min", least, raid.min, |s, v| s.raid.min = v),
            cx,
        ));
        rows.push(row(
            tr("Ver cómo queda", "See how it looks"),
            Some(tr(
                "Si el saludo está activado, se escribe de verdad en tu chat de Twitch.",
                "If the greeting is on, it's really written in your Twitch chat.",
            )),
            Button::new("show-raid-try")
                .outline()
                .small()
                .disabled(raid.scene.is_none() && !raid.greet)
                .label(tr("Probar", "Try it"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    let show = this.main.read(cx).show.clone();
                    show.update(cx, |s, cx| s.raid(Platform::Twitch, "NEXARA", 25, true, cx));
                })),
            cx,
        ));
        group(tr("Cuando llega una raid", "When a raid arrives"), rows, cx)
    }

    fn clips_group(&self, s: &ShowSettings, replay_on: bool, cx: &Context<Self>) -> Div {
        let clips = &s.clips;
        let mut rows = vec![
            row(
                tr("Cuando gritas", "When you shout"),
                Some(tr("Aprende cómo hablas en los primeros 15 segundos.", "It learns how you talk in the first 15 seconds.")),
                self.switch("show-clip-shout", clips.shout, |s, on| s.clips.shout = on, cx),
                cx,
            ),
            row(
                tr("Cuando el chat se dispara", "When the chat goes wild"),
                Some(tr("Muchos más mensajes de golpe que de costumbre.", "Many more messages at once than usual.")),
                self.switch("show-clip-burst", clips.burst, |s, on| s.clips.burst = on, cx),
                cx,
            ),
        ];
        if clips.shout {
            let margins = vec![
                (tr("Sólo gritos fuertes", "Only loud shouts").to_string(), 12u32),
                ("Normal".into(), 9),
                (tr("Muy sensible", "Very sensitive").into(), 6),
            ];
            rows.push(row(
                tr("Sensibilidad", "Sensitivity"),
                None,
                self.pick("show-clip-margin", margins, clips.margin.round() as u32, |s, v| s.clips.margin = v as f32),
                cx,
            ));
        }
        if clips.shout || clips.burst {
            rows.push(row(
                tr("Guardar el vídeo en este equipo", "Save the video on this PC"),
                (!replay_on).then(|| tr("Activa antes la repetición en Ajustes → Grabación.", "Turn on replays first in Settings → Recording.")),
                self.switch("show-clip-replay", clips.replay, |s, on| s.clips.replay = on, cx),
                cx,
            ));
            rows.push(row(
                tr("Crear también un clip en Twitch", "Also create a Twitch clip"),
                Some(tr("Se publica en tu canal.", "It's published on your channel.")),
                self.switch("show-clip-twitch", clips.twitch, |s, on| s.clips.twitch = on, cx),
                cx,
            ));
        }
        group(tr("Clips automáticos", "Automatic clips"), rows, cx).child(footnote(
            tr(
                "Espera 8 segundos para no cortar la reacción y deja una marca. Como mucho, uno cada minuto y medio.",
                "Waits 8 seconds so the reaction isn't cut off, and leaves a mark. At most one every minute and a half.",
            ),
            cx,
        ))
    }

    fn captions_group(&self, s: &ShowSettings, cx: &Context<Self>) -> Div {
        let show = self.main.read(cx).show.read(cx);
        let model = s.caption_model;
        let supported = captions::supported();
        let languages =
            vec![("Español".to_string(), "es".to_string()), ("English".into(), "en".into()), ("Português".into(), "pt".into())];
        let models = Model::ALL.map(|m| (m.label().to_string(), m)).to_vec();
        let state = match show.download_percent() {
            Some(percent) => footnote(trf!("Descargando… {percent} %", "Downloading… {percent}%"), cx).into_any_element(),
            None if model.is_here() => footnote(tr("Listo", "Ready"), cx).into_any_element(),
            None => Button::new("show-captions-get")
                .outline()
                .small()
                .disabled(!supported)
                .label(trf!("Descargar ({} MB)", "Download ({} MB)", model.megabytes()))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.main.read(cx).show.clone().update(cx, |s, cx| s.download(model, cx));
                }))
                .into_any_element(),
        };
        let rows = [
            row(
                tr("Idioma en el que hablas", "Language you speak"),
                None,
                self.pick("show-captions-language", languages, s.caption_language.clone(), |s, v| s.caption_language = v),
                cx,
            ),
            row(
                tr("Precisión", "Accuracy"),
                Some(tr("El más preciso usa unas tres veces más procesador.", "The more accurate one uses about three times more CPU.")),
                self.pick("show-captions-model", models, model, |s, v| s.caption_model = v),
                cx,
            ),
            row(
                tr("Reconocimiento de voz", "Speech recognition"),
                Some(tr("Se descarga una sola vez.", "It's downloaded only once.")),
                state,
                cx,
            ),
        ];
        let note = if !supported {
            tr("El procesador de este equipo no puede hacer subtítulos.", "This PC's processor can't make captions.").to_string()
        } else if let Some(error) = &show.captions_error {
            error.clone()
        } else {
            tr(
                "Agrega la fuente «Subtítulos» a la escena y habla: salen solos, con un instante de retraso. Se hacen en este equipo; tu voz no se envía a ninguna parte para esto.",
                "Add the “Captions” source to the scene and talk: they show up by themselves, a moment later. They're made on this PC; your voice isn't sent anywhere for this.",
            )
            .to_string()
        };
        group(tr("Subtítulos automáticos", "Automatic captions"), rows, cx).child(footnote(note, cx))
    }

    fn boss_group(&self, s: &ShowSettings, cx: &Context<Self>) -> Div {
        let lives = [100u32, 250, 500, 1000, 2500, 5000].map(|n| (n.to_string(), n)).to_vec();
        let name = if s.boss.name.is_empty() { tr("nadie todavía", "nobody yet").to_string() } else { s.boss.name.clone() };
        let rows = [
            row(
                tr("Vida de cada jefe", "Each boss's health"),
                Some(tr(
                    "Un seguidor quita 25; una suscripción o una donación, 150; una raid, uno por persona.",
                    "A follower takes 25; a subscription or donation, 150; a raid, one per person.",
                )),
                self.pick("show-boss-life", lives, s.boss.full, |s, v| (s.boss.full, s.boss.life) = (v, v)),
                cx,
            ),
            row(
                tr("El chat también ataca", "The chat attacks too"),
                Some(tr("Un golpe por mensaje.", "One hit per message.")),
                self.switch("show-boss-chat", s.boss_chat, |s, on| s.boss_chat = on, cx),
                cx,
            ),
            row(
                trf!("Jefe actual: {name}", "Current boss: {name}"),
                None,
                Button::new("show-boss-reset").outline().small().label(tr("Empezar de nuevo", "Start over")).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.change(cx, |s| (s.boss.name, s.boss.life) = (String::new(), s.boss.full));
                        this.main.update(cx, |m, cx| m.boss_changed(cx));
                    },
                )),
                cx,
            ),
        ];
        group(tr("Jefe del directo", "Stream boss"), rows, cx).child(footnote(
            tr(
                "Quien lo derrota ocupa su puesto, y se cura cuando participa. Agrega la fuente «Jefe del directo» a la escena.",
                "Whoever beats it takes its place, and heals by taking part. Add the “Stream boss” source to the scene.",
            ),
            cx,
        ))
    }
}

impl Render for ShowForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.main.read(cx);
        let s = m.config.show.clone();
        let scenes = m.config.scenes.iter().map(|s| (s.name.clone(), Some(s.id))).collect();
        let (points, replay) = (m.config.bot.points && m.config.bot.enabled, m.config.output.replay_secs > 0);
        v_flex()
            .gap_6()
            .child(super::phone::settings_group(&self.main, m, cx))
            .child(self.sounds_group(&s, points, cx))
            .child(self.vtuber_group(&s, cx))
            .child(self.marks_group(&s, cx))
            .child(self.raid_group(&s, scenes, cx))
            .child(self.clips_group(&s, replay, cx))
            .child(self.captions_group(&s, cx))
            .child(self.boss_group(&s, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::sound_name;

    #[test]
    fn names_are_one_word() {
        assert_eq!(sound_name(" !Susto "), Some("susto".into()));
        assert_eq!((sound_name("!"), sound_name("dos palabras")), (None, None));
    }
}
