//! Historial de directos: apunta lo que pasa en cada emisión, enseña el resumen
//! al terminar y guarda los anteriores. Todo se queda en este equipo.

use super::AppIcon;
use super::activity::{Activity, Entry, Kind};
use super::chat::{Badge, Chat, Incoming};
use super::main_view::MainView;
use super::twitch::lucide;
use crate::bitrate::{Cause, Reading, Summary, Watch};
use crate::engine::{DestState, Stats};
use crate::i18n::{is_english, tr};
use crate::config::Platform;
use crate::streams::{self, MIN_SECS, Mark, Share, Stream, total};
use chrono::{Datelike as _, Local, TimeZone as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

/// Cada cuántos segundos se guarda el directo en curso, por si la app se cierra de golpe.
const SAVE_EVERY: u64 = 60;
/// Cuántos de los que más escribieron se enseñan.
const TOP: usize = 5;

pub struct Streams {
    main: WeakEntity<MainView>,
    /// `None`: hay un historial que no se dejó abrir y no se puede pisar.
    path: Option<PathBuf>,
    /// Del más antiguo al más reciente.
    all: Vec<Stream>,
    live: Option<Stream>,
    /// El bitrate de cada destino en el directo en curso.
    watches: HashMap<u64, (String, Watch)>,
    /// Fotogramas perdidos y tardíos de cada destino, hasta la última lectura.
    lost: HashMap<u64, (u64, u64)>,
    /// Fotogramas que el PC no llegó a componer, hasta la última lectura.
    lagged: u64,
    /// Quiénes pasaron por el chat de Twitch en el directo en curso. Sólo en
    /// memoria: se guarda cuántos, no quiénes.
    visitors: HashSet<String>,
    _subs: [Subscription; 3],
}

impl Streams {
    pub fn new(main: WeakEntity<MainView>, chat: &Entity<Chat>, activity: &Entity<Activity>, cx: &mut Context<Self>) -> Self {
        let path = streams::path();
        let subs = [
            cx.subscribe(chat, |this: &mut Self, _, ev: &Incoming, _| {
                let Some(live) = &mut this.live else { return };
                // Lo que escribe el propio canal (y su bot) no cuenta como chat.
                for m in ev.0.iter().filter(|m| !is_owner(&m.badges)) {
                    live.message(m.platform.label(), &m.author, &m.name);
                }
            }),
            cx.subscribe(activity, |this: &mut Self, _, entries: &Vec<Entry>, _| {
                if let Some(live) = &mut this.live {
                    entries.iter().for_each(|e| add(live, e));
                }
            }),
            // Al cerrar la app en pleno directo.
            cx.on_release(|this, _| this.save()),
        ];
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (path, all) = match streams::load(&path) {
            Ok(all) => (Some(path), all),
            Err(e) => {
                log::warn!("No se pudo abrir el historial de directos, no se guardará: {e}");
                (None, Vec::new())
            }
        };
        Self { main, path, all, live: None, watches: HashMap::new(), lost: HashMap::new(), lagged: 0, visitors: HashSet::new(), _subs: subs }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let secs = m.engine.is_streaming().then(|| m.engine.live_secs());
        let counts = [("Twitch", m.viewers.twitch), ("YouTube", m.viewers.youtube), ("Kick", m.viewers.kick)];
        // Una emisión sólo de prueba no la ve nadie: no es un directo.
        let mut dests = m.config.destinations.iter().filter(|d| d.enabled && d.is_configured()).peekable();
        let test = dests.peek().is_some() && dests.all(|d| d.test_mode());
        let stats = m.stats.clone();
        let fps = m.config.video.fps;
        let names: HashMap<u64, String> = m.config.destinations.iter().map(|d| (d.id, d.name.clone())).collect();
        self.follow(secs, test, &counts, cx);
        self.watch(&stats, fps, &names, cx);
    }

    /// Apunta el bitrate de cada destino y avisa si baja por un problema.
    fn watch(&mut self, stats: &Stats, fps: u32, names: &HashMap<u64, String>, cx: &mut Context<Self>) {
        let lagged = stats.frames_lagged.saturating_sub(std::mem::replace(&mut self.lagged, stats.frames_lagged));
        let Some(live) = self.live.as_mut().filter(|_| stats.streaming) else { return };
        if lagged > 0 {
            log::info!("El PC no llegó a componer {lagged} fotogramas a los {} s; CPU {:.0} %", live.secs, stats.pc_cpu_percent);
            live.lost(live.secs, "", lagged, true);
        }
        let mut problems = Vec::new();
        for dest in &stats.dests {
            let Some(name) = names.get(&dest.id).filter(|_| dest.target_kbps > 0) else { continue };
            let (_, watch) = self.watches.entry(dest.id).or_insert_with(|| (name.clone(), Watch::default()));
            let on_air = dest.state == Some(DestState::Live);
            let kbps = if on_air { dest.kbps } else { 0 };
            let reading = Reading {
                kbps,
                target: dest.target_kbps,
                live: on_air,
                reduced: dest.reduced,
                dropped: dest.dropped_frames,
                frames: stats.render_fps / fps.max(1) as f32,
                qp: dest.qp,
            };
            let problem = watch.read(name, live.secs, reading);
            let (lost, late) = self.lost.insert(dest.id, (dest.dropped_frames, dest.late_frames)).unwrap_or_default();
            let late = dest.late_frames.saturating_sub(late);
            let lost = dest.dropped_frames.saturating_sub(lost);
            live.lost(live.secs, name, late, true);
            live.lost(live.secs, name, lost.saturating_sub(late), false);
            live.frames.insert(name.clone(), (dest.dropped_frames, dest.total_frames));
            if watch.summary.secs > 0 {
                live.bitrate.insert(name.clone(), watch.summary.clone());
            }
            problems.extend(problem.map(|cause| warning(name, cause, kbps, dest.target_kbps)));
        }
        if problems.is_empty() {
            return;
        }
        let Some(home) = self.main.upgrade().and_then(|m| m.read(cx).window) else { return };
        cx.defer(move |cx| {
            let _ = home.update(cx, |_, window, cx| {
                window.push_notification(gpui_kit::component::notification::Notification::warning(problems.join("\n")), cx);
            });
        });
    }

    /// Un segundo más: `secs`, lo que lleva la emisión, o `None` si no hay.
    fn follow(&mut self, secs: Option<u64>, test: bool, viewers: &[(&str, Option<u64>)], cx: &mut Context<Self>) {
        // Parar y volver a empezar entre dos avisos son dos directos.
        if self.live.as_ref().is_some_and(|live| secs.is_none_or(|secs| secs < live.secs)) {
            self.finish(cx);
        }
        let Some(secs) = secs else { return };
        if self.live.is_none() {
            if test {
                return;
            }
            self.visitors.clear();
            self.live = Some(Stream { started: Local::now().timestamp() - secs as i64, ..Stream::default() });
        }
        let live = self.live.as_mut().expect("recién puesto");
        let save = secs / SAVE_EVERY > live.secs / SAVE_EVERY;
        live.secs = secs;
        live.viewers(viewers);
        if save {
            self.save();
        }
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.lost.clear();
        for (name, mut watch) in self.watches.drain().map(|(_, w)| w) {
            watch.write(&name);
        }
        self.save();
        let Some(live) = self.live.take().filter(|s| s.secs >= MIN_SECS) else { return };
        let started = live.started;
        self.all.push(live.trimmed());
        self.kick_views(started, &[20, 60, 180, 600], cx);
        cx.notify();
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let Some(home) = m.window.filter(|_| m.config.stream_summary) else { return };
        let streams = cx.entity();
        cx.defer(move |cx| {
            let _ = home.update(cx, |_, window, cx| {
                if !window.has_active_dialog(cx) {
                    open(streams, Some(started), window, cx);
                }
            });
        });
    }

    /// Guarda los terminados y, si ya merece la pena, el que está en curso.
    fn save(&self) {
        let Some(live) = self.live.as_ref().filter(|s| s.secs >= MIN_SECS) else { return };
        let mut all = self.all.clone();
        all.push(live.trimmed());
        self.write(&all);
    }

    fn write(&self, all: &[Stream]) {
        let Some(path) = &self.path else { return };
        if let Err(e) = streams::save(path, all) {
            log::warn!("No se pudo guardar el historial de directos: {e}");
        }
    }

    pub fn clip_saved(&mut self) {
        if let Some(live) = &mut self.live {
            live.clips += 1;
        }
    }

    pub fn mark(&mut self, mark: Mark) {
        if let Some(live) = &mut self.live {
            live.marks.push(mark);
        }
    }

    /// Las vistas en total que dice una plataforma del directo en curso.
    pub fn seen(&mut self, platform: &str, views: u64) {
        if let Some(live) = &mut self.live {
            live.seen(platform, views);
        }
    }

    /// Quienes están ahora en el chat de Twitch; `me`, el propio canal, no cuenta.
    pub fn present(&mut self, logins: Vec<String>, me: &str) {
        let Some(live) = &mut self.live else { return };
        // Quien escribió y se fue entre dos consultas también pasó.
        let wrote = live.chatters.keys().filter_map(|key| key.strip_prefix("Twitch:")).map(str::to_string);
        let people = logins.into_iter().chain(wrote).map(|login| login.to_lowercase());
        self.visitors.extend(people.filter(|login| !login.eq_ignore_ascii_case(me) && !super::show::BOTS.contains(&login.as_str())));
        live.visitors.insert("Twitch".into(), self.visitors.len() as u64);
    }

    /// Kick sólo dice las vistas al terminar, y tarda un poco en tenerlas.
    fn kick_views(&mut self, started: i64, waits: &'static [u64], cx: &mut Context<Self>) {
        let missing = |s: &Self| s.all.iter().any(|s| s.started == started && s.platforms.contains_key("Kick") && !s.views.contains_key("Kick"));
        let Some(main) = self.main.upgrade().filter(|_| !cfg!(test) && missing(self)) else { return };
        let config = &main.read(cx).config;
        let slug = match crate::kick::slug(&config.kick_channel) {
            slug if slug.is_empty() => config.kick.as_ref().map(|k| k.slug.clone()).unwrap_or_default(),
            slug => slug,
        };
        if slug.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for wait in waits {
                cx.background_executor().timer(Duration::from_secs(*wait)).await;
                let channel = slug.clone();
                match super::twitch::blocking(move || crate::kick::views(&channel, started)).await {
                    Ok(Some(views)) => {
                        let _ = this.update(cx, |this, cx| this.add_views(started, "Kick", views, cx));
                        break;
                    }
                    Ok(None) => {}
                    Err(e) => log::warn!("Kick: no se pudieron leer las vistas: {e:#}"),
                }
            }
        })
        .detach();
    }

    fn add_views(&mut self, started: i64, platform: &str, views: u64, cx: &mut Context<Self>) {
        let Some(stream) = self.all.iter_mut().find(|s| s.started == started) else { return };
        stream.seen(platform, views);
        self.write_all();
        cx.notify();
    }

    /// Los terminados y el que está en curso.
    fn write_all(&self) {
        let mut all = self.all.clone();
        all.extend(self.live.as_ref().filter(|s| s.secs >= MIN_SECS).map(Stream::trimmed));
        self.write(&all);
    }

    fn remove(&mut self, started: i64, cx: &mut Context<Self>) {
        self.all.retain(|s| s.started != started);
        self.write_all();
        cx.notify();
    }

    /// «12 directos · 34 h 10 min» de este año.
    pub fn this_year(&self) -> String {
        let year = Local::now().year();
        headline(&self.all.iter().filter(|s| year_of(s) == year).collect::<Vec<_>>())
    }

    #[cfg(test)]
    pub fn test_follow(&mut self, secs: Option<u64>, test: bool, viewers: &[(&str, Option<u64>)], cx: &mut Context<Self>) {
        self.follow(secs, test, viewers, cx);
    }

    #[cfg(test)]
    pub fn test_watch(&mut self, stats: &Stats, names: &HashMap<u64, String>, cx: &mut Context<Self>) {
        self.watch(stats, 60, names, cx);
    }

    #[cfg(test)]
    pub fn test_add_views(&mut self, started: i64, views: u64, cx: &mut Context<Self>) {
        self.add_views(started, "Kick", views, cx);
    }

    #[cfg(test)]
    pub fn all(&self) -> &[Stream] {
        &self.all
    }
}

