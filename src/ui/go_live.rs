//! «Título y categoría»: los pone en las cuentas conectadas de Twitch, YouTube
//! y Kick. Es la ventana que sale antes de emitir (y con su botón) y también la
//! pestaña «Información del stream» (ver `ui::live_panel`), que añade las
//! etiquetas y el idioma de Twitch.

use super::kick_account::KickAccount;
use super::main_view::MainView;
use super::twitch::{Twitch, languages, lucide};
use super::youtube::YouTube;
use super::palette;
use crate::config::{LiveInfo, Platform};
use crate::i18n::tr;
use crate::twitch::api::{self, Category};
use crate::youtube::api::{BroadcastInfo, latency_for};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::time::Duration;

type BoxedSearch = std::pin::Pin<Box<dyn Future<Output = anyhow::Result<Vec<Category>>>>>;

const TWITCH_TITLE: usize = 140;
const YOUTUBE_TITLE: usize = 100;

/// Las plataformas cuya categoría se busca en su propia lista.
#[derive(Clone, Copy, PartialEq)]
enum Site {
    Twitch,
    Kick,
}

/// Buscador de categorías de una plataforma.
struct Picker {
    input: Entity<InputState>,
    /// La elegida de la lista.
    pick: Option<Category>,
    results: Vec<Category>,
    searching: bool,
    /// Descarta las búsquedas que ya no interesan.
    seq: u64,
}

impl Picker {
    fn new(pick: Option<Category>, window: &mut Window, cx: &mut Context<GoLive>) -> Self {
        let name = pick.as_ref().map(|c| c.name.clone()).unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx).default_value(name).placeholder(tr("Busca el juego o la categoría", "Search for a game or category"))
        });
        Self { input, pick, results: Vec::new(), searching: false, seq: 0 }
    }

    /// Pone la que tiene el canal.
    fn load(&mut self, pick: Option<Category>, window: &mut Window, cx: &mut App) {
        let name = pick.as_ref().map(|c| c.name.clone()).unwrap_or_default();
        self.seq += 1;
        self.searching = false;
        self.results.clear();
        self.pick = pick;
        self.input.update(cx, |s, cx| s.set_value(name, window, cx));
    }

    /// La categoría elegida, o la que se llama justo como lo escrito. Vacío: ninguna.
    fn category(&self, name: &str, cx: &App) -> Result<Option<Category>, String> {
        let text = self.input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return Ok(None);
        }
        self.pick.clone().or_else(|| same_name(&self.results, &text)).map(Some).ok_or_else(|| {
            trf!("{name}: elige la categoría de la lista de resultados", "{name}: choose the category from the results list")
        })
    }
}

fn same_name(categories: &[Category], name: &str) -> Option<Category> {
    categories.iter().find(|c| c.name.to_lowercase() == name.to_lowercase()).cloned()
}

/// Dónde se va a poner lo escrito.
#[derive(Clone, Default, PartialEq)]
struct Targets {
    twitch: bool,
    /// Claves de los destinos de YouTube activos. Vacío: no se toca YouTube.
    youtube_keys: Vec<String>,
    /// YouTube está conectado, pero sin ningún destino activo.
    youtube_idle: bool,
    /// Kick está entre los destinos activos…
    kick_active: bool,
    /// …y con su cuenta conectada.
    kick: bool,
    /// Ya se está en directo: no se cambia la visibilidad.
    live: bool,
}

impl Targets {
    /// La ventana de antes de emitir mira los destinos activos; la pestaña, las
    /// cuentas conectadas (YouTube necesita además la clave de su destino).
    fn of(m: &MainView, panel: bool, cx: &App) -> Self {
        let active =
            |platform: Platform| m.config.destinations.iter().filter(move |d| d.enabled && d.platform == platform && d.is_configured());
        let t = m.twitch.read(cx);
        let y = m.youtube.read(cx);
        let youtube = y.channel.is_some() && !y.expired;
        let youtube_keys: Vec<String> =
            if youtube { active(Platform::YouTube).map(|d| d.key.clone()).collect() } else { Vec::new() };
        let kick_active = active(Platform::Kick).next().is_some();
        Self {
            twitch: t.user.is_some() && !t.expired && (panel || active(Platform::Twitch).next().is_some()),
            youtube_idle: youtube && youtube_keys.is_empty(),
            youtube_keys,
            kick_active,
            kick: (panel || kick_active) && m.kick_account.read(cx).connected(),
            live: m.engine.is_streaming(),
        }
    }

