//! Ventana principal: barra superior, preview interactivo y paneles inferiores.
//!
//! El preview vive en su propia vista: sólo ella se repinta a 30/60 fps; el
//! resto de la ventana queda cacheado y no consume CPU mientras no cambie.

use super::clipboard::{self, Clip};
use super::dialogs;
use super::floating;
use super::go_live::{self, GoLive};
use super::history::{self, History};
use super::palette;
use super::settings;
use super::simple::{self, Slot};
use super::chat::Chat;
use super::activity::{self, Activity};
use super::kick::Kick;
use super::kick_account::KickAccount;
use super::live_panel::LivePanel;
use super::tips::Tips;
use super::meters::{self, Meters};
use super::twitch::Twitch;
use super::update::Updater;
use super::youtube::YouTube;
use super::{CopyItem, PasteItem, Redo, Undo};
use super::{
    AppIcon, DeleteSelected, NudgeDown, NudgeLeft, NudgeRight, NudgeUp, OpenSettings, ShowAbout, ToggleRecord,
    ToggleStream, ToggleChatPanel, ChatZoomIn, ChatZoomOut, format_bytes, format_clock, steady,
};
use super::{Scene1, Scene2, Scene3, Scene4, Scene5, Scene6, Scene7, Scene8, Scene9};
use crate::config::{AnimationSettings, AppVolume, 
    Canvas, Config, Countdown, CountdownState, Formats, CountdownStyle, Crop, Destination, DockPanel, Feed, FloatingPanel, GoalKind, MicEffects, MouseAction, MouseBinding, Platform,
    Rect, SavedBounds, Scene, Source,
    FRAME_RATES, STINGER_CUTS, SourceKind, Stinger, TRANSITION_DURATIONS, TransitionKind, now_ms,
};
use crate::control::{self, Order};
use crate::widgets::{Stage, WidgetKind};
use crate::engine::compositor;
use crate::engine::devices::{self, DeviceInfo, ShareableContent};
use crate::engine::enhanced::EnhancedState;
use crate::engine::phone::Status as PhoneStatus;
use crate::engine::{DestState, DestStats, Engine, FrameHealth, Stats};
use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{
    ResizablePanel, ResizablePanelEvent, ResizableState, h_resizable, resizable_panel, resize_handle,
};
use gpui_kit::base::{InteractiveElementExt as _, ResizeHandleRenderer, ResizeHandleState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, StyledExt as _, TitleBar,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use arrayvec::ArrayVec;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// `MIDULIVE_DEBUG_UI`: traza ticks y repintados del preview. Se lee una vez
/// (consultar el entorno en cada frame toma un cerrojo global y reserva memoria).
fn debug_ui() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("MIDULIVE_DEBUG_UI").is_some());
    *ON
}

/// Altura por defecto del panel inferior (sin la barra de estado).
const DOCK_HEIGHT: f32 = 268.;
/// En modo simple, para que quepan todas las filas de «Qué emitir» y un aviso.
const SIMPLE_DOCK_HEIGHT: f32 = 316.;
const DOCK_MIN_HEIGHT: f32 = 160.;
/// Lo mínimo que se deja al preview al agrandar el panel inferior.
const PREVIEW_MIN_HEIGHT: f32 = 140.;
const STATUS_HEIGHT: f32 = 28.;
pub(crate) const TOP_HEIGHT: f32 = 40.;
const STAGE_PADDING: f32 = 18.;
const HANDLE: f32 = 9.;

// Bordes que mueve un tirador (máscara de bits).
pub(super) const LEFT: u8 = 1;
pub(super) const TOP: u8 = 2;
pub(super) const RIGHT: u8 = 4;
pub(super) const BOTTOM: u8 = 8;

/// Recorte y caja resultantes de arrastrar los bordes `edges` de una fuente de
/// tamaño original `native` un desplazamiento `delta` en píxeles de lienzo.
pub(super) fn drag_crop(edges: u8, delta: (f32, f32), native: (f32, f32), rect: Rect, crop: Crop) -> (Rect, Crop) {
    // El recorte va en píxeles originales: se convierte con la escala de la fuente.
    let (_, scale) = crate::config::contain(rect, crop.visible(native));
    let (ux, uy) = (delta.0 / scale.max(1e-6), delta.1 / scale.max(1e-6));
    let start = crop.clamped(native);
    let mut next = start;
    // Cada borde arrastrado choca contra el opuesto, que no se mueve.
    let room = |fixed: f32, size: f32| (size - fixed - crate::config::MIN_VISIBLE).max(0.);
    if edges & LEFT != 0 {
        next.left = (start.left + ux).clamp(0., room(start.right, native.0));
    }
    if edges & RIGHT != 0 {
        next.right = (start.right - ux).clamp(0., room(start.left, native.0));
    }
    if edges & TOP != 0 {
        next.top = (start.top + uy).clamp(0., room(start.bottom, native.1));
    }
    if edges & BOTTOM != 0 {
        next.bottom = (start.bottom - uy).clamp(0., room(start.top, native.1));
    }
    let next = next.clamped(native);
    (start.recrop_rect(next, rect, native), next)
}

/// Tiradores de la caja de selección: posición y bordes que arrastran.
/// Las esquinas van primero para que ganen si se solapan con un lateral.
fn handles((x, y, w, h): Rect) -> [((f32, f32), u8); 8] {
    [
        ((x, y), LEFT | TOP),
        ((x + w, y), RIGHT | TOP),
        ((x, y + h), LEFT | BOTTOM),
        ((x + w, y + h), RIGHT | BOTTOM),
        ((x + w / 2., y), TOP),
        ((x + w / 2., y + h), BOTTOM),
        ((x, y + h / 2.), LEFT),
        ((x + w, y + h / 2.), RIGHT),
    ]
}

#[derive(Clone, Copy, PartialEq)]
enum DragKind {
    Move,
    /// Escala la fuente desde los bordes indicados.
    Resize(u8),
    /// Recorta la fuente (de tamaño original conocido) por los bordes indicados.
    Crop(u8, (f32, f32)),
}

struct Drag {
    id: u64,
    kind: DragKind,
    start_mouse: (f32, f32),
    start_rect: Rect,
    start_crop: Crop,
}

/// Estado de la aplicación y toda la lógica de edición. No es una vista.
pub struct MainView {
    pub config: Config,
    pub engine: Engine,
    pub selected: Option<u64>,
    pub stats: Stats,
    /// Micrófonos conectados y el predeterminado del sistema (se refrescan cada segundo).
    pub mics: Vec<DeviceInfo>,
    pub default_mic: Option<DeviceInfo>,
    /// Pantallas y cámaras que ofrece el modo simple (ver `refresh_devices`).
    pub screens: Vec<devices::DisplayInfo>,
    pub cameras: Vec<DeviceInfo>,
    /// La cámara del modo simple está elegida pero no da imagen.
    pub camera_silent: bool,
    /// Falta memoria en el PC (ver `crate::memory`), cuánta queda y quién la usa.
    memory: crate::memory::Watch,
    memory_free: u64,
    /// Ya se ha avisado de que Windows no termina de abrir el micrófono u otro sonido.
    audio_stuck: bool,
    memory_users: Vec<(String, u64)>,
    /// La ventana principal: los diálogos se abren en ella también cuando se
    /// piden desde un panel flotante (ver `in_main_window`).
    pub window: Option<AnyWindowHandle>,
    /// La ventana de Ajustes, si está abierta.
    pub settings_window: Option<(AnyWindowHandle, WeakEntity<settings::SettingsView>)>,
    drag: Option<Drag>,
    pub(super) dirty: bool,
    /// Hay un guardado en segundo plano en curso: el siguiente espera a que
    /// acabe, para que uno antiguo nunca quede escrito encima de otro más nuevo.
    saving: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Micros y predeterminado leídos en segundo plano (ver `tick`), y si hay
    /// una lectura en curso.
    device_probe: std::sync::Arc<parking_lot::Mutex<Option<(Vec<DeviceInfo>, Option<DeviceInfo>)>>>,
    probing: std::sync::Arc<std::sync::atomic::AtomicBool>,
    save_failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) enumerating_devices: bool,
    mic_slider: Entity<SliderState>,
    system_slider: Entity<SliderState>,
    pub phone_slider: Entity<SliderState>,
    pub(super) phone_slider_sub: Subscription,
    /// Ventanas que enseñan el código del celular: no salen en las capturas.
    pub(super) secret_windows: Vec<WindowId>,
    phone_state: PhoneStatus,
    phone_route: crate::engine::phone::Route,
    /// Se le ha pedido a Windows que no se suspenda.
    pub(super) awake: bool,
    /// «Voy a salir»: despierto y esperando al celular hasta apagarlo a mano.
    pub(super) going_out: bool,
    /// Cómo estaba el micrófono del PC antes de que el celular saliera a la calle.
    mic_before_outside: Option<bool>,
    /// Uno por programa con volumen propio, en el orden de la configuración.
    app_sliders: Vec<(String, Entity<SliderState>, Subscription)>,
    history: History,
    /// Pantallas conectadas en la última comprobación (`sync_displays`).
    displays_seen: Vec<u32>,
    clipboard: Option<Clip>,
    /// Panel con el que se interactuó por última vez: decide qué copia ⌘C.
    target: EditTarget,
    /// Cuentas atrás de todas las escenas y si se ven ahora mismo.
    countdowns_shown: HashMap<u64, bool>,
    /// Chat combinado de Twitch y YouTube.
    pub chat: Entity<Chat>,
    /// Seguidores, suscripciones, regalos… de todas las plataformas.
    pub activity: Entity<Activity>,
    /// Sesión de Twitch: inicio de sesión, chat e información del canal.
    pub twitch: Entity<Twitch>,
    /// Sesión de YouTube: inicio de sesión y chat.
    pub youtube: Entity<YouTube>,
    /// Chat y actividad de Kick.
    pub kick: Entity<Kick>,
    pub kick_account: Entity<KickAccount>,
    /// Donaciones de StreamElements.
    pub tips: Entity<Tips>,
    pub donations: Entity<super::donations::Donations>,
    /// Bot de los chats.
    pub bot: Entity<super::bot::Bot>,
    /// Historial de directos.
    pub streams: Entity<super::streams::Streams>,
    /// Lo que se escribe en pantalla en lugar de `{ultimo_seguidor}` y los demás.
    pub values: super::bot::Values,
    pub show: Entity<super::show::Show>,
    /// La conexión con VTube Studio, si está activada (y su puerto).
    pub vtube_studio: Option<(u16, crate::vtube_studio::VtubeStudio)>,
    /// Cuenta las expresiones lanzadas: la que acaba por tiempo sólo se quita
    /// si no se lanzó otra después.
    expression_turn: u64,
    vtube_studio_seen: Option<(crate::vtube_studio::Status, usize)>,
    /// Lo que enseñan las animaciones.
    stage: Stage,
    phone: Option<crate::phone::Server>,
    pub phone_error: Option<String>,
    pub twitch_live: Entity<super::twitch_live::TwitchLive>,
    /// Modo estudio: la escena que sale, tal como estaba al pasarla al directo.
    pub on_air: Option<Scene>,
    /// Control externo: el servidor, si está activado, y por dónde llegan sus órdenes.
    control: Option<control::Server>,
    /// El mando del celular, mientras esté vinculado.
    phone_remote: Option<crate::phone_remote::Server>,
    control_tx: async_channel::Sender<control::Request>,
    /// Por qué no se ha podido activar.
    pub control_error: Option<String>,
    /// Versiones nuevas de la app: el botón «Actualizar» de la barra superior.
    pub updater: Entity<Updater>,
    /// Mensaje del chat que se muestra ahora en el directo.
    pub chat_highlight: Option<crate::config::ChatHighlight>,
    /// Lienzo que se edita en el preview (ver `editing_canvas`).
    pub editing: Canvas,
    /// Espectadores en directo según cada plataforma (`None`: sin dato).
    pub viewers: Viewers,
    /// Ventana «Título y categoría», mientras está abierta.
    pub(super) go_live: WeakEntity<GoLive>,
    /// Se notifica cada segundo (CPU, memoria y fps de la barra de estado). El
    /// resto de vistas sólo se repinta si cambia algo más (ver `tick`).
    pub ticker: Entity<Ticker>,
    /// Se notifica al arrastrar en el preview: sólo cambia el recuadro de la
    /// selección, así que no hace falta reconstruir el resto de la ventana.
    pub preview_signal: Entity<Ticker>,
    /// En directo, cada segundo: reloj, kbps y estado de los destinos. Sólo la
    /// observan las vistas que los muestran; el resto de la ventana no se rehace.
    pub live_signal: Entity<Ticker>,
    /// Al arrastrar el volumen del mezclador: sólo repinta la columna del mezclador.
    pub audio_signal: Entity<Ticker>,
    /// Cuentas atrás en marcha en el último tick: al terminar una cambia su botón.
    running_countdowns: Vec<u64>,
    /// Captura de los botones extra del ratón; se crea al asignar el primero.
    mouse_hook: Option<::platform::input::MouseButtonHook>,
    /// Ajustes → Ratón espera a que se pulse el botón que se va a asignar.
    pub mouse_learning: bool,
    /// Escena en pantalla y la anterior, para «volver a la escena de antes».
    scene_now: u64,
    scene_before: Option<u64>,
    _subs: Vec<Subscription>,
}

/// Señal sin estado: de un segundo para la barra de estado o de arrastre para el preview.
pub struct Ticker;

/// Espectadores en directo que informan Twitch, YouTube y Kick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Viewers {
    pub twitch: Option<u64>,
    pub youtube: Option<u64>,
    pub kick: Option<u64>,
}

impl Viewers {
    /// Los de las que ya lo dijeron.
    fn known(self) -> Vec<(Platform, u64)> {
        let all = [(Platform::Twitch, self.twitch), (Platform::YouTube, self.youtube), (Platform::Kick, self.kick)];
        all.into_iter().filter_map(|(platform, n)| Some((platform, n?))).collect()
    }
}


#[derive(Clone, Copy, PartialEq, Eq)]
enum EditTarget {
    Scenes,
    Sources,
}

