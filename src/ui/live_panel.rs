//! Panel lateral: el chat combinado de Twitch, YouTube y Kick y la información
//! del stream. Cada uno se puede sacar a su propia ventana (ver `ui::floating`).

use super::chat::{self, Chat};
use super::kick::Kick;
use super::kick_account::KickAccount;
use super::main_view::MainView;
use super::floating::PanelDrag;
use super::go_live::GoLive;
use super::twitch::{Twitch, lucide};
use super::youtube::YouTube;
use super::{AppIcon, palette};
use crate::config::{DockPanel, Platform};
use crate::i18n::tr;
use crate::kick::Status as KickStatus;
use crate::twitch::chat::ChatStatus;
use crate::twitch::commands;
use crate::youtube::chat::Status as YtStatus;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, Position};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::message_scroller::MessageScroller;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub const PANEL_WIDTH: f32 = 340.;

/// Botón de la barra superior que muestra u oculta el panel.
pub fn toggle_button(selected: bool) -> Button {
    Button::new("toggle-chat-panel")
        .ghost()
        .small()
        .icon(AppIcon::MessageSquare.icon())
        .selected(selected)
        .tooltip(tr("Panel de chat e información del stream", "Chat and stream info panel"))
}

/// A qué chats se envía lo que se escribe (si hay varios conectados).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendTarget {
    All,
    Twitch,
    YouTube,
    Kick,
}

impl SendTarget {
    fn label(self) -> &'static str {
        match self {
            SendTarget::All => tr("Todos los chats", "All chats"),
            SendTarget::Twitch => tr("Sólo Twitch", "Twitch only"),
            SendTarget::YouTube => tr("Sólo YouTube", "YouTube only"),
            SendTarget::Kick => tr("Sólo Kick", "Kick only"),
        }
    }
}

fn message_hint() -> &'static str {
    tr("Enviar un mensaje", "Send a message")
}

/// Aviso de sesión caducada de cualquiera de los chats.
fn session_expired() -> &'static str {
    tr("Sesión caducada: vuelve a conectar en Ajustes → Emisión", "Session expired: reconnect in Settings → Stream")
}

pub struct LivePanel {
    main: Entity<MainView>,
    chat: Entity<Chat>,
    twitch: Entity<Twitch>,
    youtube: Entity<YouTube>,
    kick: Entity<Kick>,
    kick_account: Entity<KickAccount>,
    /// Lo que enseña esta ventana si no es el panel lateral.
    part: Option<DockPanel>,
    /// Pestaña elegida en el panel lateral.
    tab: DockPanel,
    /// Las pestañas que hay (ver `MainView::side_panels`).
    tabs: Vec<DockPanel>,
    target: SendTarget,
    message: Entity<InputState>,
    info: Entity<GoLive>,
    /// Sugerencia de comando seleccionada y si el usuario cerró la lista (Esc).
    suggestion_ix: usize,
    suggestions_dismissed: bool,
    /// Idioma del texto de ejemplo del mensaje (`true`: inglés). Se rehace al
    /// pintar si ha cambiado.
    placeholders_english: bool,
    /// Veces que se ha construido (para comprobar qué se repinta).
    #[cfg(test)]
    renders: usize,
    _subs: Vec<Subscription>,
}