pub(super) fn is_owner(badges: &[Badge]) -> bool {
    badges.iter().any(|badge| match badge {
        Badge::Owner => true,
        Badge::Twitch((set, _)) => set == "broadcaster",
        _ => false,
    })
}

fn add(stream: &mut Stream, entry: &Entry) {
    let count = u64::from(entry.count);
    // Una donación de fuera no es de ninguna plataforma: sólo va al total.
    let mut outside = Share::default();
    let share = match entry.platform {
        Platform::Custom => &mut outside,
        platform => stream.shares.entry(platform.label().to_string()).or_default(),
    };
    match entry.kind {
        Kind::Follow => {
            stream.followers += count;
            share.followers += count;
        }
        Kind::Subscription | Kind::Resubscription => {
            stream.subs += count;
            share.subs += count;
        }
        Kind::Gift => {
            stream.gifts += count;
            share.gifts += count;
        }
        Kind::Raid => {
            stream.raids += count;
            share.raids += count;
        }
        Kind::Reward => {}
        Kind::Money => {
            if let Some((amount, currency)) = entry.money.as_ref().filter(|(n, _)| n.is_finite() && *n > 0.) {
                *share.money.entry(currency.clone()).or_default() += amount;
                stream.paid(*amount, currency);
            }
        }
    }
}

