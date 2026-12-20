//! Ajustes → Transiciones: crear, retocar, probar y borrar las transiciones
//! animadas. Lo que se ve aquí lo dibuja el mismo código que las guarda
//! (`engine::design`), en pequeño.

use super::alerts::{color_field, file_name};
use super::main_view::{MainView, on};
use super::settings::{BODY_WIDTH, footnote, group, row, row_stacked};
use super::{palette, parse_hex_color};
use crate::config::TransitionKind;
use crate::engine::animation;
use crate::engine::design::{self, DURATIONS, Design, Preview, Save, Sound, Template};
use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::sync::Arc;
use std::time::Duration;

/// Lo que se espera a que se deje de escribir o arrastrar antes de redibujar.
const PAUSE: Duration = Duration::from_millis(220);
/// Alto de la vista previa.
const PREVIEW_HEIGHT: f32 = 252.;

struct Item {
    name: String,
    /// La plantilla con la que se hizo. `None`: hecha a mano, no se puede editar.
    template: Option<Template>,
}

/// Qué se está preguntando en una fila de la lista.
enum Asking {
    Delete(String),
    Rename(String, Entity<InputState>),
}

struct Editor {
    /// La que se edita; `None` si es nueva.
    old: Option<String>,
    /// Como estaba al empezar.
    start: (String, Design),
    design: Design,
    name: Entity<InputState>,
    text: Entity<InputState>,
    names: [Entity<InputState>; 2],
    colors: [Entity<InputState>; 3],
    scale: Entity<SliderState>,
    position: Entity<SliderState>,
    duration: Entity<SliderState>,
    volume: Entity<SliderState>,
    /// Ha pedido salir con cambios sin guardar.
    leaving: bool,
    _subs: Vec<Subscription>,
}

impl Editor {
    fn changed(&self, cx: &App) -> bool {
        self.design != self.start.1 || self.name.read(cx).value().trim() != self.start.0
    }
}

pub struct TransitionsView {
    main: Entity<MainView>,
    items: Vec<Item>,
    /// La que se está viendo.
    shown: Option<String>,
    /// El estilo que se está viendo, aún sin elegir.
    tried: Option<Template>,
    asking: Option<Asking>,
    editor: Option<Editor>,
    preview: Option<(Arc<RenderImage>, Arc<Vec<f32>>)>,
    /// Dibuja la vista previa. Al empezar otra se abandona ésta.
    drawing: Option<Task<()>>,
    saving: bool,
    error: Option<String>,
    _sub: Subscription,
}

fn items() -> Vec<Item> {
    animation::list().into_iter().map(|name| Item { template: Design::read(&name).map(|d| d.template), name }).collect()
}

fn render_image(preview: &Preview) -> Option<Arc<RenderImage>> {
    let (w, h) = preview.size;
    let frames: Option<Vec<_>> = preview
        .frames
        .iter()
        .map(|pixels| {
            let buffer = image::RgbaImage::from_raw(w, h, pixels.clone())?;
            Some(image::Frame::from_parts(buffer, 0, 0, image::Delay::from_numer_denom_ms(preview.frame_ms, 1)))
        })
        .collect();
    Some(Arc::new(RenderImage::new(frames?)))
}

impl TransitionsView {
    pub fn new(main: Entity<MainView>, cx: &mut Context<Self>) -> Self {
        Self {
            _sub: cx.observe(&main, |_, _, cx| cx.notify()),
            main,
            items: items(),
            shown: None,
            tried: None,
            asking: None,
            editor: None,
            preview: None,
            drawing: None,
            saving: false,
            error: None,
        }
    }

    /// ¿Hay algo que se perdería al cerrar? Si lo hay, lo pregunta aquí mismo.
    pub fn keep_open(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = self.editor.as_ref() else { return false };
        let ask = editor.changed(cx) && !editor.leaving;
        if ask {
            self.editor.as_mut().unwrap().leaving = true;
            cx.notify();
        }
        ask
    }

    fn fail(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.error = Some(format!("{error:#}"));
        cx.notify();
    }

    // ---------- Vista previa ----------