impl LivePanel {
    /// `part`: `None`, el panel lateral con sus pestañas; si no, sólo eso, en su
    /// propia ventana.
    pub fn new(main: Entity<MainView>, part: Option<DockPanel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (chat, twitch, youtube, kick, kick_account) = {
            let m = main.read(cx);
            (m.chat.clone(), m.twitch.clone(), m.youtube.clone(), m.kick.clone(), m.kick_account.clone())
        };
        let message = cx.new(|cx| InputState::new(window, cx).placeholder(message_hint()));
        let info = cx.new(|cx| GoLive::panel(&main, window, cx));
        let _subs = vec![
            cx.observe(&chat, |_, _, cx| cx.notify()),
            cx.observe(&youtube, |_, _, cx| cx.notify()),
            cx.observe(&kick, |_, _, cx| cx.notify()),
            cx.observe(&kick_account, |_, _, cx| cx.notify()),
            cx.observe(&twitch, |_, _, cx| cx.notify()),
            // Al sacar o devolver el chat o la información cambian las pestañas.
            cx.observe(&main, |this: &mut Self, main, cx| {
                if main.read(cx).side_panels(cx) != this.tabs {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&message, window, |this: &mut Self, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.on_enter(window, cx),
                InputEvent::Change => {
                    this.suggestion_ix = 0;
                    this.suggestions_dismissed = false;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        Self {
            main,
            chat,
            twitch,
            youtube,
            kick,
            kick_account,
            part,
            tab: part.unwrap_or(DockPanel::Chat),
            tabs: Vec::new(),
            target: SendTarget::All,
            message,
            info,
            suggestion_ix: 0,
            suggestions_dismissed: false,
            placeholders_english: crate::i18n::is_english(),
            #[cfg(test)]
            renders: 0,
            _subs,
        }
    }

    /// Pone el texto de ejemplo en el idioma actual si ha cambiado desde la última vez.
    fn sync_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let english = crate::i18n::is_english();
        if english == self.placeholders_english {
            return;
        }
        self.placeholders_english = english;
        self.message.update(cx, |s, cx| s.set_placeholder(message_hint(), window, cx));
    }

    /// (Twitch, YouTube, Kick): chats conectados a los que se puede escribir.
    fn available(&self, cx: &App) -> (bool, bool, bool) {
        let t = self.twitch.read(cx);
        let y = self.youtube.read(cx);
        (t.user.is_some() && !t.expired, y.channel.is_some() && !y.expired, self.kick_account.read(cx).can_write())
    }

    /// (Twitch, YouTube, Kick): a dónde va el próximo mensaje según el selector.
    fn targets(&self, cx: &App) -> (bool, bool, bool) {
        let (twitch, youtube, kick) = self.available(cx);
        match self.target {
            SendTarget::Twitch if twitch => (true, false, false),
            SendTarget::YouTube if youtube => (false, true, false),
            SendTarget::Kick if kick => (false, false, true),
            // Todos, o el elegido ya no está conectado: se usan los que queden.
            _ => (twitch, youtube, kick),
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.message.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let (to_twitch, to_youtube, to_kick) = self.targets(cx);
        let command = text.trim_start().starts_with('/');
        let mut sent = false;
        if to_twitch {
            sent |= self.twitch.update(cx, |t, cx| t.send_chat(&text, cx));
        } else if command {
            self.chat.update(cx, |c, cx| c.push(chat::Line::Error(tr("Los comandos sólo funcionan en el chat de Twitch", "Commands only work in the Twitch chat").into()), cx));
        }
        if to_youtube && !command {
            sent |= self.youtube.update(cx, |y, cx| y.send_message(&text, cx));
        }
        if to_kick && !command {
            sent |= self.kick_account.update(cx, |k, cx| k.send_message(&text, cx));
        }
        if !to_twitch && !to_youtube && !to_kick {
            self.chat.update(cx, |c, cx| c.push(chat::Line::Error(tr("Conecta Twitch, YouTube o Kick para escribir en el chat", "Connect Twitch, YouTube or Kick to write in the chat").into()), cx));
        }
        if sent {
            self.message.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.main.update(cx, |m, cx| {
            m.config.ui.twitch_panel = false;
            m.settings_changed(cx);
        });
    }
}

impl LivePanel {
    /// Avisos de estado de cada chat (conectando, desconectado, sesión caducada…).
    fn chat_statuses(&self, cx: &App) -> Vec<(Platform, String, Hsla)> {
        let muted = cx.theme().muted_foreground;
        let mut statuses = Vec::new();
        let t = self.twitch.read(cx);
        if t.user.is_some() {
            match &t.chat_status {
                _ if t.expired => statuses.push((Platform::Twitch, session_expired().into(), palette::warn())),
                ChatStatus::Connected => {}
                ChatStatus::Connecting => {
                    statuses.push((Platform::Twitch, tr("Conectando al chat…", "Connecting to chat…").into(), muted))
                }
                ChatStatus::Disconnected(error) => statuses.push((
                    Platform::Twitch,
                    trf!("Chat desconectado, reintentando… ({error})", "Chat disconnected, retrying… ({error})"),
                    palette::warn(),
                )),
            }
        }
        let y = self.youtube.read(cx);
        if y.channel.is_some() {
            match &y.status {
                _ if y.expired => statuses.push((Platform::YouTube, session_expired().into(), palette::warn())),
                YtStatus::Live { .. } | YtStatus::Waiting => {}
                YtStatus::Error(error) => statuses.push((Platform::YouTube, error.clone(), palette::warn())),
            }
        }
        let k = self.kick.read(cx);
        if !k.channel.is_empty() {
            match &k.status {
                KickStatus::Connected => {}
                KickStatus::Connecting => {
                    statuses.push((Platform::Kick, tr("Conectando al chat…", "Connecting to chat…").into(), muted))
                }
                KickStatus::Error(error) => statuses.push((Platform::Kick, error.clone(), palette::warn())),
            }
        }
        if self.kick_account.read(cx).needs_chat_permission() {
            statuses.push((
                Platform::Kick,
                tr("Para escribir, vuelve a conectar en Ajustes → Emisión", "To write, reconnect in Settings → Stream").into(),
                muted,
            ));
        }
        statuses
    }

    fn chat_tab(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let statuses = self.chat_statuses(cx);
        let c = self.chat.read(cx);
        let empty = c.lines().is_empty();
        // Los avisos del moderador cuya línea no se ve entera se fijan encima del chat. Se decide
        // al colocar la lista, en el mismo frame: `alert_rows` apunta dónde ha quedado cada línea.
        let alert_rows: Rc<RefCell<HashMap<u64, Bounds<Pixels>>>> = Rc::default();
        let alerts: Vec<(u64, AnyElement)> = c
            .alerts()
            .iter()
            .map(|(key, message)| (*key, chat::pinned_alert(c, *key, message, self.chat.downgrade(), cx)))
            .collect();
        let rows = alert_rows.clone();
        let scroller_state = c.scroller.clone();
        let (twitch_ok, youtube_ok, kick_ok) = self.available(cx);
        let writable = (twitch_ok && self.twitch.read(cx).chat_status == ChatStatus::Connected)
            || (youtube_ok && self.youtube.read(cx).is_live())
            || kick_ok;
        let (weak_chat, weak_twitch) = (self.chat.downgrade(), self.twitch.downgrade());
        let scroller = MessageScroller::new("live-chat", scroller_state, move |ix, _, cx| {
            let (Some(chat), Some(twitch)) = (weak_chat.upgrade(), weak_twitch.upgrade()) else {
                return div().into_any_element();
            };
            let c = chat.read(cx);
            let Some(line) = c.lines().get(ix) else { return div().into_any_element() };
            let row = chat::chat_line(c, line, twitch.read(cx), chat.downgrade(), cx);
            let key = line.key;
            if !c.alerts().iter().any(|(alert, _)| *alert == key) {
                return row;
            }
            let rows = rows.clone();
            let note_bounds = canvas(move |bounds, _, _| _ = rows.borrow_mut().insert(key, bounds), |_, _, _, _| {});
            div().relative().child(row).child(note_bounds.absolute().top_0().left_0().size_full()).into_any_element()
        })
        .with_jump_button_label(tr("Ir a lo último", "Jump to latest"))
        .with_row_style(StyleRefinement::default().px_2().pb(px(2.)))
        .size_full();
        let send = Button::new("chat-send")
            .primary()
            .icon(AppIcon::Send.icon())
            .tooltip(tr("Enviar (Intro)", "Send (Return)"))
            .disabled(!writable)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.send(window, cx)));
        v_flex()
            .flex_1()
            .min_h_0()
            .children(statuses.into_iter().map(|(platform, text, color)| {
                h_flex()
                    .flex_none()
                    .gap_1p5()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(color)
                    .child(super::platform_logo_sized(platform, 12., theme.muted_foreground))
                    .child(div().flex_1().min_w_0().truncate().child(text))
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    // Si el panel es muy bajo, el aviso de chat vacío no se sale por debajo.
                    .overflow_hidden()
                    .debug_selector(|| "chat-messages".into())
                    .child(scroller)
                    .when(empty, |el| {
                        el.child(
                            // Sin `top_0`/`left_0` el bloque absoluto queda en su posición
                            // estática, debajo del scroller: fuera del panel, encima del dock.
                            v_flex()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .debug_selector(|| "chat-empty".into())
                                .items_center()
                                .justify_center()
                                .gap_1()
                                .text_color(theme.muted_foreground)
                                .child(AppIcon::MessageSquare.icon().with_size(px(24.)))
                                .child(div().text_sm().child(tr("Bienvenido al chat", "Welcome to the chat")))
                                .child(
                                    div()
                                        .text_xs()
                                        .child(tr(
                                            "Haz clic en un mensaje para mostrarlo en el directo",
                                            "Click a message to show it on stream",
                                        )),
                                ),
                        )
                    })
                    .child(
                        canvas(
                            move |area, window, cx| {
                                let rows = alert_rows.borrow();
                                let mut top = area.top();
                                let mut pinned = Vec::new();
                                for (key, mut alert) in alerts {
                                    let seen = |row: &Bounds<Pixels>| row.top() >= top - px(1.) && row.bottom() <= area.bottom() + px(1.);
                                    if rows.get(&key).is_some_and(seen) {
                                        continue;
                                    }
                                    let space = size(AvailableSpace::Definite(area.size.width), AvailableSpace::MinContent);
                                    let height = alert.layout_as_root(space, window, cx).height;
                                    alert.prepaint_at(point(area.left(), top), window, cx);
                                    top += height;
                                    pinned.push(alert);
                                }
                                pinned
                            },
                            |_, pinned, window, cx| {
                                for mut alert in pinned {
                                    alert.paint(window, cx);
                                }
                            },
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .p_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .relative()
                    .when_some(self.target_selector(cx), |el, selector| el.child(selector))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_suggestion(-1, cx)))
                            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_suggestion(1, cx)))
                            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                                if let Some(command) = this.selected_suggestion(cx) {
                                    this.complete(command, window, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                                if !this.suggestions(cx).is_empty() {
                                    this.suggestions_dismissed = true;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .child(Input::new(&self.message).disabled(!writable)),
                    )
                    .child(send)
                    .when_some(self.command_popup(cx), |el, popup| el.child(popup)),
            )
    }

    /// Selector de destino del mensaje, sólo con varios chats conectados a la vez.
    fn target_selector(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (twitch, youtube, kick) = self.available(cx);
        let options: Vec<SendTarget> = [(twitch, SendTarget::Twitch), (youtube, SendTarget::YouTube), (kick, SendTarget::Kick)]
            .into_iter()
            .filter_map(|(ok, target)| ok.then_some(target))
            .collect();
        if options.len() < 2 {
            return None;
        }
        let (to_twitch, to_youtube, to_kick) = self.targets(cx);
        let muted = cx.theme().muted_foreground;
        let logos = h_flex()
            .gap_0p5()
            .when(to_twitch, |el| el.child(super::platform_logo_sized(Platform::Twitch, 14., muted)))
            .when(to_youtube, |el| el.child(super::platform_logo_sized(Platform::YouTube, 14., muted)))
            .when(to_kick, |el| el.child(super::platform_logo_sized(Platform::Kick, 14., muted)));
        let weak = cx.entity().downgrade();
        // Si el elegido se desconectó, se envía a todos: que el menú lo diga.
        let current = if options.contains(&self.target) { self.target } else { SendTarget::All };
        Some(
            Button::new("chat-target")
                .ghost()
                .small()
                .child(logos)
                .tooltip(trf!("Enviar a: {}", "Send to: {}", current.label()))
                .dropdown_menu(move |mut menu, _, _| {
                    for target in std::iter::once(SendTarget::All).chain(options.iter().copied()) {
                        let weak = weak.clone();
                        menu = menu.item(PopupMenuItem::new(target.label()).checked(target == current).on_click(move |_, _, cx| {
                            weak.update(cx, |this, cx| {
                                this.target = target;
                                cx.notify();
                            })
                            .ok();
                        }));
                    }
                    menu
                })
                .into_any_element(),
        )
    }

    /// Comandos que encajan con lo escrito (vacío si no se está escribiendo uno).
    fn suggestions(&self, cx: &App) -> Vec<&'static commands::CommandInfo> {
        if self.suggestions_dismissed {
            return Vec::new();
        }
        commands::suggestions(&self.message.read(cx).value())
    }

    fn selected_suggestion(&self, cx: &App) -> Option<&'static commands::CommandInfo> {
        let suggestions = self.suggestions(cx);
        suggestions.get(self.suggestion_ix.min(suggestions.len().saturating_sub(1))).copied()
    }

    fn move_suggestion(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.suggestions(cx).len();
        if count == 0 {
            return;
        }
        let ix = self.suggestion_ix.min(count - 1) as isize + delta;
        self.suggestion_ix = ix.rem_euclid(count as isize) as usize;
        cx.stop_propagation();
        cx.notify();
    }

    /// Escribe «/comando » en el campo, con el cursor al final.
    fn complete(&mut self, command: &commands::CommandInfo, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("/{} ", command.name);
        let end = text.len() as u32;
        self.message.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.set_cursor_position(Position::new(0, end), window, cx);
        });
        self.suggestion_ix = 0;
        cx.notify();
    }

    /// Intro: si hay sugerencias, completa el comando; si ya está completo y
    /// no necesita argumentos, lo ejecuta.
    fn on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(command) = self.selected_suggestion(cx) {
            let typed = self.message.read(cx).value().trim().to_lowercase();
            let exact = typed == format!("/{}", command.name);
            if !exact || command.args.starts_with('<') {
                self.complete(command, window, cx);
                return;
            }
        }
        self.send(window, cx);
    }

    /// Lista de comandos sobre el campo de mensaje, o la ayuda del comando que se está escribiendo.
    fn command_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let suggestions = self.suggestions(cx);
        let popup = || {
            v_flex()
                .absolute()
                .bottom_full()
                .left_2()
                .right_2()
                .mb_1()
                .p_1()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_lg()
        };
        if suggestions.is_empty() {
            // Ya escrito el comando: recuerda sus argumentos.
            let text = self.message.read(cx).value();
            let name = text.strip_prefix('/')?.split_whitespace().next()?.to_lowercase();
            let command = commands::COMMANDS.iter().find(|c| c.name == name && !c.args.is_empty())?;
            return Some(
                popup()
                    .px_2()
                    .child(
                        h_flex()
                            .gap_1()
                            .text_xs()
                            .child(div().font_semibold().child(format!("/{}", command.name)))
                            .child(div().text_color(theme.muted_foreground).child(command.args)),
                    )
                    .into_any_element(),
            );
        }
        // Ventana de 8 sugerencias que contiene la seleccionada.
        const VISIBLE: usize = 8;
        let selected = self.suggestion_ix.min(suggestions.len() - 1);
        let first = selected.saturating_sub(VISIBLE - 1);
        let rows = suggestions.iter().enumerate().skip(first).take(VISIBLE).map(|(ix, command)| {
            let command: &'static commands::CommandInfo = command;
            v_flex()
                .id(("twitch-command", ix))
                .px_2()
                .py_1()
                .rounded(theme.radius)
                .cursor_pointer()
                .when(ix == selected, |el| el.bg(palette::row_selected()))
                .hover(|s| s.bg(palette::row_hover()))
                .child(
                    h_flex()
                        .gap_1()
                        .text_sm()
                        .child(div().font_semibold().child(format!("/{}", command.name)))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(command.args)),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(command.help))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.complete(command, window, cx);
                    this.message.update(cx, |s, cx| s.focus(window, cx));
                }))
        });
        Some(
            popup()
                .children(rows)
                .child(
                    div()
                        .px_2()
                        .pt_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(tr(
                            "↑↓ elegir · Tab o Intro completar · Esc cerrar",
                            "↑↓ select · Tab or Return complete · Esc close",
                        )),
                )
                .into_any_element(),
        )
    }

    /// Nombre del chat o de la información; en el panel lateral, además, se
    /// arrastra para sacarlo a su ventana.
    fn heading(&self) -> AnyElement {
        if self.part.is_some() {
            // En su ventana, el título ya está en la barra.
            return div().flex_1().into_any_element();
        }
        let (kind, (es, en)) = (self.tab, self.tab.title());
        div()
            .id("side-title")
            .debug_selector(|| "side-title".into())
            .flex_1()
            .min_w_0()
            .truncate()
            .cursor_grab()
            .text_sm()
            .font_semibold()
            .child(tr(es, en))
            .on_drag(PanelDrag(kind), |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| *drag)
            })
            .into_any_element()
    }

    /// Saca a su ventana lo que se está viendo, o lo devuelve al panel lateral.
    fn float_button(&self) -> impl IntoElement + use<> {
        let (kind, out) = (self.tab, self.part.is_some());
        let (icon, tip) = if out {
            (lucide("panel-right"), tr("Volver a la ventana principal", "Back to the main window"))
        } else {
            (Icon::default().path("midulive/picture-in-picture-2.svg"), tr("Abrir en su propia ventana", "Open in its own window"))
        };
        let main = self.main.clone();
        let button = Button::new("side-float").ghost().xsmall().icon(icon).tooltip(tip).on_click(move |_, window, cx| {
            if out {
                // En otra tarea: devolverlo cierra esta ventana.
                let main = main.clone();
                cx.defer(move |cx| main.update(cx, |m, cx| m.dock_side(kind, cx)));
                return;
            }
            // Encima de donde estaba, un poco hacia dentro.
            let bounds = window.bounds();
            let step = point(kind.window_size().width + px(60.), px(-90.));
            let origin = point(bounds.right() - step.x, bounds.top() - step.y);
            main.update(cx, |m, cx| m.float_panel(kind, origin, cx));
        });
        div().debug_selector(|| "side-float".into()).child(button)
    }
}