fn date(stream: &Stream) -> chrono::DateTime<Local> {
    Local.timestamp_opt(stream.started, 0).earliest().unwrap_or_default()
}

fn year_of(stream: &Stream) -> i32 {
    date(stream).year()
}

/// «18 de diciembre, 13:20».
fn date_label(stream: &Stream) -> String {
    const ES: [&str; 12] =
        ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];
    let date = date(stream);
    let time = date.format("%H:%M");
    if is_english() { format!("{}, {time}", date.format("%B %-d")) } else { format!("{} de {}, {time}", date.day(), ES[date.month0() as usize]) }
}

fn duration(secs: u64) -> String {
    match (secs / 3600, secs / 60 % 60) {
        (0, min) => format!("{min} min"),
        (h, 0) => format!("{h} h"),
        (h, min) => format!("{h} h {min} min"),
    }
}

fn headline(streams: &[&Stream]) -> String {
    let secs = streams.iter().map(|s| s.secs).sum();
    match streams.len() {
        0 => tr("Todavía no hay directos guardados", "No streams saved yet").into(),
        1 => trf!("1 directo · {}", "1 stream · {}", duration(secs)),
        n => trf!("{n} directos · {}", "{n} streams · {}", duration(secs)),
    }
}

/// Con los miles separados: «37.500», o «37,500» en inglés.
fn number(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(if is_english() { ',' } else { '.' });
        }
        out.push(digit);
    }
    out
}