impl MainView {
    fn new(config: Config, engine: Engine, cx: &mut Context<Self>) -> Self {
        let mic_slider =
            cx.new(|_| SliderState::new().min(0.).max(1.5).step(0.01).default_value(config.audio.mic_volume));
        let (phone_slider, phone_slider_sub) = super::phone_camera::slider(config.phone_camera.volume, cx);
        let system_slider =
            cx.new(|_| SliderState::new().min(0.).max(1.5).step(0.01).default_value(config.audio.system_volume));
        let subs = vec![
            cx.subscribe(&mic_slider, |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(v) => {
                    this.config.audio.mic_volume = v.start();
                    this.audio_volume_dragging(cx);
                }
                SliderEvent::Release(v) => {
                    this.config.audio.mic_volume = v.start();
                    this.audio_changed(cx);
                }
            }),
            cx.subscribe(&system_slider, |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(v) => {
                    this.config.audio.system_volume = v.start();
                    this.audio_volume_dragging(cx);
                }
                SliderEvent::Release(v) => {
                    this.config.audio.system_volume = v.start();
                    this.audio_changed(cx);
                }
            }),
        ];

        // Estadísticas, dispositivos de audio y guardado (1 Hz). Los vúmetros van aparte (`meters`).
        cx.spawn(async move |this, cx| {
            let mut tick = 0u32;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                tick += 1;
                if debug_ui() {
                    eprintln!("[ui] tick {tick}");
                }
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let active_scene = config.active_scene;
        let history = History::new(&config.scenes, config.active_scene);
        let countdowns_shown = countdowns_shown(&config);
        let weak = cx.weak_entity();
        let chat = cx.new(|cx| Chat::new(weak.clone(), engine.clone(), &config.ui, cx));
        let activity = cx.new(|_| Activity::new());
        chat.update(cx, |c, cx| c.watch_activity(&activity, cx));
        let twitch = cx.new(|_| Twitch::new(weak.clone(), chat.clone(), activity.clone()));
        let twitch_live = cx.new(|cx| super::twitch_live::TwitchLive::new(weak.clone(), activity.clone(), cx));
        let youtube = cx.new(|_| YouTube::new(weak.clone(), chat.clone(), activity.clone()));
        let kick = cx.new(|_| Kick::new(weak.clone(), chat.clone(), activity.clone()));
        let kick_account = cx.new(|_| KickAccount::new(weak.clone()));
        let tips = cx.new(|_| Tips::new(activity.clone()));
        let donations = cx.new(|_| super::donations::Donations::new(weak.clone(), activity.clone()));
        let (control_tx, orders) = async_channel::bounded::<control::Request>(16);
        cx.spawn(async move |this, cx| {
            while let Ok((order, reply)) = orders.recv().await {
                let Ok(home) = this.update(cx, |m, _| m.window) else { break };
                let answer = match (home, this.upgrade()) {
                    (Some(home), Some(main)) => home
                        .update(cx, |_, window, cx| main.update(cx, |m, cx| m.run_order(order, window, cx)))
                        .unwrap_or_default(),
                    _ => None,
                };
                let _ = reply.try_send(answer);
            }
        })
        .detach();
        let bot = cx.new(|cx| super::bot::Bot::new(weak.clone(), chat.clone(), &activity, cx));
        let streams = cx.new(|cx| super::streams::Streams::new(weak.clone(), &chat, &activity, cx));
        let show = cx.new(|cx| super::show::Show::new(weak.clone(), &chat, &activity, cx));
        let updater = cx.new(|_| Updater::new(config.check_updates, weak));
        let ticker = cx.new(|_| Ticker);
        let preview_signal = cx.new(|_| Ticker);
        let live_signal = cx.new(|_| Ticker);
        let audio_signal = cx.new(|_| Ticker);
        let mut this = Self {
            config,
            engine,
            selected: None,
            stats: Stats::default(),
            mics: devices::list_microphones(),
            default_mic: devices::default_microphone(),
            screens: Vec::new(),
            cameras: Vec::new(),
            camera_silent: false,
            memory: Default::default(),
            memory_free: 0,
            audio_stuck: false,
            memory_users: Vec::new(),
            window: None,
            settings_window: None,
            drag: None,
            dirty: false,
            saving: Default::default(),
            device_probe: Default::default(),
            probing: Default::default(),
            save_failed: Default::default(),
            enumerating_devices: false,
            mic_slider,
            system_slider,
            phone_slider,
            phone_slider_sub,
            secret_windows: Vec::new(),
            phone_state: Default::default(),
            awake: false,
            going_out: false,
            mic_before_outside: None,
            phone_route: Default::default(),
            app_sliders: Vec::new(),
            history,
            displays_seen: Vec::new(),
            clipboard: None,
            target: EditTarget::Sources,
            countdowns_shown,
            chat,
            activity,
            twitch,
            twitch_live,
            youtube,
            kick,
            kick_account,
            tips,
            donations,
            bot,
            streams,
            values: Default::default(),
            show,
            vtube_studio: None,
            expression_turn: 0,
            vtube_studio_seen: None,
            stage: Stage::default(),
            phone: None,
            phone_error: None,
            on_air: None,
            control: None,
            phone_remote: None,
            control_tx,
            control_error: None,
            updater,
            chat_highlight: None,
            editing: Canvas::Main,
            viewers: Viewers::default(),
            go_live: WeakEntity::new_invalid(),
            ticker,
            preview_signal,
            live_signal,
            audio_signal,
            running_countdowns: Vec::new(),
            mouse_hook: None,
            mouse_learning: false,
            scene_now: active_scene,
            scene_before: None,
            _subs: subs,
        };
        this.engine.set_preview_canvases(this.shown_canvases());
        if this.config.ui.studio {
            this.on_air = Some(this.config.active_scene().clone());
            this.show_scene();
        }
        this.sync_app_sliders(cx);
        this.apply_mouse_buttons(cx);
        this.apply_control();
        this.apply_phone();
        this.apply_phone_remote();
        if this.config.ui.simple {
            this.refresh_devices(cx);
        }
        this
    }

    /// Vuelve a listar pantallas y cámaras para el modo simple. En segundo
    /// plano: preguntar por las cámaras puede tardar.
    pub fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let found = cx.background_spawn(async {
            crate::autoreleasepool(|| (devices::list_shareable().displays, devices::list_cameras()))
        });
        cx.spawn(async move |this, cx| {
            let (screens, cameras) = found.await;
            this.update(cx, |m, cx| {
                (m.screens, m.cameras) = (screens, cameras);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Saca la ventana de las capturas de pantalla, o la devuelve.
    pub fn set_hide_window(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.ui.hide_window = on;
        // Todas las de la app, no sólo aquella donde se pulsa; y cuando ésta ya
        // se pueda tocar.
        let secret = self.secret_windows.clone();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let on = on || secret.contains(&handle.window_id());
                let _ = handle.update(cx, |_, window, _| exclude_from_capture(window, on));
            }
        });
        self.settings_changed(cx);
    }

    /// Si esa ventana no debe salir en las capturas.
    pub(super) fn hides(&self, window: WindowId) -> bool {
        self.config.ui.hide_window || self.secret_windows.contains(&window)
    }

    /// Saca un panel a su propia ventana, con la esquina en `origin`.
    pub fn float_panel(&mut self, panel: DockPanel, origin: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.config.ui.is_floating(panel) {
            self.config.ui.floating.push(FloatingPanel::new(panel, Bounds { origin, size: panel.window_size() }));
            self.settings_changed(cx);
        }
    }

    /// Cambia el orden de los paneles: `panel`, justo delante de `before` (o el último).
    pub fn move_panel(&mut self, panel: DockPanel, before: Option<DockPanel>, cx: &mut Context<Self>) {
        self.config.ui.move_panel(panel, before);
        self.settings_changed(cx);
    }

    /// Devuelve un panel flotante a la ventana principal.
    pub fn dock_panel(&mut self, panel: DockPanel, cx: &mut Context<Self>) {
        self.config.ui.floating.retain(|f| f.panel != panel);
        self.settings_changed(cx);
    }

    /// Devuelve al panel lateral el chat o la información del stream, y lo enseña.
    pub(super) fn dock_side(&mut self, panel: DockPanel, cx: &mut Context<Self>) {
        self.config.ui.twitch_panel = true;
        self.dock_panel(panel, cx);
    }

    /// Lo que queda en el panel lateral: el chat y, con alguna cuenta en la que
    /// ponerla, la información del stream; sin los que están en su ventana.
    pub(super) fn side_panels(&self, cx: &App) -> Vec<DockPanel> {
        let info = self.twitch.read(cx).user.is_some()
            || self.youtube.read(cx).channel.is_some()
            || self.kick_account.read(cx).connected();
        [(true, DockPanel::Chat), (info, DockPanel::StreamInfo)]
            .into_iter()
            .filter(|(there, panel)| *there && !self.config.ui.is_floating(*panel))
            .map(|(_, panel)| panel)
            .collect()
    }

    /// Recuerda lo que mide la ventana de Ajustes.
    pub(super) fn settings_moved(&mut self, bounds: Bounds<Pixels>) {
        let moved = SavedBounds::from(bounds);
        if moved.is_usable() && self.config.ui.settings_window != Some(moved) {
            self.config.ui.settings_window = Some(moved);
            self.dirty = true;
        }
    }

    /// Se movió o cambió de tamaño la ventana de un panel.
    pub(super) fn panel_moved(&mut self, panel: DockPanel, bounds: Bounds<Pixels>) {
        if !SavedBounds::from(bounds).is_usable() {
            return;
        }
        let moved = FloatingPanel::new(panel, bounds);
        if let Some(saved) = self.config.ui.floating.iter_mut().find(|f| f.panel == panel)
            && *saved != moved
        {
            *saved = moved;
            self.dirty = true;
        }
    }

    /// Pasa del modo simple al avanzado y al revés. Las escenas no cambian.
    pub fn set_simple(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.ui.simple = on;
        if on {
            self.refresh_devices(cx);
        }
        self.settings_changed(cx);
    }

    /// Pone en la escena la pantalla o la cámara elegida en el modo simple, o
    /// la quita (`None`). Si ya había una, sólo cambia el dispositivo: conserva
    /// su posición y sus efectos.
    pub fn set_slot(&mut self, slot: Slot, choice: Option<(String, SourceKind)>, cx: &mut Context<Self>) {
        match choice {
            None => {
                self.selected = None;
                self.config.active_scene_mut().sources.retain(|s| !slot.holds(&s.kind));
            }
            Some((name, kind)) => {
                if let Some(source) = self.config.active_scene_mut().sources.iter_mut().find(|s| slot.holds(&s.kind)) {
                    (source.name, source.kind, source.visible) = (name, kind, true);
                } else {
                    let source = self.config.new_source(name, kind);
                    let scene = self.config.active_scene_mut();
                    scene.sources.insert(slot.insert_at(scene), source);
                }
            }
        }
        self.scene_changed(cx);
    }

    /// Cada segundo: si falta memoria se ve abajo y, en directo, avisa.
    fn watch_memory(&mut self, free: Option<(u64, u64)>, cx: &mut Context<Self>) {
        let Some(free) = free else { return };
        self.memory_free = free.0.min(free.1);
        if !self.memory.read(free) {
            return;
        }
        self.memory_users.clear();
        cx.spawn(async move |this, cx| {
            let users = cx.background_spawn(async { ::platform::process::biggest_programs(4) }).await;
            let _ = this.update(cx, |this, cx| {
                this.memory_users = users;
                let (free, who) = (crate::memory::gigas(this.memory_free), crate::memory::culprits(&this.memory_users));
                log::warn!("Poca memoria en el PC: quedan {free}; usan más: {who}");
                let Some(home) = this.window.filter(|_| this.is_live()) else { return };
                let text = memory_text(&free, &who);
                cx.defer(move |cx| {
                    let _ = home.update(cx, |_, window, cx| {
                        window.push_notification(gpui_kit::component::notification::Notification::warning(text), cx);
                    });
                });
            });
        })
        .detach();
    }

    /// Avisa una vez si Windows se queda abriendo el micrófono: si no, parece que está puesto.
    #[cfg(windows)]
    fn watch_audio(&mut self, cx: &mut Context<Self>) {
        let stuck = ::platform::wasapi::stuck_opening(std::time::Duration::from_secs(8));
        let warned = std::mem::replace(&mut self.audio_stuck, stuck.is_some());
        let Some(what) = stuck.filter(|_| !warned) else { return };
        log::warn!("Windows no termina de abrir el audio: {what}");
        let text = if what == "microphone" {
            tr(
                "Windows no responde al abrir el micrófono: ahora no se te oye. Mira si tu antivirus (Kaspersky, por ejemplo) te está pidiendo permiso para usarlo.",
                "Windows isn't responding when opening the microphone: you can't be heard right now. Check whether your antivirus (Kaspersky, for example) is asking for permission to use it.",
            )
        } else {
            tr(
                "Windows no responde al capturar el sonido del PC: puede que no salga en el directo.",
                "Windows isn't responding when capturing the PC's sound: it may be missing from your stream.",
            )
        };
        let Some(home) = self.window else { return };
        cx.defer(move |cx| {
            let _ = home.update(cx, |_, window, cx| {
                window.push_notification(gpui_kit::component::notification::Notification::warning(text), cx);
            });
        });
    }

    #[cfg(test)]
    pub fn test_memory(&mut self, free: (u64, u64), cx: &mut Context<Self>) {
        self.watch_memory(Some(free), cx);
    }

    // ----- vtuber -----

    /// Pone la expresión `id`, o la quita si ya estaba puesta. Con duración,
    /// se quita sola al acabar.
    pub fn toggle_expression(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(expression) = self.config.show.expressions.iter().find(|e| e.id == id).cloned() else { return };
        let was = self.engine.expression();
        self.end_expression();
        if was == Some(id) {
            return;
        }
        self.engine.set_expression(Some(id));
        if let Some((_, vts)) = &self.vtube_studio {
            vts.trigger(&expression.vts_hotkey);
        }
        self.expression_turn += 1;
        if expression.secs > 0 {
            let (turn, secs) = (self.expression_turn, expression.secs);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(secs.into())).await;
                this.update(cx, |m, _| {
                    if m.expression_turn == turn && m.engine.expression() == Some(id) {
                        m.end_expression();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Quita la expresión puesta (y la de VTube Studio, si es de las que se
    /// quitan pulsando otra vez).
    fn end_expression(&mut self) {
        let Some(id) = self.engine.expression() else { return };
        self.engine.set_expression(None);
        let expression = self.config.show.expressions.iter().find(|e| e.id == id);
        if let (Some((_, vts)), Some(expression)) = (&self.vtube_studio, expression)
            && expression.vts_toggle
        {
            vts.trigger(&expression.vts_hotkey);
        }
    }

    /// Abre, cierra o vuelve a abrir la conexión con VTube Studio según los
    /// ajustes, y guarda la llave que dé.
    fn sync_vtube_studio(&mut self, cx: &mut Context<Self>) {
        let settings = &self.config.show.vtube_studio;
        let wanted = settings.enabled.then_some(settings.port);
        if self.vtube_studio.as_ref().map(|(port, _)| *port) != wanted {
            self.vtube_studio = wanted.map(|port| (port, crate::vtube_studio::VtubeStudio::start(port, settings.token.clone())));
            cx.notify();
        }
        // Los ajustes enseñan el estado: se repintan cuando cambia.
        let seen = self.vtube_studio.as_ref().map(|(_, vts)| (vts.status(), vts.hotkeys().len()));
        if seen != self.vtube_studio_seen {
            self.vtube_studio_seen = seen;
            cx.notify();
        }
        let token = self.vtube_studio.as_ref().and_then(|(_, vts)| vts.take_token());
        if let Some(token) = token {
            self.config.show.vtube_studio.token = token;
            self.settings_changed(cx);
        }
    }

    /// Si se le ha pedido a Windows que no se suspenda.
    pub fn keeps_awake(&self) -> bool {
        self.awake
    }

    /// «Voy a salir»: el PC sigue despierto y esperando hasta que se apague a mano.
    pub fn set_going_out(&mut self, on: bool, cx: &mut Context<Self>) {
        self.going_out = on;
        self.tick(cx);
        cx.notify();
    }

    /// Lo que conviene tener antes de salir, y si ya está.
    pub fn going_out_checklist(&self) -> Vec<(&'static str, bool)> {
        let settings = &self.config.phone_camera;
        vec![
            (tr("Celular emparejado", "Phone paired"), !settings.key.is_empty() && self.has_phone()),
            (tr("Conexión probada desde la calle", "Connection tested from outside"), settings.tested_outside),
            (tr("Destinos listos", "Destinations ready"), self.config.destinations.iter().any(|d| d.enabled && d.is_configured())),
            (tr("Servicio de encuentro alcanzable", "Meeting service reachable"), self.engine.phone().online()),
        ]
    }

    /// Con el celular en la calle, silencia el micrófono del PC (si se quiere) y,
    /// al volver, lo deja como estaba. Se avisa en el PC; el teléfono lo ve en su estado.
    fn watch_outside(&mut self, outside: bool, cx: &mut Context<Self>) {
        if outside && !self.config.phone_camera.tested_outside {
            self.config.phone_camera.tested_outside = true;
            self.settings_changed(cx);
        }
        let text = if outside && self.config.phone_camera.mute_pc_outside && self.mic_before_outside.is_none() {
            self.mic_before_outside = Some(self.config.audio.mic_muted);
            if self.config.audio.mic_muted {
                return;
            }
            self.config.audio.mic_muted = true;
            tr("El celular está en la calle: micrófono del PC silenciado.", "The phone is out on the street: PC mic muted.")
        } else if !outside && let Some(before) = self.mic_before_outside.take() {
            if self.config.audio.mic_muted == before {
                return;
            }
            self.config.audio.mic_muted = before;
            tr("El celular volvió: el micrófono del PC está como antes.", "The phone is back: the PC mic is as it was.")
        } else {
            return;
        };
        self.audio_changed(cx);
        let Some(window) = self.window else { return };
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| window.push_notification(Notification::info(text), cx));
        });
    }

    pub(super) fn tick(&mut self, cx: &mut Context<Self>) {
        self.sync_vtube_studio(cx);
        self.sync_displays(cx);
        if !cfg!(test) {
            self.watch_memory(::platform::process::free_memory(), cx);
            #[cfg(windows)]
            self.watch_audio(cx);
        }
        let stats = self.engine.stats();
        // Los dispositivos se consultan en segundo plano: AVFoundation puede
        // tardar mientras se conecta uno (Bluetooth, USB) y aquí congelaría la
        // ventana. Lo leído llega en el siguiente tick.
        let probed = self.device_probe.lock().take();
        let (mics, default_mic) = probed.unwrap_or_else(|| (self.mics.clone(), self.default_mic.clone()));
        if !self.probing.swap(true, std::sync::atomic::Ordering::AcqRel) {
            let (engine, slot, probing) = (self.engine.clone(), self.device_probe.clone(), self.probing.clone());
            cx.background_spawn(async move {
                crate::autoreleasepool(|| {
                    // Sigue al micro elegido cuando se enchufa y vuelve al predeterminado si se desenchufa.
                    engine.check_audio_devices();
                    *slot.lock() = Some((devices::list_microphones(), devices::default_microphone()));
                });
                probing.store(false, std::sync::atomic::Ordering::Release);
            })
            .detach();
        }
        let running = self.running_countdowns();
        let phone_state = self.engine.phone().status();
        let phone_route = self.engine.phone().route();
        let outside = phone_route == crate::engine::phone::Route::Direct
            && matches!(phone_state, PhoneStatus::Connected { .. } | PhoneStatus::Lost { .. });
        self.watch_outside(outside, cx);
        // En directo cambian cada segundo el reloj, los kbps y el estado de los
        // destinos: sólo se rehacen las vistas que los muestran (`live_signal`).
        // La barra de estado (CPU, memoria, fps) sigue a `ticker`. El resto de
        // la ventana sólo al empezar o terminar el directo o si cambia otra cosa.
        let camera_silent = matches!(
            Slot::Camera.find(self.config.active_scene()).map(|s| &s.kind),
            Some(SourceKind::Camera { device_id }) if devices::camera_silent(device_id)
        );
        let live = stats.streaming || stats.recording || self.stats.streaming || self.stats.recording;
        let changed = stats.streaming != self.stats.streaming
            || stats.recording != self.stats.recording
            || stats.frames_failed != self.stats.frames_failed
            || mics != self.mics
            || default_mic != self.default_mic
            || running != self.running_countdowns
            || camera_silent != self.camera_silent
            || phone_state != self.phone_state
            || phone_route != self.phone_route;
        (self.phone_state, self.phone_route) = (phone_state, phone_route);
        // Dormido, se cortaría el directo o el celular no podría volver.
        let awake =
            stats.streaming || self.going_out || matches!(phone_state, PhoneStatus::Connected { .. } | PhoneStatus::Lost { .. });
        if awake != self.awake {
            self.awake = awake;
            #[cfg(windows)]
            if !cfg!(test) && !::platform::process::keep_awake(awake) {
                log::warn!("No se pudo evitar que el PC se suspenda");
            }
        }
        self.stats = stats;
        self.camera_silent = camera_silent;
        self.mics = mics;
        self.default_mic = default_mic;
        self.running_countdowns = running;
        if self.save_failed.swap(false, std::sync::atomic::Ordering::AcqRel) {
            self.dirty = true;
        }
        if self.dirty && !self.saving.swap(true, std::sync::atomic::Ordering::AcqRel) {
            self.dirty = false;
            let config = self.config.clone();
            let seq = crate::config::next_save_seq();
            let saving = self.saving.clone();
            let save_failed = self.save_failed.clone();
            cx.background_spawn(async move {
                if let Err(e) = config.save_seq(seq) {
                    log::warn!("No se pudo guardar la configuración: {e}");
                    save_failed.store(true, std::sync::atomic::Ordering::Release);
                }
                saving.store(false, std::sync::atomic::Ordering::Release);
            })
            .detach();
        }
        if changed {
            cx.notify();
        } else if live {
            self.live_signal.update(cx, |_, cx| cx.notify());
        }
        self.ticker.update(cx, |_, cx| cx.notify());
    }

    /// Ids de las cuentas atrás que siguen en marcha (en todas las escenas).
    fn running_countdowns(&self) -> Vec<u64> {
        let now = now_ms();
        self.config
            .scenes
            .iter()
            .flat_map(|scene| &scene.sources)
            .filter(|s| matches!(&s.kind, SourceKind::Countdown(c) if c.is_running(now)))
            .map(|s| s.id)
            .collect()
    }

    /// Tamaño del lienzo que se edita.
    pub fn canvas(&self) -> (u32, u32) {
        self.config.canvas_size(self.editing_canvas())
    }

    /// Lienzo que se edita: uno de los que se ven en el preview.
    pub fn editing_canvas(&self) -> Canvas {
        let shown = self.shown_canvases();
        if shown.contains(&self.editing) { self.editing } else { shown[0] }
    }

    /// Lienzos que se ven en el preview, en orden: el vertical sólo si está
    /// activado, y nunca ninguno.
    pub fn shown_canvases(&self) -> &'static [Canvas] {
        let hidden = &self.config.ui.hidden_canvases;
        if !self.config.vertical.enabled {
            return &[Canvas::Main];
        }
        match (hidden.contains(&Canvas::Main), hidden.contains(&Canvas::Vertical)) {
            (true, false) => &[Canvas::Vertical],
            (false, true) => &[Canvas::Main],
            _ => &Canvas::ALL,
        }
    }

    /// Lienzos visibles con su tamaño, tal como los reparte el preview.
    fn shown_canvas_sizes(&self) -> ArrayVec<(Canvas, (u32, u32)), 2> {
        self.shown_canvases().iter().map(|&c| (c, self.config.canvas_size(c))).collect()
    }

    /// Cambia el lienzo que se edita (sólo entre los que se ven).
    pub fn set_editing(&mut self, canvas: Canvas, cx: &mut Context<Self>) {
        if self.editing_canvas() != canvas && self.shown_canvases().contains(&canvas) {
            self.editing = canvas;
            self.drag = None;
            cx.notify();
        }
    }

    /// Muestra u oculta un lienzo en el preview. Siempre queda al menos uno y
    /// el que se muestra pasa a ser el que se edita.
    ///
    /// Con el lienzo vertical apagado, pedirlo lo enciende (en directo no, igual
    /// que en Ajustes).
    pub fn toggle_canvas_shown(&mut self, canvas: Canvas, cx: &mut Context<Self>) {
        if !self.config.vertical.enabled {
            if canvas == Canvas::Vertical && !self.is_live() {
                self.config.ui.hidden_canvases.clear();
                self.editing = canvas;
                self.set_vertical_enabled(true, cx);
                self.settings_changed(cx);
            }
            return;
        }
        let shown = self.shown_canvases();
        let hidden = &mut self.config.ui.hidden_canvases;
        if shown.contains(&canvas) {
            if shown.len() == 1 {
                return;
            }
            hidden.push(canvas);
        } else {
            hidden.retain(|c| *c != canvas);
            self.editing = canvas;
        }
        self.drag = None;
        self.engine.set_preview_canvases(self.shown_canvases());
        self.settings_changed(cx);
    }

    /// Tras cambiar los ajustes del lienzo vertical: da posición vertical a las
    /// fuentes que no la tengan y avisa al motor.
    pub fn vertical_changed(&mut self, cx: &mut Context<Self>) {
        // Antes que el lienzo: sin vertical, la repetición vertical lo suelta.
        self.engine.set_replay(&self.config);
        let vertical = &self.config.vertical;
        self.engine.set_vertical(vertical.enabled.then_some((vertical.width, vertical.height)));
        if vertical.enabled {
            self.config.ensure_vertical_layouts();
            self.show_scene();
        }
        self.engine.set_preview_canvases(self.shown_canvases());
        self.drag = None;
        self.dirty = true;
        cx.notify();
    }

    /// Enciende o apaga el lienzo vertical. Al encenderlo, Instagram y TikTok
    /// pasan a él; al apagarlo, se desactivan los destinos que sólo tienen
    /// sentido en vertical (como una segunda señal de YouTube).
    pub fn set_vertical_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.vertical.enabled = on;
        for dest in self.config.destinations.iter_mut() {
            if on && dest.platform.is_vertical() {
                dest.canvas = Canvas::Vertical;
            }
            if !on && dest.needs_vertical() {
                dest.enabled = false;
            }
        }
        self.vertical_changed(cx);
    }

    /// Lienzo de un destino: uno o, con `None`, los dos (Twitch y YouTube, que
    /// usa una segunda señal). Si hace falta el vertical, lo enciende.
    pub fn choose_canvas(&mut self, id: u64, only: Option<Canvas>, cx: &mut Context<Self>) {
        let Some(dest) = self.config.destinations.iter_mut().find(|d| d.id == id) else { return };
        if dest.platform == Platform::YouTube {
            dest.canvas = only.unwrap_or_default();
            let second = self.config.youtube_vertical().map(|d| d.id);
            match (only, second) {
                (None, None) => drop(self.config.add_vertical_destination(Platform::YouTube)),
                (Some(_), Some(second)) => self.config.destinations.retain(|d| d.id != second),
                _ => {}
            }
        } else {
            dest.choose_canvas(only);
        }
        if only != Some(Canvas::Main) && !self.config.vertical.enabled {
            self.set_vertical_enabled(true, cx);
        }
        self.settings_changed(cx);
    }

    /// Activa o desactiva un destino, también en pleno directo: se suma al
    /// momento y, para quitarlo, se pide confirmación. Un destino del lienzo
    /// vertical enciende ese lienzo.
    /// Lo que pide la plataforma para emitir, al intentar activarla.
    pub fn warn_requirement(platform: Platform, window: &mut Window, cx: &mut App) {
        if let Some(needs) = platform.requirement() {
            window.push_notification(
                Notification::warning(needs).title(trf!("{} necesita", "{} needs", platform.label())),
                cx,
            );
        }
    }

    pub fn set_destination_enabled(&mut self, id: u64, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dest) = self.config.destinations.iter().find(|d| d.id == id).cloned() else { return };
        let streaming = self.engine.is_streaming();
        if on {
            Self::warn_requirement(dest.platform, window, cx);
            if !dest.is_configured() {
                // Sin clave no se puede activar: se abre su configuración, desplegada.
                settings::open_destination(self, id, window, cx);
                return;
            }
            if dest.needs_vertical() && !self.config.vertical.enabled {
                self.set_vertical_enabled(true, cx);
            }
            self.set_dest_flag(id, true);
            if streaming && let Err(error) = self.engine.add_destination(&dest, &self.config) {
                self.set_dest_flag(id, false);
                window.push_notification(
                    Notification::error(format!("{error:#}"))
                        .title(trf!("No se pudo emitir a {}", "Couldn't stream to {}", dest.name)),
                    cx,
                );
            }
            self.stats = self.engine.stats();
            self.settings_changed(cx);
            return;
        }
        let sending: Vec<u64> = if streaming { self.engine.stats().dests.iter().map(|d| d.id).collect() } else { Vec::new() };
        if !sending.contains(&id) {
            self.set_dest_flag(id, false);
            self.settings_changed(cx);
            return;
        }
        let last = sending.iter().all(|other| *other == id);
        let (title, detail, confirm) = if last {
            (
                tr("¿Detener la transmisión?", "Stop streaming?").to_string(),
                trf!("{} es el único destino en directo.", "{} is the only live destination.", dest.name),
                tr("Detener", "Stop"),
            )
        } else {
            (
                trf!("¿Dejar de emitir a {}?", "Stop streaming to {}?", dest.name),
                tr("El resto de destinos sigue en directo.", "The other destinations stay live.").to_string(),
                tr("Dejar de emitir", "Stop streaming"),
            )
        };
        let answer =
            window.prompt(PromptLevel::Warning, &title, Some(&detail), &[confirm, tr("Cancelar", "Cancel")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            this.update_in(cx, |m, window, cx| {
                m.set_dest_flag(id, false);
                if last && m.engine.is_streaming() {
                    m.toggle_stream(window, cx);
                } else {
                    m.engine.remove_destination(id);
                    m.stats = m.engine.stats();
                }
                m.settings_changed(cx);
            })
            .ok();
        })
        .detach();
    }

    fn set_dest_flag(&mut self, id: u64, enabled: bool) {
        if let Some(dest) = self.config.destinations.iter_mut().find(|d| d.id == id) {
            dest.enabled = enabled && dest.is_configured();
        }
    }

    pub fn set_transition(&mut self, kind: Option<TransitionKind>, duration_ms: Option<u32>, cx: &mut Context<Self>) {
        if let Some(kind) = kind {
            self.config.transition.kind = kind;
        }
        if let Some(ms) = duration_ms {
            self.config.transition.duration_ms = ms;
        }
        self.engine.set_transition(self.config.transition);
        self.engine.set_animation(&self.config.animation, self.config.transition.kind == TransitionKind::Animation);
        self.dirty = true;
        cx.notify();
    }

    /// Elige una animación (vacía: una al azar cada vez) como transición.
    pub fn set_animation(&mut self, change: impl FnOnce(&mut AnimationSettings), cx: &mut Context<Self>) {
        change(&mut self.config.animation);
        self.set_transition(Some(TransitionKind::Animation), None, cx);
    }

    /// Con sonido o sin él, sin cambiar de transición.
    #[cfg(windows)]
    pub fn set_animation_sound(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.animation.sound = on;
        self.set_transition(None, None, cx);
    }

    /// Se han guardado, cambiado de nombre o borrado animaciones. `stale`: las
    /// que el motor tiene que volver a leer.
    #[cfg(windows)]
    pub fn animations_changed(&mut self, stale: &[&str], renamed: Option<(&str, &str)>, cx: &mut Context<Self>) {
        for name in stale {
            self.engine.forget_animation(name);
        }
        let current = &mut self.config.animation.name;
        if let Some((_, new)) = renamed.filter(|(old, _)| old == current) {
            *current = new.to_string();
        }
        let names = crate::engine::animation::list();
        if !current.is_empty() && !names.contains(current) {
            current.clear();
        }
        let none_left = names.is_empty() && self.config.transition.kind == TransitionKind::Animation;
        self.set_transition(none_left.then_some(TransitionKind::Fade), None, cx);
    }

    pub fn set_stinger(&mut self, change: impl FnOnce(&mut Stinger), cx: &mut Context<Self>) {
        change(&mut self.config.stinger);
        self.engine.set_stinger(&self.config.stinger);
        self.dirty = true;
        cx.notify();
    }

    /// Elige el vídeo de la transición y la activa.
    fn pick_stinger(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Elegir vídeo", "Choose video").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next().map(|p| p.to_string_lossy().to_string()) else { return };
            let file = path.clone();
            let length = cx.background_executor().spawn(async move { crate::engine::video_length(&file) }).await;
            this.update_in(cx, |m, window, cx| match length {
                // Un vídeo largo elegido por error taparía el directo.
                Some(length) if length.as_secs() < 20 => {
                    m.set_stinger(|s| (s.path, s.duration_ms) = (path, length.as_millis() as u32), cx);
                    m.set_transition(Some(TransitionKind::Video), None, cx);
                }
                length => {
                    let reason = if length.is_some() {
                        tr("Tiene que durar menos de 20 segundos.", "It has to be shorter than 20 seconds.")
                    } else {
                        tr("Windows no lo puede abrir. Conviértelo a MP4 (H.264).", "Windows can't open it. Convert it to MP4 (H.264).")
                    };
                    window.push_notification(
                        Notification::warning(reason).title(tr("Ese vídeo no sirve para la transición", "That video can't be used as a transition")),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn set_viewers(&mut self, platform: Platform, count: Option<u64>, cx: &mut Context<Self>) {
        let slot = match platform {
            Platform::Twitch => &mut self.viewers.twitch,
            Platform::YouTube => &mut self.viewers.youtube,
            Platform::Kick => &mut self.viewers.kick,
            _ => return,
        };
        if *slot != count {
            *slot = count;
            self.viewers_changed(cx);
        }
    }

    fn viewers_changed(&mut self, cx: &mut Context<Self>) {
        self.stage.viewers = self.viewers.known();
        if self.shows_widget(WidgetKind::Viewers) {
            self.show_scene();
        }
        cx.notify();
    }

    pub fn is_live(&self) -> bool {
        self.engine.is_streaming() || self.engine.is_recording()
    }

    pub fn has_chat_accounts(&self) -> bool {
        self.config.twitch.is_some() || self.config.youtube.is_some() || !self.config.kick_channel.is_empty()
    }

    pub fn toggle_chat_panel(&mut self, cx: &mut Context<Self>) {
        if self.has_chat_accounts() {
            if self.side_panels(cx).is_empty() {
                // Está todo en sus ventanas: el botón lo trae de vuelta.
                self.config.ui.floating.retain(|f| !f.panel.is_side());
                self.config.ui.twitch_panel = true;
            } else {
                self.config.ui.twitch_panel = !self.config.ui.twitch_panel;
            }
            self.settings_changed(cx);
        }
    }

    /// Agranda (o reduce) la letra del chat.
    pub fn zoom_chat(&mut self, steps: i32, cx: &mut Context<Self>) {
        self.config.ui.chat_zoom = (self.config.ui.chat_zoom + steps).clamp(-3, 10);
        self.chat_look_changed(cx);
    }

    /// Tras cambiar el aspecto del chat en `config.ui`.
    pub fn chat_look_changed(&mut self, cx: &mut Context<Self>) {
        self.chat.update(cx, |c, cx| c.set_look(&self.config.ui, cx));
        self.settings_changed(cx);
    }

    /// Muestra (o quita) un mensaje del chat en el directo. Si la escena activa
    /// no tiene fuente «Chat individual», se añade una abajo a la izquierda.
    pub fn show_chat_highlight(&mut self, highlight: Option<crate::config::ChatHighlight>, cx: &mut Context<Self>) {
        self.engine.set_chat_highlight(highlight.clone());
        let missing =
            highlight.is_some() && !self.config.active_scene().sources.iter().any(|s| matches!(s.kind, SourceKind::Chat(_)));
        self.chat_highlight = highlight;
        if missing {
            let selected = self.selected;
            self.add_source(tr("Chat individual", "Chat message").into(), SourceKind::Chat(Default::default()), cx);
            // Que aparezca no debe quitar la selección con la que se estaba trabajando.
            self.selected = selected;
        }
        cx.notify();
    }

    // ----- cambios -----

    /// Tras modificar la escena activa: actualiza el motor, lo apunta en el
    /// historial de deshacer y marca para guardar.
    pub fn scene_changed(&mut self, cx: &mut Context<Self>) {
        self.note_scene_switch();
        // En modo estudio, al pasarla al directo.
        if self.on_air.is_none() {
            self.countdowns_on_shown();
        }
        self.history.record(&self.config.scenes, self.config.active_scene, true);
        self.engine.set_scenes(&self.config.scenes);
        self.show_scene();
        self.dirty = true;
        cx.notify();
    }

    /// Pasa al motor la escena activa (en modo estudio, la que está al aire y la
    /// que se prepara), con los datos del directo ya escritos en sus textos.
    fn show_scene(&self) {
        let filled = |scene: &Scene| {
            let mut scene = scene.clone();
            for source in &mut scene.sources {
                match &mut source.kind {
                    SourceKind::Text { text, .. } => *text = self.values.fill(text),
                    SourceKind::Goal(style) if style.counts == GoalKind::Total => self.config.count_goal(style),
                    SourceKind::Goal(style) => style.now = self.values.goal(style),
                    SourceKind::Widget(style) => style.live = self.stage.live(style, &self.config.show.boss),
                    _ => {}
                }
            }
            scene
        };
        let active = filled(self.config.active_scene());
        match &self.on_air {
            Some(on_air) => {
                self.engine.stage(Some(&active));
                self.engine.set_scene(&filled(on_air));
            }
            None => {
                self.engine.set_scene(&active);
                self.engine.stage(None);
            }
        }
    }

    /// Enciende o apaga el modo estudio. Al apagarlo se queda la escena que sale.
    pub fn toggle_studio(&mut self, cx: &mut Context<Self>) {
        self.config.ui.studio = !self.config.ui.studio;
        match self.on_air.take() {
            Some(on_air) => {
                if self.config.scenes.iter().any(|s| s.id == on_air.id) && self.config.active_scene != on_air.id {
                    self.config.active_scene = on_air.id;
                    self.selected = None;
                }
            }
            None => {
                self.on_air = Some(self.config.active_scene().clone());
                // Se prepara algo: hay que verlo.
                self.config.ui.preview_off = false;
            }
        }
        self.scene_changed(cx);
        self.settings_changed(cx);
    }

    /// Modo estudio: saca al directo la escena que se está preparando.
    pub fn go_on_air(&mut self, cx: &mut Context<Self>) {
        if self.on_air.is_none() {
            return;
        }
        self.countdowns_on_shown();
        self.on_air = Some(self.config.active_scene().clone());
        self.show_scene();
        self.dirty = true;
        cx.notify();
    }

    /// ¿Lo que se prepara es distinto de lo que sale?
    fn has_staged_changes(&self) -> bool {
        self.on_air.as_ref().is_some_and(|s| s != self.config.active_scene())
    }

    /// Las animaciones de la escena activa y de la que sale.
    fn shown_widgets(&self) -> impl Iterator<Item = WidgetKind> + '_ {
        let scenes = std::iter::once(self.config.active_scene()).chain(&self.on_air);
        let canvases = [Canvas::Main, Canvas::Vertical];
        scenes.flat_map(|s| &s.sources).filter(move |s| canvases.iter().any(|c| s.layout(*c).visible)).filter_map(|s| match &s.kind {
            SourceKind::Widget(style) => Some(style.kind),
            _ => None,
        })
    }

    pub fn shows_widget(&self, kind: WidgetKind) -> bool {
        self.shown_widgets().any(|k| k == kind)
    }

    /// ¿La hay en alguna escena?
    pub fn has_widget(&self, kind: WidgetKind) -> bool {
        self.config.scenes.iter().flat_map(|s| &s.sources).any(|s| matches!(&s.kind, SourceKind::Widget(w) if w.kind == kind))
    }

    /// Lo que enseña ahora la animación de ese tipo.
    #[cfg(test)]
    pub fn test_widget(&self, kind: WidgetKind) -> Option<crate::widgets::Live> {
        self.config.active_scene().sources.iter().find_map(|s| match &s.kind {
            SourceKind::Widget(style) if style.kind == kind => Some(self.stage.live(style, &self.config.show.boss)),
            _ => None,
        })
    }

    /// Datos nuevos para las animaciones.
    pub fn set_stage(&mut self, mut stage: Stage, cx: &mut Context<Self>) {
        // Los espectadores no los lleva quien la manda.
        stage.viewers = self.viewers.known();
        if self.stage == stage {
            return;
        }
        self.stage = stage;
        if self.shown_widgets().next().is_some() {
            self.show_scene();
            cx.notify();
        }
    }

    /// El jefe ha cambiado: se guarda y se repinta.
    pub fn boss_changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        if self.shows_widget(WidgetKind::Boss) {
            self.show_scene();
            cx.notify();
        }
    }

    pub fn set_values(&mut self, values: super::bot::Values, cx: &mut Context<Self>) {
        self.values = values;
        let shown = |s: &Source| match &s.kind {
            SourceKind::Text { text, .. } => text.contains('{'),
            SourceKind::Goal(_) => true,
            _ => false,
        };
        if self.config.active_scene().sources.iter().chain(self.on_air.iter().flat_map(|s| &s.sources)).any(shown) {
            self.show_scene();
        }
        cx.notify();
    }

    /// El total de seguidores que dice una plataforma, para las metas que lo enseñan.
    pub fn set_follower_total(&mut self, platform: Platform, total: u64, cx: &mut Context<Self>) {
        if self.config.follower_totals.insert(platform.label().to_string(), total) == Some(total) {
            return;
        }
        if platform == Platform::YouTube {
            self.config.add_youtube_exact(0);
        }
        self.followers_changed(cx);
    }

    /// Alguien se suscribió en YouTube, que del total sólo da tres cifras.
    pub fn youtube_subscribed(&mut self, cx: &mut Context<Self>) {
        let before = self.config.youtube_exact;
        self.config.add_youtube_exact(1);
        if self.config.youtube_exact != before {
            self.followers_changed(cx);
        }
    }

    fn followers_changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        let shown = |s: &Source| matches!(&s.kind, SourceKind::Goal(style) if style.counts == GoalKind::Total);
        if self.config.active_scene().sources.iter().chain(self.on_air.iter().flat_map(|s| &s.sources)).any(shown) {
            self.show_scene();
            cx.notify();
        }
    }

    /// Suma lo que llega a las metas que siguen de un directo a otro. No es una
    /// edición: no deja paso de deshacer, ni deshacer lo descuenta.
    pub fn add_to_goals(&mut self, entries: &[super::activity::Entry], cx: &mut Context<Self>) {
        let add = |source: &mut Source| match &mut source.kind {
            SourceKind::Goal(style) => {
                let amount = entries.iter().map(|e| super::bot::counts_for(style, e)).sum();
                style.add(amount)
            }
            _ => false,
        };
        let changed = self.config.scenes.iter_mut().flat_map(|s| &mut s.sources).fold(false, |changed, s| add(s) | changed);
        if !changed {
            return;
        }
        if let Some(on_air) = &mut self.on_air {
            on_air.sources.iter_mut().for_each(|s| _ = add(s));
        }
        self.history.patch(add);
        self.engine.set_scenes(&self.config.scenes);
        self.show_scene();
        self.dirty = true;
        cx.notify();
    }

    /// Al cambiar las pantallas conectadas, pone al día las capturas: macOS da
    /// otro id a la que se apaga y vuelve, y se reconoce por su UUID. Las de
    /// antes, sin UUID, lo toman de la pantalla que tienen si está conectada.
    /// No es una edición: no deja paso de deshacer.
    fn sync_displays(&mut self, cx: &mut Context<Self>) {
        let ids = ::platform::cg::active_displays();
        if ids == self.displays_seen {
            return;
        }
        let displays: Vec<(u32, String)> = ids.iter().map(|&id| (id, ::platform::cg::display_uuid(id))).collect();
        self.displays_seen = ids;
        let mut changed = false;
        for source in self.config.scenes.iter_mut().flat_map(|s| &mut s.sources) {
            changed |= source.sync_display(&displays);
        }
        if !changed {
            return;
        }
        self.history.patch(|source| source.sync_display(&displays));
        self.engine.set_scenes(&self.config.scenes);
        self.show_scene();
        self.dirty = true;
        cx.notify();
    }

    // ----- deshacer, rehacer, copiar y pegar -----

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        // Lo que aún no se hubiera registrado (p. ej. un arrastre a medias) es el último paso.
        self.history.record(&self.config.scenes, self.config.active_scene, false);
        if let Some(step) = self.history.undo() {
            self.restore(step, cx);
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        self.history.record(&self.config.scenes, self.config.active_scene, false);
        if let Some(step) = self.history.redo() {
            self.restore(step, cx);
        }
    }

    fn restore(&mut self, step: history::Step, cx: &mut Context<Self>) {
        let mut scenes = step.scenes;
        history::keep_countdown_state(&mut scenes, &self.config.scenes);
        let prev = std::mem::replace(&mut self.config.scenes, scenes);
        // Un paso anterior a activar el lienzo vertical no tiene sus posiciones.
        self.config.ensure_vertical_layouts();
        // El aspecto de las alertas es un ajuste, no parte de la escena: no se deshace.
        self.sync_alert_sources();
        let current = (self.config.active_scene, self.selected);
        (self.config.active_scene, self.selected) =
            history::focus_after(&prev, &self.config.scenes, current, step.active_scene);
        self.scene_changed(cx);
    }

    pub fn has_clip(&self) -> bool {
        self.clipboard.is_some()
    }

    /// ⌘C: la fuente seleccionada si se estaba trabajando con fuentes; si no, la escena activa.
    fn copy_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.selected.filter(|_| self.target == EditTarget::Sources) {
            Some(id) => self.copy_source(id, window, cx),
            None => self.copy_scene(self.config.active_scene, window, cx),
        }
    }

    pub fn copy_scene(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scene) = self.config.scenes.iter().find(|s| s.id == id) else { return };
        self.set_clip(Clip::Scene(scene.clone()), window, cx);
    }

    pub fn copy_source(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        // La fuente completa, con su posición en cada lienzo.
        let Some(source) = self.config.active_scene().sources.iter().find(|s| s.id == id) else { return };
        self.set_clip(Clip::Source(source.clone()), window, cx);
    }

    fn set_clip(&mut self, clip: Clip, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(Notification::info(trf!("{} copiada", "{} copied", clip.label())), cx);
        self.clipboard = Some(clip);
        cx.notify();
    }

    /// ⌘V: una escena se pega tras la activa; una fuente, encima de todo en la escena activa.
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        match self.clipboard.clone() {
            Some(Clip::Scene(scene)) => self.paste_scene(&scene, cx),
            Some(Clip::Source(source)) => self.paste_source(&source, cx),
            None => {}
        }
    }

    fn paste_scene(&mut self, scene: &Scene, cx: &mut Context<Self>) {
        let copy = clipboard::scene_for(&self.config.scenes, scene);
        let at = self.config.scenes.iter().position(|s| s.id == self.config.active_scene).map_or(0, |ix| ix + 1);
        self.config.active_scene = copy.id;
        self.config.scenes.insert(at.min(self.config.scenes.len()), copy);
        self.selected = None;
        self.target = EditTarget::Scenes;
        self.scene_changed(cx);
    }

    fn paste_source(&mut self, source: &Source, cx: &mut Context<Self>) {
        let copy = clipboard::source_for(self.config.active_scene(), source);
        self.selected = Some(copy.id);
        self.config.active_scene_mut().sources.push(copy);
        self.target = EditTarget::Sources;
        self.scene_changed(cx);
    }

    /// Clic en una fila de escena: la activa y hace que ⌘C copie escenas.
    fn focus_scene(&mut self, id: u64, cx: &mut Context<Self>) {
        self.target = EditTarget::Scenes;
        self.select_scene(id, cx);
        cx.notify();
    }

    /// Clic en una fila de fuente: la selecciona y hace que ⌘C copie fuentes.
    pub(super) fn focus_source(&mut self, id: u64, cx: &mut Context<Self>) {
        self.target = EditTarget::Sources;
        self.selected = Some(id);
        cx.notify();
    }

    pub fn audio_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_app_sliders(cx);
        self.engine.apply_audio(&self.config.audio);
        self.dirty = true;
        cx.notify();
    }

    /// Cambia el efecto de voz del micrófono, también en directo.
    pub fn set_voice(&mut self, voice: MicEffects, cx: &mut Context<Self>) {
        self.config.audio.set_voice(voice);
        self.audio_changed(cx);
    }

    /// Volumen propio de un programa; `None` lo deja como los demás.
    /// Twitch: la música siempre `(false, true)`, sólo en directo `(false, false)`
    /// o nunca `(true, _)` (`no_music`, `vod_music`).
    pub fn set_twitch_music(&mut self, id: u64, (no_music, vod_music): (bool, bool), cx: &mut Context<Self>) {
        if let Some(d) = self.config.destinations.iter_mut().find(|d| d.id == id) {
            (d.no_music, d.vod_music) = (no_music, vod_music && !no_music);
            self.settings_changed(cx);
        }
    }

    pub fn set_app_volume(&mut self, app: &str, volume: Option<f32>, cx: &mut Context<Self>) {
        let volumes = &mut self.config.audio.app_volumes;
        match (volumes.iter_mut().find(|v| v.app.eq_ignore_ascii_case(app)), volume) {
            (Some(v), Some(volume)) => v.volume = volume,
            (None, Some(volume)) => volumes.push(AppVolume { app: app.to_string(), volume, muted: false }),
            (_, None) => volumes.retain(|v| !v.app.eq_ignore_ascii_case(app)),
        }
        self.audio_changed(cx);
    }

    pub fn toggle_app_mute(&mut self, app: &str, cx: &mut Context<Self>) {
        if let Some(v) = self.config.audio.app_volumes.iter_mut().find(|v| v.app == app) {
            v.muted = !v.muted;
        }
        self.audio_changed(cx);
    }

    /// Un deslizador por programa, donde diga la configuración (también se
    /// cambia en Ajustes). El que se arrastra ya coincide y no se rehace.
    fn sync_app_sliders(&mut self, cx: &mut Context<Self>) {
        let mut old = std::mem::take(&mut self.app_sliders);
        for v in &self.config.audio.app_volumes {
            let kept = old.iter().position(|(app, slider, _)| *app == v.app && slider.read(cx).value().start() == v.volume);
            if let Some(ix) = kept {
                self.app_sliders.push(old.swap_remove(ix));
                continue;
            }
            let slider = cx.new(|_| SliderState::new().min(0.).max(2.).step(0.01).default_value(v.volume));
            let app = v.app.clone();
            let sub = cx.subscribe(&slider, move |this: &mut Self, _, ev: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = ev;
                if let Some(v) = this.config.audio.app_volumes.iter_mut().find(|v| v.app == app) {
                    v.volume = value.start();
                }
                match ev {
                    SliderEvent::Change(_) => this.audio_volume_dragging(cx),
                    SliderEvent::Release(_) => this.audio_changed(cx),
                }
            });
            self.app_sliders.push((v.app.clone(), slider, sub));
        }
    }

    fn audio_volume_dragging(&mut self, cx: &mut Context<Self>) {
        self.engine.apply_audio(&self.config.audio);
        self.dirty = true;
        self.audio_signal.update(cx, |_, cx| cx.notify());
    }

    pub fn video_changed(&mut self, cx: &mut Context<Self>) {
        self.engine.set_video(&self.config.video);
        self.dirty = true;
        cx.notify();
    }

    /// Cambia los fps del lienzo. Como en Ajustes → Vídeo, no mientras se
    /// emite o se graba: el motor no los aplicaría y la configuración mentiría.
    pub fn set_fps(&mut self, fps: u32, cx: &mut Context<Self>) {
        if self.is_live() || self.config.video.fps == fps {
            return;
        }
        self.config.video.fps = fps;
        self.video_changed(cx);
    }

    /// Apaga o enciende la vista previa. Apagada no se pinta, así que el motor
    /// deja de componerla (ver `Engine::preview_seen`); la emisión no cambia.
    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.config.ui.preview_off = !self.config.ui.preview_off;
        self.settings_changed(cx);
    }

    pub fn toggle_eco_preview(&mut self, cx: &mut Context<Self>) {
        self.config.video.eco_preview = !self.config.video.eco_preview;
        self.video_changed(cx);
    }

    /// Cambia el aspecto de las alertas, en todas las escenas a la vez.
    pub fn edit_alerts(&mut self, edit: impl FnOnce(&mut crate::config::TwitchAlertStyle), cx: &mut Context<Self>) {
        edit(&mut self.config.alerts);
        if self.sync_alert_sources() {
            self.scene_changed(cx);
        } else {
            self.settings_changed(cx);
        }
    }

    /// Pasa los ajustes a las fuentes «Alertas». `false`: no hay ninguna.
    fn sync_alert_sources(&mut self) -> bool {
        let mut found = false;
        for source in self.config.scenes.iter_mut().flat_map(|s| s.sources.iter_mut()).filter(|s| s.kind.is_alerts()) {
            source.kind = SourceKind::TwitchAlerts(self.config.alerts.clone());
            found = true;
        }
        found
    }

    /// Pone las alertas en todas las escenas que no las tengan, o las quita de todas.
    pub fn show_alerts(&mut self, on: bool, cx: &mut Context<Self>) {
        for i in 0..self.config.scenes.len() {
            if !on {
                self.config.scenes[i].sources.retain(|s| !s.kind.is_alerts());
            } else if !self.config.scenes[i].sources.iter().any(|s| s.kind.is_alerts()) {
                let kind = SourceKind::TwitchAlerts(self.config.alerts.clone());
                let source = self.config.new_source(tr("Alertas", "Alerts"), kind);
                self.config.scenes[i].sources.push(source);
            }
        }
        if self.selected.is_some_and(|id| self.source(id).is_none()) {
            self.selected = None;
        }
        self.scene_changed(cx);
    }

    pub fn settings_changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.notify();
    }

    pub fn save_now(&mut self) {
        self.dirty = false;
        if let Err(e) = self.config.save() {
            log::warn!("No se pudo guardar la configuración: {e}");
        }
    }

    // ----- escenas -----

    fn select_scene(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.config.active_scene != id {
            self.config.active_scene = id;
            self.selected = None;
            self.scene_changed(cx);
        }
    }

    /// La siguiente de la lista (o la anterior, con `step` -1), dando la vuelta.
    pub(super) fn step_scene(&mut self, step: isize, cx: &mut Context<Self>) {
        let scenes = &self.config.scenes;
        let current = scenes.iter().position(|s| s.id == self.config.active_scene);
        if let Some(i) = current {
            let next = (i as isize + step).rem_euclid(scenes.len() as isize) as usize;
            self.select_scene(scenes[next].id, cx);
        }
    }

    /// Apunta qué escena había antes si la activa ha cambiado (por cualquier
    /// camino: clic, atajo, deshacer, borrar…).
    fn note_scene_switch(&mut self) {
        if self.config.active_scene != self.scene_now {
            self.scene_before = Some(self.scene_now);
            self.scene_now = self.config.active_scene;
        }
    }

    /// Vuelve a la escena que estaba antes; otra vez, a la de ahora.
    pub(super) fn last_scene(&mut self, cx: &mut Context<Self>) {
        self.note_scene_switch();
        let before = self.scene_before.filter(|id| self.config.scenes.iter().any(|s| s.id == *id));
        if let Some(id) = before {
            self.select_scene(id, cx);
        }
    }

    /// Inicia las cuentas atrás de la escena activa o, si alguna corre, las pausa.
    fn toggle_countdowns(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        let countdowns: Vec<(u64, bool)> = self
            .config
            .active_scene()
            .sources
            .iter()
            .filter_map(|s| match &s.kind {
                SourceKind::Countdown(c) => Some((s.id, c.is_running(now))),
                _ => None,
            })
            .collect();
        let pause = countdowns.iter().any(|(_, running)| *running);
        for (id, running) in countdowns {
            if running == pause {
                self.edit_countdown(id, |c| c.toggle(now), cx);
            }
        }
    }

    pub fn run_mouse_action(&mut self, action: MouseAction, cx: &mut Context<Self>) {
        match action {
            MouseAction::NextScene => self.step_scene(1, cx),
            MouseAction::PreviousScene => self.step_scene(-1, cx),
            MouseAction::LastScene => self.last_scene(cx),
            MouseAction::Scene(id) => {
                if self.config.scenes.iter().any(|s| s.id == id) {
                    self.select_scene(id, cx);
                }
            }
            MouseAction::ToggleMic => {
                self.config.audio.mic_muted = !self.config.audio.mic_muted;
                self.audio_changed(cx);
            }
            MouseAction::ToggleSystemAudio => {
                self.config.audio.system_muted = !self.config.audio.system_muted;
                self.audio_changed(cx);
            }
            MouseAction::ToggleCountdowns => self.toggle_countdowns(cx),
            MouseAction::SaveReplay => self.save_replay(cx),
            MouseAction::TwitchClip => self.twitch_live.clone().update(cx, |t, cx| t.clip(cx)),
            MouseAction::GoOnAir => self.go_on_air(cx),
            MouseAction::Marker => self.show_later(cx, |s, cx| s.mark("", false, cx)),
            MouseAction::SpinWheel => self.show_later(cx, |s, cx| s.spin(cx)),
            MouseAction::ReplayTransition => {
                self.engine.replay_transition();
            }
            MouseAction::Expression(id) => self.toggle_expression(id, cx),
            MouseAction::Sound(id) => self.show_later(cx, move |s, cx| s.play_sound(id, cx)),
            MouseAction::ClearChatHighlight => {
                if self.chat_highlight.is_some() {
                    self.show_chat_highlight(None, cx);
                }
            }
        }
    }

    /// `Show` lee esta vista: se espera a que termine lo que esté haciendo.
    fn show_later(&self, cx: &mut Context<Self>, run: impl FnOnce(&mut super::show::Show, &mut Context<super::show::Show>) + 'static) {
        let show = self.show.clone();
        cx.defer(move |cx| show.update(cx, run));
    }

    /// Pulsación de un botón extra del ratón (llega del hilo del event tap).
    pub(super) fn mouse_button_pressed(&mut self, button: i64, cx: &mut Context<Self>) {
        if self.mouse_learning {
            self.mouse_learning = false;
            if !self.config.mouse_buttons.iter().any(|b| b.button == button) {
                self.config.mouse_buttons.push(MouseBinding { button, action: MouseAction::NextScene });
            }
            self.apply_mouse_buttons(cx);
            self.settings_changed(cx);
            return;
        }
        if let Some(binding) = self.config.mouse_buttons.iter().find(|b| b.button == button).copied() {
            self.run_mouse_action(binding.action, cx);
        }
    }

    /// Ajustes → Ratón: el siguiente botón extra que se pulse se asigna.
    pub fn learn_mouse_button(&mut self, on: bool, cx: &mut Context<Self>) {
        self.mouse_learning = on;
        self.apply_mouse_buttons(cx);
        cx.notify();
    }

    /// Cambia el idioma de la interfaz: menús y ventanas salen ya en el nuevo.
    pub fn set_language(&mut self, language: crate::i18n::Language, cx: &mut Context<Self>) {
        self.config.ui.language = language;
        crate::i18n::apply(language);
        super::set_menus(cx);
        self.settings_changed(cx);
        cx.refresh_windows();
    }

    /// Ajustes → General: los avisos de macOS no salen en las capturas.
    pub fn set_hide_notifications(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.hide_notifications = on;
        self.engine.set_hide_notifications(on);
        self.settings_changed(cx);
    }

    /// Ajustes → General: buscar versiones nuevas de la app.
    /// Guarda el informe para pedir ayuda y lo enseña en su carpeta.
    pub fn create_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = match crate::report::create(&self.config) {
            Ok(path) => {
                cx.reveal_path(&path);
                Notification::success(tr("El informe está en tu escritorio.", "The report is on your desktop."))
            }
            Err(e) => Notification::warning(format!("{e}")).title(tr("No se pudo crear el informe", "Couldn't create the report")),
        };
        window.push_notification(note, cx);
    }

    pub fn set_check_updates(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.check_updates = on;
        self.updater.update(cx, |u, cx| u.set_auto(on, cx));
        self.settings_changed(cx);
    }

    pub fn set_stream_summary(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.stream_summary = on;
        self.settings_changed(cx);
    }

    pub fn set_mouse_action(&mut self, button: i64, action: MouseAction, cx: &mut Context<Self>) {
        if let Some(binding) = self.config.mouse_buttons.iter_mut().find(|b| b.button == button) {
            binding.action = action;
            self.settings_changed(cx);
        }
    }

    /// ¿Otro programa tiene ya esa tecla?
    pub fn shortcut_is_taken(&self, button: i64) -> bool {
        #[cfg(windows)]
        return self.mouse_hook.as_ref().is_some_and(|hook| hook.is_taken(button));
        #[cfg(not(windows))]
        {
            let _ = button;
            false
        }
    }

    pub fn remove_mouse_button(&mut self, button: i64, cx: &mut Context<Self>) {
        self.config.mouse_buttons.retain(|b| b.button != button);
        self.apply_mouse_buttons(cx);
        self.settings_changed(cx);
    }

    /// El tap se crea al asignar el primer botón (y entonces macOS pide el
    /// permiso de Accesibilidad); después sólo cambia qué botones captura.
    fn apply_mouse_buttons(&mut self, cx: &mut Context<Self>) {
        let wanted = self.mouse_learning || !self.config.mouse_buttons.is_empty();
        // En los tests no se toca el ratón del sistema.
        if self.mouse_hook.is_none() && wanted && !cfg!(test) {
            let (tx, rx) = async_channel::unbounded::<i64>();
            self.mouse_hook = Some(::platform::input::MouseButtonHook::start(move |button| {
                let _ = tx.try_send(button);
            }));
            cx.spawn(async move |this, cx| {
                while let Ok(button) = rx.recv().await {
                    if this.update(cx, |this, cx| this.mouse_button_pressed(button, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        if let Some(hook) = &self.mouse_hook {
            hook.set_buttons(self.config.mouse_buttons.iter().map(|b| b.button));
            hook.set_learning(self.mouse_learning);
        }
    }

    /// Atajos ⌘1…⌘9.
    fn select_scene_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.config.scenes.get(index).map(|s| s.id) {
            self.select_scene(id, cx);
        }
    }

    pub fn add_scene(&mut self, cx: &mut Context<Self>) {
        let scene = Scene::new(trf!("Escena {}", "Scene {}", self.config.scenes.len() + 1));
        self.config.active_scene = scene.id;
        self.config.scenes.push(scene);
        self.selected = None;
        self.scene_changed(cx);
    }

    fn duplicate_scene(&mut self, cx: &mut Context<Self>) {
        let mut copy = self.config.active_scene().clone();
        copy.id = crate::config::new_id();
        copy.name = trf!("{} (copia)", "{} (copy)", copy.name);
        for source in &mut copy.sources {
            source.id = crate::config::new_id();
        }
        self.config.active_scene = copy.id;
        self.config.scenes.push(copy);
        self.selected = None;
        self.scene_changed(cx);
    }

    fn delete_scene(&mut self, cx: &mut Context<Self>) {
        if self.config.scenes.len() <= 1 {
            return;
        }
        let id = self.config.active_scene;
        if let Some(ix) = self.config.scenes.iter().position(|s| s.id == id) {
            self.config.scenes.remove(ix);
        }
        if let Some(first) = self.config.scenes.first() {
            self.config.active_scene = first.id;
        }
        self.selected = None;
        self.scene_changed(cx);
    }

    #[cfg(test)]
    pub fn rename_scene(&mut self, name: String, cx: &mut Context<Self>) {
        self.rename_scene_by_id(self.config.active_scene, name, cx);
    }

    pub fn rename_scene_by_id(&mut self, scene_id: u64, name: String, cx: &mut Context<Self>) {
        let name = name.trim();
        if !name.is_empty()
            && let Some(scene) = self.config.scenes.iter_mut().find(|s| s.id == scene_id)
        {
            scene.name = name.to_string();
            self.scene_changed(cx);
        }
    }

    // ----- fuentes -----

    /// La fuente tal como está en el lienzo que se edita (posición, recorte y
    /// visibilidad de ese lienzo).
    pub fn source(&self, id: u64) -> Option<Source> {
        let canvas = self.editing_canvas();
        self.config.active_scene().sources.iter().find(|s| s.id == id).map(|s| s.view(canvas))
    }

    /// La fuente tal como está guardada (posición del lienzo principal).
    pub fn source_mut(&mut self, id: u64) -> Option<&mut Source> {
        self.config.active_scene_mut().sources.iter_mut().find(|s| s.id == id)
    }

    /// Edita la fuente tal como está en el lienzo que se edita: los cambios de
    /// posición, recorte y visibilidad van a ese lienzo; el resto, a la fuente.
    pub fn edit_source<R>(&mut self, id: u64, edit: impl FnOnce(&mut Source) -> R) -> Option<R> {
        let canvas = self.editing_canvas();
        let source = self.source_mut(id)?;
        if canvas == Canvas::Main {
            return Some(edit(source));
        }
        let mut view = source.view(canvas);
        let result = edit(&mut view);
        source.apply_view(canvas, view);
        Some(result)
    }

    /// El ojo de la lista: la oculta o la muestra en los dos lienzos a la vez.
    pub fn toggle_source(&mut self, id: u64, cx: &mut Context<Self>) {
        let vertical = self.config.vertical.enabled;
        if let Some(source) = self.source_mut(id) {
            source.toggle_visible(vertical);
            self.scene_changed(cx);
        }
    }

    /// Vuelve a abrir la captura de una fuente (p. ej. recargar una página web).
    pub fn reload_source(&mut self, id: u64) {
        if let Some(source) = self.config.active_scene().sources.iter().find(|s| s.id == id) {
            self.engine.restart_capture(&source.kind);
        }
    }

    pub fn add_source(&mut self, name: String, kind: SourceKind, cx: &mut Context<Self>) -> u64 {
        let source = self.config.new_source(name, kind);
        let id = source.id;
        self.config.active_scene_mut().sources.push(source);
        self.selected = Some(id);
        self.scene_changed(cx);
        id
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.take() {
            self.config.active_scene_mut().sources.retain(|s| s.id != id);
            self.scene_changed(cx);
        }
    }

    /// `delta` > 0 sube la fuente hacia el frente.
    /// Suelta la fuente arrastrada `id` en el sitio de `onto` en la lista.
    fn drop_source(&mut self, id: u64, onto: u64, cx: &mut Context<Self>) {
        self.focus_source(id, cx);
        if self.config.active_scene_mut().move_source(id, onto) {
            self.scene_changed(cx);
        }
    }

    fn reorder_selected(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(id) = self.selected else { return };
        let sources = &mut self.config.active_scene_mut().sources;
        let Some(ix) = sources.iter().position(|s| s.id == id) else { return };
        let target = ix as i32 + delta;
        if target < 0 || target >= sources.len() as i32 {
            return;
        }
        sources.swap(ix, target as usize);
        self.scene_changed(cx);
    }

    fn nudge(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let Some(id) = self.selected else { return };
        let moved = self.edit_source(id, |source| {
            if !source.locked {
                source.x += dx;
                source.y += dy;
            }
            !source.locked
        });
        if moved == Some(true) {
            self.scene_changed(cx);
        }
    }

    /// Ajusta la fuente al lienzo respetando su proporción nativa.
    pub fn fit_to_canvas(&mut self, id: u64, cx: &mut Context<Self>) {
        let (cw, ch) = (self.canvas().0 as f32, self.canvas().1 as f32);
        let native = self.engine.native_size(id);
        let fitted = self.edit_source(id, |source| {
            // Con recorte se ajusta la parte visible, no la imagen completa.
            let (nw, nh) = native.map(|n| source.crop.visible(n)).unwrap_or((source.w.max(1.), source.h.max(1.)));
            let scale = (cw / nw).min(ch / nh);
            source.w = (nw * scale).round();
            source.h = (nh * scale).round();
            source.x = ((cw - source.w) / 2.).round();
            source.y = ((ch - source.h) / 2.).round();
        });
        if fitted.is_some() {
            self.scene_changed(cx);
        }
    }

    pub fn center_source(&mut self, id: u64, cx: &mut Context<Self>) {
        let (cw, ch) = (self.canvas().0 as f32, self.canvas().1 as f32);
        let centered = self.edit_source(id, |source| {
            source.x = ((cw - source.w) / 2.).round();
            source.y = ((ch - source.h) / 2.).round();
        });
        if centered.is_some() {
            self.scene_changed(cx);
        }
    }

    // ----- cuenta atrás -----

    /// Modifica una cuenta atrás sin notificar todavía (`(cambió, redimensionó)`).
    pub(super) fn edit_countdown_silent(&mut self, id: u64, edit: impl FnOnce(&mut Countdown)) -> (bool, bool) {
        let editing_canvas = self.editing_canvas();
        let Some(source) = self.source_mut(id) else { return (false, false) };
        let SourceKind::Countdown(countdown) = &mut source.kind else { return (false, false) };
        let before = countdown.clone();
        edit(countdown);
        if *countdown == before {
            return (false, false);
        }
        let after = countdown.clone();
        // La caja se reajusta en cada lienzo que tenga su propia posición.
        let mut resized = relayout_countdown(source, &before, &after);
        if source.vertical.is_some() {
            let mut view = source.view(Canvas::Vertical);
            if relayout_countdown(&mut view, &before, &after) {
                source.apply_view(Canvas::Vertical, view);
                resized |= editing_canvas == Canvas::Vertical;
            }
        }
        (true, resized)
    }

    /// Modifica una cuenta atrás. Si cambia el tamaño de su texto, la caja se
    /// redimensiona alrededor de su centro conservando la escala que tuviera.
    /// Devuelve `true` si la caja ha cambiado.
    pub fn edit_countdown(&mut self, id: u64, edit: impl FnOnce(&mut Countdown), cx: &mut Context<Self>) -> bool {
        let (changed, resized) = self.edit_countdown_silent(id, edit);
        if changed {
            // Ponerla en marcha o pararla vale también para la que está al aire.
            let state = self.source(id).and_then(|s| match &s.kind {
                SourceKind::Countdown(c) => Some(c.state),
                _ => None,
            });
            let on_air = self.on_air.iter_mut().flat_map(|s| &mut s.sources).find(|s| s.id == id);
            if let (Some(state), Some(SourceKind::Countdown(c))) = (state, on_air.map(|s| &mut s.kind)) {
                c.state = state;
            }
            self.scene_changed(cx);
        }
        resized
    }

    /// Inicia, pausa o reanuda (y, si había terminado, vuelve a empezar).
    pub fn countdown_toggle(&mut self, id: u64, cx: &mut Context<Self>) {
        let now = now_ms();
        self.edit_countdown(id, |c| c.toggle(now), cx);
    }

    /// Para la cuenta atrás y la devuelve a la duración completa.
    pub fn countdown_reset(&mut self, id: u64, cx: &mut Context<Self>) {
        self.edit_countdown(id, Countdown::reset, cx);
    }

    /// Aplica «al mostrar» a las cuentas atrás que acaban de pasar a verse
    /// (mostrada con el ojo o al cambiar a su escena). Las recién creadas o
    /// pegadas no cuentan: antes no existían.
    fn countdowns_on_shown(&mut self) {
        let now = now_ms();
        for source in &mut self.config.active_scene_mut().sources {
            if let SourceKind::Countdown(c) = &mut source.kind
                && source.visible
                && self.countdowns_shown.get(&source.id) == Some(&false)
            {
                c.on_shown(now);
            }
        }
        self.countdowns_shown = countdowns_shown(&self.config);
    }

    /// Devuelve la caja de la cuenta atrás a su tamaño real (1:1), sin moverle el centro.
    pub fn countdown_actual_size(&mut self, id: u64, cx: &mut Context<Self>) {
        let resized = self.edit_source(id, |source| {
            let SourceKind::Countdown(countdown) = &source.kind else { return false };
            let Some((w, h)) = compositor::countdown_size(countdown) else { return false };
            let (cx_, cy_) = (source.x + source.w / 2., source.y + source.h / 2.);
            source.set_rect(((cx_ - w / 2.).round(), (cy_ - h / 2.).round(), w, h));
            true
        });
        if resized == Some(true) {
            self.scene_changed(cx);
        }
    }

    /// Recorta una fuente manteniendo en su sitio lo que ya se veía.
    pub fn set_crop(&mut self, id: u64, crop: Crop, cx: &mut Context<Self>) {
        let native = self.engine.native_size(id);
        let changed = self.edit_source(id, |source| {
            let changed = source.kind.supports_crop() && source.crop != crop;
            if changed {
                source.set_crop(crop, native);
            }
            changed
        });
        if changed == Some(true) {
            self.scene_changed(cx);
        }
    }

    // ----- interacción con el preview (coordenadas de lienzo) -----

    /// `crop_modifier` (⌥): las esquinas recortan en vez de escalar. Los
    /// tiradores laterales siempre recortan las fuentes que lo admiten.
    fn preview_mouse_down(&mut self, pos: (f32, f32), handle_radius: f32, crop_modifier: bool, cx: &mut Context<Self>) {
        self.target = EditTarget::Sources;
        // 1) Tiradores de la fuente seleccionada.
        if let Some(source) = self.selected.and_then(|id| self.source(id)).filter(|s| !s.locked && s.visible) {
            let hit = handles(source.rect()).into_iter().find(|((hx, hy), _)| {
                (pos.0 - hx).abs() <= handle_radius && (pos.1 - hy).abs() <= handle_radius
            });
            if let Some((_, edges)) = hit {
                let corner = edges.count_ones() == 2;
                // Sin un frame todavía no se conoce el tamaño original y no se puede recortar.
                let native = self.engine.native_size(source.id).filter(|_| source.kind.supports_crop());
                let kind = match native {
                    Some(native) if !corner || crop_modifier => DragKind::Crop(edges, native),
                    _ => DragKind::Resize(edges),
                };
                self.drag = Some(Drag {
                    id: source.id,
                    kind,
                    start_mouse: pos,
                    start_rect: source.rect(),
                    start_crop: source.crop,
                });
                return;
            }
        }
        // 2) Fuente bajo el cursor, de delante hacia atrás.
        let canvas = self.editing_canvas();
        let hit = self.config.active_scene().sources.iter().rev().find_map(|source| {
            let l = source.layout(canvas);
            (l.visible && pos.0 >= l.x && pos.0 <= l.x + l.w && pos.1 >= l.y && pos.1 <= l.y + l.h)
                .then_some((source.id, source.locked, (l.x, l.y, l.w, l.h), l.crop))
        });
        match hit {
            Some((id, locked, rect, crop)) => {
                self.selected = Some(id);
                self.drag = (!locked).then_some(Drag {
                    id,
                    kind: DragKind::Move,
                    start_mouse: pos,
                    start_rect: rect,
                    start_crop: crop,
                });
            }
            None => {
                self.selected = None;
                self.drag = None;
            }
        }
        cx.notify();
    }

    fn preview_mouse_move(&mut self, pos: (f32, f32), free: bool, snap: f32, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let (dx, dy) = (pos.0 - drag.start_mouse.0, pos.1 - drag.start_mouse.1);
        let (sx, sy, sw, sh) = drag.start_rect;
        let (cw, ch) = (self.canvas().0 as f32, self.canvas().1 as f32);
        let mut crop = drag.start_crop;
        let rect = match drag.kind {
            DragKind::Move => {
                let snap_axis = |value: f32, size: f32, canvas: f32| {
                    [0., canvas - size, (canvas - size) / 2.]
                        .into_iter()
                        .find(|target| (value - target).abs() <= snap)
                        .unwrap_or(value)
                };
                let (x, y) = (sx + dx, sy + dy);
                let (x, y) = if free { (x, y) } else { (snap_axis(x, sw, cw), snap_axis(y, sh, ch)) };
                (x.round(), y.round(), sw, sh)
            }
            DragKind::Resize(edges) if edges.count_ones() == 1 => {
                // Lateral: cambia un solo eje.
                let (mut x, mut y, mut w, mut h) = (sx, sy, sw, sh);
                match edges {
                    LEFT => (x, w) = (sx + dx.min(sw - 16.), (sw - dx).max(16.)),
                    RIGHT => w = (sw + dx).max(16.),
                    TOP => (y, h) = (sy + dy.min(sh - 16.), (sh - dy).max(16.)),
                    _ => h = (sh + dy).max(16.),
                }
                (x.round(), y.round(), w.round(), h.round())
            }
            DragKind::Resize(edges) => {
                let right = edges & RIGHT != 0;
                let bottom = edges & BOTTOM != 0;
                let w = (sw + if right { dx } else { -dx }).max(16.);
                let h = if free { (sh + if bottom { dy } else { -dy }).max(16.) } else { w * sh / sw.max(1.) };
                let x = if right { sx } else { sx + sw - w };
                let y = if bottom { sy } else { sy + sh - h };
                (x.round(), y.round(), w.round(), h.round())
            }
            DragKind::Crop(edges, native) => {
                let (rect, new_crop) = drag_crop(edges, (dx, dy), native, drag.start_rect, drag.start_crop);
                crop = new_crop;
                rect
            }
        };
        let id = drag.id;
        let canvas = self.editing_canvas();
        if self.source_mut(id).is_some_and(|source| source.set_geometry(canvas, rect, crop)) {
            self.engine.set_source_geometry(id, canvas, rect, crop);
            // Al soltar (`preview_mouse_up`) se notifica a toda la ventana.
            self.preview_signal.update(cx, |_, cx| cx.notify());
        }
    }

    fn preview_mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            // Cada arrastre es un paso propio de deshacer.
            self.history.record(&self.config.scenes, self.config.active_scene, false);
            self.dirty = true;
            cx.notify();
        }
    }

    // ----- emisión y grabación -----

    pub fn stop_stream(&mut self, cx: &mut Context<Self>) {
        self.engine.stop_stream();
        self.stats = self.engine.stats();
        self.viewers = Viewers::default();
        self.viewers_changed(cx);
    }

    /// Botón y atajo de emisión: al iniciar, antes revisa que todo esté en
    /// orden y, si algo no lo está, pregunta si emitir igualmente.
    pub fn toggle_stream(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.engine.is_streaming() {
            self.stop_stream(cx);
            return;
        }
        let problems = self.preflight();
        if problems.is_empty() {
            self.ask_info_and_start(window, cx);
            return;
        }
        let detail = problems.iter().map(|p| format!("• {p}")).collect::<Vec<_>>().join("\n");
        let answer = window.prompt(
            PromptLevel::Warning,
            tr("Revisa esto antes de emitir", "Check this before streaming"),
            Some(&detail),
            &[tr("Emitir igualmente", "Stream anyway"), tr("Cancelar", "Cancel")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |m, window, cx| m.ask_info_and_start(window, cx)).ok();
            }
        })
        .detach();
    }

    /// Pide título y categoría y emite al confirmar; sin cuentas conectadas no
    /// hay dónde ponerlos y empieza directamente.
    fn ask_info_and_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !go_live::open(self, true, window, cx) {
            self.start_stream(window, cx);
        }
    }

    /// Inicia la emisión sin más comprobaciones.
    /// Devuelve por qué no pudo empezar, si no pudo (también se avisa en el PC).
    pub fn start_stream(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        let failed = match self.engine.start_stream(&self.config) {
            Err(error) => {
                let why = format!("{error:#}");
                window.push_notification(
                    Notification::error(why.clone()).title(tr("No se pudo iniciar la transmisión", "Couldn't start streaming")),
                    cx,
                );
                Some(why)
            }
            Ok(()) => {
                self.youtube.read(cx).stream_started();
                None
            }
        };
        self.stats = self.engine.stats();
        cx.notify();
        failed
    }

    /// Páginas donde se prepara el directo de los destinos activos, sin repetir
    /// (YouTube puede tener dos señales).
    fn live_pages(&self, cx: &App) -> Vec<String> {
        let mut pages = Vec::new();
        for dest in self.config.destinations.iter().filter(|d| d.enabled) {
            let page = match (dest.platform, &self.twitch.read(cx).user, &self.config.youtube) {
                (Platform::Twitch, Some(user), _) => Some(user.edit_stream_info_url()),
                (Platform::YouTube, _, Some(account)) => {
                    account.live_page().or_else(|| Platform::YouTube.live_page().map(String::from))
                }
                (platform, _, _) => platform.live_page().map(String::from),
            };
            pages.extend(page.filter(|p| !pages.contains(p)));
        }
        pages
    }

    /// Abre `live_pages` en una ventana nueva de Helium.
    fn open_live_pages(&self, window: &mut Window, cx: &mut Context<Self>) {
        let pages = self.live_pages(cx);
        if pages.is_empty() {
            return;
        }
        let opened = cx.background_spawn(async move { open_pages(pages) });
        cx.spawn_in(window, async move |this, cx| {
            let error = match opened.await {
                Ok(out) if out.status.success() => return,
                Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
                Err(e) => e.to_string(),
            };
            this.update_in(cx, |_, window, cx| {
                window.push_notification(
                    Notification::error(error).title(tr("No se pudo abrir Helium", "Couldn't open Helium")),
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// Lo que conviene revisar antes de emitir: micrófono silenciado o sin
    /// señal, fuentes en negro o sin imagen y destinos activos sin clave.
    pub fn preflight(&self) -> Vec<String> {
        let mic_live = self.engine.mixer().mic.is_live();
        let health = self.engine.frame_health(self.config.active_scene());
        preflight_problems(&self.config, mic_live, &health)
    }

    pub fn toggle_record(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.engine.is_recording() {
            let paths = self.engine.stop_record();
            if let Some(first) = paths.first().cloned() {
                window.push_notification(
                    Notification::success(file_names(&paths))
                        .title(if paths.len() > 1 {
                            tr("Grabaciones guardadas", "Recordings saved")
                        } else {
                            tr("Grabación guardada", "Recording saved")
                        })
                        .on_click(move |_, _, cx| cx.reveal_path(&first)),
                    cx,
                );
            }
        } else if let Err(error) = self.engine.start_record(&self.config) {
            window.push_notification(
                Notification::error(format!("{error:#}"))
                    .title(tr("No se pudo iniciar la grabación", "Couldn't start recording")),
                cx,
            );
        }
        self.stats = self.engine.stats();
        cx.notify();
    }

    /// Guarda la repetición sin parar nada. Sin ventana a mano (llega de un
    /// atajo con un juego delante), el aviso sale en la principal.
    pub fn save_replay(&mut self, cx: &mut Context<Self>) {
        let job = self.engine.take_replay(&self.config.output.record_dir);
        let (home, streams) = (self.window, self.streams.clone());
        cx.spawn(async move |_, cx| {
            let result = match job {
                Ok(write) => cx.background_executor().spawn(async move { write() }).await,
                Err(e) => Err(e),
            };
            match &result {
                Ok(paths) => paths.iter().for_each(|path| log::info!("Repetición guardada: {}", path.display())),
                Err(e) => log::warn!("No se pudo guardar la repetición: {e:#}"),
            }
            if result.is_ok() {
                let _ = streams.update(cx, |s, _| s.clip_saved());
            }
            let Some(home) = home else { return };
            let _ = home.update(cx, |_, window, cx| {
                let notification = match result {
                    Ok(paths) => Notification::success(file_names(&paths))
                        .title(if paths.len() > 1 {
                            tr("Repeticiones guardadas", "Replays saved")
                        } else {
                            tr("Repetición guardada", "Replay saved")
                        })
                        .on_click(move |_, _, cx| {
                            if let Some(path) = paths.first() {
                                cx.reveal_path(path);
                            }
                        }),
                    Err(e) => Notification::error(format!("{e:#}"))
                        .title(tr("No se pudo guardar la repetición", "Couldn't save the replay")),
                };
                window.push_notification(notification, cx);
            });
        })
        .detach();
    }

    pub fn toggle_virtual_camera(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = !self.engine.has_virtual_camera();
        let notification = match self.engine.set_virtual_camera(on) {
            Ok(()) if on => Notification::success(tr(
                "Elige «OBS Virtual Camera» como cámara en Discord, el navegador o donde quieras.",
                "Choose “OBS Virtual Camera” as the camera in Discord, the browser or anywhere else.",
            ))
            .title(tr("Cámara virtual encendida", "Virtual camera on")),
            Ok(()) => Notification::info(tr("Cámara virtual apagada", "Virtual camera off")),
            Err(e) => Notification::error(format!("{e:#}")).title(tr("No se pudo encender la cámara virtual", "Couldn't turn on the virtual camera")),
        };
        window.push_notification(notification, cx);
        cx.notify();
    }

    /// Enciende, apaga o reinicia el control externo según los ajustes.
    fn apply_control(&mut self) {
        // Suelta el puerto antes de volver a pedirlo.
        self.control = None;
        self.control_error = None;
        let settings = &self.config.control;
        if !settings.enabled || settings.key.is_empty() {
            return;
        }
        match control::Server::start(settings.port, settings.key.clone(), self.control_tx.clone()) {
            Ok(server) => self.control = Some(server),
            Err(e) => {
                log::warn!("Control externo: no se pudo abrir el puerto {}: {e}", settings.port);
                self.control_error = Some(trf!(
                    "No se pudo activar: otro programa usa el puerto {}.",
                    "Couldn't turn it on: another program uses port {}.",
                    settings.port
                ));
            }
        }
    }

    /// Atiende al mando del celular con la clave del código QR.
    pub(super) fn apply_phone_remote(&mut self) {
        // Suelta el puerto antes de volver a pedirlo.
        self.phone_remote = None;
        let key = &self.config.phone_camera.key;
        if key.is_empty() {
            return;
        }
        let at = if cfg!(test) { (std::net::Ipv4Addr::LOCALHOST, 0) } else { (std::net::Ipv4Addr::UNSPECIFIED, phone_camera::pairing::CONTROL_PORT) };
        match crate::phone_remote::Server::start(at.into(), key, self.control_tx.clone()) {
            Ok(server) => self.phone_remote = Some(server),
            Err(e) => log::warn!("El mando del celular no podrá entrar: {e}"),
        }
    }

    pub fn set_control(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.control.enabled = on;
        if on && self.config.control.key.is_empty() {
            self.config.control.key = control::new_key().unwrap_or_default();
        }
        self.apply_control();
        self.settings_changed(cx);
    }

    /// Enciende, apaga o reinicia la página del celular según los ajustes.
    fn apply_phone(&mut self) {
        // Suelta el puerto antes de volver a pedirlo.
        self.phone = None;
        self.phone_error = None;
        let settings = &self.config.phone;
        if !settings.enabled || settings.key.is_empty() {
            return;
        }
        match crate::phone::Server::start(settings.port, settings.key.clone(), self.control_tx.clone()) {
            Ok(server) => self.phone = Some(server),
            Err(e) => {
                log::warn!("Celular: no se pudo abrir el puerto {}: {e}", settings.port);
                self.phone_error = Some(trf!(
                    "No se pudo activar: otro programa usa el puerto {}.",
                    "Couldn't turn it on: another program uses port {}.",
                    settings.port
                ));
            }
        }
    }

    pub fn set_phone(&mut self, on: bool, cx: &mut Context<Self>) {
        self.config.phone.enabled = on;
        if on && self.config.phone.key.is_empty() {
            self.config.phone.key = crate::phone::key().unwrap_or_default();
        }
        self.apply_phone();
        self.settings_changed(cx);
    }

    /// Un código nuevo: los celulares de antes dejan de entrar.
    pub fn renew_phone(&mut self, cx: &mut Context<Self>) {
        self.config.phone.key = crate::phone::key().unwrap_or_default();
        self.apply_phone();
        self.settings_changed(cx);
    }

    /// Cumple una orden de fuera y contesta cómo queda todo; `None` si no puede.
    pub(super) fn run_order(&mut self, order: Order, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        let mut why = None;
        match order {
            Order::Scene(name) => {
                let id = self.config.scenes.iter().find(|s| s.name.to_lowercase() == name.to_lowercase())?.id;
                self.select_scene(id, cx);
            }
            Order::NextScene => self.run_mouse_action(MouseAction::NextScene, cx),
            Order::PreviousScene => self.run_mouse_action(MouseAction::PreviousScene, cx),
            Order::OnAir => self.run_mouse_action(MouseAction::GoOnAir, cx),
            Order::Mic => self.run_mouse_action(MouseAction::ToggleMic, cx),
            Order::System => self.run_mouse_action(MouseAction::ToggleSystemAudio, cx),
            Order::Countdowns => self.run_mouse_action(MouseAction::ToggleCountdowns, cx),
            Order::Replay => self.run_mouse_action(MouseAction::SaveReplay, cx),
            Order::TwitchClip => self.run_mouse_action(MouseAction::TwitchClip, cx),
            Order::Marker => {
                if !self.engine.is_streaming() && !self.engine.is_recording() {
                    return None;
                }
                self.run_mouse_action(MouseAction::Marker, cx);
            }
            Order::Wheel => {
                if !self.shows_widget(WidgetKind::Wheel) {
                    return None;
                }
                self.run_mouse_action(MouseAction::SpinWheel, cx);
            }
            Order::Transition => {
                if !self.engine.replay_transition() {
                    return None;
                }
            }
            Order::Effect(name) => {
                let id = self.config.show.sounds.iter().find(|s| s.name == name.to_lowercase())?.id;
                self.run_mouse_action(MouseAction::Sound(id), cx);
            }
            Order::Expression(name) => {
                let id = self.config.show.expressions.iter().find(|e| e.name.to_lowercase() == name.to_lowercase())?.id;
                self.run_mouse_action(MouseAction::Expression(id), cx);
            }
            Order::GoLive => {
                if !self.engine.is_streaming() {
                    why = self.start_stream(window, cx);
                }
            }
            Order::SceneOnAir(name) => {
                let id = self.config.scenes.iter().find(|s| s.name.to_lowercase() == name.to_lowercase())?.id;
                self.select_scene(id, cx);
                // En modo estudio, también al aire: quien lo pide no ve el PC.
                self.go_on_air(cx);
            }
            Order::PhoneMute => self.mute_phone(!self.config.phone_camera.muted, cx),
            Order::BeRightBack(on) => self.engine.phone().set_be_right_back(on),
            Order::Record(on) => {
                if on != self.engine.is_recording() {
                    self.toggle_record(window, cx);
                }
            }
            Order::Stream(on) => {
                if on != self.engine.is_streaming() {
                    self.toggle_stream(window, cx);
                }
            }
            Order::Status => {}
        }
        let mut state = serde_json::json!({
                "escena": self.config.active_scene().name,
                "al_aire": self.on_air.as_ref().map_or(&self.config.active_scene().name, |s| &s.name),
                "directo": self.engine.is_streaming(),
                "grabando": self.engine.is_recording(),
                "micro": self.config.audio.mic_enabled && !self.config.audio.mic_muted,
                "sonido": self.config.audio.system_enabled && !self.config.audio.system_muted,
                "segundos": self.engine.live_secs(),
                "escenas": self.config.scenes.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
                "efectos": self.config.show.sounds.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
                "expresiones": self.config.show.expressions.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
                "expresion": self.engine.expression().and_then(|id| self.config.show.expressions.iter().find(|e| e.id == id)).map(|e| e.name.as_str()),
                "ruleta": self.shows_widget(WidgetKind::Wheel),
                "clip": self.engine.is_streaming() && self.twitch_live.read(cx).is_ready(),
                "repeticion": self.engine.replay_ready(),
                "idioma": if crate::i18n::is_english() { "en" } else { "es" },
                "celular_mudo": self.config.phone_camera.muted,
                "ya_vuelvo": self.engine.phone().be_right_back(),
            });
        if let Some(why) = why {
            state["por"] = why.into();
        }
        Some(state.to_string())
    }

    /// Ajustes → Grabación: cuántos segundos guarda la repetición.
    pub fn set_replay_secs(&mut self, secs: u32, cx: &mut Context<Self>) {
        self.config.output.replay_secs = secs;
        self.engine.set_replay(&self.config);
        self.settings_changed(cx);
    }

    /// Ajustes → Grabación: de qué lienzos sale la repetición.
    pub fn set_replay_formats(&mut self, formats: Formats, cx: &mut Context<Self>) {
        self.config.output.replay_formats = formats;
        self.engine.set_replay(&self.config);
        self.settings_changed(cx);
    }

    /// Simula un arrastre completo en el preview (coordenadas de lienzo).
    #[cfg(test)]
    pub fn test_drag(&mut self, from: (f32, f32), to: (f32, f32), free: bool, cx: &mut Context<Self>) {
        self.preview_mouse_down(from, 12., false, cx);
        self.preview_mouse_move(to, free, 10., cx);
        self.preview_mouse_up(cx);
    }

    /// Cada paso de un arrastre en el preview por separado: pulsar, mover (`Some`) o soltar (`None`).
    #[cfg(test)]
    pub fn test_drag_step(&mut self, step: Option<(f32, f32)>, pressed: bool, cx: &mut Context<Self>) {
        match (step, pressed) {
            (Some(pos), true) => self.preview_mouse_down(pos, 12., false, cx),
            (Some(pos), false) => self.preview_mouse_move(pos, true, 0., cx),
            (None, _) => self.preview_mouse_up(cx),
        }
    }

    fn dest_stats(&self, id: u64) -> Option<&DestStats> {
        self.stats.dests.iter().find(|d| d.id == id)
    }
}

/// Crea un manejador de eventos que actúa sobre `MainView`.
pub fn on<E: 'static>(
    main: &Entity<MainView>,
    f: impl Fn(&mut MainView, &E, &mut Window, &mut Context<MainView>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let main = main.clone();
    move |event, window, cx| in_main_window(&main, window, cx, |m, window, cx| f(m, event, window, cx))
}

/// Ejecuta `f` con la ventana principal, aunque el clic sea en un panel
/// flotante: ahí no cabría un diálogo. Si abre uno, la trae al frente. En la de
/// Ajustes sí cabe.
fn in_main_window(
    main: &Entity<MainView>,
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut MainView, &mut Window, &mut Context<MainView>),
) {
    let here = window.window_handle();
    let m = main.read(cx);
    let in_settings = m.settings_window.as_ref().is_some_and(|(settings, _)| *settings == here);
    match m.window.filter(|home| *home != here && !in_settings) {
        None => main.update(cx, |m, cx| f(m, window, cx)),
        Some(home) => {
            home.update(cx, |_, window, cx| {
                let before = window.has_active_dialog(cx);
                main.update(cx, |m, cx| f(m, window, cx));
                if !before && window.has_active_dialog(cx) {
                    window.activate_window();
                }
            })
            .ok();
        }
    }
}

// =====================================================================
// Shell: raíz de la ventana
// =====================================================================

#[derive(PartialEq, Eq)]
enum CloseState {
    Open,
    Confirming,
    Stopping,
}

pub struct Shell {
    close_state: CloseState,
    main: Entity<MainView>,
    top: Entity<TopBar>,
    preview: Entity<PreviewView>,
    dock: Entity<Dock>,
    status: Entity<StatusBar>,
    /// Vúmetros (~60 Hz): su nivel lo pinta `Shell` encima del panel inferior.
    meters: Entity<Meters>,
    meter_slots: MeterSlots,
    /// Ventanas de los paneles flotantes (ver `sync_floats`).
    floats: Vec<(DockPanel, AnyWindowHandle)>,
    /// Panel que se está arrastrando por su título.
    panel_drag: Option<DockPanel>,
    /// Los vúmetros están en una ventana flotante.
    meters_away: bool,
    /// Una ventana flotante se arrastra sobre la zona de los paneles.
    redock: bool,
    /// Dónde quedaría el panel que se arrastra si se soltara ahora: su puesto
    /// entre los que se ven y la x de la línea que lo marca.
    insert: Option<(usize, Pixels)>,
    native: Option<isize>,
    chat_panel: Entity<LivePanel>,
    /// Panel de chat a la derecha del preview (alguna cuenta conectada y panel no oculto).
    show_chat: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

fn chat_panel_visible(main: &Entity<MainView>, cx: &App) -> bool {
    let m = main.read(cx);
    m.config.ui.twitch_panel && m.has_chat_accounts() && !m.side_panels(cx).is_empty()
}

// Las ventanas que han recibido la opción, para los tests.
#[cfg(test)]
thread_local!(pub(super) static EXCLUDED: std::cell::RefCell<Vec<(gpui_kit::WindowId, bool)>> = const { std::cell::RefCell::new(Vec::new()) });

/// Sólo las ventanas de la app: las páginas del navegador también son ventanas
/// del proceso y tienen que poder capturarse.
pub(super) fn exclude_from_capture(window: &Window, on: bool) {
    #[cfg(test)]
    EXCLUDED.with_borrow_mut(|all| all.push((window.window_handle().window_id(), on)));
    #[cfg(windows)]
    if let Some(hwnd) = native_window(window) {
        ::platform::process::exclude_from_capture(hwnd, on);
    }
    #[cfg(not(windows))]
    let _ = (window, on);
}

/// La ventana de Windows (`HWND`). En los tests no la hay.
#[cfg(windows)]
pub(super) fn native_window(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if cfg!(test) {
        return None;
    }
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
pub(super) fn native_window(_window: &Window) -> Option<isize> {
    None
}

impl Shell {
    pub fn new(config: Config, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if config.ui.hide_window {
            exclude_from_capture(window, true);
        }
        let (engine, preview_rx) = Engine::new(&config);
        let main = cx.new(|cx| MainView::new(config, engine.clone(), cx));
        let top = cx.new(|cx| TopBar::new(main.clone(), cx));
        let meters = cx.new(|cx| Meters::new(engine.clone(), cx));
        let meter_slots = MeterSlots::default();
        let dock = cx.new(|cx| Dock::new(main.clone(), meters.clone(), meter_slots.clone(), cx));
        let status = cx.new(|cx| StatusBar::new(main.clone(), cx));
        let preview = cx.new(|cx| PreviewView::new(main.clone(), engine, preview_rx, meters.clone(), cx));
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        // Twitch y YouTube: retoman las sesiones guardadas y se prepara el panel de chat.
        let (twitch, youtube) = {
            let m = main.read(cx);
            (m.twitch.clone(), m.youtube.clone())
        };
        let (twitch_account, youtube_account) = {
            let config = &main.read(cx).config;
            (config.twitch.clone(), config.youtube.clone())
        };
        let handle = window.window_handle();
        twitch.update(cx, |t, cx| t.start(twitch_account, handle, cx));
        youtube.update(cx, |y, cx| y.start(youtube_account, handle, cx));
        let (kick, channel) = main.read_with(cx, |m, _| (m.kick.clone(), m.config.kick_channel.clone()));
        kick.update(cx, |k, cx| k.follow(&channel, false, cx));
        let (kick_account, saved) = main.read_with(cx, |m, _| (m.kick_account.clone(), m.config.kick.clone()));
        kick_account.update(cx, |k, cx| k.start(saved, cx));
        let (tips, token) = main.read_with(cx, |m, _| (m.tips.clone(), m.config.streamelements_token.clone()));
        tips.update(cx, |t, cx| t.follow(&token, false, cx));
        let (donations, page) = main.read_with(cx, |m, _| (m.donations.clone(), m.config.donations.clone()));
        donations.update(cx, |d, cx| d.follow(&page, cx));
        let updater = main.read(cx).updater.clone();
        updater.update(cx, |u, cx| u.start(handle, cx));
        // Desde el menú, también con el foco en un diálogo.
        App::on_action(cx, move |_: &super::CheckForUpdates, cx| updater.update(cx, |u, cx| u.check(true, cx)));
        let chat_panel = cx.new(|cx| LivePanel::new(main.clone(), None, window, cx));
        let show_chat = chat_panel_visible(&main, cx);
        main.update(cx, |m, _| {
            m.window = Some(handle);
            // Los textos y las metas se rellenan aquí: el motor los recibió sin hacer.
            m.show_scene();
        });
        // Los paneles que quedaron fuera la última vez, cuando ya exista esta ventana.
        let shell = cx.weak_entity();
        let guide = main.read(cx).config.ui.guide.then(|| main.clone());
        cx.defer(move |cx| {
            shell.update(cx, |s, cx| s.sync_floats(cx)).ok();
            if let Some(main) = guide {
                let _ = handle.update(cx, |_, window, cx| super::guide::open(&main, window, cx));
            }
        });
        let _subs = vec![
            cx.observe(&main, |this: &mut Self, main, cx| {
                this.sync_floats(cx);
                let show = chat_panel_visible(&main, cx);
                if show != this.show_chat {
                    this.show_chat = show;
                    cx.notify();
                }
            }),
            cx.observe(&meters, |_, _, cx| cx.notify()),
        ];
        // Al cambiar de app con ⌘ pulsado no llega la suelta de la tecla.
        cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            if !window.is_window_active() {
                this.dock.update(cx, |dock, cx| dock.set_scene_hints(false, cx));
            }
        })
        .detach();

        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            shell.update(cx, |s, cx| s.request_close(window, cx)).ok();
            false
        });
        // El menú y ⌘Q también funcionan con el foco en un diálogo de ajustes.
        let shell = cx.weak_entity();
        App::on_action(cx, move |_: &super::Quit, cx| {
            let shell = shell.clone();
            cx.defer(move |cx| {
                handle
                    .update(cx, |_, window, cx| {
                        shell.update(cx, |s, cx| s.request_close(window, cx)).ok();
                    })
                    .ok();
            });
        });
        cx.on_app_quit(|shell, cx| {
            let engine = shell.shutdown(cx);
            cx.background_spawn(async move { engine.wait_for_outputs() })
        })
        .detach();

        // Flags de depuración: --settings[=N], --stream, --record (se ejecutan tras abrir la ventana).
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a.starts_with("--settings") || a == "--stream" || a == "--record") {
            let main = main.clone();
            cx.spawn_in(window, async move |_, cx| {
                cx.background_executor().timer(Duration::from_millis(1200)).await;
                main.update_in(cx, |m, window, cx| {
                    if args.iter().any(|a| a == "--stream") {
                        m.toggle_stream(window, cx);
                    }
                    if args.iter().any(|a| a == "--record") {
                        m.toggle_record(window, cx);
                    }
                    if let Some(arg) = args.iter().find(|a| a.starts_with("--settings")) {
                        let tab = arg.split('=').nth(1).and_then(|t| t.parse().ok()).unwrap_or(0);
                        settings::open_tab(m, tab, window, cx);
                    }
                })
                .ok();
            })
            .detach();
        }

        Self {
            close_state: CloseState::Open, main, top, preview, dock, status, meters, meter_slots,
            chat_panel, show_chat, focus, _subs,
            floats: Vec::new(), panel_drag: None, meters_away: false, redock: false, insert: None, native: native_window(window),
        }
    }

    /// Abre y cierra las ventanas de los paneles flotantes para que coincidan
    /// con la configuración y el modo.
    fn sync_floats(&mut self, cx: &mut Context<Self>) {
        let ui = &self.main.read(cx).config.ui;
        let simple = ui.simple;
        let chats = self.main.read(cx).has_chat_accounts();
        let wanted: Vec<FloatingPanel> = if self.close_state == CloseState::Stopping {
            Vec::new()
        } else {
            ui.floating.iter().filter(|f| f.panel.in_mode(simple) && (chats || !f.panel.is_side())).copied().collect()
        };
        if self.close_state == CloseState::Stopping
            && let Some((settings, _)) = self.main.update(cx, |m, _| m.settings_window.take())
        {
            settings.update(cx, |_, window, _| window.remove_window()).ok();
        }
        let away = wanted.iter().any(|f| f.panel.has_meters());
        if away != self.meters_away {
            // Las posiciones anotadas son de la otra ventana.
            self.meters_away = away;
            self.meter_slots.borrow_mut().fill(None);
        }
        self.floats.retain(|(panel, handle)| {
            let keep = wanted.iter().any(|f| f.panel == *panel);
            if !keep {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            }
            keep
        });
        for floating in wanted {
            let panel = floating.panel;
            if self.floats.iter().any(|(open, _)| *open == panel) {
                continue;
            }
            let column = (!panel.is_side()).then(|| self.dock.read(cx).column_of(panel));
            let (main, meters, slots) = (self.main.clone(), self.meters.clone(), self.meter_slots.clone());
            let owner = self.native;
            let shell = cx.weak_entity();
            let options = floating::window_options(&floating, cx);
            let opened = gpui_kit::open_window(options, cx, |window, cx| {
                // Por encima de la principal, y se oculta con ella al minimizarla.
                #[cfg(windows)]
                if let (Some(owner), Some(hwnd)) = (owner, native_window(window)) {
                    ::platform::process::set_window_owner(hwnd, owner);
                }
                #[cfg(not(windows))]
                let _ = owner;
                let content = match column {
                    Some(column) => AnyView::from(column),
                    None => cx.new(|cx| LivePanel::new(main.clone(), Some(panel), window, cx)).into(),
                };
                cx.new(|cx| floating::FloatingWindow::new(panel, main, content, meters, slots, shell, window, cx))
            });
            match opened {
                Ok((handle, _)) => self.floats.push((panel, handle)),
                Err(e) => {
                    // Mejor en su sitio que perdido.
                    log::warn!("No se pudo abrir la ventana del panel {panel:?}: {e:#}");
                    self.main.update(cx, |m, cx| m.dock_panel(panel, cx));
                }
            }
        }
    }

    /// Altura del panel inferior, 0 si todos sus paneles están fuera.
    fn dock_height(&self, window: &Window, cx: &App) -> f32 {
        let ui = &self.main.read(cx).config.ui;
        if docked_panels(ui).is_empty() {
            return 0.;
        }
        let wanted = if ui.simple && ui.dock_height <= 0. { SIMPLE_DOCK_HEIGHT } else { ui.dock_height };
        clamp_dock_height(wanted, window.viewport_size().height.into())
    }

    /// Dónde se sueltan los paneles para que vuelvan: el panel inferior, o el
    /// sitio que tendría si están todos fuera.
    fn dock_zone(&self, window: &Window, cx: &App) -> Bounds<Pixels> {
        let viewport = window.viewport_size();
        let height = match self.dock_height(window, cx) {
            0. => clamp_dock_height(0., viewport.height.into()),
            height => height,
        };
        let height = px(height + STATUS_HEIGHT);
        Bounds { origin: point(px(0.), viewport.height - height), size: size(viewport.width, height) }
    }

    /// Dónde está el puntero en la ventana principal, aunque esté fuera de ella.
    #[cfg(windows)]
    pub(super) fn pointer(&self, cx: &mut App) -> Option<Point<Pixels>> {
        let (x, y) = ::platform::process::pointer_in_window(self.native?)?;
        let home = self.main.read(cx).window?;
        let scale = home.update(cx, |_, window, _| window.scale_factor()).ok()?;
        Some(point(px(x as f32 / scale), px(y as f32 / scale)))
    }

    fn over_dock(&self, position: Option<Point<Pixels>>, cx: &mut App) -> bool {
        let (Some(position), Some(home)) = (position, self.main.read(cx).window) else { return false };
        home.update(cx, |_, window, cx| self.dock_zone(window, cx).contains(&position)).unwrap_or(false)
    }

    /// Se arrastra una ventana flotante: con el puntero en la zona de los
    /// paneles, se resalta.
    pub(super) fn drag_float(&mut self, position: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let over = self.over_dock(position, cx);
        let insert = position.filter(|_| over).and_then(|at| self.insert_at(at, cx));
        if (over, insert) != (self.redock, self.insert) {
            self.redock = over;
            self.insert = insert;
            cx.notify();
        }
    }

    /// El puesto entre los paneles que se ven que corresponde a `position`: cada
    /// uno se parte por la mitad. `None` si no hay ninguno.
    fn insert_at(&self, position: Point<Pixels>, cx: &App) -> Option<(usize, Pixels)> {
        let dock = self.dock.read(cx);
        let slots = dock.slots.borrow();
        let bounds: Vec<_> = dock.docked.iter().map(|panel| slots[*panel as usize]).collect::<Option<_>>()?;
        let ix = bounds.iter().filter(|b| b.center().x < position.x).count();
        let x = match (ix.checked_sub(1).map(|i| bounds[i].right()), bounds.get(ix).map(|b| b.left())) {
            (Some(left), Some(right)) => (left + right) / 2.,
            (Some(edge), None) | (None, Some(edge)) => edge,
            (None, None) => return None,
        };
        Some((ix, x))
    }

    /// Como `insert_at` para un panel que ya está entre ellos: `None` si se
    /// quedaría donde está.
    fn reorder_at(&self, panel: DockPanel, position: Point<Pixels>, cx: &App) -> Option<(usize, Pixels)> {
        let from = self.dock.read(cx).docked.iter().position(|p| *p == panel)?;
        self.insert_at(position, cx).filter(|(ix, _)| *ix != from && *ix != from + 1)
    }

    /// Se suelta: en la zona de los paneles, el suyo vuelve a ese puesto.
    pub(super) fn drop_float(&mut self, panel: DockPanel, position: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        self.redock = false;
        self.insert = None;
        cx.notify();
        if self.over_dock(position, cx) {
            let insert = position.and_then(|at| self.insert_at(at, cx));
            let before = insert.map(|(ix, _)| self.dock.read(cx).docked.get(ix).copied());
            self.main.update(cx, |m, cx| {
                if let Some(before) = before {
                    m.config.ui.move_panel(panel, before);
                }
                m.dock_panel(panel, cx);
            });
        }
    }

    /// Se suelta el título de un panel: en la zona de los paneles cambia de
    /// puesto; fuera, pasa a su propia ventana en ese punto.
    fn drop_panel(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(panel) = self.panel_drag.take() else { return };
        if self.insert.take().is_some() {
            cx.notify();
        }
        // Sin arrastre en curso (se canceló), no se suelta nada.
        if !cx.has_active_drag() {
            return;
        }
        if self.dock_zone(window, cx).contains(&position) {
            if let Some((ix, _)) = self.reorder_at(panel, position, cx) {
                let before = self.dock.read(cx).docked.get(ix).copied();
                self.main.update(cx, |m, cx| m.move_panel(panel, before, cx));
            }
            return;
        }
        let origin = window.bounds().origin + position - floating::grab();
        self.main.update(cx, |m, cx| m.float_panel(panel, origin, cx));
    }
}

/// Paneles que siguen en la ventana principal, en orden.
fn docked_panels(ui: &crate::config::UiSettings) -> Vec<DockPanel> {
    ui.ordered_panels()
        .into_iter()
        .filter(|panel| panel.in_mode(ui.simple) && !ui.is_floating(*panel))
        .collect()
}

/// El nivel de los vúmetros, encima de sus pistas (ver `MeterSlots`).
pub(super) fn meter_levels(
    main: &Entity<MainView>,
    meters: &Entity<Meters>,
    slots: &MeterSlots,
    cx: &App,
) -> impl IntoElement + use<> {
    let slots = slots.clone();
    let db = meters.read(cx).db;
    let painted = meters.read(cx).painted();
    let audio = &main.read(cx).config.audio;
    let active = [audio.mic_enabled && !audio.mic_muted, audio.system_enabled && !audio.system_muted, true];
    let gray = cx.theme().border;
    canvas(|_, _, _| {}, move |_, _, window, _| {
        painted.set(None);
        paint_meter_levels(window, &slots.borrow(), db, active, gray)
    })
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

impl Shell {
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_state != CloseState::Open {
            return;
        }
        let engine = &self.main.read(cx).engine;
        let detail = match (engine.is_streaming(), engine.is_recording()) {
            (true, true) => tr(
                "Se detendrá la retransmisión y se guardará la grabación antes de salir.",
                "The stream will stop and the recording will be saved before quitting.",
            ),
            (true, false) => tr(
                "Se detendrá la retransmisión antes de salir.",
                "The stream will stop before quitting.",
            ),
            (false, true) => tr(
                "Se guardará la grabación antes de salir.",
                "The recording will be saved before quitting.",
            ),
            (false, false) => return self.finish_close(window, cx),
        };
        self.close_state = CloseState::Confirming;
        let answer = window.prompt(
            PromptLevel::Warning,
            tr("¿Quieres salir de NEXARA LIVE?", "Quit NEXARA LIVE?"),
            Some(detail),
            &[
                PromptButton::cancel(tr("Cancelar", "Cancel")),
                PromptButton::new(tr("Detener y salir", "Stop and quit")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |shell, cx| {
            let confirmed = answer.await == Ok(1);
            shell
                .update_in(cx, |shell, window, cx| {
                    if confirmed {
                        shell.finish_close(window, cx);
                    } else {
                        shell.close_state = CloseState::Open;
                    }
                })
                .ok();
        })
        .detach();
    }

    fn shutdown(&mut self, cx: &mut Context<Self>) -> Engine {
        if self.close_state != CloseState::Stopping {
            self.close_state = CloseState::Stopping;
            // Los tokens renovados en segundo plano, antes del último guardado.
            let (twitch, youtube) = self.main.read_with(cx, |m, _| (m.twitch.clone(), m.youtube.clone()));
            twitch.update(cx, |t, cx| t.sync_tokens(cx));
            youtube.update(cx, |y, cx| y.sync_tokens(cx));
            self.main.update(cx, |m, _| {
                m.save_now();
                m.engine.shutdown();
            });
        }
        self.main.read(cx).engine.clone()
    }

    fn finish_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let engine = self.shutdown(cx);
        window.close_all_dialogs(cx);
        self.sync_floats(cx);
        cx.notify();
        let stopped = cx.background_spawn(async move { engine.wait_for_outputs() });
        window
            .spawn(cx, async move |cx| {
                stopped.await;
                cx.update(|window, _| window.remove_window()).ok();
            })
            .detach();
    }

    #[cfg(test)]
    pub fn main(&self) -> &Entity<MainView> {
        &self.main
    }

    /// Rectángulo del vídeo en pantalla tal como lo registró el último frame pintado.
    #[cfg(test)]
    pub fn preview_video_rect(&self, cx: &App) -> Option<Bounds<Pixels>> {
        self.preview_canvas_rect(self.main.read(cx).editing_canvas(), cx)
    }

    /// Rectángulo en pantalla de un lienzo visible en el preview.
    #[cfg(test)]
    pub fn preview_canvas_rect(&self, canvas: Canvas, cx: &App) -> Option<Bounds<Pixels>> {
        self.preview.read(cx).rects(cx).into_iter().find(|(c, _)| *c == canvas).map(|(_, r)| r)
    }

    #[cfg(test)]
    pub fn chat_panel(&self) -> Option<&Entity<LivePanel>> {
        self.show_chat.then_some(&self.chat_panel)
    }

    /// Estado de las columnas redimensionables del panel inferior.
    #[cfg(test)]
    pub fn dock_columns(&self, cx: &App) -> Entity<ResizableState> {
        self.dock.read(cx).columns.clone()
    }

    /// Veces que se han construido el panel inferior y la barra de estado.
    #[cfg(test)]
    pub fn dock_renders(&self, cx: &App) -> (usize, usize) {
        (self.dock.read(cx).renders, self.status.read(cx).renders)
    }

    #[cfg(test)]
    pub fn notify_dock(&self, cx: &mut App) {
        self.dock.update(cx, |_, cx| cx.notify());
    }

    /// Veces que se ha construido cada columna del panel inferior (escenas,
    /// fuentes, mezclador, destinos y controles).
    #[cfg(test)]
    pub fn dock_panel_renders(&self, cx: &App) -> [usize; 6] {
        self.dock.read(cx).panels.each_ref().map(|panel| panel.read(cx).renders)
    }

    /// Veces que se ha construido el preview.
    #[cfg(test)]
    pub fn preview_renders(&self, cx: &App) -> usize {
        self.preview.read(cx).renders
    }

    /// Dónde se pintan las barras de los vúmetros.
    #[cfg(test)]
    pub fn meter_slots(&self) -> [Option<(Bounds<Pixels>, Bounds<Pixels>)>; 6] {
        *self.meter_slots.borrow()
    }

    /// Simula un frame nuevo del preview (lo que hace el motor 30-60 veces por segundo).
    #[cfg(test)]
    pub fn notify_preview(&self, cx: &mut App) {
        self.preview.update(cx, |_, cx| cx.notify());
    }

    /// Vúmetros del mezclador.
    #[cfg(test)]
    pub fn dock_meters(&self) -> Entity<Meters> {
        self.meters.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.close_state == CloseState::Stopping {
            return v_flex().size_full().bg(cx.theme().background).items_center().justify_center()
                .child(tr("Cerrando NEXARA LIVE…", "Closing NEXARA LIVE…")).into_any_element();
        }
        let main = &self.main;
        let top_style = StyleRefinement::default().w_full().h(px(TOP_HEIGHT)).flex_none();
        let dock_height = self.dock_height(window, cx);
        window_actions(v_flex(), main)
            .size_full()
            .bg(cx.theme().background)
            .key_context("Midulive")
            .track_focus(&self.focus)
            // Arrastre del borde superior del panel inferior: cambia su altura.
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<DockResize>, _, cx| {
                let bottom: f32 = ev.bounds.bottom().into();
                let wanted = bottom - f32::from(ev.event.position.y) - STATUS_HEIGHT;
                let height = clamp_dock_height(wanted.max(DOCK_MIN_HEIGHT), ev.bounds.size.height.into()).round();
                this.main.update(cx, |m, _| {
                    if m.config.ui.dock_height != height {
                        m.config.ui.dock_height = height;
                        m.dirty = true;
                    }
                });
                cx.notify();
            }))
            // Arrastre de un panel por su título: entre los demás cambia de
            // puesto; fuera de su zona, se va a otra ventana.
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<floating::PanelDrag>, window, cx| {
                let (panel, position) = (ev.drag(cx).0, ev.event.position);
                this.panel_drag = Some(panel);
                let insert = this
                    .dock_zone(window, cx)
                    .contains(&position)
                    .then(|| this.reorder_at(panel, position, cx))
                    .flatten();
                if insert != this.insert {
                    this.insert = insert;
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, ev: &MouseUpEvent, window, cx| this.drop_panel(ev.position, window, cx)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, window, cx| this.drop_panel(ev.position, window, cx)),
            )
            .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, _, cx| {
                let m = ev.modifiers;
                let only_cmd = if cfg!(target_os = "macos") {
                    m.platform && !(m.shift || m.alt || m.control)
                } else {
                    m.control && !(m.shift || m.alt || m.platform)
                };
                this.dock.update(cx, |dock, cx| dock.set_scene_hints(only_cmd, cx));
            }))
            .child(AnyView::from(self.top.clone()).cached(top_style))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(PREVIEW_MIN_HEIGHT))
                    .w_full()
                    .child(self.preview.clone())
                    // Cacheado: si no, se volvería a construir con cada frame del preview.
                    .when(self.show_chat, |el| {
                        let style = StyleRefinement::default()
                            .w(px(super::live_panel::PANEL_WIDTH))
                            .flex_none()
                            .h_full()
                            .min_h_0();
                        el.child(AnyView::from(self.chat_panel.clone()).cached(style))
                    }),
            )
            .child(
                v_flex()
                    .relative()
                    .flex_none()
                    .w_full()
                    .h(px(dock_height + STATUS_HEIGHT))
                    .when(dock_height > 0., |el| {
                        el.child(AnyView::from(self.dock.clone()).cached(StyleRefinement::default().w_full().h(px(dock_height))))
                    })
                    .child(
                        AnyView::from(self.status.clone())
                            .cached(StyleRefinement::default().w_full().flex_none().h(px(STATUS_HEIGHT))),
                    )
                    .when(!self.meters_away, |el| el.child(meter_levels(main, &self.meters, &self.meter_slots, cx)))
                    .children((dock_height > 0.).then(||
                        resize_handle::<DockResize, DockResize>("dock-height", Axis::Vertical)
                            .with_appearance(divider_handle())
                            .on_drag(DockResize, |drag, _, _, cx| {
                                cx.stop_propagation();
                                cx.new(|_| drag.clone())
                            })
                            // Doble clic: vuelve a la altura por defecto.
                            .on_double_click(on(main, |m, _: &ClickEvent, _, cx| {
                                m.config.ui.dock_height = 0.;
                                m.settings_changed(cx);
                            }))
                    )),
            )
            .when(self.redock, |el| {
                let zone = self.dock_zone(window, cx);
                el.child(
                    div()
                        .debug_selector(|| "redock-zone".into())
                        .absolute()
                        .left_0()
                        .top(zone.origin.y)
                        .w_full()
                        .h(zone.size.height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(cx.theme().background.opacity(0.75))
                        .border_2()
                        .border_color(palette::accent())
                        .text_sm()
                        .font_semibold()
                        .child(tr("Suelta aquí para devolver el panel", "Drop here to put the panel back")),
                )
            })
            // Dónde quedaría el panel. Un arrastre cancelado (Esc) no avisa: se mira aquí.
            .when_some(self.insert.filter(|_| self.redock || cx.has_active_drag()), |el, (_, x)| {
                el.child(
                    div()
                        .debug_selector(|| "panel-insert".into())
                        .absolute()
                        .left(x - px(1.5))
                        .top(self.dock_zone(window, cx).origin.y + px(8.))
                        .w(px(3.))
                        .h(px((dock_height - 16.).max(0.)))
                        .rounded_full()
                        .bg(palette::accent()),
                )
            })
            .into_any_element()
    }
}