impl Render for LivePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        self.sync_placeholders(window, cx);
        self.tabs = self.main.read(cx).side_panels(cx);
        if self.part.is_none() && !self.tabs.contains(&self.tab) {
            self.tab = self.tabs.first().copied().unwrap_or(DockPanel::Chat);
        }
        let theme = cx.theme().clone();
        let (twitch_on, youtube_on) = (self.twitch.read(cx).user.is_some(), self.youtube.read(cx).channel.is_some());
        let dot = |ok: bool, expired: bool| if expired { palette::warn() } else if ok { palette::ok() } else { theme.muted_foreground };
        let t = self.twitch.read(cx);
        let twitch_dot = dot(t.chat_status == ChatStatus::Connected, t.expired);
        let y = self.youtube.read(cx);
        let youtube_dot = dot(y.is_live(), y.expired);
        let k = self.kick.read(cx);
        let (kick_on, kick_dot) = (!k.channel.is_empty(), dot(k.status == KickStatus::Connected, false));
        let platform = |platform: Platform, color: Hsla| {
            h_flex()
                .gap_1()
                .child(super::platform_logo_sized(platform, 16., theme.muted_foreground))
                .child(div().size(px(6.)).rounded_full().bg(color))
        };
        let header = h_flex()
            .flex_none()
            .h(px(36.))
            .pl_3()
            .pr_1()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .child(self.heading())
            .when(twitch_on, |el| el.child(platform(Platform::Twitch, twitch_dot)))
            .when(youtube_on, |el| el.child(platform(Platform::YouTube, youtube_dot)))
            .when(kick_on, |el| el.child(platform(Platform::Kick, kick_dot)))
            .child(
                h_flex().flex_none().child(self.float_button()).when(self.part.is_none(), |el| {
                    el.child(
                        Button::new("chat-panel-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip(tr("Ocultar el panel", "Hide the panel"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
                    )
                }),
            );
        let tabs = (self.part.is_none() && self.tabs.len() > 1).then(|| {
            let selected = self.tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0);
            TabBar::new("chat-panel-tabs")
                .underline()
                .small()
                .px_2()
                .selected_index(selected)
                .children(self.tabs.iter().map(|tab| {
                    let (es, en) = tab.title();
                    Tab::new().label(tr(es, en))
                }))
                .on_click(cx.listener(|this, ix: &usize, _, cx| {
                    if let Some(tab) = this.tabs.get(*ix) {
                        this.tab = *tab;
                    }
                    cx.notify();
                }))
        });
        let body = match self.tab {
            DockPanel::StreamInfo => div().flex_1().min_h_0().child(self.info.clone()),
            _ => self.chat_tab(cx),
        };
        v_flex()
            .map(|el| if self.part.is_some() { el.w_full() } else { el.w(px(PANEL_WIDTH)).flex_none().border_l_1() })
            .h_full()
            .min_h_0()
            .bg(palette::panel())
            .border_color(cx.theme().border)
            .child(header)
            .children(tabs.map(|tabs| div().flex_none().child(tabs)))
            .child(body)
    }
}