    fn any(&self) -> bool {
        self.twitch || self.kick || !self.youtube_keys.is_empty()
    }
}

/// Lo que sólo tiene la pestaña «Información del stream».
struct Panel {
    tags: Entity<InputState>,
    language: String,
    /// Última información del canal de Twitch pasada al formulario.
    revision: u64,
    /// Última categoría del canal de Kick pasada al formulario.
    kick_category: Option<Category>,
    /// Última configuración guardada que se ha visto.
    saved: LiveInfo,
    /// Título recién puesto y en qué plataformas.
    done: Option<(String, String)>,
}

pub struct GoLive {
    main: WeakEntity<MainView>,
    twitch: Entity<Twitch>,
    youtube: Entity<YouTube>,
    kick: Entity<KickAccount>,
    title: Entity<InputState>,
    twitch_category: Picker,
    kick_category: Picker,
    youtube_category: String,
    privacy: String,
    targets: Targets,
    /// Se está pidiendo a Twitch la información del canal, o por qué no ha llegado.
    loading: bool,
    load_error: Option<String>,
    /// `None`: es la ventana, no la pestaña.
    panel: Option<Panel>,
    /// Al confirmar se empieza a emitir.
    start: bool,
    busy: bool,
    cancelled: bool,
    errors: Vec<String>,
    _subs: Vec<Subscription>,
}

fn youtube_categories() -> [(&'static str, &'static str); 9] {
    [
        ("20", tr("Videojuegos", "Gaming")),
        ("24", tr("Entretenimiento", "Entertainment")),
        ("22", tr("Gente y blogs", "People & Blogs")),
        ("23", tr("Comedia", "Comedy")),
        ("10", tr("Música", "Music")),
        ("17", tr("Deportes", "Sports")),
        ("27", tr("Educación", "Education")),
        ("28", tr("Ciencia y tecnología", "Science & Technology")),
        ("25", tr("Noticias y política", "News & Politics")),
    ]
}

fn privacies() -> [(&'static str, &'static str); 3] {
    [("public", tr("Público", "Public")), ("unlisted", tr("Oculto", "Unlisted")), ("private", tr("Privado", "Private"))]
}

/// El título limpio, o por qué no vale. YouTube admite menos caracteres y no acepta «<» ni «>».
fn check_title(text: &str, youtube: bool) -> Result<String, String> {
    let title = text.trim();
    let max = if youtube { YOUTUBE_TITLE } else { TWITCH_TITLE };
    if title.is_empty() {
        return Err(tr("Escribe un título", "Write a title").into());
    }
    if title.chars().count() > max {
        return Err(trf!("El título admite como máximo {max} caracteres", "The title can be at most {max} characters"));
    }
    if youtube && title.contains(['<', '>']) {
        return Err(tr("YouTube no admite «<» ni «>» en el título", "YouTube doesn't allow “<” or “>” in the title").into());
    }
    Ok(title.to_string())
}

/// Lo que el formulario usa de la ventana principal.
struct Parts {
    main: WeakEntity<MainView>,
    twitch: Entity<Twitch>,
    youtube: Entity<YouTube>,
    kick: Entity<KickAccount>,
    saved: LiveInfo,
}

impl Parts {
    fn of(m: &MainView, main: WeakEntity<MainView>) -> Self {
        Self {
            main,
            twitch: m.twitch.clone(),
            youtube: m.youtube.clone(),
            kick: m.kick_account.clone(),
            saved: m.config.live_info.clone(),
        }
    }
}