    fn draw(&mut self, wait: Duration, work: impl FnOnce() -> anyhow::Result<Preview> + Send + 'static, cx: &mut Context<Self>) {
        self.drawing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let done = cx.background_executor().spawn(async move { work().map(|p| (render_image(&p), p.sound)) }).await;
            this.update(cx, |this, cx| {
                this.drawing = None;
                match done {
                    Ok((image, sound)) => {
                        this.error = None;
                        let old = match image {
                            Some(image) => this.preview.replace((image, Arc::new(sound))),
                            None => this.preview.take(),
                        };
                        drop_preview(old, cx);
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn draw_design(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let Some(design) = self.editor.as_ref().map(|e| e.design.clone()) else { return };
        self.draw(wait, move || design::preview(&design), cx);
    }

    fn show(&mut self, name: &str, cx: &mut Context<Self>) {
        self.shown = Some(name.to_string());
        self.tried = None;
        self.asking = None;
        let (folder, name) = (animation::folder(), name.to_string());
        self.draw(Duration::ZERO, move || design::preview_saved(&folder, &name), cx);
    }

    /// El ratón está sobre un estilo: se ve cómo es antes de elegirlo.
    fn try_style(&mut self, template: Template, cx: &mut Context<Self>) {
        if self.tried.replace(template) == Some(template) {
            return;
        }
        self.shown = None;
        // Al pasar de largo no se dibuja ninguno.
        self.draw(Duration::from_millis(150), move || design::preview(&Design::new(template)), cx);
    }

    fn clear_preview(&mut self, cx: &mut App) {
        self.tried = None;
        self.drawing = None;
        self.error = None;
        drop_preview(self.preview.take(), cx);
    }

    // ---------- Lista ----------

    /// La carpeta ha cambiado: se relee y el motor se entera.
    fn reload(&mut self, stale: &[&str], renamed: Option<(&str, &str)>, cx: &mut Context<Self>) {
        self.items = items();
        self.main.update(cx, |m, cx| m.animations_changed(stale, renamed, cx));
        cx.notify();
    }

    fn duplicate(&mut self, name: &str, cx: &mut Context<Self>) {
        match design::duplicate(name) {
            Ok(copy) => {
                self.reload(&[], None, cx);
                self.show(&copy, cx);
            }
            Err(e) => self.fail(e, cx),
        }
    }

    fn delete(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.asking = None;
        let work = match design::delete(name) {
            Ok(work) => work,
            Err(e) => return self.fail(e, cx),
        };
        let name = name.to_string();
        self.in_background(
            work,
            move |this, cx| {
                if this.shown.as_ref() == Some(&name) {
                    this.shown = None;
                    this.clear_preview(cx);
                }
                this.reload(&[&name], None, cx);
            },
            cx,
        );
    }

    /// Hace `work` sin parar la ventana y después `then`, o enseña el error.
    fn in_background(
        &mut self,
        work: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.saving = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { work() }).await;
            this.update(cx, |this, cx| {
                this.saving = false;
                match done {
                    Ok(()) => then(this, cx),
                    Err(e) => this.fail(e, cx),
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn ask_name(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name.to_string()));
        input.update(cx, |input, cx| input.focus(window, cx));
        self.asking = Some(Asking::Rename(name.to_string(), input));
        cx.notify();
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(Asking::Rename(old, input)) = &self.asking else { return };
        let (old, wanted) = (old.clone(), input.read(cx).value().to_string());
        match design::rename(&old, &wanted) {
            Ok((name, work)) => self.in_background(
                work,
                move |this, cx| {
                    this.asking = None;
                    if this.shown.as_ref() == Some(&old) {
                        this.shown = Some(name.clone());
                    }
                    this.reload(&[&old], Some((&old, &name)), cx);
                },
                cx,
            ),
            Err(e) => self.fail(e, cx),
        }
    }

    // ---------- Editor ----------

    fn edit(&mut self, old: Option<String>, name: String, design: Design, window: &mut Window, cx: &mut Context<Self>) {
        let mut subs = Vec::new();
        let mut field = |value: String, placeholder: &'static str, set: Option<fn(&mut Design, &str)>, cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder));
            subs.push(cx.subscribe(&state, move |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let value = state.read(cx).value().to_string();
                    match set {
                        Some(set) => this.change(|d| set(d, &value), cx),
                        None => cx.notify(),
                    }
                }
            }));
            state
        };
        let name_input = field(name.clone(), tr("Nombre", "Name"), None, cx);
        let text = field(design.text.clone(), tr("Sin texto", "No text"), Some(|d, v| d.text = v.trim().into()), cx);
        let names = [
            field(design.name.clone(), tr("Sin nombre", "No name"), Some(|d, v| d.name = v.trim().into()), cx),
            field(design.name2.clone(), tr("Sin nombre", "No name"), Some(|d, v| d.name2 = v.trim().into()), cx),
        ];
        let colors: [(u32, fn(&mut Design, &str)); 3] = [
            (design.text_rgb, |d, v| d.text_rgb = parse_hex_color(v).unwrap_or(d.text_rgb)),
            (design.rgb, |d, v| d.rgb = parse_hex_color(v).unwrap_or(d.rgb)),
            (design.rgb2, |d, v| d.rgb2 = parse_hex_color(v).unwrap_or(d.rgb2)),
        ];
        let colors = colors.map(|(rgb, set)| field(format!("#{rgb:06X}"), "#RRGGBB", Some(set), cx));
        let mut slider = |(min, max, step): (f32, f32, f32), value: f32, set: fn(&mut Design, f32), cx: &mut Context<Self>| {
            let state = cx.new(|_| SliderState::new().min(min).max(max).step(step).default_value(value));
            subs.push(cx.subscribe(&state, move |this: &mut Self, _, ev: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
                let v = v.start().clamp(min, max);
                this.change(|d| set(d, v), cx);
            }));
            state
        };
        let scale = slider((0.3, 1.8, 0.01), design.image_scale, |d, v| d.image_scale = v, cx);
        let position = slider((0., 1., 0.01), design.image_x, |d, v| d.image_x = v, cx);
        let duration = slider(
            (DURATIONS.0 as f32 / 1000., DURATIONS.1 as f32 / 1000., 0.1),
            design.duration_ms as f32 / 1000.,
            |d, v| d.duration_ms = (v * 1000.).round() as u32,
            cx,
        );
        let volume = slider((0., 1., 0.01), design.volume, |d, v| d.volume = v, cx);
        self.asking = None;
        self.shown = None;
        self.clear_preview(cx);
        self.editor = Some(Editor {
            old,
            start: (name, design.clone()),
            design,
            name: name_input,
            text,
            names,
            colors,
            scale,
            position,
            duration,
            volume,
            leaving: false,
            _subs: subs,
        });
        self.draw_design(Duration::ZERO, cx);
    }

    fn change(&mut self, change: impl FnOnce(&mut Design), cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else { return };
        let before = editor.design.clone();
        change(&mut editor.design);
        editor.leaving = false;
        if editor.design != before {
            self.draw_design(PAUSE, cx);
        }
        cx.notify();
    }

    fn close_editor(&mut self, cx: &mut Context<Self>) {
        if self.keep_open(cx) {
            return;
        }
        let old = self.editor.take().and_then(|e| e.old);
        self.clear_preview(cx);
        if let Some(old) = old {
            self.show(&old, cx);
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref().filter(|_| !self.saving) else { return };
        let save = match Save::new(&editor.design, &editor.name.read(cx).value(), editor.old.as_deref()) {
            Ok(save) => save,
            Err(e) => return self.fail(e, cx),
        };
        let (old, name) = (editor.old.clone(), save.name.clone());
        self.in_background(
            move || save.run(),
            move |this, cx| {
                this.editor = None;
                let old = old.as_deref().unwrap_or(&name);
                this.reload(&[old, &name], (old != name).then_some((old, &name)), cx);
                this.show(&name, cx);
            },
            cx,
        );
    }

    /// Elige un archivo y lo pone en el diseño con `set`.
    fn pick_file(&self, prompt: &'static str, set: fn(&mut Design, String), cx: &mut Context<Self>) {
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
            this.update(cx, |this, cx| this.change(|d| set(d, path), cx)).ok();
        })
        .detach();
    }

    // ---------- Lo que se pinta ----------

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .small()
            .outline()
            .label(label)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| click(this, window, cx)))
    }

    fn preview_box(&self, cx: &mut Context<Self>) -> Div {
        let waiting = self.drawing.is_some();
        let listen = self.preview.as_ref().filter(|(_, sound)| !sound.is_empty()).map(|(_, sound)| {
            let sound = sound.clone();
            self.button(
                "transition-listen",
                tr("Escuchar", "Listen"),
                move |_, _, cx| {
                    let sound = sound.clone();
                    cx.background_executor().spawn(async move { crate::engine::chime::play_here(&sound) }).detach();
                },
                cx,
            )
        });
        let theme = cx.theme();
        let picture = match &self.preview {
            // Se repite sola. El identificador cambia con la imagen: cada una empieza por el principio.
            Some((image, _)) => div()
                .debug_selector(|| "transition-preview".into())
                .child(
                    img(image.clone())
                        .id(("transition-preview", Arc::as_ptr(image) as usize))
                        .w(px(PREVIEW_HEIGHT * 16. / 9.))
                        .h(px(PREVIEW_HEIGHT)),
                )
                .into_any_element(),
            None => h_flex()
                .size_full()
                .justify_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(if waiting { tr("Dibujando…", "Drawing…") } else { tr("Pasa el ratón por un estilo, o elige una de las tuyas, para verlo.", "Hover over a style, or pick one of yours, to see it.") })
                .into_any_element(),
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .h(px(PREVIEW_HEIGHT + 12.))
                    .justify_center()
                    .overflow_hidden()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.title_bar)
                    .child(picture),
            )
            .child(
                h_flex().gap_3().min_h(px(24.)).children(listen).children(
                    (waiting && self.preview.is_some()).then(|| footnote(tr("Dibujando…", "Drawing…"), cx)),
                ),
            )
            .children(self.error.clone().map(|e| {
                div().debug_selector(|| "transition-error".into()).px_1().text_sm().text_color(palette::warn()).child(e)
            }))
    }

    fn item_row(&self, i: usize, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let name = item.name.clone();
        let (playing, active) = {
            let config = &self.main.read(cx).config;
            (config.transition.kind == TransitionKind::Animation, config.animation.name == name)
        };
        let active = playing && active;
        let controls = match &self.asking {
            Some(Asking::Delete(n)) if *n == name => {
                let delete = name.clone();
                h_flex()
                    .gap_2()
                    .child(footnote(tr("Irá a la papelera.", "It goes to the Recycle Bin."), cx))
                    .child(
                        div().debug_selector(|| "transition-delete-yes".into()).child(
                            self.button("transition-delete-yes", tr("Eliminar", "Delete"), move |t, _, cx| t.delete(&delete, cx), cx).danger(),
                        ),
                    )
                    .child(self.button("transition-delete-no", tr("Cancelar", "Cancel"), Self::stop_asking, cx))
            }
            Some(Asking::Rename(n, input)) if *n == name => h_flex()
                .gap_2()
                .child(div().w(px(160.)).child(Input::new(input).small()))
                .child(
                    div()
                        .debug_selector(|| "transition-rename-yes".into())
                        .child(self.button("transition-rename-yes", tr("Guardar", "Save"), |t, _, cx| t.rename(cx), cx)),
                )
                .child(self.button("transition-rename-no", tr("Cancelar", "Cancel"), Self::stop_asking, cx)),
            _ => {
                let edit = item.template.is_some().then(|| {
                    let name = name.clone();
                    div().debug_selector(move || format!("transition-edit-{i}")).child(self.button(
                        ("transition-edit", i),
                        tr("Editar", "Edit"),
                        move |this, window, cx| {
                            if let Some(design) = Design::read(&name) {
                                this.edit(Some(name.clone()), name.clone(), design, window, cx);
                            }
                        },
                        cx,
                    ))
                });
                let using = if active {
                    Button::new(("transition-use", i)).small().outline().label(tr("En uso", "In use")).disabled(true)
                } else {
                    let name = name.clone();
                    self.button(
                        ("transition-use", i),
                        tr("Usar", "Use"),
                        move |this, _, cx| this.main.update(cx, |m, cx| m.set_animation(|a| a.name.clone_from(&name), cx)),
                        cx,
                    )
                };
                let weak = cx.weak_entity();
                let more = Button::new(("transition-more", i)).small().outline().label(tr("Más", "More")).dropdown_caret(true).dropdown_menu(
                    move |menu, _, _| {
                        type Act = fn(&mut TransitionsView, &str, &mut Window, &mut Context<TransitionsView>);
                        let acts: [(&'static str, Act); 3] = [
                            (tr("Duplicar", "Duplicate"), |t, name, _, cx| t.duplicate(name, cx)),
                            (tr("Cambiar el nombre", "Rename"), |t, name, window, cx| t.ask_name(name, window, cx)),
                            (tr("Eliminar…", "Delete…"), |t, name, _, cx| {
                                t.asking = Some(Asking::Delete(name.into()));
                                cx.notify();
                            }),
                        ];
                        acts.into_iter().fold(menu, |menu, (label, act)| {
                            let (weak, name) = (weak.clone(), name.clone());
                            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                weak.update(cx, |t, cx| act(t, &name, window, cx)).ok();
                            }))
                        })
                    },
                );
                let use_it = div().debug_selector(move || format!("transition-use-{i}")).child(using);
                h_flex().gap_2().child(use_it).children(edit).child(more)
            }
        };
        let theme = cx.theme();
        let seen = self.shown.as_ref() == Some(&item.name);
        let show = item.name.clone();
        h_flex()
            .gap_4()
            .px_4()
            .py_2p5()
            .min_h(px(52.))
            .when(seen, |el| el.bg(theme.accent.opacity(0.5)))
            .child(
                v_flex()
                    .id(("transition-row", i))
                    .debug_selector(move || format!("transition-row-{i}"))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .child(div().text_sm().font_medium().truncate().child(item.name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(item.template.map_or(tr("Hecha a mano", "Handmade"), Template::label)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show(&show, cx))),
            )
            .child(controls.flex_none())
            .into_any_element()
    }

    fn stop_asking(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.asking = None;
        self.error = None;
        cx.notify();
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        let new = h_flex().flex_wrap().gap_2().children(Template::ALL.into_iter().enumerate().map(|(i, template)| {
            let over = cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.try_style(template, cx);
                }
            });
            div().id(("transition-style", i)).on_hover(over).debug_selector(move || format!("transition-new-{i}")).child(self.button(
                ("transition-new", i),
                template.label(),
                move |this, window, cx| {
                    let name = design::free_name(tr("Mi transición", "My transition"));
                    this.edit(None, name, Design::new(template), window, cx);
                },
                cx,
            ))
        }));
        let rows: Vec<_> = self.items.iter().enumerate().map(|(i, item)| self.item_row(i, item, cx)).collect();
        let config = &self.main.read(cx).config;
        let playing = config.transition.kind == TransitionKind::Animation;
        let (random, sound) = (playing && config.animation.name.is_empty(), config.animation.sound);
        let preview = self.preview_box(cx);
        let cx: &App = cx;
        let use_random = Button::new("transition-random")
            .small()
            .outline()
            .label(if random { tr("En uso", "In use") } else { tr("Usar", "Use") })
            .disabled(random)
            .on_click(on(&self.main, |m, _: &ClickEvent, _, cx| m.set_animation(|a| a.name.clear(), cx)));
        let with_sound = Switch::new("transition-sound").checked(sound).on_change(on(&self.main, |m, on: &bool, _, cx| {
            let on = *on;
            m.set_animation_sound(on, cx);
        }));
        let list = v_flex()
            .gap_6()
            .child(group(
                tr("Crear una", "Create one"),
                [row_stacked(
                    tr("Elige un estilo para empezar", "Pick a style to start with"),
                    Some(tr(
                        "Después le pones tu texto, tus imágenes, los colores y el sonido.",
                        "Then you add your text, your pictures, the colors and the sound.",
                    )),
                    new,
                    cx,
                )],
                cx,
            ))
            .when(!rows.is_empty(), |el| el.child(group(tr("Tus transiciones", "Your transitions"), rows, cx)))
            .when(!self.items.is_empty(), |el| {
                el.child(group(
                    tr("Al cambiar de escena", "When changing scenes"),
                    [
                        row(tr("Una al azar cada vez", "A random one each time"), None, use_random, cx),
                        row(
                            tr("Con sonido", "With sound"),
                            Some(tr("También lo oye quien ve el directo.", "Your viewers hear it too.")),
                            with_sound,
                            cx,
                        ),
                    ],
                    cx,
                ))
            });
        v_flex()
            .size_full()
            .child(column(preview).flex_none().pt_4())
            .child(scrolled("transition-list", list))
    }

    fn file_row(
        &self,
        id: &'static str,
        label: &'static str,
        hint: Option<&'static str>,
        path: &str,
        set: fn(&mut Design, String),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choose = self.button(
            SharedString::from(format!("{id}-pick")),
            tr("Elegir…", "Choose…"),
            move |this, _, cx| this.pick_file(tr("Usar imagen", "Use image"), set, cx),
            cx,
        );
        let current = (!path.is_empty()).then(|| {
            let clear = self.button(
                SharedString::from(format!("{id}-clear")),
                tr("Quitar", "Remove"),
                move |this, _, cx| this.change(|d| set(d, String::new()), cx),
                cx,
            );
            h_flex().gap_2().child(div().max_w(px(150.)).truncate().text_xs().child(file_name(path))).child(clear)
        });
        row(label, hint, h_flex().gap_2().children(current).child(choose), cx)
    }

    fn pick<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        options: Vec<(String, T)>,
        current: T,
        set: fn(&mut Design, T),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<T> {
        let label = options.iter().find(|(_, v)| *v == current).map(|(l, _)| l.clone()).unwrap_or_default();
        let weak = cx.weak_entity();
        Button::new(id).outline().small().label(label).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
            options.iter().cloned().fold(menu, |menu, (label, value)| {
                let weak = weak.clone();
                menu.item(PopupMenuItem::new(label).checked(value == current).on_click(move |_, _, cx| {
                    weak.update(cx, |t, cx| t.change(|d| set(d, value), cx)).ok();
                }))
            })
        })
    }

    fn form(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let d = &editor.design;
        let (clash, bands) = (d.template == Template::Clash, d.template == Template::Bands);
        let slider = |state: &Entity<SliderState>, label: String| {
            h_flex().w(px(240.)).gap_3().child(div().flex_1().child(Slider::new(state))).child(div().w(px(48.)).text_xs().child(label))
        };
        let percent = |v: f32| trf!("{:.0} %", "{:.0}%", v * 100.);

        let templates = Template::ALL.map(|t| (t.label().to_string(), t)).to_vec();
        let style = self.pick("transition-template", templates, d.template, |d, t| d.template = t, cx);
        let mut sounds: Vec<_> = Sound::ALL.into_iter().filter(|s| *s != Sound::File).map(|s| (s.label().to_string(), s)).collect();
        if !d.sound_file.is_empty() {
            sounds.push((file_name(&d.sound_file), Sound::File));
        }
        let sound = self.pick("transition-sound-kind", sounds, d.sound, |d, s| d.sound = s, cx);
        let sound_file = self.button(
            "transition-sound-file",
            tr("Archivo…", "File…"),
            |this, _, cx| {
                this.pick_file(tr("Usar sonido", "Use sound"), |d, path| (d.sound, d.sound_file) = (Sound::File, path), cx);
            },
            cx,
        );

        let mut pictures = vec![self.file_row(
            "transition-image",
            if clash { tr("Imagen izquierda", "Left picture") } else { tr("Imagen", "Picture") },
            Some(tr("Mejor un PNG con el fondo transparente.", "A PNG with a transparent background works best.")),
            &d.image,
            |d, path| d.image = path,
            cx,
        )];
        if clash {
            pictures.push(self.file_row("transition-image2", tr("Imagen derecha", "Right picture"), None, &d.image2, |d, p| d.image2 = p, cx));
        }
        if !d.image.is_empty() || (clash && !d.image2.is_empty()) {
            pictures.push(row(tr("Tamaño", "Size"), None, slider(&editor.scale, percent(d.image_scale)), cx));
            let label = if clash { tr("Separación", "Spacing") } else { tr("Posición", "Position") };
            pictures.push(row(label, None, slider(&editor.position, percent(d.image_x)), cx));
        }
        pictures.push(self.file_row(
            "transition-background",
            if clash { tr("Fondo izquierdo", "Left background") } else { tr("Fondo", "Background") },
            Some(tr("Sin imagen se usa el color.", "Without a picture, the color is used.")),
            &d.background,
            |d, path| d.background = path,
            cx,
        ));
        if clash {
            let label = tr("Fondo derecho", "Right background");
            pictures.push(self.file_row("transition-background2", label, None, &d.background2, |d, p| d.background2 = p, cx));
        }

        let [text_color, color, color2] = &editor.colors;
        let (main_label, other_label) = match d.template {
            Template::Break => (tr("Color del fondo", "Background color"), tr("Color de las grietas", "Crack color")),
            Template::Wave => (tr("Color del agua", "Water color"), tr("Color de la espuma", "Foam color")),
            Template::Clash => (tr("Color izquierdo", "Left color"), tr("Color derecho", "Right color")),
            Template::Bands => (tr("Color principal", "Main color"), tr("Color de los bordes", "Edge color")),
        };
        let platforms = bands.then(|| {
            let toggle = Switch::new("transition-platforms")
                .checked(d.platforms)
                .on_change(cx.listener(|this, on: &bool, _, cx| this.change(|d| d.platforms = *on, cx)));
            row(tr("Colores de Twitch, YouTube y Kick", "Twitch, YouTube and Kick colors"), None, toggle, cx)
        });
        let at_hit = (d.sound == Sound::File).then(|| {
            let toggle = Switch::new("transition-at-hit")
                .checked(d.at_hit)
                .on_change(cx.listener(|this, on: &bool, _, cx| this.change(|d| d.at_hit = *on, cx)));
            let hint = tr("Si no, suena desde el principio.", "Otherwise it plays from the start.");
            row(tr("Que suene con el golpe", "Play it on the hit"), Some(hint), toggle, cx)
        });
        let cx: &App = cx;
        let mut texts = vec![
            row(tr("Nombre", "Name"), None, div().w(px(240.)).child(Input::new(&editor.name).small()), cx),
            row(tr("Estilo", "Style"), None, style, cx),
            row(
                tr("Texto", "Text"),
                None,
                div().debug_selector(|| "transition-text".into()).w(px(240.)).child(Input::new(&editor.text).small()),
                cx,
            ),
            row(tr("Color del texto", "Text color"), None, color_field(text_color, cx), cx),
        ];
        if clash {
            let labels = [tr("Nombre de la izquierda", "Name on the left"), tr("Nombre de la derecha", "Name on the right")];
            for (label, state) in labels.into_iter().zip(&editor.names) {
                texts.push(row(label, None, div().w(px(240.)).child(Input::new(state).small()), cx));
            }
        }
        // Con una imagen de fondo, su color no se ve.
        if bands || d.background.is_empty() {
            texts.push(row(main_label, None, color_field(color, cx), cx));
        }
        if !clash || d.background2.is_empty() {
            texts.push(row(other_label, None, color_field(color2, cx), cx));
        }
        texts.extend(platforms);
        let mut timing = vec![
            row(
                tr("Duración", "Duration"),
                None,
                slider(&editor.duration, trf!("{:.1} s", "{:.1} s", d.duration_ms as f32 / 1000.)),
                cx,
            ),
            row(tr("Sonido", "Sound"), None, h_flex().gap_2().child(sound).child(sound_file), cx),
        ];
        timing.extend(at_hit);
        if d.sound != Sound::None {
            timing.push(row(tr("Volumen", "Volume"), None, slider(&editor.volume, percent(d.volume)), cx));
        }
        v_flex()
            .gap_6()
            .child(group(tr("Texto y colores", "Text and colors"), texts, cx))
            .child(group(tr("Imágenes", "Pictures"), pictures, cx))
            .child(group(tr("Tiempo y sonido", "Timing and sound"), timing, cx))
    }

    fn editor(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let changed = editor.changed(cx);
        let save = Button::new("transition-save")
            .small()
            .primary()
            .label(if self.saving { tr("Guardando…", "Saving…") } else { tr("Guardar", "Save") })
            .disabled(self.saving || (!changed && editor.old.is_some()))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)));
        let back = if editor.leaving { tr("Descartar los cambios", "Discard the changes") } else { tr("Volver", "Back") };
        let back = self.button("transition-back", back, |this, _, cx| this.close_editor(cx), cx).disabled(self.saving);
        let note = match (editor.leaving, changed) {
            (true, _) => Some(tr("Si sales ahora se pierden.", "They'll be lost if you leave now.")),
            (_, true) => Some(tr("Cambios sin guardar", "Unsaved changes")),
            _ => None,
        };
        let bar = h_flex()
            .gap_3()
            .child(div().debug_selector(|| "transition-back".into()).child(back))
            .child(div().flex_1())
            .children(note.map(|note| div().text_xs().text_color(palette::warn()).child(note)))
            .child(div().debug_selector(|| "transition-save".into()).child(save));
        let top = v_flex().gap_4().child(bar).child(self.preview_box(cx));
        v_flex().size_full().child(column(top).flex_none().pt_4().pb_2()).child(scrolled("transition-form", self.form(editor, cx)))
    }
}