/// Atajos de teclado: los mismos en la ventana principal y en las flotantes.
pub(super) fn window_actions(el: Div, main: &Entity<MainView>) -> Div {
    el
        .on_action(on(main, |m, _: &OpenSettings, window, cx| settings::open(m, window, cx)))
        .on_action(on(main, |_, _: &ShowAbout, window, cx| super::about::open(window, cx)))
        .on_action(on(main, |m, _: &ToggleStream, window, cx| m.toggle_stream(window, cx)))
        .on_action(on(main, |m, _: &ToggleRecord, window, cx| m.toggle_record(window, cx)))
        .on_action(on(main, |m, _: &DeleteSelected, _, cx| m.delete_selected(cx)))
        .on_action(on(main, |m, _: &Undo, _, cx| m.undo(cx)))
        .on_action(on(main, |m, _: &Redo, _, cx| m.redo(cx)))
        .on_action(on(main, |m, _: &CopyItem, window, cx| m.copy_selection(window, cx)))
        .on_action(on(main, |m, _: &PasteItem, _, cx| m.paste(cx)))
        .on_action(on(main, |m, _: &ToggleChatPanel, _, cx| m.toggle_chat_panel(cx)))
        .on_action(on(main, |m, _: &ChatZoomIn, _, cx| m.zoom_chat(1, cx)))
        .on_action(on(main, |m, _: &ChatZoomOut, _, cx| m.zoom_chat(-1, cx)))
        .on_action(on(main, |m, _: &NudgeLeft, _, cx| m.nudge(-1., 0., cx)))
        .on_action(on(main, |m, _: &NudgeRight, _, cx| m.nudge(1., 0., cx)))
        .on_action(on(main, |m, _: &NudgeUp, _, cx| m.nudge(0., -1., cx)))
        .on_action(on(main, |m, _: &NudgeDown, _, cx| m.nudge(0., 1., cx)))
        .on_action(on(main, |m, _: &Scene1, _, cx| m.select_scene_index(0, cx)))
        .on_action(on(main, |m, _: &Scene2, _, cx| m.select_scene_index(1, cx)))
        .on_action(on(main, |m, _: &Scene3, _, cx| m.select_scene_index(2, cx)))
        .on_action(on(main, |m, _: &Scene4, _, cx| m.select_scene_index(3, cx)))
        .on_action(on(main, |m, _: &Scene5, _, cx| m.select_scene_index(4, cx)))
        .on_action(on(main, |m, _: &Scene6, _, cx| m.select_scene_index(5, cx)))
        .on_action(on(main, |m, _: &Scene7, _, cx| m.select_scene_index(6, cx)))
        .on_action(on(main, |m, _: &Scene8, _, cx| m.select_scene_index(7, cx)))
        .on_action(on(main, |m, _: &Scene9, _, cx| m.select_scene_index(8, cx)))
}