/// Abre la ventana. `false` si no hay ninguna cuenta conectada en la que poner el título.
pub fn open(m: &mut MainView, start: bool, window: &mut Window, cx: &mut Context<MainView>) -> bool {
    if m.go_live.upgrade().is_some() {
        return true;
    }
    let targets = Targets::of(m, false, cx);
    if !targets.any() {
        return false;
    }
    let live = targets.live;
    let main = cx.entity().downgrade();
    let parts = Parts::of(m, main);
    let view = cx.new(|cx| {
        let view = GoLive::build(parts, targets, start, None, window, cx);
        view.title.update(cx, |s, cx| s.focus(window, cx));
        view
    });
    m.go_live = view.downgrade();
    let heading = if start && !live { tr("Antes de salir en directo", "Before going live") } else { tr("Título y categoría", "Title and category") };
    window.open_dialog(cx, move |dialog, _, _| {
        let closed = view.downgrade();
        dialog
            .title(heading)
            .w(px(520.))
            .overlay_closable(false)
            // Intro no confirma: al escribir no se sale en directo sin querer.
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, cx| {
                closed.update(cx, |this, _| this.cancelled = true).ok();
            })
            .child(view.clone())
    });
    true
}

impl GoLive {
    /// La pestaña «Información del stream».
    pub fn panel(main: &Entity<MainView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let m = main.read(cx);
        let targets = Targets::of(m, true, cx);
        let parts = Parts::of(m, main.downgrade());
        let tags = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Español, programacion", "English, programming")));
        let panel =
            Panel { tags, language: "es".into(), revision: 0, kick_category: None, saved: parts.saved.clone(), done: None };
        let (twitch, youtube, kick) = (parts.twitch.clone(), parts.youtube.clone(), parts.kick.clone());
        let mut this = Self::build(parts, targets, false, Some(panel), window, cx);
        this._subs.extend([
            cx.observe_in(&twitch, window, |this: &mut Self, _, window, cx| this.sync(window, cx)),
            cx.observe_in(&youtube, window, |this: &mut Self, _, window, cx| this.sync(window, cx)),
            cx.observe_in(&kick, window, |this: &mut Self, _, window, cx| this.sync(window, cx)),
            cx.observe_in(main, window, |this: &mut Self, _, window, cx| this.sync(window, cx)),
        ]);
        this.sync(window, cx);
        this
    }

