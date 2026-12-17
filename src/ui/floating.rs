//! Paneles sacados de la ventana principal: cada uno vive en su propia ventana,
//! que se puede llevar a otra pantalla. Cerrarla devuelve el panel a su sitio.
//!
//! Qué paneles flotan y dónde está en `UiSettings::floating`; `Shell` abre y
//! cierra las ventanas para que coincidan (ver `Shell::sync_floats`).

use super::main_view::{MainView, MeterSlots, Shell, exclude_from_capture, meter_levels, window_actions};
use super::meters::Meters;
use crate::config::{DockPanel, FloatingPanel, SavedBounds};
use crate::i18n::tr;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

const BAR_HEIGHT: f32 = 32.;
/// Cada cuánto se mira dónde va la ventana mientras se arrastra.
#[cfg(windows)]
const DRAG_POLL: std::time::Duration = std::time::Duration::from_millis(30);

/// Dónde queda el puntero dentro de la ventana al soltar el panel: en su barra.
pub fn grab() -> Point<Pixels> {
    point(px(60.), px(BAR_HEIGHT / 2.))
}

impl DockPanel {
    /// Las columnas del modo avanzado, en el orden del enum: su posición es su índice.
    pub const ALL: [DockPanel; 6] = [
        DockPanel::Scenes,
        DockPanel::Sources,
        DockPanel::Mixer,
        DockPanel::Destinations,
        DockPanel::Activity,
        DockPanel::Controls,
    ];

    /// Título en español y en inglés.
    pub fn title(self) -> (&'static str, &'static str) {
        match self {
            DockPanel::Scenes => ("Escenas", "Scenes"),
            DockPanel::Sources => ("Fuentes", "Sources"),
            DockPanel::Mixer => ("Mezclador de audio", "Audio mixer"),
            DockPanel::Destinations => ("Destinos", "Destinations"),
            DockPanel::Activity => ("Actividad", "Activity"),
            DockPanel::Controls => ("Controles", "Controls"),
            DockPanel::Setup => ("Qué emitir", "What to stream"),
            DockPanel::Chat => ("Chat", "Chat"),
            DockPanel::StreamInfo => ("Información del stream", "Stream info"),
        }
    }

    /// ¿Sale en el modo simple (`true`) o en el avanzado?
    pub fn in_mode(self, simple: bool) -> bool {
        match self {
            DockPanel::Destinations | DockPanel::Controls | DockPanel::Chat | DockPanel::StreamInfo => true,
            DockPanel::Setup => simple,
            _ => !simple,
        }
    }

    /// Son del panel lateral, no de los de abajo.
    pub fn is_side(self) -> bool {
        matches!(self, DockPanel::Chat | DockPanel::StreamInfo)
    }

    /// ¿Pinta vúmetros? Sólo hay uno en cada modo.
    pub fn has_meters(self) -> bool {
        matches!(self, DockPanel::Mixer | DockPanel::Setup)
    }

    /// Tamaño de su ventana la primera vez.
    pub fn window_size(self) -> Size<Pixels> {
        match self {
            DockPanel::Scenes => size(px(260.), px(320.)),
            DockPanel::Sources => size(px(340.), px(320.)),
            DockPanel::Mixer => size(px(380.), px(340.)),
            DockPanel::Destinations => size(px(360.), px(440.)),
            DockPanel::Activity => size(px(320.), px(440.)),
            DockPanel::Controls => size(px(290.), px(320.)),
            DockPanel::Setup => size(px(500.), px(370.)),
            DockPanel::Chat => size(px(380.), px(620.)),
            DockPanel::StreamInfo => size(px(400.), px(640.)),
        }
    }
}

/// Carga del arrastre de un panel por su título.
#[derive(Clone, Copy)]
pub struct PanelDrag(pub DockPanel);

impl Render for PanelDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (es, en) = self.0.title();
        h_flex()
            .h(px(30.))
            .px_3()
            .rounded(theme.radius)
            .bg(theme.popover)
            .border_1()
            .border_color(super::palette::accent())
            .shadow_md()
            .opacity(0.92)
            .text_sm()
            .text_color(theme.foreground)
            .child(tr(es, en))
    }
}