/// Fuente que se arrastra en la lista para cambiar su orden.
#[derive(Clone)]
struct DraggedSource {
    id: u64,
    /// Su fila en la lista al empezar (0 = la de delante).
    row: usize,
    name: SharedString,
    icon: Icon,
}

impl Render for DraggedSource {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .h(px(30.))
            .max_w(px(260.))
            .pl_2()
            .pr_3()
            .gap_2()
            .rounded(theme.radius)
            .bg(palette::row_selected())
            .border_1()
            .border_color(palette::accent())
            .shadow_md()
            .opacity(0.92)
            .child(self.icon.clone().small().text_color(theme.muted_foreground))
            .child(div().min_w_0().truncate().text_sm().text_color(theme.foreground).child(self.name.clone()))
    }
}

/// Carga del arrastre que cambia la altura del panel inferior.
#[derive(Clone)]
struct DockResize;

impl Render for DockResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// Altura del panel inferior (sin la barra de estado): la guardada o la de por
/// defecto, sin bajar del mínimo ni dejar el preview sin sitio.
fn clamp_dock_height(saved: f32, window_height: f32) -> f32 {
    let wanted = if saved.is_finite() && saved > 0. { saved } else { DOCK_HEIGHT };
    let max = (window_height - TOP_HEIGHT - STATUS_HEIGHT - PREVIEW_MIN_HEIGHT).max(DOCK_MIN_HEIGHT);
    wanted.clamp(DOCK_MIN_HEIGHT, max)
}

