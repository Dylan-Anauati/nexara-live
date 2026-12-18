//! Historial de directos: apunta lo que pasa en cada emisión, enseña el resumen
//! al terminar y guarda los anteriores. Todo se queda en este equipo.

use super::activity::{Activity, Entry, Kind};
use super::chat::{Badge, Chat, Incoming};
use super::main_view::MainView;
use crate::i18n::{is_english, tr};
use crate::streams::{self, MIN_SECS, Stream, total};
use chrono::{Datelike as _, Local, TimeZone as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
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
        Self { main, path, all, live: None, _subs: subs }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let m = main.read(cx);
        let secs = m.engine.is_streaming().then(|| m.engine.live_secs());
        let counts = [("Twitch", m.viewers.twitch), ("YouTube", m.viewers.youtube), ("Kick", m.viewers.kick)];
        // Una emisión sólo de prueba no la ve nadie: no es un directo.
        let mut dests = m.config.destinations.iter().filter(|d| d.enabled && d.is_configured()).peekable();
        let test = dests.peek().is_some() && dests.all(|d| d.test_mode());
        self.follow(secs, test, &counts, cx);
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
        self.save();
        let Some(live) = self.live.take().filter(|s| s.secs >= MIN_SECS) else { return };
        let started = live.started;
        self.all.push(live.trimmed());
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

    fn remove(&mut self, started: i64, cx: &mut Context<Self>) {
        self.all.retain(|s| s.started != started);
        let mut all = self.all.clone();
        all.extend(self.live.as_ref().filter(|s| s.secs >= MIN_SECS).map(Stream::trimmed));
        self.write(&all);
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
    pub fn all(&self) -> &[Stream] {
        &self.all
    }
}

fn is_owner(badges: &[Badge]) -> bool {
    badges.iter().any(|badge| match badge {
        Badge::Owner => true,
        Badge::Twitch((set, _)) => set == "broadcaster",
        _ => false,
    })
}

fn add(stream: &mut Stream, entry: &Entry) {
    let count = u64::from(entry.count);
    match entry.kind {
        Kind::Follow => stream.followers += count,
        Kind::Subscription | Kind::Resubscription => stream.subs += count,
        Kind::Gift => stream.gifts += count,
        Kind::Raid => stream.raids += count,
        Kind::Reward => {}
        Kind::Money => {
            if let Some((amount, currency)) = &entry.money {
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
    window.open_dialog(cx, move |dialog, _, _| dialog.w(px(560.)).child(view.clone()));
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
            .child(heading(title, &date_label(stream), cx))
            .child(body(stream, Some(stream.people), None, cx))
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
                    .child(div().max_h(px(220.)).overflow_y_scrollbar().child(v_flex().children(rows))),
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

/// Las cifras de un directo o de un año: sólo las que tienen algo que contar.
fn body(s: &Stream, people: Option<u64>, longest: Option<u64>, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let mut figures = vec![(tr("En directo", "Live"), duration(s.secs))];
    figures.extend(longest.map(|secs| (tr("El más largo", "Longest"), duration(secs))));
    if let Some(average) = s.average() {
        figures.push((tr("Pico de espectadores", "Peak viewers"), number(s.peak)));
        figures.push((tr("Espectadores de media", "Average viewers"), number(average)));
    }
    let counts = [
        (tr("Mensajes del chat", "Chat messages"), s.messages),
        (tr("Personas en el chat", "People chatting"), people.unwrap_or(0)),
        (tr("Seguidores nuevos", "New followers"), s.followers),
        (tr("Suscripciones", "Subscriptions"), s.subs),
        (tr("Suscripciones regaladas", "Gifted subscriptions"), s.gifts),
        (tr("Raids recibidas", "Raids received"), s.raids),
        (tr("Clips guardados", "Clips saved"), s.clips),
    ];
    figures.extend(counts.into_iter().filter(|(_, n)| *n > 0).map(|(label, n)| (label, number(n))));
    figures.extend(s.money.iter().map(|(currency, amount)| (tr("Recibido", "Received"), money(*amount, currency))));
    let only_time = s.average().is_none() && s.messages == 0;
    let top = s.top(TOP);
    v_flex()
        .gap_4()
        .child(div().grid().grid_cols(3).gap_2().children(figures.into_iter().map(|(label, value)| {
            v_flex()
                .p_3()
                .gap_0p5()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(super::palette::panel())
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(value))
                .child(div().text_xs().text_color(muted).child(label))
        })))
        .when(s.platforms.len() > 1, |el| {
            let peaks = s.platforms.iter().map(|(name, n)| format!("{name} {}", number(*n))).collect::<Vec<_>>().join(" · ");
            el.child(div().text_xs().text_color(muted).child(trf!("Pico en cada plataforma: {peaks}", "Peak on each platform: {peaks}")))
        })
        .when(!top.is_empty(), |el| {
            el.child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(tr("Quienes más escribieron", "Top chatters")))
                    .children(top.into_iter().map(|c| {
                        h_flex()
                            .text_sm()
                            .gap_2()
                            .child(div().flex_1().min_w_0().truncate().child(c.name.clone()))
                            .child(div().text_xs().text_color(muted).child(match c.messages {
                                1 => tr("1 mensaje", "1 message").to_string(),
                                n => trf!("{} mensajes", "{} messages", number(n)),
                            }))
                    })),
            )
        })
        .when(only_time, |el| {
            el.child(div().text_xs().text_color(muted).child(tr(
                "Para ver también espectadores y chat, conecta tus cuentas en Ajustes → Emisión.",
                "To see viewers and chat too, connect your accounts in Settings → Stream.",
            )))
        })
}

#[cfg(test)]
mod tests {
    use super::{Entry, Kind, Stream, add, duration, money, number};
    use crate::config::Platform;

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
        assert_eq!((duration(59), duration(3600), duration(5430)), ("0 min".into(), "1 h".into(), "1 h 30 min".into()));
        assert_eq!((money(1500., "ARS"), money(4.2, "USD")), ("1.500 ARS".into(), "4,20 USD".into()));
        assert_eq!((number(999), number(1_234_567)), ("999".into(), "1.234.567".into()));
    }
}