    /// Pasa a la pestaña lo que haya cambiado en las cuentas: conectadas o no, y
    /// la información del canal. Lo que se está escribiendo no se toca.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let targets = Targets::of(main.read(cx), true, cx);
        let saved = main.read(cx).config.live_info.clone();
        let (error, busy, revision) = {
            let t = self.twitch.read(cx);
            (t.channel_error.clone(), t.channel_busy, t.channel_revision)
        };
        let channel = self.twitch.read(cx).channel.clone().filter(|_| targets.twitch);
        let kick = self.kick.read(cx).channel.clone().filter(|_| targets.kick);
        let Some(panel) = self.panel.as_mut() else { return };
        let mut changed = self.targets != targets || (&self.load_error, self.loading) != (&error, busy);
        self.targets = targets;
        (self.load_error, self.loading) = (error, busy);
        if panel.saved != saved {
            self.youtube_category.clone_from(&saved.youtube_category);
            self.privacy.clone_from(&saved.youtube_privacy);
            panel.saved = saved;
            changed = true;
        }
        if let Some(info) = channel
            && panel.revision != revision
        {
            panel.revision = revision;
            panel.language = if info.broadcaster_language.is_empty() { "other".into() } else { info.broadcaster_language };
            panel.tags.update(cx, |s, cx| s.set_value(info.tags.join(", "), window, cx));
            self.title.update(cx, |s, cx| s.set_value(info.title, window, cx));
            let pick = (!info.game_id.is_empty()).then(|| Category { id: info.game_id, name: info.game_name });
            self.twitch_category.load(pick, window, cx);
            changed = true;
        }
        if let Some(kick) = kick {
            if self.title.read(cx).value().is_empty() && !kick.title.is_empty() {
                self.title.update(cx, |s, cx| s.set_value(kick.title, window, cx));
            }
            let panel = self.panel.as_mut().expect("es la pestaña");
            if panel.kick_category.as_ref().map(|c| &c.id) != kick.category.as_ref().map(|c| &c.id) {
                panel.kick_category.clone_from(&kick.category);
                self.kick_category.load(kick.category, window, cx);
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn build(
        parts: Parts,
        targets: Targets,
        start: bool,
        panel: Option<Panel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Parts { main, twitch, youtube, kick, saved } = parts;
        let channel = twitch.read(cx).channel.clone().filter(|_| targets.twitch && panel.is_none());
        let (title_text, pick) = match channel {
            Some(info) => {
                let pick = (!info.game_id.is_empty()).then(|| Category { id: info.game_id, name: info.game_name });
                (info.title, pick)
            }
            None => (saved.title.clone(), None),
        };
        let twitch_category = Picker::new(pick, window, cx);
        // En la pestaña las pone `sync`, también cuando se conecta la cuenta después.
        let kick_pick = if panel.is_some() { None } else { kick.read(cx).channel.as_ref().and_then(|c| c.category.clone()) };
        let kick_category = Picker::new(kick_pick, window, cx);
        let title = cx.new(|cx| {
            InputState::new(window, cx).default_value(title_text).placeholder(tr("Título del directo", "Stream title"))
        });
        let _subs = vec![
            cx.subscribe(&title, |_: &mut GoLive, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&twitch_category.input, window, |this: &mut GoLive, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.category_changed(Site::Twitch, window, cx);
                }
            }),
            cx.subscribe_in(&kick_category.input, window, |this: &mut GoLive, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.category_changed(Site::Kick, window, cx);
                }
            }),
        ];
        Self {
            main,
            twitch,
            youtube,
            kick,
            title,
            twitch_category,
            kick_category,
            youtube_category: saved.youtube_category,
            privacy: saved.youtube_privacy,
            start: start && !targets.live,
            targets,
            panel,
            loading: false,
            load_error: None,
            busy: false,
            cancelled: false,
            errors: Vec::new(),
            _subs,
        }
    }

    fn picker(&mut self, site: Site) -> &mut Picker {
        match site {
            Site::Twitch => &mut self.twitch_category,
            Site::Kick => &mut self.kick_category,
        }
    }

    /// Las categorías de `site` que coinciden con `query`.
    fn search(&self, site: Site, query: String, cx: &App) -> Option<BoxedSearch> {
        match site {
            Site::Twitch => self.twitch.read(cx).search_categories(query).map(|f| Box::pin(f) as BoxedSearch),
            Site::Kick => self.kick.read(cx).search_categories(query).map(|f| Box::pin(f) as BoxedSearch),
        }
    }

    fn category_changed(&mut self, site: Site, window: &mut Window, cx: &mut Context<Self>) {
        let picker = self.picker(site);
        let query = picker.input.read(cx).value().trim().to_string();
        if picker.pick.as_ref().is_some_and(|c| c.name == query) {
            return;
        }
        // Al escribir, la categoría anterior deja de estar elegida.
        picker.pick = None;
        picker.seq += 1;
        let seq = picker.seq;
        picker.searching = !query.is_empty();
        cx.notify();
        if query.is_empty() {
            picker.results.clear();
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let search = this
                .update(cx, |this, cx| if this.picker(site).seq == seq { this.search(site, query, cx) } else { None })
                .ok()
                .flatten();
            let result = match search {
                Some(search) => search.await,
                None => Ok(Vec::new()),
            };
            this.update(cx, |this, cx| {
                let picker = this.picker(site);
                if picker.seq != seq {
                    return;
                }
                picker.searching = false;
                picker.results = result.unwrap_or_else(|e| {
                    log::warn!("Búsqueda de categorías: {e:#}");
                    Vec::new()
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose(&mut self, site: Site, category: Category, window: &mut Window, cx: &mut Context<Self>) {
        let name = category.name.clone();
        let picker = self.picker(site);
        picker.seq += 1;
        picker.searching = false;
        picker.results.clear();
        picker.pick = Some(category);
        let input = picker.input.clone();
        input.update(cx, |s, cx| s.set_value(name.clone(), window, cx));
        cx.notify();
        if site == Site::Twitch && self.targets.kick {
            self.match_kick(name, window, cx);
        }
    }

    /// Si Kick tiene una categoría con ese mismo nombre, la elige también ahí.
    fn match_kick(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let seq = self.kick_category.seq;
        let Some(search) = self.search(Site::Kick, name.clone(), cx) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let Some(found) = search.await.ok().and_then(|found| same_name(&found, &name)) else { return };
            this.update_in(cx, |this, window, cx| {
                // Mientras tanto se puede haber elegido otra a mano.
                if this.kick_category.seq == seq && !this.busy {
                    this.choose(Site::Kick, found, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let checked = check_title(&self.title.read(cx).value(), !self.targets.youtube_keys.is_empty())
            .and_then(|title| {
                let twitch = if self.targets.twitch { self.twitch_category.category("Twitch", cx)? } else { None };
                let kick = if self.targets.kick { self.kick_category.category("Kick", cx)? } else { None };
                let extras = match &self.panel {
                    Some(panel) if self.targets.twitch => Some((panel.language.clone(), api::parse_tags(&panel.tags.read(cx).value())?)),
                    _ => None,
                };
                Ok((title, twitch, kick, extras))
            });
        let (title, category, kick_category, extras) = match checked {
            Ok(checked) => checked,
            Err(error) => {
                self.errors = vec![error];
                cx.notify();
                return;
            }
        };
        self.errors.clear();
        if let Some(panel) = &mut self.panel {
            panel.done = None;
        }
        let info = LiveInfo {
            title: title.clone(),
            youtube_category: self.youtube_category.clone(),
            youtube_privacy: self.privacy.clone(),
        };
        self.main
            .update(cx, |m, cx| {
                if m.config.live_info != info {
                    m.config.live_info = info;
                    m.settings_changed(cx);
                }
            })
            .ok();

        let no_session = || Err(tr("la cuenta no está conectada", "the account isn't connected").to_string());
        let sent = title.clone();
        let mut jobs = Vec::new();
        if self.targets.twitch {
            let title = title.clone();
            jobs.push(("Twitch", self.twitch.update(cx, |t, cx| t.apply_info(title, category, extras, cx))));
        }
        if self.targets.kick {
            let title = title.clone();
            jobs.push(("Kick", self.kick.update(cx, |k, cx| k.apply_info(title, kick_category, cx))));
        }
        if !self.targets.youtube_keys.is_empty() {
            let keys = self.targets.youtube_keys.clone();
            let size = self.main.read_with(cx, |m, _| m.config.youtube_size()).unwrap_or((1920, 1080));
            let info = BroadcastInfo {
                title,
                category_id: self.youtube_category.clone(),
                privacy: self.privacy.clone(),
                latency: latency_for(size),
            };
            jobs.push(("YouTube", self.youtube.update(cx, |y, cx| y.apply_info(keys, info, cx))));
        }
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut errors = Vec::new();
            let mut done = Vec::new();
            for (name, job) in jobs {
                let result = match job {
                    Some(job) => job.await,
                    None => no_session(),
                };
                match result {
                    Ok(()) => done.push(name),
                    Err(error) => errors.push(format!("{name}: {error}")),
                }
            }
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                cx.notify();
                if let Some(panel) = &mut this.panel {
                    panel.done = (!done.is_empty()).then(|| (sent, done.join(", ")));
                    this.errors = errors;
                    return;
                }
                if this.cancelled {
                    return;
                }
                if !errors.is_empty() {
                    this.errors = errors;
                    return;
                }
                this.finish(this.start, window, cx);
                if !this.start {
                    window.push_notification(Notification::success(tr("Título y categoría actualizados", "Title and category updated")), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Cierra la ventana y, si toca, empieza a emitir.
    fn finish(&mut self, start: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.cancelled = true;
        window.close_dialog(cx);
        if start {
            self.main
                .update(cx, |m, cx| {
                    if !m.engine.is_streaming() {
                        m.start_stream(window, cx);
                    }
                })
                .ok();
        }
    }

    fn select(
        &self,
        id: &'static str,
        options: Vec<(&'static str, &'static str)>,
        current: &str,
        set: fn(&mut Self, String),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let label = options.iter().find(|(v, _)| *v == current).map_or("—", |(_, l)| *l);
        let current = current.to_string();
        let weak = cx.entity().downgrade();
        Button::new(id).outline().small().label(label).dropdown_caret(true).disabled(self.busy).dropdown_menu(move |mut menu, _, _| {
            for (value, label) in options.iter().copied() {
                let weak = weak.clone();
                menu = menu.item(PopupMenuItem::new(label).checked(value == current).on_click(move |_, _, cx| {
                    weak.update(cx, |this, cx| {
                        set(this, value.to_string());
                        cx.notify();
                    })
                    .ok();
                }));
            }
            menu
        })
    }
}

impl GoLive {
    fn category_field(&self, site: Site, cx: &mut Context<Self>) -> Div {
        let (picker, heading, id) = match site {
            Site::Twitch => (&self.twitch_category, tr("CATEGORÍA EN TWITCH", "TWITCH CATEGORY"), "go-live-twitch"),
            Site::Kick => (&self.kick_category, tr("CATEGORÍA EN KICK", "KICK CATEGORY"), "go-live-kick-category"),
        };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let note = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let no_results = !picker.searching
            && picker.results.is_empty()
            && picker.pick.is_none()
            && !picker.input.read(cx).value().trim().is_empty();
        let results = picker.results.iter().enumerate().map(|(ix, category)| {
            let category = category.clone();
            div()
                .id((id, ix))
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .text_sm()
                .cursor_pointer()
                .hover(|s| s.bg(palette::row_hover()))
                .child(category.name.clone())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.choose(site, category.clone(), window, cx)))
        });
        v_flex()
            .gap_1p5()
            .child(div().text_xs().font_semibold().text_color(muted).child(heading))
            .child(Input::new(&picker.input).disabled(self.busy).prefix(lucide("search").small().text_color(muted)))
            .when(picker.searching, |el| el.child(note(tr("Buscando…", "Searching…"))))
            .when(no_results, |el| el.child(note(tr("Sin resultados", "No results"))))
            .when(!picker.results.is_empty(), |el| {
                el.child(v_flex().p_1().rounded(theme.radius).border_1().border_color(theme.border).bg(theme.popover).children(results))
            })
    }
}

impl GoLive {
    /// Los campos, iguales en la ventana y en la pestaña.
    fn fields(&self, cx: &mut Context<Self>) -> Div {
        let use_youtube = !self.targets.youtube_keys.is_empty();
        let youtube_category =
            self.select("go-live-yt-category", youtube_categories().to_vec(), &self.youtube_category, |t, v| t.youtube_category = v, cx);
        let privacy = self.select("go-live-yt-privacy", privacies().to_vec(), &self.privacy, |t, v| t.privacy = v, cx);
        let twitch_category = self.targets.twitch.then(|| self.category_field(Site::Twitch, cx));
        let kick_category = self.targets.kick.then(|| self.category_field(Site::Kick, cx));
        let twitch_extras = self.targets.twitch.then(|| self.twitch_extras(cx)).flatten();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let label = |text: &'static str| div().text_xs().font_semibold().text_color(muted).child(text);
        let note = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let length = self.title.read(cx).value().trim().chars().count();
        let max = if use_youtube { YOUTUBE_TITLE } else { TWITCH_TITLE };
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_1p5()
                    .child(h_flex().justify_between().child(label(tr("TÍTULO", "TITLE"))).child(
                        div().text_xs().text_color(if length > max { palette::live() } else { muted }).child(format!("{length}/{max}")),
                    ))
                    .child(Input::new(&self.title).disabled(self.busy)),
            )
            .children(twitch_category)
            .children(twitch_extras)
            .children(kick_category)
            .when(use_youtube, |el| {
                el.child(
                    v_flex()
                        .gap_1p5()
                        .child(label("YOUTUBE"))
                        .child(h_flex().gap_2().child(youtube_category).when(!self.targets.live, |el| el.child(privacy)))
                        .when(!self.targets.live, |el| {
                            el.child(note(tr(
                                "Si hace falta, se crea el directo en tu canal, marcado como «no es para niños».",
                                "If needed, the broadcast is created on your channel, marked as “not made for kids”.",
                            )))
                        }),
                )
            })
            .when(self.targets.kick_active && !self.targets.kick, |el| {
                el.child(
                    h_flex()
                        .gap_2()
                        .justify_between()
                        .child(note(tr("Kick: conecta tu cuenta en Ajustes → Emisión.", "Kick: connect your account in Settings → Stream.")))
                        .child(
                            Button::new("go-live-kick")
                                .outline()
                                .small()
                                .icon(lucide("external-link"))
                                .label(tr("Copiar título y abrir Kick", "Copy title and open Kick"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    let title = this.title.read(cx).value().trim().to_string();
                                    cx.write_to_clipboard(ClipboardItem::new_string(title));
                                    if let Some(page) = Platform::Kick.live_page() {
                                        cx.open_url(page);
                                    }
                                })),
                        ),
                )
            })
            .when(self.panel.is_some() && !self.targets.any() && !self.targets.youtube_idle, |el| {
                el.child(note(tr(
                    "No hay ninguna cuenta conectada: conecta Twitch, YouTube o Kick en Ajustes → Emisión.",
                    "No account is connected: connect Twitch, YouTube or Kick in Settings → Stream.",
                )))
            })
            .when(self.panel.is_some() && self.targets.youtube_idle, |el| {
                el.child(note(tr(
                    "YouTube: activa su destino, con su clave, para poner aquí su título.",
                    "YouTube: enable its destination, with its key, to set its title here.",
                )))
            })
            .when(!self.errors.is_empty(), |el| {
                el.child(
                    v_flex()
                        .gap_1()
                        .px_3()
                        .py_2()
                        .rounded(theme.radius)
                        .bg(palette::live().opacity(0.12))
                        .text_color(palette::live())
                        .text_xs()
                        .children(self.errors.iter().map(|e| div().child(e.clone()))),
                )
            })
    }

    /// Etiquetas, idioma y aviso de directo de Twitch: sólo en la pestaña.
    fn twitch_extras(&self, cx: &mut Context<Self>) -> Option<Div> {
        let panel = self.panel.as_ref()?;
        let mut options = languages().to_vec();
        if !options.iter().any(|(code, _)| *code == panel.language) {
            options.push(("other", tr("Otro", "Other")));
        }
        let language = self.select("twitch-language", options, &panel.language, |t, v| {
            if let Some(panel) = &mut t.panel {
                panel.language = v;
            }
        }, cx);
        let url = self.twitch.read(cx).user.as_ref().map(|u| u.edit_stream_info_url());
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_xs().font_semibold().text_color(muted).child(text);
        Some(
            v_flex()
                .gap_4()
                .child(
                    v_flex()
                        .gap_1p5()
                        .child(label(tr("ETIQUETAS EN TWITCH", "TWITCH TAGS")))
                        .child(Input::new(&panel.tags).disabled(self.busy))
                        .child(div().text_xs().text_color(muted).child(tr(
                            "Separadas por comas. Hasta 10, sólo letras y números (máx. 25 caracteres).",
                            "Comma-separated. Up to 10, letters and numbers only (max. 25 characters).",
                        ))),
                )
                .child(
                    v_flex().gap_1p5().child(label(tr("IDIOMA EN TWITCH", "TWITCH LANGUAGE"))).child(
                        h_flex().gap_2().child(language).when_some(url, |el, url| {
                            el.child(
                                Button::new("twitch-notification")
                                    .ghost()
                                    .small()
                                    .icon(lucide("external-link"))
                                    .label(tr("Aviso de directo", "Go live notification"))
                                    .tooltip(tr(
                                        "Twitch sólo deja cambiar el aviso de directo en su panel",
                                        "Twitch only lets you change the go live notification in its dashboard",
                                    ))
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                        }),
                    ),
                ),
        )
    }

    /// La pestaña: los campos, que se desplazan, y debajo los botones.
    fn panel_view(&self, panel: &Panel, cx: &mut Context<Self>) -> Div {
        let fields = self.fields(cx);
        let theme = cx.theme();
        // Sin saber lo que tiene el canal, guardar le quitaría la categoría.
        let ready = self.targets.any() && (!self.targets.twitch || self.twitch.read(cx).channel.is_some());
        let done = panel.done.as_ref().filter(|(title, _)| *title == self.title.read(cx).value().trim());
        v_flex()
            .size_full()
            .min_h_0()
            .child(div().flex_1().min_h_0().child(
                v_flex().size_full().overflow_y_scrollbar().child(div().p_3().child(fields).when_some(
                    self.load_error.clone().filter(|_| self.targets.twitch),
                    |el, error| el.child(div().pt_3().text_xs().text_color(palette::live()).child(format!("Twitch: {error}"))),
                )),
            ))
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .p_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .when(self.targets.twitch, |el| {
                        el.child(
                            Button::new("twitch-reload")
                                .ghost()
                                .small()
                                .icon(lucide("refresh-cw"))
                                .tooltip(tr("Volver a cargar desde Twitch", "Reload from Twitch"))
                                .disabled(self.busy || self.loading)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.twitch.update(cx, |t, cx| t.load_channel(cx));
                                })),
                        )
                    })
                    .child(div().flex_1().min_w_0().text_xs().text_color(palette::ok()).when_some(done, |el, (_, names)| {
                        el.child(trf!("Puesto en {names}", "Set on {names}"))
                    }))
                    .child(
                        Button::new("go-live-ok")
                            .primary()
                            .small()
                            .label(tr("Actualizar", "Update"))
                            .loading(self.busy || self.loading)
                            .disabled(self.busy || self.loading || !ready)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

impl Render for GoLive {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(panel) = &self.panel {
            return self.panel_view(panel, cx);
        }
        self.fields(cx)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .when(self.start, |el| {
                        el.child(
                            Button::new("go-live-skip")
                                .ghost()
                                .label(tr("Emitir sin cambiarlos", "Stream without changing them"))
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.finish(true, window, cx))),
                        )
                    })
                    .child(
                        Button::new("go-live-ok")
                            .primary()
                            .label(if self.start { tr("Iniciar transmisión", "Start streaming") } else { tr("Guardar", "Save") })
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
impl GoLive {
    /// Título, etiquetas e id de la categoría de Twitch del formulario.
    pub fn shown(&self, cx: &App) -> (String, String, Option<String>) {
        let tags = self.panel.as_ref().map(|p| p.tags.read(cx).value().to_string()).unwrap_or_default();
        (self.title.read(cx).value().to_string(), tags, self.twitch_category.pick.as_ref().map(|c| c.id.clone()))
    }

    /// Las plataformas en las que se pondría: Twitch, YouTube y Kick.
    pub fn reaches(&self) -> (bool, bool, bool) {
        (self.targets.twitch, !self.targets.youtube_keys.is_empty(), self.targets.kick)
    }
}

#[cfg(test)]
mod tests {
    use super::check_title;

    #[test]
    fn title_limits_depend_on_youtube() {
        let long = "a".repeat(120);
        assert!(check_title(&long, true).is_err());
        assert_eq!(check_title(&long, false), Ok(long));
        assert!(check_title("   ", false).is_err());
        assert!(check_title("a < b", true).is_err());
        assert_eq!(check_title("  Ranked  ", true), Ok("Ranked".into()));
    }
}