// =====================================================================
// Barra superior
// =====================================================================

struct TopBar {
    main: Entity<MainView>,
    _subs: [Subscription; 3],
}

impl TopBar {
    fn new(main: Entity<MainView>, cx: &mut Context<Self>) -> Self {
        let (live, updater) = main.read_with(cx, |m, _| (m.live_signal.clone(), m.updater.clone()));
        let _subs = [
            cx.observe(&main, |_, _, cx| cx.notify()),
            cx.observe(&live, |_, _, cx| cx.notify()),
            cx.observe(&updater, |_, _, cx| cx.notify()),
        ];
        Self { main, _subs }
    }
}

/// Que un clic en un control de la barra superior no llegue a la propia barra:
/// su `on_double_click` maximiza la ventana, y dos clics seguidos en un botón
/// (p. ej. «Horizontal») no deben hacerlo.
fn own_clicks<E: InteractiveElement>(el: E) -> E {
    el.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Botón de la barra superior con el efecto de voz puesto y los que hay.
fn voice_menu(main: &Entity<MainView>, m: &MainView) -> impl IntoElement + use<> {
    let audio = &m.config.audio;
    let (voices, current) = (audio.voices(), audio.voice());
    let main = main.clone();
    Button::new("voice-menu")
        .ghost()
        .small()
        .icon(Icon::default().path("midulive/audio-lines.svg"))
        // La natural es no llevar efecto: el botón sólo destaca con uno puesto.
        .label(if current == 0 { tr("Voz", "Voice") } else { voices[current].0 })
        .selected(current != 0)
        .dropdown_caret(true)
        .disabled(!audio.mic_enabled)
        .tooltip(if audio.mic_enabled {
            tr("Efecto de voz del micrófono; cambia al momento, también en directo", "Microphone voice effect; changes at once, even while live")
        } else {
            tr("Activa el micrófono para cambiar la voz", "Turn the microphone on to change your voice")
        })
        .dropdown_menu(move |mut menu, _, _| {
            for (ix, (name, voice)) in voices.iter().copied().enumerate() {
                let main = main.clone();
                menu = menu.item(
                    PopupMenuItem::new(name)
                        .checked(ix == current)
                        .on_click(move |_, _, cx| main.update(cx, |m, cx| m.set_voice(voice, cx))),
                );
            }
            let main = main.clone();
            menu.separator().item(
                PopupMenuItem::new(tr("Ajustar la voz…", "Adjust the voice…"))
                    .on_click(move |_, window, cx| main.update(cx, |m, cx| settings::open_tab(m, settings::AUDIO_TAB, window, cx))),
            )
        })
}

impl Render for TopBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = self.main.clone();
        let m = main.read(cx);
        let theme = cx.theme();
        let (cw, ch) = m.canvas();
        let stats = &m.stats;
        let badge = |label: String, color: Hsla| {
            h_flex()
                .gap_1p5()
                .px_2()
                .h(px(22.))
                .rounded(px(11.))
                .bg(color.opacity(0.16))
                .text_color(color)
                .text_xs()
                .font_semibold()
                .child(div().size(px(7.)).rounded_full().bg(color))
                .child(label)
        };
        TitleBar::new()
            .h(px(TOP_HEIGHT))
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .child(img(super::ISOTIPO).flex_none().h(px(18.)).w(px(19.)))
                    .child(div().font_family(super::HEADING_FONT).font_bold().text_sm().child("NEXARA LIVE"))
                    .child(div().text_color(theme.muted_foreground).text_xs().child("/"))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(m.config.active_scene().name.clone())),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pr_3()
                    .children(super::update::button(&m.updater, m.is_live(), cx))
                    .when(stats.streaming, |el| {
                        el.child(badge(trf!("EN VIVO  {}", "LIVE  {}", format_clock(stats.stream_secs)), palette::live()))
                    })
                    .when(stats.recording, |el| {
                        el.child(badge(format!("REC  {}", format_clock(stats.record_secs)), palette::live()))
                    })
                    .map(|el| {
                        let vertical_on = m.config.vertical.enabled;
                        let live = m.is_live();
                        // Qué lienzos se ven en el preview (uno o los dos, nunca ninguno).
                        // Se ve siempre: con el vertical apagado, su botón lo enciende.
                        let el = el.when(!vertical_on, |el| {
                            el.child(div().text_xs().text_color(theme.muted_foreground).child(format!("{cw}×{ch}")))
                        });
                        let shown = m.shown_canvases();
                        let segment = |canvas: Canvas| {
                            let (id, icon) = match canvas {
                                Canvas::Main => ("canvas-main", AppIcon::Monitor),
                                Canvas::Vertical => ("canvas-vertical", AppIcon::Smartphone),
                            };
                            let on_ = shown.contains(&canvas);
                            let last = on_ && shown.len() == 1;
                            let name = canvas.label().to_lowercase();
                            let tip: SharedString = if !vertical_on && canvas == Canvas::Vertical {
                                if live {
                                    tr("El lienzo vertical se enciende antes de transmitir o grabar", "Turn on the vertical canvas before streaming or recording")
                                } else {
                                    tr(
                                        "Encender el lienzo vertical, para TikTok, Reels o Shorts y para clips verticales",
                                        "Turn on the vertical canvas, for TikTok, Reels or Shorts and for vertical clips",
                                    )
                                }
                                .into()
                            } else if last {
                                tr("Siempre se ve al menos un lienzo", "At least one canvas is always shown").into()
                            } else if on_ {
                                trf!("Ocultar el lienzo {name} del preview", "Hide the {name} canvas from the preview").into()
                            } else {
                                trf!("Ver también el lienzo {name} en el preview", "Also show the {name} canvas in the preview")
                                    .into()
                            };
                            h_flex()
                                .id(id)
                                .h(px(22.))
                                .px_2p5()
                                .gap_1p5()
                                .rounded(px(5.))
                                .text_xs()
                                .font_medium()
                                .map(|el| {
                                    if on_ {
                                        el.bg(theme.secondary_active)
                                            .text_color(theme.foreground)
                                            .shadow(vec![BoxShadow {
                                                color: hsla(0., 0., 0., 0.35),
                                                offset: point(px(0.), px(1.)),
                                                blur_radius: px(2.),
                                                spread_radius: px(0.),
                                                inset: false,
                                            }])
                                    } else {
                                        el.text_color(theme.muted_foreground)
                                            .hover(|s| s.bg(theme.secondary_hover).text_color(theme.foreground))
                                    }
                                })
                                .when(!last, |el| el.cursor_pointer())
                                .child(icon.icon().small())
                                .child(canvas.label())
                                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                                .on_click(on(&main, move |m, _: &ClickEvent, _, cx| m.toggle_canvas_shown(canvas, cx)))
                        };
                        el.child(own_clicks(
                            h_flex()
                                .id("canvas-toggle")
                                .debug_selector(|| "canvas-toggle".into())
                                .flex_none()
                                .p(px(2.))
                                .gap(px(2.))
                                .rounded(px(7.))
                                .bg(theme.muted)
                                .border_1()
                                .border_color(theme.border)
                                .children(Canvas::ALL.map(segment)),
                        ))
                    })
                    .when(!m.config.ui.simple, |el| {
                        let studio = m.config.ui.studio;
                        el.child(own_clicks(
                            div().id("studio-switch").debug_selector(|| "studio-toggle".into()).child(
                                Button::new("studio-toggle")
                                    .ghost()
                                    .small()
                                    .selected(studio)
                                    .label(tr("Modo estudio", "Studio mode"))
                                    .tooltip(tr(
                                        "Prepara y edita una escena sin que salga, y pásala al directo cuando esté lista",
                                        "Prepare and edit a scene off air, and put it on air when it's ready",
                                    ))
                                    .on_click(on(&main, |m, _: &ClickEvent, _, cx| m.toggle_studio(cx))),
                            ),
                        ))
                    })
                    .child(own_clicks(div().id("voice-switch").debug_selector(|| "voice-menu".into()).child(voice_menu(&main, m))))
                    .child(own_clicks(div().id("preview-switch").debug_selector(|| "preview-toggle".into()).child({
                        let off = m.config.ui.preview_off;
                        Button::new("preview-toggle")
                            .ghost()
                            .small()
                            .icon(if off { IconName::EyeOff } else { IconName::Eye })
                            .label(tr("Vista previa", "Preview"))
                            .tooltip(if off {
                                tr("Encender la vista previa", "Turn the preview on")
                            } else {
                                tr(
                                    "Apagar la vista previa para gastar menos GPU; el directo sigue igual",
                                    "Turn the preview off to use less GPU; your stream is not affected",
                                )
                            })
                            .on_click(on(&main, |m, _: &ClickEvent, _, cx| m.toggle_preview(cx)))
                    })))
                    .when(m.has_chat_accounts(), |el| {
                        el.child(own_clicks(
                            super::live_panel::toggle_button(m.config.ui.twitch_panel)
                                .on_click(on(&main, |m, _: &ClickEvent, _, cx| m.toggle_chat_panel(cx))),
                        ))
                    })
                    .child(own_clicks(
                        h_flex()
                            .id("undo-redo")
                            .child(
                                Button::new("undo")
                                    .ghost()
                                    .small()
                                    .icon(lucide("undo-2"))
                                    .tooltip(format!("{} ({})", tr("Deshacer", "Undo"), super::shortcut_label(false, "Z")))
                                    .disabled(!m.can_undo())
                                    .on_click(on(&main, |m, _: &ClickEvent, _, cx| m.undo(cx))),
                            )
                            .child(
                                Button::new("redo")
                                    .ghost()
                                    .small()
                                    .icon(lucide("redo-2"))
                                    .tooltip(format!("{} ({})", tr("Rehacer", "Redo"), super::shortcut_label(true, "Z")))
                                    .disabled(!m.can_redo())
                                    .on_click(on(&main, |m, _: &ClickEvent, _, cx| m.redo(cx))),
                            ),
                    ))
                    .child(own_clicks(
                        div().debug_selector(|| "mode-toggle".into()).child(
                            Button::new("mode-toggle")
                                .ghost()
                                .small()
                                .label(if m.config.ui.simple { tr("Modo avanzado", "Advanced mode") } else { tr("Modo simple", "Simple mode") })
                                .on_click(on(&main, |m, _: &ClickEvent, _, cx| m.set_simple(!m.config.ui.simple, cx))),
                        ),
                    ))
                    .child(own_clicks(
                        Button::new("open-settings")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .tooltip(format!("{} ({})", tr("Ajustes", "Settings"), super::shortcut_label(false, ",")))
                            .on_click(on(&main, |m, _: &ClickEvent, window, cx| settings::open(m, window, cx))),
                    )),
            )
    }
}

// =====================================================================
// Preview
// =====================================================================

#[cfg(test)]
mod preview_tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_preview_lands_on_whole_even_pixels() {
        for scale in [1., 1.25, 1.5] {
            for width in [801.3, 1249.9, 1333.4] {
                let rect = Bounds { origin: point(px(10.3), px(57.8)), size: size(px(width), px(width * 9. / 16.)) };
                let snapped = snap_to_pixels(rect, scale);
                let device = |v: Pixels| f32::from(v) * scale;
                for v in [snapped.origin.x, snapped.origin.y, snapped.size.width, snapped.size.height].map(device) {
                    assert!((v - v.round()).abs() < 1e-2, "{scale} {width}: {v}");
                }
                assert_eq!(device(snapped.size.width).round() as u32 % 2, 0);
                assert_eq!(device(snapped.size.height).round() as u32 % 2, 0);
                assert!(device(rect.size.width) - device(snapped.size.width) < 2.01);
            }
        }
    }
}

#[cfg(windows)]
type PreviewImages = Vec<(Canvas, crate::engine::sys::PixelBuffer, std::sync::Arc<gpui_kit::RenderImage>)>;

/// Paints a preview frame as a GPUI image. A new frame replaces the canvas's
/// previous image, which is released from the sprite atlas.
#[cfg(windows)]
fn paint_preview_image(
    images: &mut PreviewImages,
    canvas: Canvas,
    rect: Bounds<Pixels>,
    frame: &crate::engine::sys::PixelBuffer,
    window: &mut Window,
) {
    let cached = images.iter().position(|(c, ..)| *c == canvas);
    let image = match cached {
        Some(i) if images[i].1 == *frame => images[i].2.clone(),
        _ => {
            let Some(bgra) = compositor::to_bgra(frame) else { return };
            let Some(buffer) = image::RgbaImage::from_raw(frame.width() as u32, frame.height() as u32, bgra) else {
                return;
            };
            let image = std::sync::Arc::new(gpui_kit::RenderImage::new([image::Frame::new(buffer)]));
            let entry = (canvas, frame.clone(), image.clone());
            match cached {
                Some(i) => {
                    let (_, _, old) = std::mem::replace(&mut images[i], entry);
                    window.drop_image(old).ok();
                }
                None => images.push(entry),
            }
            image
        }
    };
    window.paint_image(rect, rect, Default::default(), image, 0, false).ok();
}

struct PreviewView {
    main: Entity<MainView>,
    engine: Engine,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Last preview frame of each canvas and its uploaded image.
    #[cfg(windows)]
    images: Rc<std::cell::RefCell<PreviewImages>>,
    /// Lo mismo del recuadro de lo que sale (modo estudio).
    #[cfg(windows)]
    program_images: Rc<std::cell::RefCell<PreviewImages>>,
    #[cfg(test)]
    renders: usize,
    _subs: [Subscription; 2],
}

/// Alto reservado sobre cada lienzo para su nombre cuando se ven los dos.
const CANVAS_LABEL: f32 = 22.;
/// Separación entre lienzos cuando se ven los dos.
const CANVAS_GAP: f32 = 16.;

type CanvasRects = ArrayVec<(Canvas, Bounds<Pixels>), 2>;

/// Dónde se pinta cada lienzo dentro del contenedor. Uno solo ocupa todo lo
/// que puede ("contain"); varios van uno al lado del otro, a la misma altura y
/// con su nombre encima, centrados como grupo.
fn canvas_rects(container: Bounds<Pixels>, canvases: &[(Canvas, (u32, u32))]) -> CanvasRects {
    if let [(canvas, size)] = canvases {
        return [(*canvas, video_rect(container, *size))].into_iter().collect();
    }
    let (cw, ch): (f32, f32) = (container.size.width.into(), container.size.height.into());
    let aspects = canvases.iter().map(|(_, (w, h))| *w as f32 / (*h).max(1) as f32);
    let aspect_sum: f32 = aspects.clone().sum();
    let gap = CANVAS_GAP * canvases.len().saturating_sub(1) as f32;
    let h = (ch - CANVAS_LABEL).min((cw - gap) / aspect_sum.max(0.01)).max(1.);
    let total = h * aspect_sum + gap;
    let mut x = (cw - total) / 2.;
    let y = (ch - h - CANVAS_LABEL) / 2. + CANVAS_LABEL;
    canvases
        .iter()
        .zip(aspects)
        .map(|((canvas, _), aspect)| {
            let rect = Bounds {
                origin: point(container.origin.x + px(x), container.origin.y + px(y)),
                size: size(px(h * aspect), px(h)),
            };
            x += h * aspect + CANVAS_GAP;
            (*canvas, rect)
        })
        .collect()
}

/// `rect` en píxeles enteros de la pantalla y de tamaño par, como los frames
/// del preview (NV12): así cada píxel del frame cae en uno de la pantalla. Con
/// fracciones se reescala al pintarlo y se ve borroso.
fn snap_to_pixels(rect: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let whole = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let even = |v: Pixels| px(((f32::from(v) * scale + 0.01) / 2.).floor() * 2. / scale);
    Bounds {
        origin: point(whole(rect.origin.x), whole(rect.origin.y)),
        size: size(even(rect.size.width), even(rect.size.height)),
    }
}

/// Nombre del lienzo encima de él; el que se edita, resaltado y con un punto de acento.
fn paint_canvas_label(
    canvas: Canvas,
    rect: Bounds<Pixels>,
    active: bool,
    foreground: Hsla,
    muted: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let mut font = window.text_style().font();
    if active {
        font.weight = FontWeight::SEMIBOLD;
    }
    let text: SharedString = canvas.label().into();
    let run = TextRun {
        len: text.len(),
        font,
        color: if active { foreground } else { muted },
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line_height = px(16.);
    let top = rect.origin.y - px(CANVAS_LABEL) + (px(CANVAS_LABEL - 4.) - line_height) / 2.;
    let mut x = rect.origin.x;
    if active {
        let dot = px(6.);
        let bounds = Bounds { origin: point(x, top + (line_height - dot) / 2.), size: size(dot, dot) };
        window.paint_quad(fill(bounds, palette::accent()).corner_radii(dot / 2.));
        x += dot + px(6.);
    }
    let line = window.text_system().shape_line(text, px(12.), &[run], None);
    let _ = line.paint(point(x, top), line_height, TextAlign::Left, None, window, cx);
}

/// Rectángulo del vídeo dentro del contenedor (ajuste "contain").
fn video_rect(container: Bounds<Pixels>, canvas: (u32, u32)) -> Bounds<Pixels> {
    let (cw, ch): (f32, f32) = (container.size.width.into(), container.size.height.into());
    let aspect = canvas.0.max(1) as f32 / canvas.1.max(1) as f32;
    let (w, h) = if cw / ch.max(1.) > aspect { (ch * aspect, ch) } else { (cw, cw / aspect) };
    Bounds {
        origin: point(container.origin.x + px((cw - w) / 2.), container.origin.y + px((ch - h) / 2.)),
        size: size(px(w), px(h)),
    }
}

impl PreviewView {
    fn new(
        main: Entity<MainView>,
        engine: Engine,
        frames: async_channel::Receiver<()>,
        meters: Entity<Meters>,
        cx: &mut Context<Self>,
    ) -> Self {
        let signal = main.read(cx).preview_signal.clone();
        let _subs = [cx.observe(&main, |_, _, cx| cx.notify()), cx.observe(&signal, |_, _, cx| cx.notify())];
        // En los tests headless el planificador es determinista y no admite
        // despertares desde el hilo del compositor.
        #[cfg(not(test))]
        cx.spawn(async move |this, cx| {
            let mut n = 0u64;
            while frames.recv().await.is_ok() {
                n += 1;
                if n % 30 == 0 && debug_ui() {
                    eprintln!("[ui] preview frame {n}");
                }
                // Los vúmetros se leen en el mismo repintado que el frame.
                if this.update(cx, |_, cx| {
                    cx.notify();
                    meters.update(cx, |m, cx| m.preview_frame(cx));
                }).is_err() {
                    break;
                }
            }
            if debug_ui() {
                eprintln!("[ui] preview loop ended after {n} frames");
            }
        })
        .detach();
        #[cfg(test)]
        drop((frames, meters));
        Self {
            main,
            engine,
            bounds: Rc::new(Cell::new(None)),
            #[cfg(windows)]
            images: Rc::default(),
            #[cfg(windows)]
            program_images: Rc::default(),
            #[cfg(test)]
            renders: 0,
            _subs,
        }
    }

    /// Rectángulos en pantalla de los lienzos visibles según el último frame pintado.
    fn rects(&self, cx: &App) -> CanvasRects {
        let Some(container) = self.bounds.get() else { return CanvasRects::new() };
        canvas_rects(container, &self.main.read(cx).shown_canvas_sizes())
    }

    /// X para quitar el mensaje del chat, en su esquina. Es de la interfaz: no sale en el directo.
    fn hide_chat_buttons(&self, cx: &App) -> Vec<AnyElement> {
        const SIZE: f32 = 24.;
        let m = self.main.read(cx);
        let Some(container) = self.bounds.get().filter(|_| m.chat_highlight.is_some()) else { return Vec::new() };
        let button = |(canvas, rect): (Canvas, Bounds<Pixels>)| {
            let (x, y, w, _) = self.engine.chat_rect(canvas)?;
            let k = f32::from(rect.size.width) / m.config.canvas_size(canvas).0.max(1) as f32;
            let corner = rect.origin - container.origin + point(px((x + w) * k), px(y * k));
            let chat = m.chat.clone();
            Some(
                div()
                    .id(("hide-chat", canvas as usize))
                    .debug_selector(|| "hide-chat".into())
                    .absolute()
                    .left(corner.x - px(SIZE / 2.))
                    .top(corner.y - px(SIZE / 2.))
                    .size(px(SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(gpui_kit::white())
                    .shadow_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0xD5D8E0)))
                    // Pulsarla no selecciona la fuente que hay debajo.
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| chat.update(cx, |c, cx| c.hide_on_stream(cx)))
                    .tooltip(|window, cx| Tooltip::new(tr("Quitar del directo", "Remove from stream")).build(window, cx))
                    .child(Icon::new(IconName::Close).with_size(px(14.)).text_color(rgb(0x15171C)))
                    .into_any_element(),
            )
        };
        self.rects(cx).into_iter().filter_map(button).collect()
    }

    /// Marca de las fuentes que sólo salen en Twitch: un marco discontinuo y una
    /// etiqueta. Es de la interfaz: no sale en el directo.
    fn twitch_marks(&self, cx: &App) -> Vec<AnyElement> {
        let m = self.main.read(cx);
        let Some(container) = self.bounds.get() else { return Vec::new() };
        let purple = rgb(super::TWITCH_PURPLE);
        let mut marks = Vec::new();
        for (canvas, rect) in self.rects(cx) {
            let k = f32::from(rect.size.width) / m.config.canvas_size(canvas).0.max(1) as f32;
            for source in m.config.active_scene().sources.iter().filter(|s| s.kind.twitch_only()) {
                let layout = source.layout(canvas);
                if !layout.visible || layout.w < 1. || layout.h < 1. {
                    continue;
                }
                let origin = rect.origin - container.origin + point(px(layout.x * k), px(layout.y * k));
                let tag = h_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_br(px(4.))
                    .bg(purple)
                    .text_color(gpui_kit::white())
                    .text_xs()
                    .child(super::twitch_glyph().with_size(px(11.)))
                    .child(tr("Sólo Twitch", "Twitch only"));
                marks.push(
                    div()
                        .debug_selector(|| "twitch-only".into())
                        .absolute()
                        .left(origin.x)
                        .top(origin.y)
                        .w(px(layout.w * k))
                        .h(px(layout.h * k))
                        .border_1()
                        .border_dashed()
                        .border_color(purple)
                        .child(tag)
                        .into_any_element(),
                );
            }
        }
        marks
    }

    /// Lienzo bajo el puntero; fuera de todos, el que se edita (p. ej. al
    /// agarrar un tirador que sobresale del lienzo).
    fn canvas_at(&self, position: Point<Pixels>, cx: &App) -> Canvas {
        self.rects(cx)
            .into_iter()
            .find(|(_, rect)| rect.contains(&position))
            .map_or_else(|| self.main.read(cx).editing_canvas(), |(canvas, _)| canvas)
    }

    /// Convierte una posición de ventana a coordenadas de un lienzo y devuelve
    /// también cuántos píxeles de lienzo equivalen a un píxel de pantalla.
    fn to_canvas(&self, position: Point<Pixels>, canvas: Canvas, cx: &App) -> Option<((f32, f32), f32)> {
        let rect = self.rects(cx).into_iter().find(|(c, _)| *c == canvas)?.1;
        let (rw, rh): (f32, f32) = (rect.size.width.into(), rect.size.height.into());
        if rw < 1. || rh < 1. {
            return None;
        }
        let x: f32 = (position.x - rect.origin.x).into();
        let y: f32 = (position.y - rect.origin.y).into();
        let scale = self.main.read(cx).config.canvas_size(canvas).0 as f32 / rw;
        Some(((x * scale, y * scale), scale))
    }
}

impl PreviewView {
    /// Lo que ocupa el sitio de la vista previa mientras está apagada.
    fn turned_off(&self, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .id("stage-off")
            .debug_selector(|| "preview-off".into())
            .flex_1()
            .min_h(px(PREVIEW_MIN_HEIGHT))
            .w_full()
            .bg(palette::stage())
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(muted)
            .child(Icon::new(IconName::EyeOff).with_size(px(28.)))
            .child(div().text_sm().child(tr("Vista previa apagada", "Preview off")))
            .child(div().text_xs().child(tr(
                "El directo y la grabación siguen igual",
                "Your stream and recording are not affected",
            )))
            .child(
                div().debug_selector(|| "preview-on".into()).child(
                    Button::new("preview-on")
                        .outline()
                        .small()
                        .label(tr("Encender", "Turn on"))
                        .on_click(on(&self.main, |m, _: &ClickEvent, _, cx| m.toggle_preview(cx))),
                ),
            )
            .into_any_element()
    }
}

impl Render for PreviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        // Sin `preview_seen`, el motor deja de componerla.
        if self.main.read(cx).config.ui.preview_off {
            self.bounds.set(None);
            return self.turned_off(cx);
        }
        if debug_ui() {
            static RENDERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = RENDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n % 30 == 0 {
                eprintln!("[ui] preview render {n}");
            }
        }
        let m = self.main.read(cx);
        let editing = m.editing_canvas();
        let canvas_size = m.config.canvas_size(editing);
        let canvases = m.shown_canvas_sizes();
        let selection = m.selected.and_then(|id| m.config.active_scene().sources.iter().find(|s| s.id == id)).map(|source| {
            let layout = source.layout(editing);
            ((layout.x, layout.y, layout.w, layout.h), layout.crop, source.locked)
        });
        let empty = m.config.active_scene().sources.is_empty();
        self.engine.preview_seen();
        let frames: ArrayVec<(Canvas, crate::engine::sys::PixelBuffer), 2> =
            canvases.iter().filter_map(|(c, _)| Some((*c, self.engine.preview_frame(*c)?))).collect();
        let hide_chat = self.hide_chat_buttons(cx);
        let twitch_marks = self.twitch_marks(cx);
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;

        let engine = self.engine.clone();
        let bounds_cell = self.bounds.clone();
        #[cfg(windows)]
        let (images, program_images) = (self.images.clone(), self.program_images.clone());
        let program = m.on_air.as_ref().and_then(|_| self.engine.program_frame(editing));
        let accent = palette::accent();
        div()
            .id("stage")
            .flex_1()
            .min_h(px(PREVIEW_MIN_HEIGHT))
            .w_full()
            .bg(palette::stage())
            .p(px(STAGE_PADDING))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    // Con los dos lienzos a la vista, se edita el que se pulsa.
                    let canvas = this.canvas_at(ev.position, cx);
                    this.main.update(cx, |m, cx| m.set_editing(canvas, cx));
                    if let Some((pos, scale)) = this.to_canvas(ev.position, canvas, cx) {
                        let alt = ev.modifiers.alt;
                        this.main.update(cx, |m, cx| {
                            m.preview_mouse_down(pos, HANDLE * scale, alt, cx);
                            // Doble clic en una fuente (no en sus tiradores): sus propiedades, como en la lista.
                            let on_handle = m.drag.as_ref().is_some_and(|d| !matches!(d.kind, DragKind::Move));
                            if let Some(id) = m.selected.filter(|_| ev.click_count == 2 && !on_handle) {
                                m.drag = None;
                                dialogs::edit_source(m, id, window, cx);
                            }
                        });
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let canvas = this.main.read(cx).editing_canvas();
                if let Some((pos, scale)) = this.to_canvas(ev.position, canvas, cx) {
                    let free = ev.modifiers.shift;
                    this.main.update(cx, |m, cx| m.preview_mouse_move(pos, free, 8. * scale, cx));
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.main.update(cx, |m, cx| m.preview_mouse_up(cx))),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.main.update(cx, |m, cx| m.preview_mouse_up(cx))),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .child({
                        let canvases = canvases.clone();
                        canvas(
                            move |bounds, window, _| {
                                bounds_cell.set(Some(bounds));
                                let scale = window.scale_factor();
                                let mut rects = canvas_rects(bounds, &canvases);
                                rects.iter_mut().for_each(|(_, rect)| *rect = snap_to_pixels(*rect, scale));
                                for ((canvas, rect), (_, size)) in rects.iter().zip(&canvases) {
                                    let pw = (f32::from(rect.size.width) * scale).round() as u32;
                                    let ph = (f32::from(rect.size.height) * scale).round() as u32;
                                    engine.set_preview_size(*canvas, pw.min(size.0), ph.min(size.1));
                                }
                                rects
                            },
                            move |_, rects, window, cx| {
                                for (canvas, rect) in &rects {
                                    if let Some((_, frame)) = frames.iter().find(|(c, _)| c == canvas) {
                                        #[cfg(target_os = "macos")]
                                        window.paint_surface(*rect, frame.0.clone());
                                        #[cfg(windows)]
                                        paint_preview_image(&mut images.borrow_mut(), *canvas, *rect, frame, window);
                                    }
                                }
                                if rects.len() > 1 {
                                    for (canvas, rect) in &rects {
                                        paint_canvas_label(*canvas, *rect, *canvas == editing, foreground, muted, window, cx);
                                    }
                                }
                            },
                        )
                        .absolute()
                        .size_full()
                    })
                    .when(empty, |el| {
                        el.child(
                            v_flex()
                                .absolute()
                                .size_full()
                                .items_center()
                                .justify_center()
                                .gap_1()
                                .text_color(muted)
                                .child(AppIcon::Layers.icon().with_size(px(28.)))
                                .child(div().text_sm().child(tr("Escena vacía", "Empty scene")))
                                .child(div().text_xs().child(if self.main.read(cx).config.ui.simple { tr("Elige abajo una pantalla o una cámara", "Choose a screen or a camera below") } else { tr(
                                    "Añade una fuente con «+» en el panel Fuentes",
                                    "Add a source with “+” in the Sources panel",
                                ) })),
                        )
                    })
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let Some(((x, y, w, h), crop, locked)) = selection else { return };
                                let Some((_, rect)) =
                                    canvas_rects(bounds, &canvases).into_iter().find(|(c, _)| *c == editing)
                                else {
                                    return;
                                };
                                let k = f32::from(rect.size.width) / canvas_size.0.max(1) as f32;
                                let color = if locked { palette::warn() } else { accent };
                                let left = rect.origin.x + px(x * k);
                                let top = rect.origin.y + px(y * k);
                                let (bw, bh) = (px(w * k), px(h * k));
                                let t = px(1.5);
                                let quad = |x: Pixels, y: Pixels, w: Pixels, h: Pixels| Bounds {
                                    origin: point(x, y),
                                    size: size(w, h),
                                };
                                // Los lados recortados se marcan en verde.
                                for (edge, cropped) in [
                                    (quad(left, top, bw, t), crop.top > 0.),
                                    (quad(left, top + bh - t, bw, t), crop.bottom > 0.),
                                    (quad(left, top, t, bh), crop.left > 0.),
                                    (quad(left + bw - t, top, t, bh), crop.right > 0.),
                                ] {
                                    window.paint_quad(fill(edge, if cropped { palette::ok() } else { color }));
                                }
                                if !locked {
                                    let hs = px(HANDLE);
                                    for ((hx, hy), edges) in handles((x * k, y * k, w * k, h * k)) {
                                        // Esquinas cuadradas; laterales alargados en el sentido del borde.
                                        let (hw, hh) = match edges {
                                            TOP | BOTTOM => (hs * 1.6, hs * 0.7),
                                            LEFT | RIGHT => (hs * 0.7, hs * 1.6),
                                            _ => (hs, hs),
                                        };
                                        let (hx, hy) = (rect.origin.x + px(hx), rect.origin.y + px(hy));
                                        let handle = quad(hx - hw / 2., hy - hh / 2., hw, hh);
                                        window.paint_quad(fill(handle, gpui_kit::white()));
                                        let inner = quad(hx - hw / 2. + t, hy - hh / 2. + t, hw - t * 2., hh - t * 2.);
                                        window.paint_quad(fill(inner, color));
                                    }
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(twitch_marks)
                    .children(hide_chat)
                    // Modo estudio: lo que está saliendo.
                    .children(program.map(|frame| {
                        let height = if editing == Canvas::Vertical { 220. } else { 124. };
                        let width = height * canvas_size.0.max(1) as f32 / canvas_size.1.max(1) as f32;
                        v_flex()
                            .absolute()
                            .top_0()
                            .right_0()
                            .border_2()
                            .border_color(palette::live())
                            .bg(gpui_kit::black())
                            .child(
                                div().px_1p5().bg(palette::live()).text_xs().text_color(gpui_kit::white()).child(tr("Al aire", "On air")),
                            )
                            .child(
                                canvas(
                                    |_, _, _| {},
                                    move |bounds, _, window, _| {
                                        #[cfg(target_os = "macos")]
                                        window.paint_surface(bounds, frame.0.clone());
                                        #[cfg(windows)]
                                        paint_preview_image(&mut program_images.borrow_mut(), editing, bounds, &frame, window);
                                    },
                                )
                                .w(px(width))
                                .h(px(height)),
                            )
                    })),
            )
            .into_any_element()
    }
}