/// «1.500 ARS», «4,20 USD»; sin decimales si no los hay.
fn money(amount: f64, currency: &str) -> String {
    let cents = (amount * 100.).round() as u64;
    let whole = number(cents / 100);
    match cents % 100 {
        0 => format!("{whole} {currency}"),
        cents => format!("{whole}{}{cents:02} {currency}", if is_english() { '.' } else { ',' }),
    }
}

/// Abre el historial, o el resumen de un directo.
pub fn open(streams: Entity<Streams>, started: Option<i64>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let sub = cx.observe(&streams, |_, _, cx| cx.notify());
        History { streams, year: Local::now().year(), shown: started, single: started.is_some(), deleting: false, _sub: sub }
    });
    window.open_dialog(cx, move |dialog, _, _| dialog.w(px(680.)).child(view.clone()));
}

struct History {
    streams: Entity<Streams>,
    year: i32,
    /// El directo que se ve; `None`, el año.
    shown: Option<i64>,
    /// Se abrió al terminar: sin «Volver» al historial hasta que se pida.
    single: bool,
    /// «Borrar» pide una segunda pulsación.
    deleting: bool,
    _sub: Subscription,
}

impl Render for History {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let streams = self.streams.read(cx);
        let one = self.shown.and_then(|started| streams.all.iter().find(|s| s.started == started)).cloned();
        match one {
            Some(stream) => self.stream(&stream, cx).into_any_element(),
            None => self.year(streams.all.clone(), cx).into_any_element(),
        }
    }
}

impl History {
    fn stream(&self, stream: &Stream, cx: &mut Context<Self>) -> impl IntoElement {
        let started = stream.started;
        let title = if self.single { tr("Resumen del directo", "Stream summary") } else { tr("Directo", "Stream") };
        let deleting = self.deleting;
        v_flex()
            .debug_selector(|| "stream-summary".into())
            .gap_4()
            .child(heading(title, &format!("{} · {}", date_label(stream), duration(stream.secs)), cx))
            .child(body(stream, Some(stream.people), None, cx))
            .when(!stream.bitrate.is_empty(), |el| el.child(bitrate(stream, cx)))
            .when(!stream.marks.is_empty(), |el| el.child(marks(stream, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("stream-history")
                            .outline()
                            .small()
                            .label(tr("Ver el historial", "See the history"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                (this.shown, this.single, this.deleting) = (None, false, false);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("stream-delete")
                            .ghost()
                            .small()
                            .label(if deleting { tr("Pulsa otra vez para borrarlo", "Press again to delete it") } else { tr("Borrar", "Delete") })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if !std::mem::replace(&mut this.deleting, true) {
                                    cx.notify();
                                    return;
                                }
                                (this.shown, this.single, this.deleting) = (None, false, false);
                                this.streams.update(cx, |s, cx| s.remove(started, cx));
                            })),
                    ),
            )
    }

    fn year(&self, all: Vec<Stream>, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut years: Vec<i32> = all.iter().map(year_of).collect();
        years.push(Local::now().year());
        years.sort_unstable();
        years.dedup();
        let of_year: Vec<&Stream> = all.iter().filter(|s| year_of(s) == self.year).collect();
        let longest = of_year.iter().map(|s| s.secs).max();
        let rows: Vec<_> = of_year
            .iter()
            .rev()
            .map(|s| {
                let started = s.started;
                let mut detail = vec![duration(s.secs)];
                if s.viewers_reads > 0 {
                    detail.push(trf!("pico de {}", "peak of {}", number(s.peak)));
                }
                h_flex()
                    .id(("stream", started as u64))
                    .px_3()
                    .py_2()
                    .gap_2()
                    .rounded(cx.theme().radius)
                    .cursor_pointer()
                    .hover(|el| el.bg(super::palette::row_hover()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        (this.shown, this.deleting) = (Some(started), false);
                        this.streams.update(cx, |s, cx| s.kick_views(started, &[0], cx));
                        cx.notify();
                    }))
                    .child(div().flex_1().text_sm().child(date_label(s)))
                    .child(div().text_xs().text_color(muted).child(detail.join(" · ")))
                    .child(Icon::from(IconName::ChevronRight).with_size(px(14.)).text_color(muted))
            })
            .collect();
        v_flex()
            .debug_selector(|| "stream-history".into())
            .gap_4()
            .child(heading(tr("Tus directos", "Your streams"), &format!("{} · {}", self.year, headline(&of_year)), cx))
            .when(years.len() > 1, |el| {
                el.child(h_flex().gap_1().children(years.into_iter().rev().map(|year| {
                    Button::new(("year", year as usize)).small().outline().label(year.to_string()).selected(year == self.year).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.year = year;
                            cx.notify();
                        }),
                    )
                })))
            })
            .map(|el| match of_year.is_empty() {
                true => el.child(div().text_sm().text_color(muted).child(tr(
                    "Cuando termines un directo de más de un minuto, su resumen aparecerá aquí.",
                    "When you finish a stream longer than a minute, its summary will show up here.",
                ))),
                false => el
                    .child(body(&total(of_year.iter().copied()), None, longest, cx))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(section(tr("Cada directo", "Each stream")))
                            .child(div().max_h(px(220.)).overflow_y_scrollbar().child(v_flex().children(rows))),
                    ),
            })
            .child(div().text_xs().text_color(muted).child(tr(
                "Se guarda solo en este equipo. No se envía a ninguna parte.",
                "Saved only on this PC. It isn't sent anywhere.",
            )))
    }
}