#[cfg(test)]
impl LivePanel {
    pub fn info(&self) -> &Entity<GoLive> {
        &self.info
    }

    pub fn set_tab(&mut self, tab: DockPanel, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` también exporta un `test`: el atributo que genera `gpui_kit::test` debe ser el de Rust.
    use crate::config::{Config, SourceKind, TwitchAccount, YouTubeAccount};
    use crate::ui::chat::Line;
    use crate::ui::main_view::Shell;
    use crate::ui::settings;
    use core::prelude::v1::test;
    use std::time::Duration;

    fn frame(window: &mut Window, cx: &mut App) {
        window.refresh();
        let _ = window.draw(cx);
    }

    fn config_with_accounts() -> Config {
        let dir = std::env::temp_dir().join(format!("midulive-chat-test-{}", std::process::id()));
        crate::config::use_test_dir(dir);
        let mut config = Config::default();
        config.audio.mic_enabled = false;
        config.audio.system_enabled = false;
        config.ui.twitch_panel = true;
        config.twitch = Some(TwitchAccount {
            user_id: "1".into(),
            login: "midudev".into(),
            display_name: "midudev".into(),
            access_token: "a".into(),
            refresh_token: "r".into(),
        });
        config.youtube = Some(YouTubeAccount {
            channel_id: "UC1".into(),
            title: "midudev".into(),
            access_token: "a".into(),
            refresh_token: "r".into(),
        });
        config
    }

    /// El panel está cacheado: los frames del preview (30-60 por segundo) no lo
    /// reconstruyen, pero un mensaje nuevo sí se ve.
    #[gpui_kit::test]
    fn chat_panel_is_rebuilt_only_when_it_changes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let config = config_with_accounts();
        let (handle, shell) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Shell::new(config, window, cx))
                })
            })
            .expect("open window");
        let draw = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| {
                let _ = window.draw(cx);
            })
            .unwrap()
        };
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        draw(cx);
        let (main, panel) = shell.read_with(cx, |s, _| (s.main().clone(), s.chat_panel().cloned()));
        let panel = panel.expect("el panel se muestra con una cuenta conectada");
        let chat = main.read_with(cx, |m, _| m.chat.clone());
        let renders = |cx: &mut TestAppContext| panel.read_with(cx, |p, _| p.renders);
        let start = renders(cx);
        for _ in 0..3 {
            shell.update(cx, |s, cx| s.notify_preview(cx));
            draw(cx);
        }
        assert_eq!(renders(cx), start, "los frames del preview no reconstruyen el chat");
        chat.update(cx, |c, cx| c.push(chat::Line::Notice("Hola desde el test".into()), cx));
        draw(cx);
        assert_eq!(renders(cx), start + 1, "un mensaje nuevo repinta el chat");
        main.update(cx, |m, _| m.engine.shutdown());
    }

    #[gpui_kit::test]
    #[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
    fn empty_chat_notice_stays_inside_the_panel(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let config = config_with_accounts();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(1320.), px(860.)),
            })),
            ..WindowOptions::default()
        };
        let (handle, shell) = cx
            .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
            .expect("open window");
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        let main = shell.read_with(cx, |s, _| s.main().clone());
        let mut cx = VisualTestContext::from_window(handle, cx);
        let area = cx.debug_bounds("chat-messages").expect("zona de mensajes del chat");
        let notice = cx.debug_bounds("chat-empty").expect("aviso de chat vacío");
        // Antes quedaba justo debajo de la zona de mensajes, pintado encima del dock.
        assert_eq!(notice, area, "el aviso ocupa la zona de mensajes: {notice:?} vs {area:?}");
        main.update(&mut cx, |m, _| m.engine.shutdown());
    }

    #[gpui_kit::test]
    fn clicking_anywhere_on_a_message_toggles_it_on_stream(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let config = config_with_accounts();
        let (handle, shell) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Shell::new(config, window, cx))
                })
            })
            .expect("open window");
        let main = shell.read_with(cx, |s, _| s.main().clone());
        let (twitch, chat) = main.read_with(cx, |m, _| (m.twitch.clone(), m.chat.clone()));
        twitch.update(cx, |t, cx| t.fake_session(cx));
        let key = chat.read_with(cx, |c, _| c.lines()[1].key);
        chat.update(cx, |c, cx| c.toggle_on_stream(key, cx));
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        let mut cx = VisualTestContext::from_window(handle, cx);
        let line = cx.debug_bounds("chat-line-on-stream").expect("línea en el directo");
        let icon = cx.debug_bounds("chat-on-stream-icon").expect("icono de la línea");
        assert_eq!(icon.size.height, line.size.height, "la caja del icono ocupa la altura de la línea");
        assert!(icon.right() <= line.right() && icon.top() >= line.top(), "{icon:?} dentro de {line:?}");
        // Sobre el logo, el texto o el icono: cada clic lo quita o lo vuelve a poner.
        let y = line.center().y;
        for (x, shown) in [(line.left() + px(6.), false), (line.center().x, true), (icon.center().x, false)] {
            cx.simulate_click(point(x, y), Modifiers::default());
            assert_eq!(chat.read_with(&cx, |c, _| c.on_stream == Some(key)), shown, "clic en x = {x:?}");
        }
        // Un enlace se abre sin poner el mensaje en el directo, y no se sale de la fila.
        chat.update(&mut cx, |c, cx| {
            let chat::Line::Message(message) = &c.lines()[1].line else { unreachable!() };
            let mut message = message.clone();
            message.text = format!("mira esto tan largo que se parte en varias líneas https://midu.dev/{} y fin", "a".repeat(120));
            c.push(chat::Line::Message(message), cx);
        });
        cx.run_until_parked();
        let link = cx.debug_bounds("chat-link").expect("enlace del mensaje");
        assert!(link.left() >= line.left() && link.right() <= line.right(), "{link:?} dentro de {line:?}");
        assert!(link.size.height > px(30.), "un enlace largo se parte: {link:?}");
        cx.simulate_click(link.center(), Modifiers::default());
        assert!(cx.opened_url().is_some_and(|url| url.starts_with("https://midu.dev/aaa")));
        assert!(chat.read_with(&cx, |c, _| c.on_stream.is_none()));
        main.update(&mut cx, |m, _| m.engine.shutdown());
    }

    /// Las suscripciones de Twitch salen de una en una en las fuentes «Alertas de
    /// Twitch», marcadas en el preview; sin esa fuente no se encolan.
    #[gpui_kit::test]
    #[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
    fn twitch_subscriptions_show_one_alert_at_a_time(cx: &mut TestAppContext) {
        use crate::config::{TwitchAlertEvent, TwitchAlertStyle};
        use crate::twitch::chat::{ChatEvent, ChatMessage, NoticeKind};
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let config = config_with_accounts();
        let (handle, shell) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Shell::new(config, window, cx))
                })
            })
            .expect("open window");
        let main = shell.read_with(cx, |s, _| s.main().clone());
        let (twitch, chat) = main.read_with(cx, |m, _| (m.twitch.clone(), m.chat.clone()));
        twitch.update(cx, |t, cx| t.fake_session(cx));
        let notice = |cx: &mut TestAppContext, login: &str, kind: NoticeKind, text: &str| {
            let message = ChatMessage {
                id: format!("{login}-{text}"),
                login: login.into(),
                display_name: login.into(),
                color: None,
                text: "¡gracias!".into(),
                action: false,
                badges: Vec::new(),
                emotes: Vec::new(),
                notice: Some((kind, text.into())),
            };
            twitch.update(cx, |t, cx| t.on_chat_event(ChatEvent::Message(message), cx));
        };
        let shown = |cx: &mut TestAppContext| chat.read_with(cx, |c, _| c.shown_twitch_alert());
        let sub = NoticeKind::Subscription { renewal: false };

        notice(cx, "ana", sub, "Suscripción");
        assert!(shown(cx).is_none(), "sin la fuente no hay alertas");

        main.update(cx, |m, cx| m.add_source("Alertas".into(), SourceKind::TwitchAlerts(TwitchAlertStyle::default()), cx));
        notice(cx, "ana", sub, "Suscripción");
        let alert = shown(cx).expect("alerta");
        assert_eq!((alert.name.as_str(), alert.title.as_str(), alert.event), ("ana", "Suscripción", TwitchAlertEvent::Subscription));
        assert_eq!(alert.text, "¡gracias!");
        assert!(!alert.test);
        // Las suscripciones de un regalo múltiple no avisan una a una; la renovación espera.
        notice(cx, "luis", NoticeKind::Gift { bundled: true }, "Regala una suscripción a Ana");
        notice(cx, "eva", NoticeKind::Subscription { renewal: true }, "Suscripción · 3 meses");
        notice(cx, "raider", NoticeKind::Raid, "Raid con 10 espectadores");
        assert_eq!(chat.read_with(cx, |c, _| c.queued_twitch_alerts()), 1);
        assert_eq!(shown(cx).unwrap().name, "ana");

        let duration = Duration::from_secs(TwitchAlertStyle::default().duration_secs.into());
        cx.executor().advance_clock(duration + Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(shown(cx).map(|a| (a.name, a.event)), Some(("eva".into(), TwitchAlertEvent::Resubscription)));
        cx.executor().advance_clock(duration + Duration::from_millis(100));
        cx.run_until_parked();
        assert!(shown(cx).is_none(), "sin más en la cola, se quita");

        // La prueba se ve enseguida y no se emite.
        chat.update(cx, |c, cx| c.test_twitch_alert(cx));
        assert!(shown(cx).expect("prueba").test);

        // En el preview, la fuente va marcada como «Sólo Twitch».
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        let mut cx = VisualTestContext::from_window(handle, cx);
        assert!(cx.debug_bounds("twitch-only").is_some());
        main.update(&mut cx, |m, _| m.engine.shutdown());
    }

    /// El aviso del moderador se fija cuando su línea deja de verse; se quita con un clic o solo.
    #[gpui_kit::test]
    #[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
    fn moderator_alerts_are_pinned_once_out_of_view(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let config = config_with_accounts();
        let (handle, shell) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Shell::new(config, window, cx))
                })
            })
            .expect("open window");
        let main = shell.read_with(cx, |s, _| s.main().clone());
        let (twitch, chat) = main.read_with(cx, |m, _| (m.twitch.clone(), m.chat.clone()));
        twitch.update(cx, |t, cx| t.fake_session(cx));
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        let mut cx = VisualTestContext::from_window(handle, cx);
        let alert = |cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                let Line::Message(message) = &c.lines()[0].line else { unreachable!() };
                let message = chat::Message { name: "pheralb".into(), text: "@midudev no se te oye".into(), ..message.clone() };
                c.push(Line::Message(message), cx);
            });
            cx.run_until_parked();
        };
        let fill = |cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| c.push_batch((0..80).map(|i| Line::Notice(format!("línea {i}"))), cx));
            cx.run_until_parked();
        };
        alert(&mut cx);
        assert!(cx.debug_bounds("chat-alert").is_none(), "con la línea a la vista no se fija");
        fill(&mut cx);
        let area = cx.debug_bounds("chat-messages").unwrap();
        let pinned = cx.debug_bounds("chat-alert").expect("aviso fijado");
        assert!(pinned.top() >= area.top() && pinned.bottom() < area.center().y, "{pinned:?} arriba de {area:?}");
        cx.simulate_click(pinned.center(), Modifiers::default());
        assert!(cx.debug_bounds("chat-alert").is_none(), "un clic lo descarta");

        alert(&mut cx);
        fill(&mut cx);
        assert!(cx.debug_bounds("chat-alert").is_some());
        cx.executor().advance_clock(chat::ALERT_TIME + Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("chat-alert").is_none(), "se quita solo");
        main.update(&mut cx, |m, _| m.engine.shutdown());
    }

    #[gpui_kit::test]
    #[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
    fn zooms_the_chat_and_hides_the_message_from_the_preview(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::ui::bind_keys(cx);
        });
        let config = config_with_accounts();
        let (handle, shell) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Shell::new(config, window, cx))
                })
            })
            .expect("open window");
        let main = shell.read_with(cx, |s, _| s.main().clone());
        let (twitch, chat) = main.read_with(cx, |m, _| (m.twitch.clone(), m.chat.clone()));
        twitch.update(cx, |t, cx| t.fake_session(cx));
        let key = chat.read_with(cx, |c, _| c.lines()[1].key);
        chat.update(cx, |c, cx| c.toggle_on_stream(key, cx));
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        let mut cx = VisualTestContext::from_window(handle, cx);
        let height = |cx: &mut VisualTestContext| cx.debug_bounds("chat-line-on-stream").unwrap().size.height;
        let normal = height(&mut cx);
        cx.simulate_keystrokes(&[primary!("+"), primary!("="), primary!("+")].join(" "));
        assert!(height(&mut cx) > normal, "⌘+ agranda la letra");
        cx.simulate_keystrokes(&[primary!("-"); 3].join(" "));
        assert_eq!(height(&mut cx), normal, "⌘- la reduce");

        // La X de la tarjeta, cuando el motor ya la ha colocado en el lienzo.
        let start = std::time::Instant::now();
        let button = loop {
            cx.update(|window, cx| frame(window, cx));
            if let Some(bounds) = cx.debug_bounds("hide-chat") {
                break bounds;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no aparece la X sobre el mensaje");
            std::thread::sleep(Duration::from_millis(20));
        };
        cx.simulate_click(button.center(), Modifiers::default());
        assert!(main.read_with(&cx, |m, _| m.chat_highlight.is_none() && m.selected.is_none()));
        assert!(cx.debug_bounds("hide-chat").is_none());
        main.update(&mut cx, |m, _| m.engine.shutdown());
    }

    /// Kick y los avisos de Twitch y YouTube llegan al chat y a «Actividad».
    #[gpui_kit::test]
    #[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
    fn activity_panel_collects_every_platform(cx: &mut TestAppContext) {
        use crate::kick::{Event, Message};
        use crate::ui::activity::Kind;
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut config = config_with_accounts();
        (config.twitch, config.youtube) = (None, None);
        config.kick_channel = "https://kick.com/Mi_Canal".into();
        let (handle, shell) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx)))
            })
            .expect("open window");
        let main = shell.read_with(cx, |s, _| s.main().clone());
        assert!(shell.read_with(cx, |s, _| s.chat_panel().is_some()), "basta con Kick para ver el chat");
        let (twitch, youtube, kick, chat, activity) = main
            .read_with(cx, |m, _| (m.twitch.clone(), m.youtube.clone(), m.kick.clone(), m.chat.clone(), m.activity.clone()));
        assert_eq!(kick.read_with(cx, |k, _| k.channel.clone()), "mi_canal");
        let mut cx = gpui_kit::VisualTestContext::from_window(handle, cx);
        let draw = |cx: &mut gpui_kit::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| frame(window, cx));
        };
        draw(&mut cx);
        assert!(cx.debug_bounds("activity-empty").is_some());

        let message = |id: &str, user: &str| {
            Event::Message(Message {
                id: id.into(),
                user_id: user.into(),
                name: format!("user{user}"),
                color: None,
                text: "hola".into(),
                emotes: Vec::new(),
                roles: Vec::new(),
            })
        };
        kick.update(&mut cx, |k, cx| {
            k.on_events(
                [
                    message("a", "1"),
                    message("b", "2"),
                    Event::Banned("1".into()),
                    Event::Followers(2),
                    Event::GiftedSubscriptions { name: "ana".into(), count: 5 },
                ],
                cx,
            )
        });
        twitch.update(&mut cx, |t, cx| t.fake_session(cx));
        youtube.update(&mut cx, |y, cx| y.fake_session(cx));
        let tips = main.read_with(&cx, |m, _| m.tips.clone());
        tips.update(&mut cx, |t, cx| {
            let tip = crate::tips::Tip { id: "t".into(), name: "Eva".into(), amount: "4.20 USD".into(), message: "¡Vamos!".into() };
            t.on_event(crate::tips::Event::Tip(tip), cx)
        });
        draw(&mut cx);
        assert!(cx.debug_bounds("activity-empty").is_none());
        let entries = activity.read_with(&cx, |a, _| a.entries());
        let got: Vec<_> = entries.iter().map(|e| (e.platform, e.kind, e.who.as_str())).collect();
        assert_eq!(
            got,
            [(Platform::Custom, Kind::Money, "Eva"), (Platform::YouTube, Kind::Money, "Pedro"), (Platform::Kick, Kind::Gift, "ana"), (Platform::Kick, Kind::Follow, "")],
            "lo último, primero"
        );
        chat.read_with(&cx, |c, _| assert!(c.lines()[0].deleted && !c.lines()[1].deleted));

        // Con la fuente «Alertas», lo siguiente sale en el directo, venga de donde venga.
        assert!(chat.read_with(&cx, |c, _| c.shown_twitch_alert()).is_none(), "sin la fuente no hay alertas");
        let mut style = crate::config::TwitchAlertStyle::everywhere();
        style.looks.raid.enabled = false;
        assert!(!SourceKind::TwitchAlerts(style.clone()).twitch_only());
        let source = main.update(&mut cx, |m, cx| m.add_source("Alertas".into(), SourceKind::TwitchAlerts(style), cx));
        kick.update(&mut cx, |k, cx| {
            k.on_events([Event::Host { name: "raider".into(), viewers: 3 }, Event::Followers(2), Event::Subscription { name: "eva".into(), months: 3 }], cx)
        });
        cx.run_until_parked();
        let alert = chat.read_with(&cx, |c, _| c.shown_twitch_alert()).expect("alerta");
        assert!(alert.everywhere && !alert.test);
        assert_eq!((alert.name.as_str(), alert.title.as_str()), ("2 seguidores nuevos", "Kick"));
        assert_eq!(chat.read_with(&cx, |c, _| c.queued_twitch_alerts()), 1, "el raid está apagado");
        main.update(&mut cx, |m, cx| {
            m.config.active_scene_mut().sources.retain(|s| s.id != source);
            m.scene_changed(cx);
        });

        // Con un mensaje de Kick en el directo, cambiar de canal en Ajustes lo quita.
        let key = chat.read_with(&cx, |c, _| c.lines()[1].key);
        chat.update(&mut cx, |c, cx| c.toggle_on_stream(key, cx));
        let dest = main.read_with(&cx, |m, _| m.config.primary_destination(Platform::Kick).unwrap().id);
        cx.update(|window, cx| main.update(cx, |m, cx| crate::ui::settings::open_destination(m, dest, window, cx)));
        let ajustes = crate::ui::ui_tests::settings_window(&mut cx, &main);
        let mut cx = gpui_kit::VisualTestContext::from_window(ajustes, &cx);
        let field = cx.debug_bounds("kick-channel").expect("campo del canal").center();
        cx.simulate_click(field, gpui_kit::Modifiers::none());
        cx.simulate_input("x");
        draw(&mut cx);
        assert_ne!(kick.read_with(&cx, |k, _| k.channel.clone()), "mi_canal");
        assert!(main.read_with(&cx, |m, _| m.chat_highlight.is_none()));
        assert!(chat.read_with(&cx, |c, _| !c.lines().iter().any(|l| matches!(&l.line, Line::Message(m) if m.platform == Platform::Kick))));
        main.update(&mut cx, |m, _| m.engine.shutdown());
    }

    #[gpui_kit::test]
    fn combined_chat_info_on_stream_and_settings(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let config = config_with_accounts();
        let (handle, shell) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Shell::new(config, window, cx))
                })
            })
            .expect("open window");
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        let (main, panel) = shell.read_with(cx, |s, _| (s.main().clone(), s.chat_panel().cloned()));
        let panel = panel.expect("el panel se muestra con una cuenta conectada");
        let (twitch, youtube, chat) = main.read_with(cx, |m, _| (m.twitch.clone(), m.youtube.clone(), m.chat.clone()));
        // Sin Client ID (tests) las sesiones guardadas quedan caducadas, sin red.
        assert!(twitch.read_with(cx, |t, _| t.expired && t.user.is_some()));
        assert!(youtube.read_with(cx, |y, _| y.expired && y.channel.is_some()));

        twitch.update(cx, |t, cx| t.fake_session(cx));
        youtube.update(cx, |y, cx| y.fake_session(cx));
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        chat.read_with(cx, |c, _| {
            assert_eq!(c.lines().len(), 6, "4 líneas de Twitch y 2 de YouTube en el mismo chat");
            // El mensaje del usuario baneado queda marcado como eliminado.
            assert!(c.lines()[2].deleted);
            // Las fuentes «Chat» reciben los mensajes de ambos, sin los eliminados ni los avisos.
            let deleted = c.lines()[2].key;
            let feed = main.read_with(cx, |m, _| m.engine.chat_messages());
            assert!([Platform::Twitch, Platform::YouTube].iter().all(|p| feed.iter().any(|m| m.platform == *p)));
            assert!(feed.iter().all(|m| m.content.key != deleted) && feed.is_sorted_by_key(|m| m.content.key));
        });
        // Varios conectados: aparece el selector de destino.
        assert!(panel.read_with(cx, |p, cx| p.available(cx) == (true, true, false)));
        let kick = main.read_with(cx, |m, _| m.kick_account.clone());
        kick.update(cx, |k, cx| k.fake_session(cx));
        panel.update(cx, |p, cx| {
            assert_eq!(p.targets(cx), (true, true, true));
            p.target = SendTarget::Kick;
            assert_eq!(p.targets(cx), (false, false, true));
        });
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        // Al desconectar Kick, el mensaje vuelve a ir a los que quedan.
        kick.update(cx, |k, cx| k.logout(cx));
        assert_eq!(panel.read_with(cx, |p, cx| p.targets(cx)), (true, true, false));

        // Mostrar un mensaje en el directo añade la fuente «Chat individual» a la escena.
        let key = chat.read_with(cx, |c, _| c.lines()[1].key);
        chat.update(cx, |c, cx| c.toggle_on_stream(key, cx));
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        main.read_with(cx, |m, _| {
            let sources = &m.config.active_scene().sources;
            assert_eq!(sources.iter().filter(|s| matches!(s.kind, SourceKind::Chat(_))).count(), 1);
            assert_eq!(m.chat_highlight.as_ref().map(|h| h.name.as_str()), Some("viewer"));
        });
        // Otro mensaje lo sustituye sin duplicar la fuente; repetir lo quita.
        let other = chat.read_with(cx, |c, _| c.lines()[4].key);
        chat.update(cx, |c, cx| c.toggle_on_stream(other, cx));
        chat.update(cx, |c, cx| c.toggle_on_stream(other, cx));
        main.read_with(cx, |m, _| {
            assert_eq!(m.config.active_scene().sources.iter().filter(|s| matches!(s.kind, SourceKind::Chat(_))).count(), 1);
            assert!(m.chat_highlight.is_none());
        });
        // Un Super Chat sale en el directo con su importe y su color.
        let paid = chat.read_with(cx, |c, _| c.lines()[5].key);
        chat.update(cx, |c, cx| c.toggle_on_stream(paid, cx));
        main.read_with(cx, |m, _| {
            let shown = m.chat_highlight.as_ref().unwrap();
            assert_eq!((shown.name.as_str(), shown.background), ("Pedro · 5,00 €", Some(0x1DE9B6)));
        });
        // Con mucho chat la línea sale del historial, pero sigue en el directo
        // y moderar a su autor la quita.
        chat.update(cx, |c, cx| c.toggle_on_stream(key, cx));
        chat.update(cx, |c, cx| {
            for i in 0..600 {
                c.push(super::chat::Line::Notice(format!("línea {i}")), cx);
            }
        });
        assert!(chat.read_with(cx, |c, _| c.lines().iter().all(|l| l.key != key)));
        assert!(main.read_with(cx, |m, _| m.chat_highlight.is_some()));
        chat.update(cx, |c, cx| c.mark_deleted(|m| m.author == "viewer", cx));
        assert!(chat.read_with(cx, |c, _| c.on_stream.is_none()));
        assert!(main.read_with(cx, |m, _| m.chat_highlight.is_none()));
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();

        // El formulario se rellena con la información del canal de Twitch.
        panel.read_with(cx, |p, cx| {
            let (title, tags, category) = p.info.read(cx).shown(cx);
            assert_eq!((title.as_str(), tags.as_str()), ("Programando NEXARA LIVE", "Español, programacion"));
            assert_eq!(category.as_deref(), Some("1469308723"));
        });
        panel.update(cx, |p, cx| p.set_tab(DockPanel::StreamInfo, cx));
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();

        // Ajustes → Emisión con las dos cuentas vinculadas.
        cx.update_window(handle, |_, window, cx| {
            main.update(cx, |m, cx| settings::open_tab(m, 0, window, cx));
        })
        .unwrap();
        crate::ui::ui_tests::settings_window(cx, &main);

        // Autocompletado de comandos: «/ba» sugiere /ban; Tab/Intro lo completa.
        panel.update(cx, |p, cx| p.set_tab(DockPanel::Chat, cx));
        cx.update_window(handle, |_, window, cx| {
            panel.update(cx, |p, cx| {
                p.message.update(cx, |s, cx| s.set_value("/ba", window, cx));
                let names: Vec<_> = p.suggestions(cx).iter().map(|c| c.name).collect();
                assert_eq!(names, ["ban"]);
                p.on_enter(window, cx);
                assert_eq!(p.message.read(cx).value().as_ref(), "/ban ");
                assert!(p.suggestions(cx).is_empty());
            });
            frame(window, cx);
            // Un comando incompleto no se envía: avisa en el chat.
            panel.update(cx, |p, cx| p.on_enter(window, cx));
            frame(window, cx);
        })
        .unwrap();
        chat.read_with(cx, |c, _| {
            assert!(matches!(&c.lines().back().unwrap().line, Line::Error(e) if e.starts_with("Uso: /ban")));
        });

        // Ocultar el panel lo quita de la ventana.
        main.update(cx, |m, cx| m.toggle_chat_panel(cx));
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
        assert!(shell.read_with(cx, |s, _| s.chat_panel().is_none()));
    }
}