// =====================================================================
// Paneles inferiores
// =====================================================================

struct Dock {
    main: Entity<MainView>,
    columns: Entity<ResizableState>,
    /// Las columnas que se ven: las que no están en su propia ventana.
    docked: Vec<DockPanel>,
    /// Dónde está cada columna en la ventana, según el último repintado.
    slots: PanelSlots,
    columns_subs: [Subscription; 2],
    /// Cada columna es una vista cacheada propia (ver `DockColumn`).
    panels: [Entity<DockColumn>; 6],
    /// «Qué emitir», la columna propia del modo simple.
    setup: Entity<DockColumn>,
    /// Modo del último repintado: al cambiar se olvidan los huecos de los vúmetros.
    simple: bool,
    meters: Entity<Meters>,
    /// Dónde quedó cada barra de los vúmetros (ver `paint_meter_levels`).
    meter_slots: MeterSlots,
    /// Señal en el micrófono y en el audio del sistema, y si el micro llega
    /// saturado, al último repintado.
    live: (bool, bool, bool),
    /// ⌘ pulsado: las escenas muestran su atajo (⌘1…⌘9).
    scene_hints: bool,
    /// Botón de emisión: cuánto lleva pulsado (ver `Hold`).
    hold: Hold,
    /// Se soltó antes de tiempo: debajo se recuerda que hay que mantenerlo.
    hold_hint: bool,
    /// Al pulsar, inicia o detiene la emisión cuando se cumple el tiempo; al
    /// soltar, quita el aviso al rato. Soltar o volver a pulsar la cancela.
    hold_task: Option<Task<()>>,
    /// Veces que se ha construido (para comprobar qué se repinta).
    #[cfg(test)]
    renders: usize,
    _subs: [Subscription; 2],
}

type PanelSlots = Rc<std::cell::RefCell<[Option<Bounds<Pixels>>; 7]>>;

/// Anota en `slots` dónde queda la columna de `panel`.
fn track_slot(slots: &PanelSlots, panel: DockPanel) -> impl IntoElement {
    let slots = slots.clone();
    canvas(move |bounds, _, _| slots.borrow_mut()[panel as usize] = Some(bounds), |_, _, _, _| {}).absolute().inset_0()
}

/// Una columna del panel inferior como vista cacheada propia. Cada una se
/// rehace sólo cuando cambia lo que muestra: en directo, el tick de cada
/// segundo rehace destinos y controles, no escenas, fuentes ni mezclador.
/// (GPUI rehace todas las vistas que contienen a una que cambia, así que con
/// el panel entero en una sola vista se reconstruían las cinco columnas.)
pub(super) struct DockColumn {
    dock: WeakEntity<Dock>,
    main: Entity<MainView>,
    panel: DockPanel,
    #[cfg(test)]
    renders: usize,
    _subs: Vec<Subscription>,
}

impl DockColumn {
    fn new(dock: WeakEntity<Dock>, main: Entity<MainView>, panel: DockPanel, cx: &mut Context<Self>) -> Self {
        let mut _subs = vec![cx.observe(&main, |_, _, cx| cx.notify())];
        if matches!(panel, DockPanel::Destinations | DockPanel::Controls) {
            // En directo: kbps y estado de cada destino, y lo que muestran los controles.
            let live = main.read(cx).live_signal.clone();
            _subs.push(cx.observe(&live, |_, _, cx| cx.notify()));
        }
        if panel == DockPanel::Mixer {
            let audio = main.read(cx).audio_signal.clone();
            _subs.push(cx.observe(&audio, |_, _, cx| cx.notify()));
        }
        if panel == DockPanel::Activity {
            let activity = main.read(cx).activity.clone();
            _subs.push(cx.observe(&activity, |_, _, cx| cx.notify()));
        }
        Self {
            dock,
            main,
            panel,
            #[cfg(test)]
            renders: 0,
            _subs,
        }
    }
}

impl Render for DockColumn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let root = v_flex().size_full();
        let Some(dock) = self.dock.upgrade() else { return root };
        let main = self.main.clone();
        let d = dock.read(cx);
        let m = main.read(cx);
        let content = match self.panel {
            DockPanel::Scenes => d.scenes_panel(m, cx),
            DockPanel::Sources => d.sources_panel(m, cx),
            DockPanel::Mixer => d.mixer_panel(m, cx),
            DockPanel::Destinations => d.destinations_panel(m, cx),
            DockPanel::Activity => d.activity_panel(m, cx),
            DockPanel::Setup => d.setup_panel(m, cx),
            // Son de `LivePanel`: nunca se les pide una columna.
            DockPanel::Chat | DockPanel::StreamInfo => div(),
            DockPanel::Controls => {
                // Relleno del botón de emisión: mientras se anima, un frame tras otro.
                let hold = d.hold.progress(cx.background_executor().now());
                match d.hold {
                    Hold::Idle => {}
                    Hold::Releasing { .. } if hold == 0. => {}
                    _ => window.request_animation_frame(),
                }
                d.controls_panel(m, hold, self.dock.clone(), cx)
            }
        };
        // Como raíz de una vista cacheada, ocupa todo el hueco de su columna.
        root.child(content)
    }
}

/// Lo que hay que mantener pulsado el botón para iniciar o detener la emisión.
pub const HOLD_TO_TOGGLE: Duration = Duration::from_millis(1200);
/// Lo que tarda la barra en vaciarse del todo al soltar antes de tiempo.
const HOLD_RELEASE: Duration = Duration::from_millis(250);
/// Lo que se ve el aviso «Mantén pulsado…» tras soltar antes de tiempo.
const HOLD_HINT: Duration = Duration::from_millis(2500);

/// Estado del botón de mantener pulsado. Mientras no está en reposo, el panel
/// se repinta en cada frame para animar el relleno (sólo dura lo que la pulsación).
#[derive(Clone, Copy, Default, PartialEq)]
enum Hold {
    #[default]
    Idle,
    /// Pulsado desde este instante.
    Pressed(Instant),
    /// Soltado antes de tiempo: el relleno vuelve a cero desde `from`.
    Releasing { from: f32, at: Instant },
}

impl Hold {
    /// Fracción del botón rellena (0–1).
    fn progress(self, now: Instant) -> f32 {
        let secs = |since: Instant| now.saturating_duration_since(since).as_secs_f32();
        match self {
            Hold::Idle => 0.,
            Hold::Pressed(at) => (secs(at) / HOLD_TO_TOGGLE.as_secs_f32()).min(1.),
            Hold::Releasing { from, at } => (from - secs(at) / HOLD_RELEASE.as_secs_f32()).max(0.),
        }
    }
}

/// Rectángulo de cada barra de los vúmetros (micro, sistema y máster; L y R)
/// y la zona visible que la recorta, según el último repintado del panel.
///
/// El panel inferior está cacheado y sólo pinta las pistas, que no cambian; el
/// nivel lo pinta encima `Shell` (que se reconstruye en cada frame de todos
/// modos). Así los vúmetros (~60 Hz) no reconstruyen el panel: GPUI repinta
/// una vista cacheada si cambia cualquiera de sus descendientes, y entonces
/// rehace también todas las que contiene.
pub(super) type MeterSlots = Rc<std::cell::RefCell<[Option<(Bounds<Pixels>, Bounds<Pixels>)>; 6]>>;

/// Barra de estado: vista cacheada propia, que se repinta cada segundo (CPU,
/// memoria, fps) sin reconstruir el resto de la ventana.
struct StatusBar {
    main: Entity<MainView>,
    /// Veces que se ha construido (para comprobar qué se repinta).
    #[cfg(test)]
    renders: usize,
    _subs: [Subscription; 2],
}

impl StatusBar {
    fn new(main: Entity<MainView>, cx: &mut Context<Self>) -> Self {
        let ticker = main.read(cx).ticker.clone();
        let _subs = [cx.observe(&main, |_, _, cx| cx.notify()), cx.observe(&ticker, |_, _, cx| cx.notify())];
        Self {
            main,
            #[cfg(test)]
            renders: 0,
            _subs,
        }
    }
}

impl Render for StatusBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        // Vista cacheada: se maqueta como raíz y necesita su ancho explícito.
        status_bar(&self.main, cx).w_full()
    }
}

/// Una columna del panel inferior. Las fijas conservan su ancho al cambiar el
/// tamaño de la ventana; las demás se reparten el espacio que queda.
struct Column {
    default: Option<f32>,
    min: f32,
    max: f32,
    fixed: bool,
}

/// En el orden de `DockPanel::ALL`.
const COLUMNS: [Column; 6] = [
    Column { default: Some(190.), min: 140., max: 420., fixed: true },
    Column { default: None, min: 180., max: f32::MAX, fixed: false },
    Column { default: None, min: 220., max: f32::MAX, fixed: false },
    Column { default: None, min: 180., max: f32::MAX, fixed: false },
    Column { default: None, min: 180., max: f32::MAX, fixed: false },
    Column { default: Some(236.), min: 200., max: 360., fixed: true },
];
/// Separación horizontal entre columnas (la mitad a cada lado de cada una).
const COLUMN_GAP: f32 = 8.;

impl Dock {
    fn new(main: Entity<MainView>, meters: Entity<Meters>, meter_slots: MeterSlots, cx: &mut Context<Self>) -> Self {
        let columns = cx.new(|_| ResizableState::default());
        let dock = cx.weak_entity();
        let panels = DockPanel::ALL.map(|panel| cx.new(|cx| DockColumn::new(dock.clone(), main.clone(), panel, cx)));
        let setup = cx.new(|cx| DockColumn::new(dock.clone(), main.clone(), DockPanel::Setup, cx));
        let simple = main.read(cx).config.ui.simple;
        let _subs = [
            // Los anchos guardados de las columnas, y cuáles se ven.
            cx.observe(&main, |this: &mut Self, main, cx| {
                let docked = docked_panels(&main.read(cx).config.ui);
                if docked != this.docked {
                    // Los anchos van por posición: con otras columnas se empieza de nuevo.
                    this.docked = docked;
                    this.columns = cx.new(|_| ResizableState::default());
                    this.columns_subs = Self::watch_columns(&this.columns, cx);
                }
                cx.notify();
            }),
            // De los vúmetros, el mezclador sólo muestra si hay señal; el nivel lo pinta `Shell`.
            cx.observe(&meters, |this: &mut Self, meters, cx| {
                let m = meters.read(cx);
                let live = (m.mic_live, m.system_live, m.mic_clipping);
                if live != this.live {
                    this.live = live;
                    this.notify_panel(DockPanel::Mixer, cx);
                }
            }),
        ];
        let docked = docked_panels(&main.read(cx).config.ui);
        let columns_subs = Self::watch_columns(&columns, cx);
        Self {
            main,
            columns,
            docked,
            slots: PanelSlots::default(),
            columns_subs,
            panels,
            setup,
            simple,
            meters,
            meter_slots,
            live: (false, false, false),
            scene_hints: false,
            hold: Hold::Idle,
            hold_hint: false,
            hold_task: None,
            #[cfg(test)]
            renders: 0,
            _subs,
        }
    }

    fn watch_columns(columns: &Entity<ResizableState>, cx: &mut Context<Self>) -> [Subscription; 2] {
        [
            cx.observe(columns, |_, _, cx| cx.notify()),
            // Recuerda los anchos al soltar un divisor.
            cx.subscribe(columns, |this: &mut Self, columns, _: &ResizablePanelEvent, cx| {
                let sizes: Vec<f32> = columns.read(cx).sizes().iter().map(|w| f32::from(*w).round()).collect();
                if sizes.len() != this.docked.len() || this.docked.contains(&DockPanel::Setup) {
                    return;
                }
                let docked = this.docked.clone();
                this.main.update(cx, |m, cx| {
                    let mut widths = m.config.ui.dock_columns.clone();
                    if widths.len() != COLUMNS.len() {
                        // Sin anchos guardados hacen falta los de todas.
                        if docked.len() != COLUMNS.len() {
                            return;
                        }
                        widths = sizes.clone();
                    }
                    for (panel, width) in docked.iter().zip(&sizes) {
                        widths[*panel as usize] = *width;
                    }
                    if m.config.ui.dock_columns != widths {
                        m.config.ui.dock_columns = widths;
                        m.settings_changed(cx);
                    }
                });
            }),
        ]
    }

    fn column_of(&self, panel: DockPanel) -> Entity<DockColumn> {
        match panel {
            DockPanel::Setup => self.setup.clone(),
            _ => self.panels[panel as usize].clone(),
        }
    }

    /// La columna `panel` muestra estado del propio panel (atajos, botón de emisión…).
    fn notify_panel(&self, panel: DockPanel, cx: &mut Context<Self>) {
        self.panels[panel as usize].update(cx, |_, cx| cx.notify());
    }

    /// Pulsar el botón de emisión: si se mantiene `HOLD_TO_TOGGLE`, la inicia o la detiene.
    fn press_stream(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hold = Hold::Pressed(cx.background_executor().now());
        self.hold_hint = false;
        self.hold_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HOLD_TO_TOGGLE).await;
            this.update_in(cx, |dock, window, cx| {
                if !matches!(dock.hold, Hold::Pressed(_)) {
                    return;
                }
                dock.hold = Hold::Idle;
                let main = dock.main.clone();
                in_main_window(&main, window, cx, |m, window, cx| m.toggle_stream(window, cx));
                dock.notify_panel(DockPanel::Controls, cx);
            })
            .ok();
        }));
        self.notify_panel(DockPanel::Controls, cx);
    }

    /// Soltar el botón (o salir de él) antes de tiempo: no hace nada, el relleno
    /// se vacía y debajo se recuerda que hay que mantenerlo pulsado.
    fn release_stream(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.hold, Hold::Pressed(_)) {
            return;
        }
        let now = cx.background_executor().now();
        self.hold = Hold::Releasing { from: self.hold.progress(now), at: now };
        self.hold_hint = true;
        self.hold_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HOLD_HINT).await;
            this.update(cx, |dock, cx| {
                dock.hold_hint = false;
                dock.notify_panel(DockPanel::Controls, cx);
            })
            .ok();
        }));
        self.notify_panel(DockPanel::Controls, cx);
    }

    fn set_scene_hints(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.scene_hints != show {
            self.scene_hints = show;
            self.notify_panel(DockPanel::Scenes, cx);
        }
    }

    /// Anchos con los que arrancan las columnas que se ven: los guardados,
    /// reajustados a la ventana actual (las fijas se respetan; las demás, en
    /// proporción).
    fn initial_widths(saved: &[f32], available: f32, docked: &[DockPanel]) -> Vec<Option<f32>> {
        let indices = || docked.iter().map(|panel| *panel as usize);
        if saved.len() != COLUMNS.len() || saved.iter().any(|w| !w.is_finite() || *w <= 0.) {
            return indices().map(|ix| COLUMNS[ix].default).collect();
        }
        let width = |ix: usize| saved[ix].clamp(COLUMNS[ix].min, COLUMNS[ix].max);
        let fixed: f32 = indices().filter(|&ix| COLUMNS[ix].fixed).map(width).sum();
        let flexible: f32 = indices().filter(|&ix| !COLUMNS[ix].fixed).map(width).sum();
        let scale = if flexible > 0. { ((available - fixed) / flexible).max(0.) } else { 1. };
        indices()
            .map(|ix| {
                let c = &COLUMNS[ix];
                Some(if c.fixed { width(ix) } else { (width(ix) * scale).max(c.min) })
            })
            .collect()
    }
}

/// Divisor (entre columnas o sobre el panel inferior): una línea fina en
/// reposo y una barra de acento al pasar por encima o arrastrar.
fn divider_handle() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| {
        let (length, opacity) = match handle.state() {
            ResizeHandleState::Idle => (0., 0.),
            ResizeHandleState::Hovered => (36., 0.55),
            ResizeHandleState::Pressed => (52., 0.85),
            ResizeHandleState::Dragging => (72., 1.),
        };
        // Vertical: el tirador cambia alturas, así que la línea es horizontal.
        let horizontal = handle.axis() == Axis::Vertical;
        let line = div().flex_none().flex().bg(cx.theme().border.opacity(0.6));
        let line = if horizontal { line.h(px(1.)).w_full().justify_center() } else { line.w(px(1.)).h_full().items_center() };
        Some(
            line.when(length > 0., |line| {
                let bar = div().flex_none().rounded_full().bg(palette::accent()).opacity(opacity);
                line.child(if horizontal {
                    bar.h(px(3.)).mt(px(-1.)).w(px(length))
                } else {
                    bar.w(px(3.)).ml(px(-1.)).h(px(length))
                })
            })
            .into_any_element(),
        )
    })
}

/// `stretch`: no queda ninguna columna flexible, así que las fijas llenan el hueco.
fn column(ix: usize, width: Option<f32>, stretch: bool, content: Div) -> ResizablePanel {
    let c = &COLUMNS[ix];
    let max = if stretch { f32::MAX } else { c.max };
    resizable_panel()
        .px(px(COLUMN_GAP / 2.))
        .size_range(px(c.min)..px(max))
        .when_some(width, |panel, w| panel.size(px(w)))
        .when(c.fixed && !stretch, |panel| panel.fixed())
        .child(content.flex_1())
}

/// Un panel con su cabecera. El título se arrastra para sacarlo a su propia
/// ventana; ahí, el botón lo devuelve. El selector de los tests usa siempre el
/// título en español.
fn panel(
    kind: DockPanel,
    main: &Entity<MainView>,
    actions: impl IntoElement,
    body: impl IntoElement,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (title, title_en) = kind.title();
    let floating = main.read(cx).config.ui.is_floating(kind);
    let (icon, tip) = if floating {
        (lucide("panel-bottom"), tr("Volver a la ventana principal", "Back to the main window"))
    } else {
        (Icon::default().path("midulive/picture-in-picture-2.svg"), tr("Abrir en su propia ventana", "Open in its own window"))
    };
    let toggle = Button::new(("float-panel", kind as usize)).ghost().xsmall().icon(icon).tooltip(tip).on_click(on(
        main,
        move |m, _: &ClickEvent, window, cx| {
            if m.config.ui.is_floating(kind) {
                return m.dock_panel(kind, cx);
            }
            // En escalera, para que varias seguidas no se tapen.
            let step = px(40. + 36. * (m.config.ui.floating.len() + 1) as f32);
            m.float_panel(kind, window.bounds().origin + point(step, step), cx);
        },
    ));
    v_flex()
        // El selector sólo existe para comprobar en los tests que ocupa toda su columna.
        .debug_selector(move || format!("panel-{title}"))
        .h_full()
        .min_w_0()
        .overflow_hidden()
        .child(
            h_flex()
                .flex_none()
                .h(px(28.))
                .pl_3()
                .pr_1()
                .justify_between()
                // En su ventana, el título ya está en la barra.
                .child(div().flex_1().min_w_0().when(!floating, |el| {
                    el.child(
                        div()
                            .id(("panel-title", kind as usize))
                            .debug_selector(move || format!("panel-title-{title}"))
                            .w_full()
                            .truncate()
                            .cursor_grab()
                            .text_xs()
                            .font_family(super::HEADING_FONT)
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(tr(title, title_en).to_uppercase())
                            .on_drag(floating::PanelDrag(kind), |drag, _, _, cx| {
                                cx.stop_propagation();
                                cx.new(|_| *drag)
                            }),
                    )
                }))
                .child(
                    h_flex()
                        .flex_none()
                        .child(actions)
                        .child(div().debug_selector(move || format!("panel-float-{title}")).child(toggle)),
                ),
        )
        .child(div().flex_1().min_h_0().child(body))
}

fn tool(id: &'static str, icon: impl Into<Icon>, tip: &'static str) -> Button {
    Button::new(id).ghost().xsmall().icon(icon.into()).tooltip(tip)
}

/// Auriculares: escuchar esa entrada en el equipo, sin cambiar lo que se emite.
fn listen_button(main: &Entity<MainView>, id: &'static str, m: &MainView, input: fn(&MainView) -> std::sync::Arc<crate::engine::audio::AudioInput>) -> Div {
    let on_now = input(m).listened();
    let button = Button::new(id)
        .ghost()
        .xsmall()
        .icon(AppIcon::Headphones.icon())
        .when(on_now, |b| b.text_color(palette::ok()))
        .tooltip(if on_now {
            tr("Dejar de escucharlo", "Stop listening")
        } else {
            tr(
                "Escucharlo aquí: sólo lo oyes tú, aunque esté silenciado. Mejor con auriculares, para que no se acople",
                "Listen to it here: only you hear it, even while muted. Best with headphones, to avoid feedback",
            )
        })
        .on_click(on(main, move |m, _: &ClickEvent, _, cx| {
            let input = input(m);
            m.engine.mixer().set_listened(&input, !input.listened());
            cx.notify();
        }));
    div().debug_selector(move || id.into()).child(button)
}

/// Icono del set Lucide incluido en gpui-kit que no tiene variante en `IconName`.
fn lucide(name: &'static str) -> Icon {
    Icon::default().path(SharedString::from(format!("icons/{name}.svg")))
}

/// Opción de menú contextual que actúa sobre `MainView`.
fn menu_item(
    main: &WeakEntity<MainView>,
    label: &'static str,
    f: impl Fn(&mut MainView, &mut Window, &mut Context<MainView>) + 'static,
) -> PopupMenuItem {
    let main = main.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        if let Some(main) = main.upgrade() {
            in_main_window(&main, window, cx, &f);
        }
    })
}

fn scene_menu(menu: PopupMenu, main: &WeakEntity<MainView>, id: u64, can_paste: bool, can_delete: bool) -> PopupMenu {
    menu.item(menu_item(main, tr("Copiar escena", "Copy scene"), move |m, window, cx| m.copy_scene(id, window, cx)).action(Box::new(CopyItem)))
        .item(
            menu_item(main, tr("Pegar", "Paste"), move |m, _, cx| {
                m.focus_scene(id, cx);
                m.paste(cx);
            })
            .action(Box::new(PasteItem))
            .disabled(!can_paste),
        )
        .item(menu_item(main, tr("Duplicar", "Duplicate"), move |m, _, cx| {
            m.focus_scene(id, cx);
            m.duplicate_scene(cx);
        }))
        .separator()
        .item(menu_item(main, tr("Renombrar…", "Rename…"), move |m, window, cx| {
            m.focus_scene(id, cx);
            dialogs::rename_scene(m, window, cx);
        }))
        .item(
            menu_item(main, tr("Eliminar", "Delete"), move |m, _, cx| {
                m.focus_scene(id, cx);
                m.delete_scene(cx);
            })
            .disabled(!can_delete),
        )
}

fn source_menu(menu: PopupMenu, main: &WeakEntity<MainView>, id: u64, can_paste: bool, on_canvases: Option<(bool, bool)>) -> PopupMenu {
    let show_on = |label, canvas, shown: bool| {
        menu_item(main, label, move |m, _, cx| {
            if let Some(source) = m.source_mut(id) {
                source.set_visible(canvas, !shown);
                m.scene_changed(cx);
            }
        })
        .checked(shown)
    };
    menu.item(menu_item(main, tr("Copiar fuente", "Copy source"), move |m, window, cx| m.copy_source(id, window, cx)).action(Box::new(CopyItem)))
        .item(menu_item(main, tr("Pegar", "Paste"), |m, _, cx| m.paste(cx)).action(Box::new(PasteItem)).disabled(!can_paste))
        .separator()
        .item(menu_item(main, tr("Propiedades…", "Properties…"), move |m, window, cx| {
            m.focus_source(id, cx);
            dialogs::edit_source(m, id, window, cx);
        }))
        .when_some(on_canvases, |menu, (horizontal, vertical)| {
            menu.separator()
                .item(show_on(tr("Se ve en horizontal", "Shown in horizontal"), Canvas::Main, horizontal))
                .item(show_on(tr("Se ve en vertical", "Shown in vertical"), Canvas::Vertical, vertical))
                .separator()
        })
        .item(
            menu_item(main, tr("Eliminar", "Delete"), move |m, _, cx| {
                m.focus_source(id, cx);
                m.delete_selected(cx);
            })
            .action(Box::new(DeleteSelected)),
        )
}

/// Problemas que conviene revisar antes de emitir (vacío: todo en orden).
pub fn preflight_problems(config: &Config, mic_live: bool, health: &[(u64, FrameHealth)]) -> Vec<String> {
    let mut problems = Vec::new();
    let audio = &config.audio;
    if audio.mic_enabled && audio.mic_muted {
        problems.push(tr("El micrófono está silenciado.", "The microphone is muted.").to_string());
    } else if audio.mic_enabled && !mic_live {
        problems.push(
            tr(
                "El micrófono no recibe señal: revisa que esté conectado y que NEXARA LIVE tenga permiso.",
                "The microphone has no signal: check that it's connected and that NEXARA LIVE has permission.",
            )
            .into(),
        );
    }
    let scene = config.active_scene();
    for (id, state) in health {
        let Some(source) = scene.sources.iter().find(|s| s.id == *id) else { continue };
        match state {
            FrameHealth::Missing => problems.push(trf!(
                "«{}» no muestra imagen: revisa el permiso, el dispositivo o la ventana capturada.",
                "“{}” shows no image: check the permission, the device or the captured window.",
                source.name
            )),
            FrameHealth::Black => problems.push(trf!("«{}» se ve en negro.", "“{}” is showing black.", source.name)),
            FrameHealth::Ok => {}
        }
    }
    for dest in config.destinations.iter().filter(|d| d.enabled) {
        if dest.key.trim().is_empty() {
            problems.push(trf!("{}: falta la clave de emisión.", "{}: stream key missing.", dest.name));
        } else if dest.server.trim().is_empty() {
            problems.push(trf!("{}: falta la URL del servidor.", "{}: server URL missing.", dest.name));
        } else if config.dest_canvas(dest) == Canvas::Main
            && config.output.encoder.is_hevc()
            && !dest.platform.supports_hevc()
            && !dest.uses_enhanced(config)
        {
            problems.push(trf!(
                "{} no admite HEVC: elige H.264 en Ajustes → Salida.",
                "{} doesn't support HEVC: choose H.264 in Settings → Output.",
                dest.name
            ));
        }
        if dest.test_mode() {
            problems.push(trf!(
                "{} está en modo prueba: no saldrás en directo ahí.",
                "{} is in test mode: you won't go live there.",
                dest.name
            ));
        }
    }
    problems
}

/// "1.234" (separador de miles español; en inglés, "1,234").
pub fn format_count(n: u64) -> String {
    let separator = if crate::i18n::is_english() { ',' } else { '.' };
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(separator);
        }
        out.push(c);
    }
    out
}

/// Cada cuenta atrás de todas las escenas y si se ve (visible en la escena activa).
fn countdowns_shown(config: &Config) -> HashMap<u64, bool> {
    config
        .scenes
        .iter()
        .flat_map(|scene| {
            let active = scene.id == config.active_scene;
            scene
                .sources
                .iter()
                .filter(|s| matches!(s.kind, SourceKind::Countdown(_)))
                .map(move |s| (s.id, active && s.visible))
        })
        .collect()
}

/// Lo que influye en el tamaño de la caja de una cuenta atrás (no los colores).
fn countdown_layout(c: &Countdown) -> (Vec<String>, CountdownStyle) {
    let mut style = c.style.clone();
    (style.rgb, style.bg_rgb, style.bg_opacity, style.bg_radius) = (0, 0, 0., 0.);
    if !style.background {
        style.bg_padding = 0.;
    }
    (c.layout_texts(), style)
}

fn relayout_countdown(source: &mut Source, before: &Countdown, after: &Countdown) -> bool {
    if countdown_layout(before) == countdown_layout(after) {
        return false;
    }
    let Some(new) = compositor::countdown_size(after) else { return false };
    // Escala actual de la caja respecto a su contenido: se conserva al cambiar el texto.
    let old = compositor::countdown_size(before).unwrap_or(new);
    let scale = (source.w / old.0.max(1.)).min(source.h / old.1.max(1.));
    let (w, h) = ((new.0 * scale).round().max(1.), (new.1 * scale).round().max(1.));
    let (cx, cy) = (source.x + source.w / 2., source.y + source.h / 2.);
    source.set_rect(((cx - w / 2.).round(), (cy - h / 2.).round(), w, h));
    true
}

fn widget_icon(kind: WidgetKind) -> Icon {
    match kind {
        WidgetKind::Wheel => AppIcon::RotateCcw.icon(),
        WidgetKind::Boss => AppIcon::Flame.icon(),
        WidgetKind::Leaders => AppIcon::Star.icon(),
        WidgetKind::Vote => AppIcon::BadgeCheck.icon(),
        WidgetKind::Credits => AppIcon::Clapperboard.icon(),
        WidgetKind::Captions => AppIcon::Type.icon(),
        WidgetKind::Reaction => AppIcon::Film.icon(),
        WidgetKind::Viewers => Icon::new(IconName::Eye),
    }
}

fn source_icon(kind: &SourceKind) -> Icon {
    match kind {
        SourceKind::Display { .. } => AppIcon::Monitor.icon(),
        SourceKind::Window { .. } => AppIcon::Window.icon(),
        SourceKind::Camera { .. } => AppIcon::Camera.icon(),
        SourceKind::Phone => AppIcon::Smartphone.icon(),
        SourceKind::Image { .. } => AppIcon::Image.icon(),
        SourceKind::Video { .. } => AppIcon::Film.icon(),
        SourceKind::Color { .. } => Icon::new(IconName::Palette),
        SourceKind::Text { .. } => AppIcon::Type.icon(),
        SourceKind::Countdown(_) => AppIcon::Timer.icon(),
        SourceKind::Chat(_) => AppIcon::MessageSquare.icon(),
        SourceKind::ChatFeed(_) => AppIcon::MessagesSquare.icon(),
        SourceKind::Browser(_) => lucide("globe"),
        SourceKind::TwitchAlerts(style) if style.everywhere => AppIcon::Sparkles.icon(),
        SourceKind::TwitchAlerts(_) => super::twitch_glyph(),
        SourceKind::NowPlaying(_) => Icon::default().path("midulive/music.svg"),
        SourceKind::Goal(_) => AppIcon::Target.icon(),
        SourceKind::Widget(style) => widget_icon(style.kind),
        SourceKind::Avatar(_) => AppIcon::Smile.icon(),
        SourceKind::Spout { .. } => AppIcon::Cast.icon(),
    }
}