fn heading(title: &'static str, detail: &str, cx: &App) -> Div {
    v_flex()
        .child(div().text_lg().font_family(super::HEADING_FONT).font_weight(FontWeight::BOLD).child(title))
        .child(div().text_sm().text_color(cx.theme().muted_foreground).child(detail.to_string()))
}

fn warning(name: &str, cause: Cause, kbps: u32, target: u32) -> String {
    let (kbps, target) = (number(kbps.into()), number(target.into()));
    match cause {
        Cause::Network => trf!(
            "{name}: la conexión con la plataforma no da abasto. Se envían {kbps} de {target} kbps.",
            "{name}: the connection to the platform can't keep up. Sending {kbps} of {target} kbps."
        ),
        Cause::Frames => trf!(
            "{name}: el PC va justo y faltan fotogramas. Se envían {kbps} de {target} kbps.",
            "{name}: the PC is struggling and frames are missing. Sending {kbps} of {target} kbps."
        ),
        Cause::Encoder | Cause::Calm => trf!(
            "{name}: el bitrate bajó en plena acción y la imagen puede verse borrosa. Se envían {kbps} de {target} kbps.",
            "{name}: the bitrate fell during action and the picture may look blurry. Sending {kbps} of {target} kbps."
        ),
    }
}

/// Por qué bajó el bitrate, en una frase.
fn verdict(s: &Summary) -> String {
    let time = |secs: u64| if secs < 60 { format!("{secs} s") } else { format!("{} min {} s", secs / 60, secs % 60) };
    match s.problem() {
        Some((Cause::Network, secs)) => trf!("La conexión no dio abasto durante {}", "The connection couldn't keep up for {}", time(secs)),
        Some((Cause::Frames, secs)) => trf!("Al PC le faltaron fotogramas durante {}", "The PC missed frames for {}", time(secs)),
        Some((_, secs)) => trf!("Bajó en plena acción durante {}", "It fell during action for {}", time(secs)),
        None if s.calm > 0 => tr("Sin problemas: bajó cuando la imagen necesitaba menos", "No problems: it fell when the picture needed less").into(),
        None => tr("Sin problemas", "No problems").into(),
    }
}

fn section(title: &'static str) -> Div {
    div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title)
}

/// La plataforma que se llama así; un destino con nombre propio no es de ninguna.
fn platform(name: &str) -> Platform {
    Platform::ALL.into_iter().find(|p| *p != Platform::Custom && name.starts_with(p.label())).unwrap_or(Platform::Custom)
}

/// Cómo fue la señal en cada destino: bien o qué pasó. Las cifras, al pasar el ratón.
fn bitrate(stream: &Stream, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let chips = stream.bitrate.iter().enumerate().map(|(ix, (name, s))| {
        let (average, target, low) = (number(s.average()), number(s.target.into()), number(s.low.into()));
        let at = streams::clock(s.low_at);
        let tip = trf!(
            "{}\nMedia: {average} de {target} kbps\nMínimo: {low} kbps, en {at}",
            "{}\nAverage: {average} of {target} kbps\nLowest: {low} kbps, at {at}",
            verdict(s)
        );
        let (icon, color) = match s.problem() {
            Some(_) => (IconName::TriangleAlert, super::palette::warn()),
            None => (IconName::Check, super::palette::ok()),
        };
        h_flex()
            .id(("stream-signal", ix))
            .px_3()
            .py_1p5()
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(super::palette::panel())
            .text_sm()
            .child(super::platform_logo_sized(platform(name), 16., muted))
            .child(name.clone())
            .child(Icon::from(icon).with_size(px(14.)).text_color(color))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    });
    let problems = stream.bitrate.iter().filter(|(_, s)| s.problem().is_some()).map(|(name, s)| format!("{name}: {}", verdict(s)));
    v_flex()
        .debug_selector(|| "stream-bitrate".into())
        .gap_2()
        .child(section(tr("Calidad de la señal", "Signal quality")))
        .child(h_flex().flex_wrap().gap_2().children(chips))
        .children(problems.map(|text| div().text_xs().text_color(super::palette::warn()).child(text)))
        .when(!stream.frames.is_empty(), |el| el.child(lost_frames(stream, cx)))
}