/// Contenido de la ventana de un panel.
pub struct FloatingWindow {
    panel: DockPanel,
    main: Entity<MainView>,
    content: AnyView,
    meters: Entity<Meters>,
    meter_slots: MeterSlots,
    focus: FocusHandle,
    /// Fuera de las capturas de pantalla, como la ventana principal.
    hidden: bool,
    shell: WeakEntity<Shell>,
    /// Tamaño del último aviso: si cambia, no es un arrastre.
    size: Size<Pixels>,
    /// Sigue el arrastre de la ventana hasta que se suelta.
    drag: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl FloatingWindow {
    pub fn new(
        panel: DockPanel,
        main: Entity<MainView>,
        content: AnyView,
        meters: Entity<Meters>,
        meter_slots: MeterSlots,
        shell: WeakEntity<Shell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let hidden = main.read(cx).config.ui.hide_window;
        if hidden {
            exclude_from_capture(window, true);
        }
        let mut _subs = vec![
            cx.observe_in(&main, window, |this, main, window, cx| {
                let hidden = main.read(cx).config.ui.hide_window;
                if hidden != this.hidden {
                    this.hidden = hidden;
                    exclude_from_capture(window, hidden);
                }
                cx.notify();
            }),
            // Recuerda dónde se deja.
            cx.observe_window_bounds(window, |this, window, cx| {
                let bounds = window.window_bounds().get_bounds();
                let panel = this.panel;
                this.main.update(cx, |m, _| m.panel_moved(panel, bounds));
                let moved = bounds.size == this.size;
                this.size = bounds.size;
                if moved {
                    this.follow_drag(cx);
                }
            }),
        ];
        if panel.has_meters() {
            _subs.push(cx.observe(&meters, |_, _, cx| cx.notify()));
        }
        let closing = main.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            // `Shell` cierra la ventana al ver que el panel ya no flota. No aquí
            // mismo: la destruiría mientras el sistema aún espera la respuesta.
            let main = closing.clone();
            cx.spawn(async move |cx| {
                main.update(cx, |m, cx| m.dock_panel(panel, cx)).ok();
            })
            .detach();
            false
        });
        let size = window.window_bounds().get_bounds().size;
        Self { panel, main, content, meters, meter_slots, focus, hidden, shell, size, drag: None, _subs }
    }

    /// Mientras se arrastra por su barra, la ventana la mueve Windows y aquí no
    /// llega el ratón: se mira cada poco hasta que se suelta. Encima de la zona
    /// de los paneles, vuelve a su sitio.
    fn follow_drag(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            use ::platform::process::mouse_button_down;
            // Los tests no tienen ratón que mirar.
            if cfg!(test) || self.panel.is_side() || self.drag.is_some() || !mouse_button_down() {
                return;
            }
            let (shell, panel) = (self.shell.clone(), self.panel);
            self.drag = Some(cx.spawn(async move |this, cx| {
                while mouse_button_down() {
                    shell.update(cx, |s, cx| s.drag_float(s.pointer(cx), cx)).ok();
                    cx.background_executor().timer(DRAG_POLL).await;
                }
                this.update(cx, |this, _| this.drag = None).ok();
                // En otra tarea: devolver el panel cierra esta ventana y, con ella, ésta.
                cx.spawn(async move |cx| {
                    shell.update(cx, |s, cx| s.drop_float(panel, s.pointer(cx), cx)).ok();
                })
                .detach();
            }));
        }
        #[cfg(not(windows))]
        let _ = (&self.shell, &self.drag, cx);
    }
}

impl Render for FloatingWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (es, en) = self.panel.title();
        window_actions(v_flex(), &self.main)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .key_context("Midulive")
            .track_focus(&self.focus)
            .child(
                TitleBar::new()
                    .h(px(BAR_HEIGHT))
                    .bg(theme.title_bar)
                    .border_color(theme.border)
                    .child(div().text_xs().font_semibold().child(tr(es, en))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p_1()
                    .child(self.content.clone().cached(StyleRefinement::default().size_full())),
            )
            .when(self.panel.has_meters(), |el| el.child(meter_levels(&self.main, &self.meters, &self.meter_slots, cx)))
    }
}

/// Opciones de la ventana de un panel: donde estaba, o centrada si esa pantalla
/// ya no está conectada.
pub fn window_options(floating: &FloatingPanel, cx: &App) -> WindowOptions {
    let mut saved = floating.bounds();
    if !SavedBounds::from(saved).is_usable() {
        saved.size = floating.panel.window_size();
    }
    let display = cx.displays().into_iter().find(|d| d.bounds().contains(&saved.center()));
    let bounds = match &display {
        Some(_) => saved,
        None => Bounds::centered(None, saved.size, cx),
    };
    let (es, en) = floating.panel.title();
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display.map(|d| d.id()),
        window_min_size: Some(size(px(220.), px(160.))),
        // Al arrancar, el foco se queda en la ventana principal.
        focus: false,
        is_minimizable: false,
        titlebar: Some(TitlebarOptions { title: Some(tr(es, en).into()), ..TitleBar::title_bar_options() }),
        ..TitleBar::window_options()
    }
}