impl Dock {
    fn scenes_panel(&self, m: &MainView, cx: &App) -> Div {
        let main = &self.main;
        let theme = cx.theme();
        let actions = h_flex()
            .gap_0p5()
            .child(tool("scene-add", IconName::Plus, tr("Nueva escena", "New scene")).on_click(on(main, |m, _: &ClickEvent, _, cx| m.add_scene(cx))))
            .child(tool("scene-dup", IconName::Copy, tr("Duplicar escena", "Duplicate scene")).on_click(on(main, |m, _: &ClickEvent, _, cx| m.duplicate_scene(cx))))
            .child(
                tool("scene-rename", AppIcon::Pencil.icon(), tr("Renombrar escena", "Rename scene"))
                    .on_click(on(main, |m, _: &ClickEvent, window, cx| dialogs::rename_scene(m, window, cx))),
            )
            .child(
                tool("scene-del", IconName::Delete, tr("Eliminar escena", "Delete scene"))
                    .disabled(m.config.scenes.len() <= 1)
                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.delete_scene(cx))),
            );
        let can_paste = m.has_clip();
        let can_delete = m.config.scenes.len() > 1;
        let rows = m.config.scenes.iter().enumerate().map(|(ix, scene)| {
            let active = scene.id == m.config.active_scene;
            let id = scene.id;
            h_flex()
                .id(("scene", ix))
                .h(px(30.))
                .px_2()
                .gap_2()
                .rounded(theme.radius)
                .cursor_pointer()
                .when(active, |el| el.bg(palette::row_selected()))
                .when(!active, |el| el.hover(|s| s.bg(palette::row_hover())))
                .on_click(on(main, move |m, _: &ClickEvent, _, cx| m.focus_scene(id, cx)))
                .on_mouse_down(MouseButton::Right, on(main, move |m, _: &MouseDownEvent, _, cx| m.focus_scene(id, cx)))
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(if active { palette::accent() } else { theme.border }),
                )
                .child(div().flex_1().min_w_0().truncate().text_sm().child(scene.name.clone()))
                .when(m.on_air.as_ref().is_some_and(|s| s.id == id), |el| {
                    el.child(div().flex_none().text_xs().text_color(palette::live()).child(tr("Al aire", "On air")))
                })
                .when(self.scene_hints && ix < 9, |el| {
                    el.child(div().text_xs().text_color(theme.muted_foreground).child(super::shortcut_label(false, &(ix + 1).to_string())))
                })
                .context_menu({
                    let weak = main.downgrade();
                    move |menu, _, _| scene_menu(menu, &weak, id, can_paste, can_delete)
                })
        });
        let list = v_flex().size_full().p_1().gap_0p5().overflow_y_scrollbar().children(rows);
        let body = div().id("scenes-list").size_full().child(list).context_menu({
            let weak = main.downgrade();
            move |menu, _, _| {
                menu.item(menu_item(&weak, tr("Nueva escena", "New scene"), |m, _, cx| m.add_scene(cx)))
                    .item(menu_item(&weak, tr("Pegar", "Paste"), |m, _, cx| m.paste(cx)).action(Box::new(PasteItem)).disabled(!can_paste))
            }
        });
        panel(DockPanel::Scenes, &self.main, actions, body, cx)
    }

    fn sources_panel(&self, m: &MainView, cx: &App) -> Div {
        let main = &self.main;
        let theme = cx.theme();
        let has_selection = m.selected.is_some();
        let weak = main.downgrade();
        let add = Button::new("source-add").ghost().xsmall().icon(IconName::Plus).tooltip(tr("Añadir fuente", "Add source")).dropdown_menu(
            move |menu, window, cx| {
                let item = |label: &'static str, icon: Icon, kind: dialogs::NewSource| {
                    let weak = weak.clone();
                    PopupMenuItem::new(label).icon(icon.mr_1()).on_click(move |_, window, cx| {
                        if let Some(main) = weak.upgrade() {
                            in_main_window(&main, window, cx, |m, window, cx| dialogs::add_source(m, kind, window, cx));
                        }
                    })
                };
                let song = item(tr("Canción que suena", "Song playing"), Icon::default().path("midulive/music.svg"), dialogs::NewSource::Song);
                menu.item(item(tr("Captura de pantalla", "Screen capture"), AppIcon::Monitor.icon(), dialogs::NewSource::Display))
                    .item(item(tr("Captura de ventana", "Window capture"), AppIcon::Window.icon(), dialogs::NewSource::Window))
                    .item(item(tr("Cámara", "Camera"), AppIcon::Camera.icon(), dialogs::NewSource::Camera))
                    .item(item(tr("Celular", "Phone"), AppIcon::Smartphone.icon(), dialogs::NewSource::Phone))
                    .separator()
                    .item(item(tr("Imagen", "Image"), AppIcon::Image.icon(), dialogs::NewSource::Image))
                    .item(item(tr("Vídeo", "Video"), AppIcon::Film.icon(), dialogs::NewSource::Video))
                    .item(item(tr("Texto", "Text"), AppIcon::Type.icon(), dialogs::NewSource::Text))
                    .item(item("Color", Icon::new(IconName::Palette), dialogs::NewSource::Color))
                    .item(item(tr("Cuenta atrás", "Countdown"), AppIcon::Timer.icon(), dialogs::NewSource::Countdown))
                    .item(item("Chat", AppIcon::MessagesSquare.icon(), dialogs::NewSource::ChatFeed))
                    .item(item(tr("Chat individual", "Chat message"), AppIcon::MessageSquare.icon(), dialogs::NewSource::Chat))
                    .item(item(tr("Alertas", "Alerts"), AppIcon::Sparkles.icon(), dialogs::NewSource::Alerts))
                    .when(cfg!(windows), |menu| {
                        menu.item(song).item(item(tr("Meta", "Goal"), AppIcon::Target.icon(), dialogs::NewSource::Goal))
                            .item(item("PNGtuber", AppIcon::Smile.icon(), dialogs::NewSource::Avatar))
                            .item(item(tr("Avatar por Spout2 (VTube Studio, VSeeFace…)", "Avatar via Spout2 (VTube Studio, VSeeFace…)"), AppIcon::Cast.icon(), dialogs::NewSource::Spout)).submenu_with_icon(
                            Some(AppIcon::Sparkles.icon().mr_1()),
                            tr("Animaciones", "Animations"),
                            window,
                            cx,
                            {
                                let weak = weak.clone();
                                move |menu, _, _| {
                                    WidgetKind::ALL.into_iter().fold(menu, |menu, kind| {
                                        let weak = weak.clone();
                                        menu.item(PopupMenuItem::new(kind.label()).icon(widget_icon(kind).mr_1()).on_click(move |_, window, cx| {
                                            if let Some(main) = weak.upgrade() {
                                                in_main_window(&main, window, cx, |m, window, cx| {
                                                    dialogs::add_source(m, dialogs::NewSource::Widget(kind), window, cx)
                                                });
                                            }
                                        }))
                                    })
                                }
                            },
                        )
                    })
                    .item(item(tr("Navegador (web)", "Browser (web)"), lucide("globe"), dialogs::NewSource::Browser))
            },
        );
        let actions = h_flex()
            .gap_0p5()
            .child(add)
            .child(
                tool("source-up", IconName::ArrowUp, tr("Traer adelante", "Bring forward"))
                    .disabled(!has_selection)
                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.reorder_selected(1, cx))),
            )
            .child(
                tool("source-down", IconName::ArrowDown, tr("Enviar atrás", "Send backward"))
                    .disabled(!has_selection)
                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.reorder_selected(-1, cx))),
            )
            .child(
                tool("source-props", IconName::Settings2, tr("Propiedades", "Properties"))
                    .disabled(!has_selection)
                    .on_click(on(main, |m, _: &ClickEvent, window, cx| {
                        if let Some(id) = m.selected {
                            dialogs::edit_source(m, id, window, cx);
                        }
                    })),
            )
            .child(
                tool("source-del", IconName::Delete, tr("Eliminar fuente (⌫)", "Delete source (⌫)"))
                    .disabled(!has_selection)
                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.delete_selected(cx))),
            );
        let can_paste = matches!(m.clipboard, Some(Clip::Source(_)));
        // La lista muestra primero la fuente que queda delante.
        let now = now_ms();
        let editing = m.editing_canvas();
        let rows = m.config.active_scene().sources.iter().rev().enumerate().map(|(ix, source)| {
            let id = source.id;
            let selected = m.selected == Some(id);
            let visible = source.layout(editing).visible;
            // Con los dos lienzos, dónde se ve: `(horizontal, vertical)`.
            let on_canvases = m.config.vertical.enabled.then(|| (source.visible, source.layout(Canvas::Vertical).visible));
            let shown = on_canvases.map_or(visible, |(main, vertical)| main || vertical);
            let dim = if visible { theme.foreground } else { theme.muted_foreground };
            let countdown = match &source.kind {
                SourceKind::Countdown(c) => Some((c.is_running(now), c.state == CountdownState::Stopped)),
                _ => None,
            };
            let dragged = DraggedSource { id, row: ix, name: source.name.clone().into(), icon: source_icon(&source.kind) };
            h_flex()
                .id(("source", ix))
                .debug_selector(move || format!("source-row-{ix}"))
                .h(px(30.))
                .pl_2()
                .pr_1()
                // El hueco de la raya que marca dónde caerá una fuente arrastrada.
                .py(px(2.))
                .gap_2()
                .rounded(theme.radius)
                .cursor_pointer()
                .when(selected, |el| el.bg(palette::row_selected()))
                .when(!selected, |el| el.hover(|s| s.bg(palette::row_hover())))
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                // Raya arriba si sube (queda delante) y abajo si baja.
                .drag_over::<DraggedSource>(move |style, dragged, _, _| match dragged.row.cmp(&ix) {
                    std::cmp::Ordering::Greater => style.border_t_2().pt_0().border_color(palette::accent()),
                    std::cmp::Ordering::Less => style.border_b_2().pb_0().border_color(palette::accent()),
                    std::cmp::Ordering::Equal => style,
                })
                .on_drop(on(main, move |m, dragged: &DraggedSource, _, cx| m.drop_source(dragged.id, id, cx)))
                .on_click(on(main, move |m, ev: &ClickEvent, window, cx| {
                    m.focus_source(id, cx);
                    if ev.click_count() >= 2 {
                        dialogs::edit_source(m, id, window, cx);
                    }
                }))
                .on_mouse_down(MouseButton::Right, on(main, move |m, _: &MouseDownEvent, _, cx| m.focus_source(id, cx)))
                .child(source_icon(&source.kind).small().text_color(theme.muted_foreground))
                .child(div().flex_1().min_w_0().truncate().text_sm().text_color(dim).child(source.name.clone()))
                .when(source.kind == SourceKind::Phone, |el| {
                    let state = super::phone_camera::label(m.engine.phone(), cx);
                    el.child(state.flex_none().debug_selector(move || format!("source-state-{ix}")))
                })
                .when_some(countdown, |el, (running, stopped)| {
                    el.child(
                        Button::new(("source-timer", ix))
                            .ghost()
                            .xsmall()
                            .icon(if running { AppIcon::Pause.icon() } else { AppIcon::Play.icon() })
                            .tooltip(if running { tr("Pausar cuenta atrás", "Pause countdown") } else { tr("Iniciar cuenta atrás", "Start countdown") })
                            .on_click(on(main, move |m, _: &ClickEvent, _, cx| m.countdown_toggle(id, cx))),
                    )
                    // Siempre presente (deshabilitado si está parada) para que los
                    // botones de la fila no se desplacen al pulsar play.
                    .child(
                        Button::new(("source-timer-reset", ix))
                            .ghost()
                            .xsmall()
                            .icon(AppIcon::RotateCcw.icon())
                            .tooltip(tr("Reiniciar cuenta atrás", "Reset countdown"))
                            .disabled(stopped)
                            .on_click(on(main, move |m, _: &ClickEvent, _, cx| m.countdown_reset(id, cx))),
                    )
                })
                .child(
                    Button::new(("source-lock", ix))
                        .ghost()
                        .xsmall()
                        .icon(if source.locked { AppIcon::Lock.icon() } else { AppIcon::Unlock.icon() })
                        .tooltip(if source.locked { tr("Desbloquear", "Unlock") } else { tr("Bloquear posición", "Lock position") })
                        .on_click(on(main, move |m, _: &ClickEvent, _, cx| {
                            if let Some(s) = m.source_mut(id) {
                                s.locked = !s.locked;
                                m.scene_changed(cx);
                            }
                        })),
                )
                .child(
                    Button::new(("source-eye", ix))
                        .ghost()
                        .xsmall()
                        .icon(if shown { IconName::Eye } else { IconName::EyeOff })
                        .tooltip(match on_canvases {
                            Some((true, false)) => tr("Ocultar (solo se ve en horizontal)", "Hide (only shown in horizontal)"),
                            Some((false, true)) => tr("Ocultar (solo se ve en vertical)", "Hide (only shown in vertical)"),
                            _ if shown => tr("Ocultar", "Hide"),
                            _ => tr("Mostrar", "Show"),
                        })
                        .on_click(on(main, move |m, _: &ClickEvent, _, cx| m.toggle_source(id, cx))),
                )
                .context_menu({
                    let weak = main.downgrade();
                    move |menu, _, _| source_menu(menu, &weak, id, can_paste, on_canvases)
                })
        });
        let list = v_flex().size_full().p_1().gap_0p5().overflow_y_scrollbar().children(rows);
        let body = div().id("sources-list").size_full().child(list).context_menu({
            let weak = main.downgrade();
            move |menu, _, _| menu.item(menu_item(&weak, tr("Pegar", "Paste"), |m, _, cx| m.paste(cx)).action(Box::new(PasteItem)).disabled(!can_paste))
        });
        panel(DockPanel::Sources, &self.main, actions, body, cx)
    }

    /// Tramos de la escala de color de `meters::segments` hasta `db`, con opacidad `alpha`.
    fn meter_scale(db: f32, alpha: f32) -> Div {
        let segments = meters::segments(db);
        let last = segments.len().saturating_sub(1);
        h_flex().size_full().children(segments.into_iter().enumerate().map(|(i, (width, from, to))| {
            let (from, to) = (from.opacity(alpha), to.opacity(alpha));
            let fill: Background = if from == to {
                from.into()
            } else {
                linear_gradient(90., linear_color_stop(from, 0.), linear_color_stop(to, 1.))
            };
            div()
                .h_full()
                .w(relative(width))
                .flex_none()
                .when(i == 0, |d| d.rounded_l_full())
                .when(i == last, |d| d.rounded_r_full())
                .bg(fill)
        }))
    }

    /// Par de barras L/R (huecos `slot` y `slot + 1` de `meter_slots`). Activas,
    /// el fondo deja ver tenue la escala de color (verde → amarillo → rojo según
    /// la zona de dB) y el nivel la pinta entera encima; desactivadas o en
    /// silencio, en gris. Aquí sólo se pinta la pista, que no cambia: el nivel
    /// lo pinta `paint_meter_levels` en la posición que se anota aquí.
    fn meter(&self, slot: usize, active: bool, cx: &App) -> Div {
        let theme = cx.theme();
        let bar = |slot: usize| {
            let slots = self.meter_slots.clone();
            let track = div().relative().h(px(4.)).w_full().rounded_full().bg(theme.muted).overflow_hidden();
            track.when(active, |track| track.child(Self::meter_scale(0., 0.2))).child(
                canvas(
                    move |bounds, window, _| {
                        slots.borrow_mut()[slot] = Some((bounds, window.content_mask().bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
        };
        v_flex().gap(px(3.)).child(bar(slot)).child(bar(slot + 1))
    }

    /// Selector del micrófono del mezclador. Los dispositivos se vuelven a listar al
    /// abrirlo, así aparece lo que se acabe de enchufar.
    fn mic_device_menu(&self, m: &MainView) -> impl IntoElement {
        let current = m.config.audio.mic_device.clone();
        let label = settings::mic_choices(&m.mics, m.default_mic.as_ref(), &current)
            .into_iter()
            .find(|(_, id)| *id == current)
            .map(|(label, _)| label)
            .unwrap_or_default();
        let weak = self.main.downgrade();
        Button::new("mixer-mic-device")
            .ghost()
            .xsmall()
            .max_w_full()
            .icon(IconName::Mic)
            .label(label)
            .dropdown_caret(true)
            .tooltip(tr("Dispositivo de entrada", "Input device"))
            .dropdown_menu(move |mut menu, _, cx| {
                // Usa la caché refrescada cada segundo en segundo plano para no bloquear
                // el hilo de la UI en CoreAudio al abrir el menú.
                let (mics, default, current) = weak
                    .read_with(cx, |m, _| (m.mics.clone(), m.default_mic.clone(), m.config.audio.mic_device.clone()))
                    .unwrap_or_default();
                for (label, id) in settings::mic_choices(&mics, default.as_ref(), &current) {
                    let weak = weak.clone();
                    let checked = id == current;
                    menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(move |_, _, cx| {
                        weak.update(cx, |m, cx| {
                            m.config.audio.mic_device = id.clone();
                            m.audio_changed(cx);
                        })
                        .ok();
                    }));
                }
                menu
            })
    }

    fn setup_panel(&self, m: &MainView, cx: &App) -> Div {
        let main = &self.main;
        let refresh = tool("simple-refresh", lucide("refresh-cw"), tr("Volver a buscar dispositivos", "Look for devices again"))
            .on_click(on(main, |m, _: &ClickEvent, _, cx| m.refresh_devices(cx)));
        let audio = &m.config.audio;
        let meter = self.meter(0, audio.mic_enabled && !audio.mic_muted, cx).into_any_element();
        let body = simple::setup_body(main, m, self.mic_device_menu(m).into_any_element(), meter, cx);
        panel(DockPanel::Setup, &self.main, refresh, body, cx)
    }

    fn mixer_panel(&self, m: &MainView, cx: &App) -> Div {
        let main = &self.main;
        let theme = cx.theme();
        let audio = &m.config.audio;
        let meters = self.meters.read(cx);
        let channel = |id: &'static str,
                       name: &'static str,
                       source: AnyElement,
                       enabled: bool,
                       muted: bool,
                       volume: f32,
                       live: bool,
                       clipping: bool,
                       slot: usize,
                       slider: &Entity<SliderState>,
                       icons: (Icon, Icon),
                       listen: Option<Div>,
                       toggle: fn(&mut MainView),
                       enable: fn(&mut MainView)| {
            let db = if volume <= 0.001 { "-∞ dB".to_string() } else { format!("{:+.1} dB", 20. * volume.log10()) };
            let state = if !enabled {
                tr("desactivado", "disabled")
            } else if live {
                ""
            } else {
                tr("sin señal", "no signal")
            };
            // Lo que llega recortado del dispositivo no se puede reparar aquí.
            let clipping = enabled && live && clipping;
            v_flex()
                .gap_1p5()
                .px_3()
                .py_2()
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().text_sm().child(name))
                                .child(div().text_xs().text_color(theme.muted_foreground).child(state))
                                .when(clipping, |el| {
                                    el.child(
                                        div()
                                            .id((id, 2usize))
                                            .text_xs()
                                            .text_color(palette::live())
                                            .child(tr("satura", "clipping"))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(tr(
                                                    "La señal ya llega recortada del micrófono o de la interfaz. \
                                                     Baja su ganancia de entrada (o el volumen de entrada en \
                                                     Ajustes del Sistema → Sonido) hasta que deje de aparecer.",
                                                    "The signal is already clipped when it leaves the microphone \
                                                     or the interface. Lower its input gain (or the input volume \
                                                     in System Settings → Sound) until this goes away.",
                                                ))
                                                .build(window, cx)
                                            }),
                                    )
                                }),
                        )
                        .when(!enabled, |el| {
                            el.child(Button::new((id, 1usize)).xsmall().outline().label(tr("Activar", "Enable")).on_click(on(
                                main,
                                move |m, _: &ClickEvent, _, cx| {
                                    enable(m);
                                    m.audio_changed(cx);
                                },
                            )))
                        })
                        .when(enabled, |el| el.child(div().text_xs().text_color(theme.muted_foreground).child(db))),
                )
                .child(source)
                .child(self.meter(slot, enabled && !muted, cx))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new(id)
                                .ghost()
                                .xsmall()
                                .icon(if muted { icons.1 } else { icons.0 })
                                .when(muted, |b| b.text_color(palette::live()))
                                .tooltip(if muted { tr("Activar sonido", "Unmute") } else { tr("Silenciar", "Mute") })
                                .on_click(on(main, move |m, _: &ClickEvent, _, cx| {
                                    toggle(m);
                                    m.audio_changed(cx);
                                })),
                        )
                        .children(listen)
                        .child(div().flex_1().child(Slider::new(slider).disabled(!enabled))),
                )
        };
        let body = v_flex()
            .size_full()
            .overflow_y_scrollbar()
            .child(channel(
                "mute-mic",
                tr("Micrófono", "Microphone"),
                // El selector sólo existe para localizar el desplegable en los tests de clic.
                h_flex().min_w_0().debug_selector(|| "mixer-mic-device".into()).child(self.mic_device_menu(m)).into_any_element(),
                audio.mic_enabled,
                audio.mic_muted,
                audio.mic_volume,
                meters.mic_live,
                meters.mic_clipping,
                0,
                &m.mic_slider,
                (Icon::new(IconName::Mic), AppIcon::MicOff.icon()),
                audio.mic_enabled.then(|| listen_button(main, "listen-mic", m, |m| m.engine.mixer().mic.clone())),
                |m| m.config.audio.mic_muted = !m.config.audio.mic_muted,
                |m| m.config.audio.mic_enabled = true,
            ))
            .child(div().h(px(1.)).mx_3().bg(theme.border))
            .child(channel(
                "mute-system",
                tr("Audio del sistema", "System audio"),
                // No hay dispositivo que elegir: se captura la mezcla de todo el Mac.
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(if cfg!(windows) {
                        tr(
                            "Todo lo que suena en el equipo (excepto NEXARA LIVE)",
                            "Everything playing on this PC (except NEXARA LIVE)",
                        )
                    } else {
                        tr(
                            "Todo lo que suena en el Mac (excepto NEXARA LIVE)",
                            "Everything playing on the Mac (except NEXARA LIVE)",
                        )
                    })
                    .into_any_element(),
                audio.system_enabled,
                audio.system_muted,
                audio.system_volume,
                meters.system_live,
                false,
                2,
                &m.system_slider,
                (AppIcon::Volume.icon(), AppIcon::VolumeOff.icon()),
                // Lo del equipo ya se oye.
                None,
                |m| m.config.audio.system_muted = !m.config.audio.system_muted,
                |m| m.config.audio.system_enabled = true,
            ))
            .children(self.program_rows(m, cx))
            .children(self.phone_row(m, cx))
            .child(div().h(px(1.)).mx_3().bg(theme.border))
            .child(
                v_flex()
                    .gap_1p5()
                    .px_3()
                    .py_2()
                    .child(div().text_xs().text_color(theme.muted_foreground).child(tr("Salida (máster)", "Output (master)")))
                    .child(self.meter(4, true, cx)),
            );
        let add = tool("mixer-add", IconName::Plus, if audio.system_enabled {
            tr("Agregar un programa con su propio volumen", "Add a program with its own volume")
        } else {
            tr("Activa el audio del sistema para agregar programas", "Turn on system audio to add programs")
        })
        .disabled(!audio.system_enabled)
        .dropdown_menu(settings::app_menu(main.downgrade(), audio.app_volumes.clone()));
        let add = div().debug_selector(|| "mixer-add".into()).child(add);
        panel(DockPanel::Mixer, &self.main, add, body, cx)
    }

    /// El sonido del celular, si está en alguna escena.
    fn phone_row(&self, m: &MainView, cx: &App) -> Option<Div> {
        let (main, theme) = (&self.main, cx.theme());
        let sound = &m.config.phone_camera;
        m.has_phone().then(|| {
            let volume = if sound.volume <= 0.001 { "-∞ dB".to_string() } else { format!("{:+.1} dB", 20. * sound.volume.log10()) };
            let muted = sound.muted;
            v_flex().debug_selector(|| "mixer-phone".into()).child(div().h(px(1.)).mx_3().bg(theme.border)).child(
                v_flex()
                    .gap_1p5()
                    .px_3()
                    .py_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().text_sm().child(tr("Celular", "Phone")))
                            .child(super::phone_camera::label(m.engine.phone(), cx).flex_1().min_w_0().truncate())
                            .child(div().text_xs().text_color(theme.muted_foreground).child(volume)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("mute-phone")
                                    .ghost()
                                    .xsmall()
                                    .icon(if muted { AppIcon::VolumeOff.icon() } else { AppIcon::Volume.icon() })
                                    .when(muted, |b| b.text_color(palette::live()))
                                    .tooltip(if muted { tr("Activar sonido", "Unmute") } else { tr("Silenciar", "Mute") })
                                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.mute_phone(!m.config.phone_camera.muted, cx))),
                            )
                            .child({
                                let clean = m.config.phone_camera.clean;
                                let button = Button::new("clean-phone")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::default().path("midulive/audio-lines.svg"))
                                    .when(clean, |b| b.text_color(palette::ok()))
                                    .tooltip(if clean {
                                        tr(
                                            "Filtro de voz activado: quita el ruido de fondo e iguala el volumen. Pulsa para oír el sonido tal cual",
                                            "Voice filter on: removes background noise and evens out the volume. Click to hear the raw sound",
                                        )
                                    } else {
                                        tr(
                                            "Filtro de voz desactivado. Pulsa para quitar el ruido de fondo e igualar el volumen",
                                            "Voice filter off. Click to remove background noise and even out the volume",
                                        )
                                    })
                                    .on_click(on(main, |m, _: &ClickEvent, _, cx| {
                                        m.config.phone_camera.clean = !m.config.phone_camera.clean;
                                        m.phone_sound_changed(cx);
                                    }));
                                div().debug_selector(|| "clean-phone".into()).child(button)
                            })
                            .child(listen_button(main, "listen-phone", m, |m| m.engine.phone().audio.clone()))
                            .child(div().flex_1().child(Slider::new(&m.phone_slider))),
                    ),
            )
        })
    }

    /// Los programas con su propio volumen, debajo del audio del sistema.
    fn program_rows(&self, m: &MainView, cx: &App) -> Vec<Div> {
        let main = &self.main;
        let muted_color = cx.theme().muted_foreground;
        let on_air = m.config.audio.system_enabled;
        m.config
            .audio
            .app_volumes
            .iter()
            .zip(&m.app_sliders)
            .enumerate()
            .map(|(ix, (v, (_, slider, _)))| {
                let volume = if v.volume <= 0.001 { "-∞ dB".to_string() } else { format!("{:+.1} dB", 20. * v.volume.log10()) };
                let (mute, remove) = (v.app.clone(), v.app.clone());
                v_flex()
                    .debug_selector(move || format!("mixer-app-{ix}"))
                    .gap_1()
                    .pl_6()
                    .pr_3()
                    .pb_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(settings::app_name(&v.app)))
                            .child(div().text_xs().text_color(muted_color).child(volume))
                            .child(
                                Button::new(("mixer-app-remove", ix))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .tooltip(tr("Quitar: vuelve a sonar como los demás", "Remove: it sounds like the rest again"))
                                    .on_click(on(main, move |m, _: &ClickEvent, _, cx| m.set_app_volume(&remove, None, cx))),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new(("mixer-app-mute", ix))
                                    .ghost()
                                    .xsmall()
                                    .icon(if v.muted { AppIcon::VolumeOff.icon() } else { AppIcon::Volume.icon() })
                                    .when(v.muted, |b| b.text_color(palette::live()))
                                    .tooltip(if v.muted { tr("Activar sonido", "Unmute") } else { tr("Silenciar en el directo", "Mute on stream") })
                                    .on_click(on(main, move |m, _: &ClickEvent, _, cx| m.toggle_app_mute(&mute, cx))),
                            )
                            .child(div().flex_1().child(Slider::new(slider).disabled(!on_air))),
                    )
            })
            .collect()
    }

    fn destination_row(&self, ix: usize, dest: &Destination, m: &MainView, cx: &App) -> Stateful<Div> {
        let main = &self.main;
        let theme = cx.theme();
        let id = dest.id;
        let stat = m.dest_stats(id);
        // Una señal vertical sigue siéndolo aunque el lienzo esté apagado (se enciende con ella).
        let canvas = if dest.needs_vertical() { Canvas::Vertical } else { m.config.dest_canvas(dest) };
        // Twitch con Enhanced Broadcasting lleva sus propios codificadores.
        let enhanced = dest.uses_enhanced(&m.config);
        let enhanced_state = if enhanced && m.stats.streaming { m.stats.enhanced.clone() } else { None };
        let hevc_unsupported = !enhanced
            && canvas == Canvas::Main
            && m.config.output.encoder.is_hevc()
            && !dest.platform.supports_hevc();
        let over_bitrate = !enhanced && m.config.feed_bitrate(m.config.dest_feed(dest)) > dest.platform.max_bitrate_kbps();
        let (status, status_color, detail): (String, Hsla, Option<String>) = match stat.and_then(|s| Some((s, s.state.clone()?))) {
            Some((s, DestState::Live)) => {
                let dropped = if s.dropped_frames > 0 {
                    trf!(" · {} perdidos", " · {} dropped", s.dropped_frames)
                } else {
                    String::new()
                };
                // En modo prueba Twitch recibe la emisión pero no la publica.
                let on_air =
                    if dest.test_mode() { tr("Prueba (no público)", "Test (not public)") } else { tr("En vivo", "Live") };
                let live = format!("{on_air} · {} kbps{dropped}", s.kbps);
                match enhanced_state {
                    Some(EnhancedState::Active { summary, warning }) => (
                        format!("{on_air} · Enhanced · {} kbps{dropped}", s.kbps),
                        palette::ok(),
                        Some(match warning {
                            Some(w) => format!("Enhanced Broadcasting: {summary}\n{w}"),
                            None => format!("Enhanced Broadcasting: {summary}"),
                        }),
                    ),
                    Some(EnhancedState::Fallback(reason)) => (
                        live,
                        palette::warn(),
                        Some(trf!(
                            "Enhanced Broadcasting no disponible ({reason}). Twitch recibe la emisión normal.",
                            "Enhanced Broadcasting unavailable ({reason}). Twitch gets the regular stream."
                        )),
                    ),
                    _ => (live, palette::ok(), None),
                }
            }
            Some((_, DestState::Connecting)) if enhanced_state == Some(EnhancedState::Preparing) => {
                (tr("Pidiendo calidades a Twitch…", "Asking Twitch for qualities…").into(), palette::warn(), None)
            }
            Some((_, DestState::Connecting)) => (tr("Conectando…", "Connecting…").into(), palette::warn(), None),
            Some((_, DestState::Reconnecting { attempt, error })) => (
                trf!("Reconectando (intento {attempt})", "Reconnecting (attempt {attempt})"),
                palette::warn(),
                Some(error),
            ),
            Some((_, DestState::Failed(error))) => ("Error".into(), palette::live(), Some(error)),
            Some((_, DestState::Stopped)) => (tr("Detenido", "Stopped").into(), theme.muted_foreground, None),
            None if !dest.is_configured() => {
                (tr("Falta la clave de emisión", "Stream key missing").into(), theme.muted_foreground, None)
            }
            None if hevc_unsupported && dest.enabled => {
                (tr("No admite HEVC: usa H.264", "No HEVC support: use H.264").into(), palette::warn(), None)
            }
            None if over_bitrate && dest.enabled => (
                trf!(
                    "Listo · el directo irá a {} kbps",
                    "Ready · will stream at {} kbps",
                    m.config.stream_bitrate(m.config.dest_feed(dest))
                ),
                palette::warn(),
                None,
            ),
            None if dest.test_mode() && dest.enabled => {
                (tr("Listo · modo prueba", "Ready · test mode").into(), palette::warn(), None)
            }
            None if enhanced && dest.enabled => (
                tr("Listo · Enhanced Broadcasting", "Ready · Enhanced Broadcasting").into(),
                theme.muted_foreground,
                None,
            ),
            None => (
                if dest.enabled { tr("Listo", "Ready") } else { tr("Desactivado", "Disabled") }.into(),
                theme.muted_foreground,
                None,
            ),
        };
        h_flex()
            .id(("dest", ix))
            .h(px(36.))
            .flex_none()
            .px_2()
            .gap_2()
            .rounded(theme.radius)
            .hover(|s| s.bg(palette::row_hover()))
            .when_some(detail, |el, detail| {
                el.tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    // Desactivado: logo y textos atenuados; el interruptor queda nítido.
                    .when(!dest.enabled, |el| el.opacity(0.4))
                    .child(super::platform_logo(dest.platform, theme.muted_foreground))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .min_w_0()
                                    .child(div().text_sm().truncate().child(dest.name.clone()))
                                    .when(canvas == Canvas::Vertical || (m.config.vertical.enabled && enhanced && dest.both_canvases()), |el| {
                                        el.child(
                                            div()
                                                .flex_none()
                                                .px_1()
                                                .rounded(px(4.))
                                                .bg(palette::accent().opacity(0.18))
                                                .text_color(palette::accent())
                                                .text_xs()
                                                .child(if canvas == Canvas::Vertical { "Vertical" } else { "+ Vertical" }),
                                        )
                                    }),
                            )
                            .child(div().text_xs().truncate().text_color(status_color).child(status)),
                    ),
            )
            .child(
                Switch::new(("dest-switch", ix))
                    .small()
                    .checked(dest.enabled)
                    .on_change(on(main, move |m, on: &bool, window, cx| m.set_destination_enabled(id, *on, window, cx))),
            )
    }

    fn destinations_panel(&self, m: &MainView, cx: &App) -> Div {
        let main = &self.main;
        let actions = h_flex()
            .child(
                tool("dest-pages", lucide("globe"), tr("Abrir las páginas de los destinos activos", "Open the pages of the active destinations"))
                    .disabled(m.live_pages(cx).is_empty())
                    .on_click(on(main, |m, _: &ClickEvent, window, cx| m.open_live_pages(window, cx))),
            )
            .child(
                tool("dest-config", IconName::Settings2, tr("Configurar destinos", "Set up destinations"))
                    .on_click(on(main, |m, _: &ClickEvent, window, cx| settings::open(m, window, cx))),
            );
        // Los que tienen su clave, arriba: los demás pueden quedar fuera de la vista. No por
        // encendidos: la fila se movería bajo el ratón al pulsar su interruptor.
        let mut rows: Vec<_> = m.config.destinations.iter().enumerate().collect();
        rows.sort_by_key(|(_, d)| !d.is_configured());
        let rows: Vec<_> = rows.into_iter().map(|(ix, d)| self.destination_row(ix, d, m, cx)).collect();
        panel(DockPanel::Destinations, &self.main, actions, v_flex().size_full().p_1().overflow_y_scrollbar().children(rows), cx)
    }

    fn activity_panel(&self, m: &MainView, cx: &App) -> Div {
        let activity = m.activity.read(cx);
        let actions = tool("activity-clear", IconName::Delete, tr("Vaciar la actividad", "Clear activity"))
            .disabled(activity.is_empty())
            .on_click(on(&self.main, |m, _: &ClickEvent, _, cx| m.activity.update(cx, |a, cx| a.clear(cx))));
        panel(DockPanel::Activity, &self.main, actions, activity::body(activity, m.has_chat_accounts() || m.tips.read(cx).is_set() || m.donations.read(cx).is_set(), cx), cx)
    }

    /// `hold`: fracción rellena del botón de emisión, que se mantiene pulsado.
    fn controls_panel(&self, m: &MainView, hold: f32, dock: WeakEntity<Dock>, cx: &App) -> Div {
        let main = &self.main;
        let theme = cx.theme();
        let streaming = m.stats.streaming;
        let recording = m.stats.recording;
        let active = m.config.destinations.iter().filter(|d| d.enabled && d.is_configured()).count();
        let stream = hold_button(
            "toggle-stream",
            if streaming { Icon::new(IconName::Square) } else { AppIcon::Radio.icon() },
            if streaming { tr("Detener transmisión", "Stop streaming") } else { tr("Iniciar transmisión", "Start streaming") },
            if streaming { palette::live() } else { palette::accent() },
            // Sin transmitir, el degradado de la marca.
            (!streaming).then(palette::brand_green),
            hold,
            dock,
        );
        // Parar una grabación no necesita confirmación: se detiene al hacer clic.
        let record = Button::new("toggle-record")
            .w_full()
            .icon(if recording { Icon::new(IconName::Square) } else { AppIcon::Record.icon() })
            .label(if recording { tr("Detener grabación", "Stop recording") } else { tr("Iniciar grabación", "Start recording") })
            .map(|b| if recording { b.danger() } else { b.outline() })
            .on_click(on(main, |m, _: &ClickEvent, window, cx| m.toggle_record(window, cx)));
        let simple = m.config.ui.simple;
        let summary = if simple { simple::cost_label(&simple::cost(&m.config)) } else { format!(
            "{} · {} kbps{} · AAC {} kbps",
            if m.config.output.encoder.is_hevc() { "HEVC" } else { "H.264" },
            m.config.output.video_bitrate_kbps,
            if m.config.output.youtube_separate {
                format!(" · YouTube {}p {} kbps", m.config.youtube_size().1, m.config.output.youtube_bitrate_kbps)
            } else {
                String::new()
            },
            m.config.output.audio_bitrate_kbps
        ) };
        let transition = m.config.transition;
        let transition_label = match transition.kind {
            TransitionKind::Cut => transition.kind.label().to_string(),
            TransitionKind::Video => {
                let name = std::path::Path::new(&m.config.stinger.path).file_stem().map(|s| s.to_string_lossy().to_string());
                format!("{} · {}", transition.kind.label(), name.unwrap_or_else(|| tr("sin elegir", "not chosen").into()))
            }
            TransitionKind::Animation if m.config.animation.name.is_empty() => tr("Animación al azar", "Random animation").to_string(),
            TransitionKind::Animation => m.config.animation.name.clone(),
            kind => format!("{} · {} ms", kind.label(), transition.duration_ms),
        };
        let stinger = m.config.stinger.clone();
        let animation = m.config.animation.clone();
        let menu_main = main.clone();
        let weak = main.downgrade();
        let transition_menu = Button::new("transition")
            .ghost()
            .small()
            .w_full()
            .icon(AppIcon::Blend.icon())
            .label(transition_label)
            .dropdown_caret(true)
            .tooltip(tr("Transición al cambiar de escena", "Transition between scenes"))
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.label(tr("Transición", "Transition"));
                let pick = |main: &Entity<MainView>, window: &mut Window, cx: &mut App| {
                    in_main_window(main, window, cx, |m, window, cx| m.pick_stinger(window, cx));
                };
                for kind in TransitionKind::ALL {
                    let (weak, main) = (weak.clone(), menu_main.clone());
                    let unset = kind == TransitionKind::Video && !stinger.is_set();
                    let label = if unset { tr("Vídeo…", "Video…") } else { kind.label() };
                    menu = menu.item(PopupMenuItem::new(label).checked(kind == transition.kind).on_click(move |_, window, cx| {
                        if unset {
                            pick(&main, window, cx);
                        } else {
                            weak.update(cx, |m, cx| m.set_transition(Some(kind), None, cx)).ok();
                        }
                    }));
                }
                #[cfg(windows)]
                {
                    let names = crate::engine::animation::list();
                    let playing = transition.kind == TransitionKind::Animation;
                    if !names.is_empty() {
                        menu = menu.separator().label(tr("Animaciones", "Animations"));
                        let random = (names.len() > 1).then(|| (tr("Una al azar", "A random one").to_string(), String::new()));
                        for (label, name) in names.into_iter().map(|n| (n.clone(), n)).chain(random) {
                            let weak = weak.clone();
                            menu = menu.item(PopupMenuItem::new(label).checked(playing && name == animation.name).on_click(move |_, _, cx| {
                                weak.update(cx, |m, cx| m.set_animation(|a| a.name.clone_from(&name), cx)).ok();
                            }));
                        }
                    }
                    let main = menu_main.clone();
                    menu = menu.separator().item(PopupMenuItem::new(tr("Crear o personalizar…", "Create or customize…")).on_click(
                        move |_, window, cx| {
                            main.update(cx, |m, cx| settings::open_tab(m, settings::TRANSITIONS_TAB, window, cx));
                        },
                    ));
                    if playing {
                        let weak = weak.clone();
                        return menu.item(PopupMenuItem::new(tr("Con sonido", "With sound")).checked(animation.sound).on_click(
                            move |_, _, cx| {
                                weak.update(cx, |m, cx| m.set_animation(|a| a.sound = !a.sound, cx)).ok();
                            },
                        ));
                    }
                }
                if transition.kind == TransitionKind::Video && stinger.is_set() {
                    let main = menu_main.clone();
                    menu = menu
                        .separator()
                        .label(tr("Vídeo", "Video"))
                        .item(PopupMenuItem::new(tr("Elegir otro vídeo…", "Choose another video…")).on_click(move |_, window, cx| pick(&main, window, cx)));
                    let green = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tr("El fondo verde es transparente", "Green background is transparent"))
                            .checked(stinger.green)
                            .on_click(move |_, _, cx| {
                                green.update(cx, |m, cx| m.set_stinger(|s| s.green = !s.green, cx)).ok();
                            }),
                    );
                    menu = menu.separator().label(tr("La escena cambia al", "The scene changes at"));
                    for cut in STINGER_CUTS {
                        let weak = weak.clone();
                        menu = menu.item(PopupMenuItem::new(trf!("{cut} % del vídeo", "{cut}% of the video")).checked(cut == stinger.cut_percent).on_click(
                            move |_, _, cx| {
                                weak.update(cx, |m, cx| m.set_stinger(|s| s.cut_percent = cut, cx)).ok();
                            },
                        ));
                    }
                    return menu;
                }
                menu = menu.separator().label(tr("Duración", "Duration"));
                for ms in TRANSITION_DURATIONS {
                    let weak = weak.clone();
                    let item = PopupMenuItem::new(format!("{ms} ms"))
                        .checked(ms == transition.duration_ms)
                        .disabled(transition.kind == TransitionKind::Cut)
                        .on_click(move |_, _, cx| {
                            weak.update(cx, |m, cx| m.set_transition(None, Some(ms), cx)).ok();
                        });
                    menu = menu.item(item);
                }
                menu
            });
        let body = v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .when(m.on_air.is_some(), |body| {
                let go = Button::new("go-on-air")
                    .w_full()
                    .label(tr("Pasar al directo", "Put on air"))
                    .tooltip(tr(
                        "Saca la escena que estás preparando. También con un atajo: Ajustes → General",
                        "Shows the scene you're preparing. Also with a shortcut: Settings → General",
                    ))
                    .map(|b| if m.has_staged_changes() { b.primary() } else { b.outline().disabled(true) })
                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.go_on_air(cx)));
                body.child(div().w_full().debug_selector(|| "go-on-air".into()).child(go))
            })
            // El selector sólo existe para localizar el botón en los tests de clic.
            .child(div().w_full().debug_selector(|| "toggle-stream".into()).child(stream))
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_xs()
                    .text_color(if self.hold_hint || active == 0 { palette::warn() } else { theme.muted_foreground })
                    .child(match active {
                        _ if self.hold_hint && streaming => tr("Mantén pulsado para detener", "Hold to stop").to_string(),
                        _ if self.hold_hint => tr("Mantén pulsado para iniciar", "Hold to start").to_string(),
                        0 => tr("Ningún destino activo", "No active destinations").to_string(),
                        1 => tr("Emitirás a 1 destino", "You'll stream to 1 destination").to_string(),
                        n => trf!("Emitirás a {n} destinos a la vez", "You'll stream to {n} destinations at once"),
                    }),
            )
            .when(streaming, |body| {
                let resync = Button::new("resync-stream")
                    .w_full()
                    .small()
                    .outline()
                    .label(tr("Resincronizar audio y vídeo", "Resync audio and video"))
                    .tooltip(tr(
                        "Retoma el directo desde un fotograma clave y realinea el audio",
                        "Restarts the stream from a keyframe and realigns the audio",
                    ))
                    .disabled(!m.stats.dests.iter().any(|d| d.state == Some(DestState::Live)))
                    .on_click(on(main, |m, _: &ClickEvent, window, cx| {
                        let message = if m.engine.resync_stream() {
                            tr("Resincronización solicitada", "Resync requested")
                        } else {
                            tr("Esperando a que se conecte un destino", "Waiting for a destination to connect")
                        };
                        window.push_notification(Notification::info(message), cx);
                    }));
                body.child(div().w_full().debug_selector(|| "resync-stream".into()).child(resync))
            })
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(record))
                    .child(
                        Button::new("go-live-info")
                            .outline()
                            .icon(AppIcon::Pencil.icon())
                            .tooltip(tr("Título y categoría", "Title and category"))
                            .on_click(on(main, |m, _: &ClickEvent, window, cx| {
                                if !go_live::open(m, false, window, cx) {
                                    window.push_notification(
                                        Notification::info(tr(
                                            "Conecta Twitch o YouTube en Ajustes → Emisión y activa su destino",
                                            "Connect Twitch or YouTube in Settings → Stream and enable its destination",
                                        )),
                                        cx,
                                    );
                                }
                            })),
                    )
            )
            .when(m.twitch.read(cx).user.is_some(), |body| {
                let live = m.twitch_live.read(cx);
                let tools = Button::new("twitch-tools")
                    .outline()
                    .small()
                    .w_full()
                    .icon(super::twitch_glyph())
                    .label(tr("Encuestas, canjes…", "Polls, rewards…"))
                    .tooltip(tr("Encuestas, predicciones, canjes, clips y anuncios de Twitch", "Twitch polls, predictions, rewards, clips and ads"))
                    .on_click(on(main, |m, _: &ClickEvent, window, cx| super::twitch_live::open(m, window, cx)));
                let clip = Button::new("clip-now").outline().small().label("Clip").tooltip(tr(
                    "Crea un clip en Twitch y copia su enlace",
                    "Creates a Twitch clip and copies its link",
                ));
                let ad = live.next_ad().filter(|_| streaming).map(|left| {
                    h_flex()
                        .w_full()
                        .gap_2()
                        .text_xs()
                        .text_color(if left <= 60 { palette::warn() } else { theme.muted_foreground })
                        .child(div().flex_1().child(trf!("Anuncios en {}:{:02}", "Ads in {}:{:02}", left / 60, left % 60)))
                        .child(
                            Button::new("ad-snooze")
                                .ghost()
                                .xsmall()
                                .disabled(!live.can_snooze())
                                .label(tr("Posponer", "Snooze"))
                                .on_click(on(main, |m, _: &ClickEvent, _, cx| m.twitch_live.clone().update(cx, |t, cx| t.snooze(cx)))),
                        )
                });
                body.child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(div().flex_1().min_w_0().debug_selector(|| "twitch-tools-open".into()).child(tools))
                        .when(streaming, |el| {
                            el.child(clip.on_click(on(main, |m, _: &ClickEvent, _, cx| m.run_mouse_action(MouseAction::TwitchClip, cx))))
                        }),
                )
                .children(ad)
            })
            .when(m.config.output.replay_secs > 0 && (streaming || recording), |body| {
                let replay = Button::new("save-replay")
                    .w_full()
                    .small()
                    .outline()
                    .icon(AppIcon::Film.icon())
                    .label(trf!("Guardar los últimos {}", "Save the last {}", settings::duration_label(m.config.output.replay_secs)))
                    .tooltip(tr(
                        "Sin parar el directo. También con un atajo: Ajustes → General",
                        "Without stopping the stream. Also with a shortcut: Settings → General",
                    ))
                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.save_replay(cx)));
                body.child(div().w_full().debug_selector(|| "save-replay".into()).child(replay))
            })
            .when(streaming || recording, |body| {
                let mark = Button::new("mark-now")
                    .w_full()
                    .small()
                    .outline()
                    .icon(AppIcon::Star.icon())
                    .label(tr("Marcar este momento", "Mark this moment"))
                    .tooltip(tr(
                        "Guarda el minuto, para encontrarlo al editar. También con un atajo: Ajustes → General",
                        "Saves the time so you can find it when editing. Also with a shortcut: Settings → General",
                    ))
                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.run_mouse_action(MouseAction::Marker, cx)));
                body.child(div().w_full().debug_selector(|| "mark-now".into()).child(mark))
            })
            .when(m.shows_widget(WidgetKind::Wheel), |body| {
                let spin = Button::new("spin-now")
                    .w_full()
                    .small()
                    .outline()
                    .icon(AppIcon::RotateCcw.icon())
                    .label(tr("Girar la ruleta", "Spin the wheel"))
                    .on_click(on(main, |m, _: &ClickEvent, _, cx| m.run_mouse_action(MouseAction::SpinWheel, cx)));
                body.child(div().w_full().debug_selector(|| "spin-now".into()).child(spin))
            })
            .when(cfg!(windows) && !simple, |body| {
                let on_now = m.engine.has_virtual_camera();
                let camera = Button::new("virtual-camera")
                    .w_full()
                    .small()
                    .icon(AppIcon::Camera.icon())
                    .label(if on_now { tr("Apagar la cámara virtual", "Turn off the virtual camera") } else { tr("Cámara virtual", "Virtual camera") })
                    .tooltip(tr("Usa lo que sale como cámara en Discord, el navegador…", "Use your output as a camera in Discord, the browser…"))
                    .map(|b| if on_now { b.danger() } else { b.outline() })
                    .on_click(on(main, |m, _: &ClickEvent, window, cx| m.toggle_virtual_camera(window, cx)));
                body.child(div().w_full().debug_selector(|| "virtual-camera".into()).child(camera))
            })
            .when(!simple, |body| {
                // A su lado, un botón chico la lanza sin cambiar de escena (no con «Corte»).
                let replay = (transition.kind != TransitionKind::Cut).then(|| {
                    let button = Button::new("replay-transition")
                        .ghost()
                        .small()
                        .icon(AppIcon::Sparkles.icon())
                        .tooltip(tr(
                            "Lanzar la transición sobre la escena actual, sin cambiarla. También con un atajo: Ajustes → General",
                            "Play the transition over the current scene, without changing it. Also with a shortcut: Settings → General",
                        ))
                        .on_click(on(main, |m, _: &ClickEvent, _, cx| m.run_mouse_action(MouseAction::ReplayTransition, cx)));
                    div().flex_none().debug_selector(|| "replay-transition".into()).child(button)
                });
                body.child(
                    h_flex()
                        .w_full()
                        .gap_1()
                        .child(div().flex_1().min_w_0().debug_selector(|| "transition".into()).child(transition_menu))
                        .children(replay),
                )
            })
            .child(div().flex_1())
            .child(div().w_full().text_center().text_xs().text_color(theme.muted_foreground).child(summary))
            .child(
                div().w_full().debug_selector(|| "open-controls-settings".into()).child(
                Button::new("controls-settings")
                    .ghost()
                    .small()
                    .w_full()
                    .icon(IconName::Settings)
                    .label(tr("Ajustes", "Settings"))
                    .on_click(on(main, |m, _: &ClickEvent, window, cx| settings::open(m, window, cx)))
                ),
            )
            // Si la columna es demasiado estrecha y el texto ocupa más líneas, se desplaza en vez de recortarse.
            .overflow_y_scrollbar();
        panel(DockPanel::Controls, &self.main, div(), body, cx)
    }

}