/// Más de uno de cada cien perdidos se nota.
const MANY_LOST: f64 = 1.0;

fn percent(part: u64, whole: u64) -> f64 {
    if whole > 0 { part as f64 * 100. / whole as f64 } else { 0. }
}

/// Cuántos fotogramas se perdieron, cuándo y por qué.
fn lost_frames(stream: &Stream, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let lagged: u64 = stream.losses.iter().filter(|l| l.name.is_empty()).map(|l| l.frames).sum();
    let (lost, sent) = stream.frames.values().fold((lagged, 0), |sum, (lost, sent)| (sum.0 + lost, sum.1 + sent));
    let worst = stream.frames.values().map(|(lost, sent)| percent(*lost, *sent)).fold(0., f64::max);
    let (text, color) = if lost == 0 {
        (tr("No se perdió ningún fotograma.", "No frames were dropped.").to_string(), super::palette::ok())
    } else if worst < MANY_LOST {
        let text = trf!(
            "{} fotogramas perdidos de {}: no se nota.",
            "{} frames dropped out of {}: not noticeable.",
            number(lost),
            number(sent)
        );
        (text, super::palette::ok())
    } else {
        let text = trf!("{} fotogramas perdidos de {}.", "{} frames dropped out of {}.", number(lost), number(sent));
        (text, super::palette::warn())
    };
    let rows = stream.losses.iter().map(|l| {
        let who: SharedString = if l.name.is_empty() { tr("Todas", "All").into() } else { l.name.clone().into() };
        let why = if l.pc { tr("El PC no llegó a tiempo", "The PC couldn't keep up") } else { tr("La conexión", "The connection") };
        h_flex()
            .gap_3()
            .text_xs()
            .text_color(muted)
            .child(div().w(px(56.)).flex_none().child(streams::clock(l.at)))
            .child(div().w(px(90.)).flex_none().truncate().child(who))
            .child(div().w(px(40.)).flex_none().text_right().child(number(l.frames)))
            .child(div().flex_1().truncate().child(why))
    });
    v_flex()
        .debug_selector(|| "stream-losses".into())
        .gap_1()
        .child(div().text_xs().text_color(color).child(text))
        .when(!stream.losses.is_empty(), |el| el.child(div().max_h(px(96.)).overflow_y_scrollbar().child(v_flex().children(rows))))
}

/// Los momentos apuntados, para copiarlos.
fn marks(stream: &Stream, cx: &App) -> Div {
    let list = streams::mark_list(&stream.marks);
    let copied = list.clone();
    v_flex()
        .debug_selector(|| "stream-marks".into())
        .gap_1()
        .child(
            h_flex()
                .child(div().flex_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(tr("Momentos marcados", "Marked moments")))
                .child(
                    Button::new("stream-marks-copy")
                        .outline()
                        .xsmall()
                        .label(tr("Copiar", "Copy"))
                        .tooltip(tr("En la descripción de un vídeo de YouTube son sus capítulos", "In a YouTube video description they become its chapters"))
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            window.push_notification(gpui_kit::component::notification::Notification::info(tr("Momentos copiados", "Moments copied")), cx);
                        }),
                ),
        )
        .child(
            div().max_h(px(140.)).overflow_y_scrollbar().child(
                v_flex().text_sm().text_color(cx.theme().muted_foreground).children(list.lines().skip(1).map(|l| div().truncate().child(l.to_string()))),
            ),
        )
}