/// Con los márgenes de las demás secciones de Ajustes.
fn column(content: Div) -> Div {
    content.w_full().max_w(px(BODY_WIDTH)).px_8()
}

fn scrolled(id: &'static str, content: Div) -> Div {
    let content = v_flex().size_full().child(column(content).pt_4().pb_8()).overflow_y_scrollbar().id(id);
    div().flex_1().min_h_0().child(content)
}

/// Suelta la memoria de la vista previa que ya no se ve.
fn drop_preview(old: Option<(Arc<RenderImage>, Arc<Vec<f32>>)>, cx: &mut App) {
    if let Some((image, _)) = old {
        cx.drop_image(image, None);
    }
}

impl Render for TransitionsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.editor.take() {
            Some(editor) => {
                let el = self.editor(&editor, cx);
                self.editor = Some(editor);
                el
            }
            None => {
                // Al entrar se ve la que está en uso.
                if self.shown.is_none() && self.error.is_none() && !self.saving && !self.items.is_empty() {
                    let current = &self.main.read(cx).config.animation.name;
                    let item = self.items.iter().find(|i| i.name == *current).unwrap_or(&self.items[0]);
                    let name = item.name.clone();
                    let asking = self.asking.take();
                    self.show(&name, cx);
                    self.asking = asking;
                }
                self.list(cx)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Asking, TransitionsView};
    use crate::config::TransitionKind;
    use crate::engine::animation;
    use crate::engine::design::{self, Design, Template};
    use gpui_kit::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, WindowOptions};

    #[gpui_kit::test]
    fn a_transition_is_created_edited_used_renamed_and_deleted(cx: &mut TestAppContext) {
        let (_, main) = crate::ui::ui_tests::open(cx);
        // Su propio perfil: las demás pruebas comparten el suyo.
        let dir = tempfile::tempdir().unwrap();
        crate::config::use_test_dir(dir.path().to_path_buf());
        let (handle, view) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|cx| TransitionsView::new(main.clone(), cx)))
            })
            .unwrap();
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(1400.)));
        let click = |cx: &mut VisualTestContext, what: &'static str| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
            let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("{what}")).center();
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
        };
        click(&mut cx, "transition-new-3");
        view.update(&mut cx, |v, cx| v.change(|d| d.text = "Hola".into(), cx));
        // Salir con cambios pregunta antes.
        click(&mut cx, "transition-back");
        assert!(view.read_with(&cx, |v, _| v.editor.as_ref().unwrap().leaving));
        click(&mut cx, "transition-save");
        assert_eq!(view.read_with(&cx, |v, _| v.error.clone()), None);
        let name = animation::list().remove(0);
        assert_eq!(Design::read(&name).unwrap().text, "Hola");

        click(&mut cx, "transition-use-0");
        main.read_with(&cx, |m, _| {
            assert_eq!((m.config.transition.kind, &m.config.animation.name), (TransitionKind::Animation, &name));
        });
        // Al cambiar de nombre sigue siendo la que se usa.
        view.update_in(&mut cx, |v, window, cx| {
            v.ask_name(&name, window, cx);
            let Some(Asking::Rename(_, input)) = &v.asking else { panic!() };
            input.clone().update(cx, |s, cx| s.set_value("Otra", window, cx));
        });
        click(&mut cx, "transition-rename-yes");
        assert_eq!(animation::list(), ["Otra"]);
        assert_eq!(main.read_with(&cx, |m, _| m.config.animation.name.clone()), "Otra");

        // Editar y guardar la sustituye, sin duplicarla.
        click(&mut cx, "transition-edit-0");
        view.update(&mut cx, |v, cx| v.change(|d| d.template = Template::Wave, cx));
        click(&mut cx, "transition-save");
        assert_eq!(animation::list(), ["Otra"]);
        assert_eq!(Design::read("Otra").unwrap().template, Template::Wave);

        // Sin ninguna, se vuelve al fundido.
        std::fs::remove_dir_all(animation::folder().join("Otra")).unwrap();
        view.update(&mut cx, |v, cx| v.reload(&["Otra"], None, cx));
        main.read_with(&cx, |m, _| assert_eq!(m.config.transition.kind, TransitionKind::Fade));
        assert!(design::delete("Otra").is_err());
        main.update(&mut cx, |m, _| m.engine.shutdown());
    }
}