/// Botón que hay que mantener pulsado `HOLD_TO_TOGGLE` (iniciar y detener la
/// emisión, para que no se haga por un clic sin querer). En reposo va tintado
/// de `color`; al pulsarlo se rellena de izquierda a derecha y, si se suelta o
/// se sale de él antes de llenarse, se vacía sin hacer nada.
/// Nombres de los archivos guardados, uno por línea, para un aviso.
fn file_names(paths: &[std::path::PathBuf]) -> String {
    paths.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>().join("\n")
}

fn hold_button(
    id: &'static str,
    icon: Icon,
    label: &'static str,
    color: Hsla,
    // Segundo color: si lo hay, el botón y su relleno van en degradado.
    to: Option<Hsla>,
    progress: f32,
    dock: WeakEntity<Dock>,
) -> Stateful<Div> {
    let paint = move |opacity: f32| -> Background {
        match to {
            Some(to) => linear_gradient(90., linear_color_stop(color.opacity(opacity), 0.), linear_color_stop(to.opacity(opacity), 1.)),
            None => color.opacity(opacity).into(),
        }
    };
    let press = {
        let dock = dock.clone();
        move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            window.prevent_default();
            dock.update(cx, |dock, cx| dock.press_stream(window, cx)).ok();
        }
    };
    let release = move |window: &mut Window, cx: &mut App| {
        dock.update(cx, |dock, cx| dock.release_stream(window, cx)).ok();
    };
    let (on_up, on_up_out, on_leave) = (release.clone(), release.clone(), release);
    div()
        .id(id)
        .relative()
        .w_full()
        .h_9()
        .overflow_hidden()
        .rounded(px(6.))
        .border_1()
        .border_color(color.opacity(0.6))
        .bg(paint(0.18))
        .hover(move |el| el.bg(paint(0.26)))
        .text_base()
        .text_color(gpui_kit::white())
        // GPUI recorta en rectángulo: el relleno redondea sus propias esquinas (por dentro del borde).
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(relative(progress))
                .rounded_l(px(5.))
                .when(progress >= 1., |el| el.rounded_r(px(5.)))
                .bg(paint(1.)),
        )
        .child(
            h_flex()
                .relative()
                .size_full()
                .px_3()
                .gap_2()
                .justify_center()
                .whitespace_nowrap()
                .child(icon)
                .child(div().min_w_0().text_ellipsis().child(label)),
        )
        .on_mouse_down(MouseButton::Left, press)
        .on_mouse_up(MouseButton::Left, move |_, window, cx| on_up(window, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, window, cx| on_up_out(window, cx))
        .on_hover(move |hovered, window, cx| {
            if !hovered {
                on_leave(window, cx);
            }
        })
}

fn memory_text(free: &str, who: &str) -> String {
    let start = trf!(
        "Al PC le quedan {free} de memoria: podrían cerrarse el juego o NEXARA LIVE.",
        "Your PC has {free} of memory left: the game or NEXARA LIVE could close."
    );
    if who.is_empty() { start } else { trf!("{start} La está usando {who}.", "{start} It's being used by {who}.") }
}

/// Barra de estado: emisión, grabación, avisos y rendimiento.
fn status_bar(main: &Entity<MainView>, cx: &App) -> Div {
    let m = main.read(cx);
    let theme = cx.theme();
    let s = &m.stats;
    let dropped: u64 = s.dests.iter().map(|d| d.dropped_frames).sum();
    let total: u64 = s.dests.iter().map(|d| d.total_frames).sum();
    let dropped_pct = if total > 0 { dropped as f64 * 100. / total as f64 } else { 0. };
    // Desglose por destino para el tooltip.
    let dropped_detail = s
        .dests
        .iter()
        .filter_map(|d| {
            let name = &m.config.destinations.iter().find(|c| c.id == d.id)?.name;
            let pct = if d.total_frames > 0 { d.dropped_frames as f64 * 100. / d.total_frames as f64 } else { 0. };
            Some(format!("{name}: {} / {} ({pct:.1} %)", d.dropped_frames, d.total_frames))
        })
        .chain(
            (s.frames_lagged > 0)
                .then(|| trf!("Por retraso de renderizado: {}", "Due to render lag: {}", s.frames_lagged)),
        )
        .collect::<Vec<_>>()
        .join("\n");
    fn item(icon: Option<Icon>, text: impl IntoElement, color: Hsla) -> Div {
        h_flex()
            .gap_1p5()
            .text_color(color)
            .when_some(icon, |el, icon| el.child(icon.xsmall()))
            .child(text)
    }
    let muted = theme.muted_foreground;
    h_flex()
        .flex_none()
        .h(px(STATUS_HEIGHT))
        // El selector sólo existe para comprobar en los tests que ocupa todo el ancho.
        .debug_selector(|| "status-bar".into())
        .px_3()
        .gap_4()
        .text_xs()
        .font_features(super::tabular_figures())
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.title_bar)
        .child(if s.streaming {
            item(Some(AppIcon::Radio.icon()), trf!("EN VIVO {}", "LIVE {}", format_clock(s.stream_secs)), palette::live())
        } else {
            item(Some(AppIcon::Radio.icon()), tr("Sin emisión", "Not streaming"), muted)
        })
        .when(s.recording, |el| {
            el.child(item(
                Some(AppIcon::Record.icon()),
                steady(
                    format!("REC {} · {}", format_clock(s.record_secs), format_bytes(s.record_bytes)),
                    "REC 00:00:00 · 000.0 MB",
                ),
                palette::live(),
            ))
        })
        .when(s.frames_failed > 0, |el| {
            el.child(item(
                Some(Icon::new(IconName::TriangleAlert)),
                trf!("Codificador: {} frames fallidos", "Encoder: {} failed frames", s.frames_failed),
                palette::warn(),
            ))
        })
        .when_some(s.record_error.clone(), |el, error| {
            el.child(item(
                Some(Icon::new(IconName::TriangleAlert)),
                trf!("Grabación: {error}", "Recording: {error}"),
                palette::live(),
            ))
        })
        .child(div().flex_1())
        .when(m.viewers != Viewers::default(), |el| {
            let viewers = m.viewers;
            let count = |platform: Platform, n: u64| {
                h_flex()
                    .gap_1()
                    .child(super::platform_logo_sized(platform, 12., muted))
                    .child(format_count(n))
            };
            el.child(
                h_flex()
                    .id("viewers")
                    .gap_2()
                    .text_color(theme.foreground)
                    .child(Icon::new(IconName::Eye).xsmall().text_color(muted))
                    .when_some(viewers.twitch, |el, n| el.child(count(Platform::Twitch, n)))
                    .when_some(viewers.youtube, |el, n| el.child(count(Platform::YouTube, n)))
                    .when_some(viewers.kick, |el, n| el.child(count(Platform::Kick, n)))
                    .tooltip(move |window, cx| {
                        let total = [viewers.twitch, viewers.youtube, viewers.kick].into_iter().flatten().sum::<u64>();
                        Tooltip::new(trf!("Espectadores en directo: {}", "Live viewers: {}", format_count(total)))
                            .build(window, cx)
                    }),
            )
        })
        .children(s.bitrates.iter().filter(|b| b.current < b.target).map(|b| {
            let canvas = match b.feed {
                Feed::YouTube => " (YouTube)".to_string(),
                feed if m.config.vertical.enabled => format!(" ({})", feed.canvas().label().to_lowercase()),
                _ => String::new(),
            };
            item(
                Some(Icon::new(IconName::Network)),
                trf!("Bitrate reducido{canvas}: {} / {} kbps", "Reduced bitrate{canvas}: {} / {} kbps", b.current, b.target),
                palette::warn(),
            )
        }))
        .when(m.memory.low(), |el| {
            let free = crate::memory::gigas(m.memory_free);
            let tip = memory_text(&free, &crate::memory::culprits(&m.memory_users));
            el.child(
                item(
                    Some(Icon::new(IconName::TriangleAlert)),
                    trf!("Poca memoria: quedan {free}", "Low memory: {free} left"),
                    palette::warn(),
                )
                .id("low-memory")
                .debug_selector(|| "low-memory".into())
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            )
        })
        // Sólo si se ha perdido alguno: a cero no dice nada.
        .when(dropped > 0, |el| {
            el.child(
                item(
                    Some(Icon::new(IconName::TriangleAlert)),
                    steady(
                        trf!(
                            "Fotogramas perdidos: {dropped} ({dropped_pct:.1} %)",
                            "Dropped frames: {dropped} ({dropped_pct:.1} %)"
                        ),
                        tr("Fotogramas perdidos: 000 (0.0 %)", "Dropped frames: 000 (0.0 %)"),
                    ),
                    if dropped_pct >= 5. { palette::live() } else { palette::warn() },
                )
                .id("dropped-frames")
                .when(!dropped_detail.is_empty(), |el| {
                    el.tooltip(move |window, cx| Tooltip::new(dropped_detail.clone()).build(window, cx))
                }),
            )
        })
        .when(s.streaming, |el| {
            el.child(item(Some(Icon::new(IconName::Network)), steady(format!("{} kbps", s.total_kbps), "00000 kbps"), muted))
        })
        .child(fps_status(main, cx))
        .child(super::gpu::status_item(main, cx))
        .child({
            let tip = trf!(
                "Procesador, todo el PC: {:.0} %\nSolo NEXARA LIVE: {:.1} %",
                "Processor, whole PC: {:.0} %\nNEXARA LIVE alone: {:.1} %",
                s.pc_cpu_percent,
                s.cpu_percent
            );
            item(Some(Icon::new(IconName::Cpu)), steady(format!("CPU {:.0} %", s.pc_cpu_percent), "CPU 000 %"), muted)
                .id("cpu-status")
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        })
        .child(
            item(Some(Icon::new(IconName::MemoryStick)), steady(format!("{:.0} MB", s.mem_mb), "0000 MB"), muted)
                .id("mem-status")
                .tooltip(|window, cx| Tooltip::new(tr("Memoria que usa NEXARA LIVE", "Memory NEXARA LIVE is using")).build(window, cx)),
        )
}

/// Fps de la barra de estado: los que da el render y, al hacer clic, un menú
/// para elegir los del lienzo y el modo ahorro del preview.
fn fps_status(main: &Entity<MainView>, cx: &App) -> Div {
    let m = main.read(cx);
    let video = m.config.video.clone();
    let live = m.is_live();
    // Mismo criterio que el bucle de render (`engine::core`): sin emitir ni
    // grabar, el modo ahorro deja el preview en 30 fps.
    let eco = video.eco_preview && !live && video.fps > 30;
    let tooltip = if eco {
        trf!(
            "Preview en modo ahorro: 30 fps mientras no emites ni grabas.\nLa emisión y la grabación van a {} fps. Haz clic para cambiarlo.",
            "Eco preview: 30 fps while you're not streaming or recording.\nThe stream and the recording run at {} fps. Click to change it.",
            video.fps
        )
    } else if live {
        trf!(
            "Lienzo a {} fps. Detén la emisión y la grabación para cambiarlos.",
            "Canvas at {} fps. Stop streaming and recording to change it.",
            video.fps
        )
    } else {
        trf!("Lienzo a {} fps. Haz clic para cambiarlos.", "Canvas at {} fps. Click to change it.", video.fps)
    };
    let weak = main.downgrade();
    let button = Button::new("fps-status")
        .ghost()
        .xsmall()
        .child(steady(format!("{:.0} fps", m.stats.render_fps), "00 fps"))
        .when(eco, |el| el.child(tr("· ahorro", "· eco")))
        .text_color(cx.theme().muted_foreground)
        .tooltip(tooltip)
        // La barra está al pie de la ventana: el menú se abre hacia arriba.
        .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
            menu = menu.label(tr("Fotogramas por segundo", "Frames per second"));
            for fps in FRAME_RATES {
                let weak = weak.clone();
                let item = PopupMenuItem::new(format!("{fps} fps"))
                    .checked(fps == video.fps)
                    .disabled(live)
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |m, cx| m.set_fps(fps, cx)).ok();
                    });
                menu = menu.item(item);
            }
            if live {
                menu = menu.label(tr(
                    "Detén la emisión y la grabación para cambiarlos",
                    "Stop streaming and recording to change it",
                ));
            }
            let weak = weak.clone();
            menu.separator().item(
                PopupMenuItem::new(tr("Preview en modo ahorro (30 fps)", "Eco preview (30 fps)")).checked(video.eco_preview).on_click(
                    move |_, _, cx| {
                        weak.update(cx, |m, cx| m.toggle_eco_preview(cx)).ok();
                    },
                ),
            )
        });
    // El selector sólo existe para localizar el botón en los tests de clic.
    div().debug_selector(|| "fps-status".into()).child(button)
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let main = self.main.clone();
        let simple = main.read(cx).config.ui.simple;
        if simple != self.simple {
            // El panel del otro modo ya no se pinta: su vúmetro quedaría suelto.
            self.simple = simple;
            self.meter_slots.borrow_mut().fill(None);
        }
        if simple {
            let column = |view: &Entity<DockColumn>| {
                div()
                    .h_full()
                    .min_w_0()
                    .child(AnyView::from(view.clone()).cached(StyleRefinement::default().size_full()))
            };
            return v_flex().size_full().child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_start()
                    .px(px(COLUMN_GAP / 2.))
                    .py_2()
                    .gap(px(COLUMN_GAP))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .children(self.docked.iter().map(|panel| {
                        let column = column(&self.column_of(*panel)).relative().child(track_slot(&self.slots, *panel));
                        if *panel == DockPanel::Controls { column.flex_none().w(px(280.)) } else { column.flex_1() }
                    })),
            );
        }
        let m = main.read(cx);
        let cx: &App = cx;
        // Sólo cuentan hasta que la columna tiene tamaño propio (primer frame).
        let available = f32::from(window.viewport_size().width) - COLUMN_GAP;
        let widths = Self::initial_widths(&m.config.ui.dock_columns, available, &self.docked);
        let stretch = self.docked.iter().all(|panel| COLUMNS[*panel as usize].fixed);
        v_flex().size_full().child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .px(px(COLUMN_GAP / 2.))
                .py_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    h_resizable("dock-columns")
                        .with_state(&self.columns)
                        .with_handle_appearance(divider_handle())
                        .children(self.docked.iter().zip(widths).map(|(panel, width)| {
                            let view = AnyView::from(self.column_of(*panel)).cached(StyleRefinement::default().size_full());
                            column(*panel as usize, width, stretch, v_flex().relative().size_full().child(view).child(track_slot(&self.slots, *panel)))
                        })),
                ),
        )
    }
}

/// Pinta el nivel de cada vúmetro sobre su pista (ver `MeterSlots`), igual que
/// lo haría el panel: la escala de color hasta el nivel si el canal está
/// activo y una barra gris si no. `active`: micro, sistema y máster.
fn paint_meter_levels(window: &mut Window, slots: &[Option<(Bounds<Pixels>, Bounds<Pixels>)>; 6], db: [f32; 6], active: [bool; 3], gray: Hsla) {
    // `rounded_full`: radio de la mitad del lado menor.
    let quad = |bounds: Bounds<Pixels>, background: Background, left: bool, right: bool| {
        let r = bounds.size.width.min(bounds.size.height) / 2.;
        let (l, r) = (if left { r } else { px(0.) }, if right { r } else { px(0.) });
        fill(bounds, background).corner_radii(Corners { top_left: l, bottom_left: l, top_right: r, bottom_right: r })
    };
    for (ix, slot) in slots.iter().enumerate() {
        let Some((track, visible)) = *slot else { continue };
        let width = f32::from(track.size.width);
        // La pista recorta su contenido (`overflow_hidden`), igual que la zona visible del panel.
        let mask = ContentMask { bounds: track.intersect(&visible) };
        window.with_content_mask(Some(mask), |window| {
            if !active[ix / 2] {
                let w = width * meters::fraction(db[ix]);
                if w > 0. {
                    let bounds = Bounds { origin: track.origin, size: size(px(w), track.size.height) };
                    window.paint_quad(quad(bounds, gray.into(), true, true));
                }
                return;
            }
            let segments = meters::segments(db[ix]);
            let last = segments.len().saturating_sub(1);
            let mut x = track.origin.x;
            for (i, (fraction, from, to)) in segments.into_iter().enumerate() {
                let w = px(width * fraction);
                let background: Background = if from == to {
                    from.into()
                } else {
                    linear_gradient(90., linear_color_stop(from, 0.), linear_color_stop(to, 1.))
                };
                let bounds = Bounds { origin: point(x, track.origin.y), size: size(w, track.size.height) };
                window.paint_quad(quad(bounds, background, i == 0, i == last));
                x += w;
            }
        });
    }
}

/// Datos de dispositivos para los diálogos de «Añadir fuente».
pub struct Devices {
    pub shareable: ShareableContent,
    pub cameras: Vec<DeviceInfo>,
}

impl Devices {
    /// Bloqueante (hasta ~3 s): llamar en segundo plano.
    pub fn load(kind: dialogs::NewSource) -> Self {
        if kind == dialogs::NewSource::Camera {
            Self { shareable: ShareableContent::default(), cameras: devices::list_cameras() }
        } else {
            Self { shareable: devices::list_shareable(), cameras: Vec::new() }
        }
    }
}

/// Abre las páginas del directo en una ventana nueva de Helium.
#[cfg(target_os = "macos")]
fn open_pages(pages: Vec<String>) -> std::io::Result<std::process::Output> {
    let mut open = std::process::Command::new("/usr/bin/open");
    // `-n`: con Helium ya abierto, `open` ignoraría los argumentos; Helium los pasa a su instancia.
    open.args(["-n", "-a", "Helium", "--args", "--new-window"]).args(pages);
    open.output()
}

/// Abre las páginas del directo en el navegador predeterminado, una por una.
#[cfg(windows)]
fn open_pages(pages: Vec<String>) -> std::io::Result<std::process::Output> {
    let mut last = None;
    for page in pages {
        let out = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", &page]).output()?;
        if !out.status.success() {
            return Ok(out);
        }
        last = Some(out);
    }
    last.ok_or_else(|| std::io::Error::other("no pages"))
}