/// Una tarjeta por plataforma, la de más público primero, sólo con lo que tiene algo que contar.
fn by_platform(s: &Stream, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let shares = s.split();
    let mut names: Vec<&String> = s.platforms.keys().chain(shares.keys()).collect::<BTreeSet<_>>().into_iter().collect();
    names.sort_by_key(|name| std::cmp::Reverse(s.platforms.get(*name).copied().unwrap_or(0)));

    let cards: Vec<_> = names
        .iter()
        .map(|name| {
            let share = shares.get(*name).cloned().unwrap_or_default();
            let counts = [
                (lucide("eye"), tr("Vistas", "Views"), s.views.get(*name).copied().unwrap_or(0)),
                (AppIcon::Users.icon(), tr("Personas que pasaron", "People who came by"), s.visitors.get(*name).copied().unwrap_or(0)),
                (AppIcon::MessageSquare.icon(), tr("Mensajes", "Messages"), share.messages),
                (AppIcon::MessagesSquare.icon(), tr("Escribieron", "People chatting"), share.people),
                (AppIcon::BadgeCheck.icon(), tr("Seguidores nuevos", "New followers"), share.followers),
                (AppIcon::Star.icon(), tr("Suscripciones", "Subscriptions"), share.subs),
                (AppIcon::Gift.icon(), tr("Regaladas", "Gifted"), share.gifts),
                (AppIcon::Megaphone.icon(), tr("Raids", "Raids"), share.raids),
            ];
            let counts = counts.into_iter().filter(|(.., n)| *n > 0).map(|(icon, label, n)| (icon, label, number(n)));
            let received = share.money.iter().map(|(currency, n)| (AppIcon::Sparkles.icon(), tr("Recibido", "Received"), money(*n, currency)));
            let rows: Vec<_> = counts.chain(received).collect();
            let peak = s.platforms.get(*name).map(|peak| {
                let label = match s.average_on(name) {
                    Some(average) => trf!("de pico · {} de media", "peak · {} on average", number(average)),
                    None => tr("espectadores de pico", "peak viewers").to_string(),
                };
                h_flex()
                    .items_baseline()
                    .gap_1p5()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child(number(*peak)))
                    .child(div().text_xs().text_color(muted).child(label))
            });
            v_flex()
                .flex_1()
                .min_w_0()
                .p_3()
                .gap_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(super::palette::panel())
                .child(
                    h_flex()
                        .gap_2()
                        .child(super::platform_logo_sized(platform(name), 18., muted))
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(name.to_string())),
                )
                .children(peak)
                .children(rows.into_iter().map(|(icon, label, value)| {
                    h_flex()
                        .gap_1p5()
                        .text_xs()
                        .child(icon.with_size(px(13.)).text_color(muted))
                        .child(div().flex_1().min_w_0().truncate().text_color(muted).child(label))
                        .child(div().flex_none().text_sm().font_weight(FontWeight::SEMIBOLD).child(value))
                }))
        })
        .collect();

    // Lo que no se ve y por qué, sólo para quien lo busque.
    let missing = |name: &str| s.platforms.contains_key(name) && !s.views.contains_key(name);
    let mut notes = Vec::new();
    if missing("Twitch") {
        notes.push(tr("Twitch no comparte sus vistas: están en tu panel de Twitch.", "Twitch doesn't share its views: see your Twitch dashboard."));
    }
    if missing("Kick") {
        notes.push(tr("Kick da sus vistas unos minutos después de terminar.", "Kick gives its views a few minutes after the stream ends."));
    }
    if s.visitors.contains_key("Twitch") {
        notes.push(tr("«Personas que pasaron» cuenta sólo a quienes tenían la sesión iniciada.", "“People who came by” only counts signed-in viewers."));
    }
    let known: u64 = shares.values().map(|s| s.followers + s.subs + s.gifts + s.raids).sum();
    if known < s.followers + s.subs + s.gifts + s.raids {
        notes.push(tr(
            "Los directos antiguos no guardaban de dónde era cada seguidor: sólo el total.",
            "Older streams didn't save where each follower came from: only the total.",
        ));
    }
    let notes = notes.join("\n");
    v_flex()
        .debug_selector(|| "stream-platforms".into())
        .gap_2()
        .child(h_flex().gap_1p5().child(section(tr("Por plataforma", "By platform"))).when(!notes.is_empty(), |el| {
            el.child(
                div()
                    .id("stream-notes")
                    .child(Icon::from(IconName::Info).with_size(px(14.)).text_color(muted))
                    .tooltip(move |window, cx| Tooltip::new(notes.clone()).build(window, cx)),
            )
        }))
        .child(h_flex().items_stretch().gap_2().children(cards))
}

/// Quienes más escribieron, con una barra que los compara.
fn top_chatters(s: &Stream, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let top = s.top(TOP);
    let most = top.first().map_or(1, |(_, c)| c.messages.max(1));
    v_flex().gap_2().child(section(tr("Quienes más escribieron", "Top chatters"))).children(top.into_iter().map(|(from, c)| {
        h_flex()
            .gap_2()
            .text_sm()
            .child(super::platform_logo_sized(platform(from), 14., muted))
            .child(div().w(px(170.)).flex_none().truncate().child(c.name.clone()))
            .child(
                div().flex_1().h(px(6.)).rounded_full().bg(theme.muted).child(
                    div().h_full().rounded_full().bg(super::palette::accent()).w(relative((c.messages as f32 / most as f32).max(0.02))),
                ),
            )
            .child(div().w(px(48.)).flex_none().text_right().font_weight(FontWeight::SEMIBOLD).child(number(c.messages)))
    }))
}

/// Lo de un directo o un año: primero lo de todas las plataformas y luego cada una.
fn body(s: &Stream, people: Option<u64>, longest: Option<u64>, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    // Icono, cifra, qué es y un detalle.
    let mut figures: Vec<(Icon, String, &str, String)> = Vec::new();
    if let Some(average) = s.average() {
        let detail = trf!("{} de media", "{} on average", number(average));
        figures.push((lucide("eye"), number(s.peak), tr("Pico de espectadores", "Peak viewers"), detail));
    }
    if s.messages > 0 {
        let detail = people.map(|n| match n {
            1 => tr("de 1 persona", "from 1 person").to_string(),
            n => trf!("de {} personas", "from {} people", number(n)),
        });
        figures.push((AppIcon::MessageSquare.icon(), number(s.messages), tr("Mensajes del chat", "Chat messages"), detail.unwrap_or_default()));
    }
    let counts = [
        (AppIcon::BadgeCheck, tr("Seguidores nuevos", "New followers"), s.followers),
        (AppIcon::Star, tr("Suscripciones", "Subscriptions"), s.subs),
        (AppIcon::Gift, tr("Suscripciones regaladas", "Gifted subscriptions"), s.gifts),
        (AppIcon::Megaphone, tr("Raids recibidas", "Raids received"), s.raids),
        (AppIcon::Film, tr("Clips guardados", "Clips saved"), s.clips),
    ];
    figures.extend(counts.into_iter().filter(|(.., n)| *n > 0).map(|(icon, label, n)| (icon.icon(), number(n), label, String::new())));
    figures.extend(s.money.iter().map(|(currency, n)| (AppIcon::Sparkles.icon(), money(*n, currency), tr("Recibido", "Received"), String::new())));
    if let Some(secs) = longest {
        figures.push((AppIcon::Timer.icon(), duration(secs), tr("El directo más largo", "Longest stream"), String::new()));
    }
    let only_time = s.average().is_none() && s.messages == 0;
    let split = !s.platforms.is_empty() || !s.shares.is_empty() || !s.chatters.is_empty();
    v_flex()
        .gap_4()
        .when(!figures.is_empty(), |el| {
            let columns = figures.len().min(3) as u16;
            el.child(v_flex().gap_2().when(split, |el| el.child(section(tr("Todas las plataformas", "All platforms")))).child(
                div().grid().grid_cols(columns).gap_2().children(figures.into_iter().map(|(icon, value, label, detail)| {
                    h_flex()
                        .items_start()
                        .p_3()
                        .gap_3()
                        .rounded(theme.radius)
                        .bg(super::palette::row_selected())
                        .child(div().pt_1().child(icon.with_size(px(18.)).text_color(super::palette::accent())))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().text_xl().font_weight(FontWeight::BOLD).child(value))
                                .child(div().text_xs().child(label))
                                .when(!detail.is_empty(), |el| el.child(div().text_xs().text_color(muted).child(detail))),
                        )
                })),
            ))
        })
        .when(split, |el| el.child(by_platform(s, cx)))
        .when(!s.chatters.is_empty(), |el| el.child(top_chatters(s, cx)))
        .when(only_time, |el| {
            el.child(div().text_xs().text_color(muted).child(tr(
                "Para ver también espectadores y chat, conecta tus cuentas en Ajustes → Emisión.",
                "To see viewers and chat too, connect your accounts in Settings → Stream.",
            )))
        })
}

#[cfg(test)]
mod tests {
    use super::{Entry, Kind, Platform, Stream, add, duration, money, number};

    #[test]
    fn counts_what_the_notices_say() {
        let mut s = Stream::default();
        let entry = |kind, count, money: Option<(f64, &str)>| Entry {
            platform: Platform::Kick,
            kind,
            who: String::new(),
            what: String::new(),
            note: String::new(),
            count,
            money: money.map(|(n, c)| (n, c.to_string())),
        };
        add(&mut s, &entry(Kind::Follow, 3, None));
        add(&mut s, &entry(Kind::Gift, 5, None));
        add(&mut s, &entry(Kind::Resubscription, 1, None));
        add(&mut s, &entry(Kind::Money, 1, Some((1500., "ARS"))));
        add(&mut s, &entry(Kind::Money, 1, None));
        assert_eq!((s.followers, s.gifts, s.subs), (3, 5, 1));
        assert_eq!(s.money["ARS"], 1500.);
        add(&mut s, &Entry { platform: Platform::Custom, ..entry(Kind::Money, 1, Some((500., "ARS"))) });
        let kick = &s.shares["Kick"];
        assert_eq!((kick.followers, kick.gifts, kick.subs, kick.money["ARS"]), (3, 5, 1, 1500.));
        assert_eq!((s.money["ARS"], s.shares.len()), (2000., 1), "lo de fuera sólo va al total");
        assert_eq!((duration(59), duration(3600), duration(5430)), ("0 min".into(), "1 h".into(), "1 h 30 min".into()));
        assert_eq!((money(1500., "ARS"), money(4.2, "USD")), ("1.500 ARS".into(), "4,20 USD".into()));
        assert_eq!((number(999), number(1_234_567)), ("999".into(), "1.234.567".into()));
    }
}
