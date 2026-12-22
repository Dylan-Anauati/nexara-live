//! Núcleo del motor: hilo de composición, sesiones de codificación y salidas.
//!
//! Hay hasta dos lienzos: el principal y, opcionalmente, uno vertical con sus
//! propias posiciones de fuentes. Cada lienzo que se emite (o se graba) tiene
//! su codificador y su reparto a destinos; el audio se codifica una sola vez y
//! va a todos (salvo a los que lo piden a otra frecuencia).

use super::audio::{Bus, Mixer, SAMPLE_RATE};
use super::capture::{CaptureKey, FrameSlot, MaskedSlot};
use super::compositor::{Compositor, MetalResources, SourceFrame, Target};
use super::enhanced::{EnhancedState, Interleaver};
use super::flv::{self, MediaPacket, StreamInfo};
use super::gpu::{EncoderStatus, GpuSampler, GpuStats, Renderer};
use super::media::VideoControl;
use super::phone::{LinkSettings, Phone};
use super::output::{BroadcastOptions, Broadcaster, DestState, Headers, OutputWorkers, QueueSample};
use super::recorder::{self, Recorder};
use super::replay::Replay;
use super::segment::Segmenter;
use super::sys::PixelBuffer;
#[cfg(windows)]
use super::animation::{self, Animation};
use super::motion::Origin;
use super::video_encoder::{FrameTick, KeyframeNeed, KeyframeRequester, VideoEncoder, VideoEncoderConfig};
use crate::config::{
    AnimationSettings, AudioSettings, Canvas, Config, CountdownState, Destination, EncoderKind, Feed, H264Profile, RateControl, Scene, Source,
    SourceKind, Stinger, TransitionKind, TransitionSettings, VideoSettings,
};
use crate::i18n::tr;
use anyhow::{Result, bail};
use parking_lot::{Mutex, RwLock};
use std::any::Any;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

mod enhanced_session;

#[cfg(test)]
pub(crate) use enhanced_session::tests::fake_server;

/// Recibe los paquetes codificados de un lienzo y los reparte a directo y grabación.
#[derive(Default)]
struct Hub {
    interleaver: Option<Mutex<Interleaver>>,
    headers: Mutex<Headers>,
    broadcaster: RwLock<Option<Broadcaster>>,
    recorder: RwLock<Option<Recorder>>,
    /// Sólo en uno de los repartos a la vez (ver `Session::place_replay`).
    replay: Mutex<Option<Replay>>,
}

impl Hub {
    fn push(&self, pkt: &MediaPacket) {
        if let Some(interleaver) = &self.interleaver
            && pkt.kind != flv::PacketKind::Script
        {
            // Se conserva el orden también cuando AAC y VideoToolbox llaman desde hilos distintos.
            let mut interleaver = interleaver.lock();
            let late_video = |track| {
                if let Some(output) = self.broadcaster.read().as_ref() {
                    output.late_video(track);
                }
            };
            interleaver.push_with(pkt.clone(), Instant::now(), late_video, |ready| self.forward(&ready));
        } else {
            self.forward(pkt);
        }
    }

    fn forward(&self, pkt: &MediaPacket) {
        if pkt.track == flv::VOD && pkt.kind == flv::PacketKind::Audio {
            // La pista del vídeo guardado de Twitch: sólo para la emisión.
            if let Some(b) = self.broadcaster.read().as_ref() {
                b.push(pkt);
            }
            return;
        }
        if pkt.header {
            self.headers.lock().update(pkt);
        }
        if let Some(b) = self.broadcaster.read().as_ref() {
            b.push(pkt);
        }
        if let Some(r) = self.recorder.read().as_ref() {
            r.push(pkt);
        }
        if let Some(replay) = self.replay.lock().as_mut() {
            replay.push(pkt);
        }
    }

    fn idle(&self) -> bool {
        self.broadcaster.read().is_none() && self.recorder.read().is_none()
    }

    /// Tras instalar un reparto o una grabación con una copia de las cabeceras:
    /// le pasa las que llegaron entre la copia y la instalación. Sin esto, un
    /// destino o un MP4 podían quedarse sin la del vídeo para siempre.
    fn sync_headers(&self) {
        // Copia fuera del cerrojo: `add_regular_destination` toma los dos al revés.
        let headers = self.headers.lock().clone();
        if let Some(b) = self.broadcaster.read().as_ref() {
            b.adopt_headers(&headers);
        }
        if let Some(r) = self.recorder.read().as_ref() {
            // La grabación conserva la primera cabecera de cada tipo e ignora las repetidas.
            for pkt in headers.video.iter().chain(&headers.audio) {
                r.push(pkt);
            }
        }
    }
}

/// Reparte el audio (codificado una vez) a los lienzos que están en marcha.
#[derive(Default)]
struct AudioFanout {
    hubs: RwLock<Vec<Arc<Hub>>>,
    /// Cabecera AAC: la necesita cualquier lienzo que arranque más tarde.
    header: Mutex<Option<MediaPacket>>,
}

impl AudioFanout {
    fn push(&self, pkt: MediaPacket) {
        if pkt.track >= flv::STEM_MIC {
            for hub in self.hubs.read().iter() {
                if let Some(r) = hub.recorder.read().as_ref() {
                    r.push(&pkt);
                }
            }
            return;
        }
        if pkt.track != 0 {
            // A otra frecuencia o sin la música: sólo para los destinos que la piden, nunca para la
            // grabación. A Enhanced Broadcasting, sólo la mezcla sin música como pista del vídeo
            // guardado (en orden con su vídeo: pasa por el intercalado).
            let vod = (!pkt.header && pkt.track == flv::audio_variant(SAMPLE_RATE, true)).then(|| flv::vod_audio(&pkt));
            for hub in self.hubs.read().iter() {
                if hub.interleaver.is_none() {
                    if let Some(b) = hub.broadcaster.read().as_ref() {
                        b.push(&pkt);
                    }
                } else if let Some(vod) = &vod {
                    let wanted = hub.broadcaster.read().as_ref().is_some_and(Broadcaster::wants_vod);
                    if wanted {
                        hub.push(vod);
                    }
                }
            }
            return;
        }
        if pkt.header {
            *self.header.lock() = Some(pkt.clone());
        }
        for hub in self.hubs.read().iter() {
            hub.push(&pkt);
        }
    }

    fn add(&self, hub: &Arc<Hub>) {
        let mut hubs = self.hubs.write();
        if let Some(header) = self.header.lock().clone() {
            hub.push(&header);
        }
        hubs.push(hub.clone());
    }

    fn remove(&self, hub: &Arc<Hub>) {
        self.hubs.write().retain(|h| !Arc::ptr_eq(h, hub));
    }
}

/// Codificador y reparto de un lienzo (o el propio de YouTube).
struct Pipeline {
    encoder: Arc<VideoEncoder>,
    kind: EncoderKind,
    hub: Arc<Hub>,
    info: SessionInfo,
    /// Tamaño de su lienzo (el del vídeo puede ser mayor).
    canvas: (u32, u32),
    /// Bitrate dinámico (`None` si está desactivado).
    governor: Option<Mutex<Governor>>,
}

struct Session {
    /// Por `Feed`: [principal, vertical, YouTube].
    pipelines: [Option<Pipeline>; 3],
    /// Codificador propio para grabación local cuando no reutiliza el de emisión.
    recording: Option<Pipeline>,
    /// Twitch Enhanced Broadcasting: sus calidades y su conexión.
    enhanced: Option<enhanced_session::Enhanced>,
    audio: Arc<AudioFanout>,
    started: Instant,
}

impl Session {
    /// Los repartos de los que puede salir una repetición, del de más calidad al
    /// de menos. La grabación va al final: empieza y acaba en pleno directo.
    fn replay_pipelines(&self) -> impl Iterator<Item = &Pipeline> {
        [&self.pipelines[feed_ix(Feed::YouTube)], &self.pipelines[feed_ix(Feed::Main)], &self.recording].into_iter().flatten()
    }

    /// Guarda los últimos `secs` segundos en un solo reparto horizontal y, si se
    /// pide, en el vertical. El que ya los tenga sigue siendo el mismo: cambiar
    /// perdería lo acumulado.
    fn place_replay(&self, secs: u32, (horizontal, vertical): (bool, bool)) {
        if secs == 0 || !horizontal {
            self.replay_pipelines().for_each(|p| *p.hub.replay.lock() = None);
        } else if !self.replay_pipelines().any(|p| p.hub.replay.lock().is_some())
            && let Some(pipeline) = self.replay_pipelines().next()
        {
            *pipeline.hub.replay.lock() = Some(Replay::new(secs));
        }
        if let Some(pipeline) = &self.pipelines[feed_ix(Feed::Vertical)] {
            let mut replay = pipeline.hub.replay.lock();
            if secs == 0 || !vertical {
                *replay = None;
            } else if replay.is_none() {
                *replay = Some(Replay::new(secs));
            }
        }
    }
}

fn ix(canvas: Canvas) -> usize {
    match canvas {
        Canvas::Main => 0,
        Canvas::Vertical => 1,
    }
}

fn feed_ix(feed: Feed) -> usize {
    match feed {
        Feed::Main => 0,
        Feed::Vertical => 1,
        Feed::YouTube => 2,
    }
}

#[derive(Clone)]
struct SessionInfo {
    width: u32,
    height: u32,
    fps: u32,
    video_kbps: u32,
    audio_kbps: u32,
    hevc: bool,
}

impl SessionInfo {
    fn stream_info(&self) -> StreamInfo {
        StreamInfo {
            width: self.width,
            height: self.height,
            fps: self.fps,
            video_kbps: self.video_kbps,
            audio_kbps: self.audio_kbps,
            hevc: self.hevc,
        }
    }
}

#[derive(Clone)]
struct CaptureSlot {
    raw: Arc<FrameSlot>,
    mask: Option<Arc<MaskedSlot>>,
}

impl CaptureSlot {
    fn generation(&self) -> (u64, u64) {
        let masked = self.mask.as_ref().map_or(0, |m| m.generation());
        if masked == 0 { (self.raw.generation(), 0) } else { (0, masked) }
    }

    fn frame(&self) -> Option<SourceFrame> {
        if let Some((frame, person, background)) = self.mask.as_ref().and_then(|m| m.get()) {
            return Some(SourceFrame { frame, person: Some(person), background });
        }
        self.raw.get().map(|frame| SourceFrame { frame, person: None, background: None })
    }
}

type CaptureSlots = HashMap<CaptureKey, CaptureSlot>;

/// Sesión de una captura que se está reabriendo (ver `Inner::reopen_capture`).
struct Reopening;

struct CaptureEntry {
    slot: Arc<FrameSlot>,
    /// Sólo en vídeos: silencio y bucle, que se ajustan sin reiniciar.
    video: Option<Arc<VideoControl>>,
    /// Sólo mientras alguna fuente visible de esta captura quita el fondo.
    segmenter: Option<Segmenter>,
    _session: Arc<dyn Any + Send + Sync>,
}

/// Cambio de escena en curso.
struct Transition {
    from: Arc<Scene>,
    start: Instant,
    duration: Duration,
    kind: TransitionKind,
    stinger: Option<StingerPlay>,
    #[cfg(windows)]
    animation: Option<Arc<Animation>>,
}

/// Vídeo de una transición, en marcha.
struct StingerPlay {
    slot: Arc<FrameSlot>,
    settings: Stinger,
    /// Al llegar su primera imagen: abrir el archivo lleva un momento.
    started: Option<Instant>,
    /// Su audio está en la mezcla mientras exista.
    _control: Arc<VideoControl>,
    _session: Arc<dyn Any + Send + Sync>,
}

/// Lo que se espera a la primera imagen del vídeo antes de cambiar sin él.
const STINGER_WAIT: Duration = Duration::from_secs(2);

/// Imagen que pasa por delante durante una transición y, si es transparente,
/// el color que no se ve.
type Overlay = (PixelBuffer, Option<u32>);

/// Las animaciones que pueden salir, ya en memoria.
#[cfg(windows)]
#[derive(Default)]
struct Animations {
    ready: Vec<Arc<Animation>>,
    sound: bool,
    /// Cuenta los cambios de elección: una carga que acaba tarde no vale.
    wanted: u64,
    last: String,
}

#[cfg(windows)]
impl Animations {
    /// Una cualquiera, sin repetir la anterior si hay más.
    fn pick(&mut self) -> Option<Arc<Animation>> {
        let mut random = [0; 8];
        let _ = getrandom::fill(&mut random);
        let others: Vec<_> = self.ready.iter().filter(|a| self.ready.len() == 1 || a.name != self.last).collect();
        let picked = others.get(u64::from_le_bytes(random).checked_rem(others.len() as u64)? as usize)?;
        let picked = Arc::clone(picked);
        self.last.clone_from(&picked.name);
        Some(picked)
    }
}

/// Cómo va la transición en curso.
struct Crossing {
    from: Arc<Scene>,
    t: f32,
    kind: TransitionKind,
    overlay: Option<Overlay>,
    #[cfg(windows)]
    animation: Option<Arc<Animation>>,
}

#[derive(Clone, Debug, Default)]
pub struct DestStats {
    pub id: u64,
    pub state: Option<DestState>,
    pub kbps: u32,
    pub dropped_frames: u64,
    /// De ésos, los que llegaron tarde del codificador (ver `DestStatus::late_frames`).
    pub late_frames: u64,
    /// Fotogramas de vídeo que llegaron a este destino (enviados + descartados).
    pub total_frames: u64,
    /// Lo que debería enviar, con el sonido.
    pub target_kbps: u32,
    /// La conexión no da abasto: hay cola, o el bitrate dinámico lo tiene bajado.
    pub reduced: bool,
    /// Cuánto se comprime la imagen (QP, de 0 a 51), si se sabe.
    pub qp: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Levels {
    pub mic: (f32, f32),
    pub system: (f32, f32),
    pub master: (f32, f32),
    pub mic_live: bool,
    pub system_live: bool,
    /// El micrófono llega recortado del dispositivo (ver `AudioInput::clipping`).
    pub mic_clipping: bool,
}

/// Bitrate de vídeo de una codificación en marcha: el configurado y el que usa ahora
/// (menor si el bitrate dinámico lo ha bajado por congestión).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeedBitrate {
    pub feed: Feed,
    pub current: u32,
    pub target: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub render_fps: f32,
    pub streaming: bool,
    pub recording: bool,
    pub stream_secs: u64,
    pub record_secs: u64,
    pub frames_encoded: u64,
    pub frames_lagged: u64,
    /// Frames que el codificador no pudo procesar.
    pub frames_failed: u64,
    pub total_kbps: u32,
    pub dests: Vec<DestStats>,
    pub bitrates: Vec<FeedBitrate>,
    pub record_bytes: u64,
    pub record_error: Option<String>,
    /// Uso del procesador entero: todo el PC…
    pub pc_cpu_percent: f32,
    /// …y sólo esta app.
    pub cpu_percent: f32,
    pub mem_mb: f32,
    pub gpu: GpuStats,
    /// Codificadores activos (uno por lienzo que emite o graba, más las
    /// calidades de Twitch Enhanced Broadcasting).
    pub encoders: Vec<EncoderStatus>,
    /// Twitch Enhanced Broadcasting en la emisión en curso.
    pub enhanced: Option<EnhancedState>,
}

/// Estado de la imagen de una fuente antes de emitir.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameHealth {
    /// Todavía no ha llegado ningún frame (permiso denegado, dispositivo ocupado…).
    Missing,
    /// La imagen es negra.
    Black,
    Ok,
}

/// Se publica al cambiar los codificadores. El hilo de composición sólo lee
/// esta instantánea mientras se prepara otra sesión de VideoToolbox.
struct RenderSession {
    encoders: enhanced_session::CanvasEncoders,
    started: Instant,
}

struct Inner {
    /// Segundos de repetición que se guardan (0: ninguno).
    replay_secs: AtomicU32,
    /// De qué lienzos sale la repetición: `(horizontal, vertical)`.
    replay_formats: Mutex<(bool, bool)>,
    scene: Mutex<Arc<Scene>>,
    scene_version: AtomicU64,
    /// La expresión del vtuber puesta (su id; 0, ninguna).
    expression: AtomicU64,
    /// Modo estudio: la escena que se prepara. Ocupa el preview, y lo que sale
    /// se ve en pequeño en `program_preview`.
    staged: Mutex<Option<Arc<Scene>>>,
    program_preview: Mutex<[Option<PixelBuffer>; 2]>,
    virtual_camera: Mutex<Option<Arc<super::virtual_camera::Output>>>,
    video: Mutex<VideoSettings>,
    /// Tamaño del lienzo vertical (`None`: desactivado).
    vertical: Mutex<Option<(u32, u32)>>,
    transition: Mutex<TransitionSettings>,
    stinger: Mutex<Stinger>,
    #[cfg(windows)]
    animations: Mutex<Animations>,
    active_transition: Mutex<Option<Transition>>,
    /// Lienzos que muestra el preview (por índice de lienzo).
    preview_canvases: Mutex<[bool; 2]>,
    /// Alguien usa los frames (preview visible, emisión o grabación).
    consuming: Arc<AtomicBool>,
    captures: Mutex<HashMap<CaptureKey, CaptureEntry>>,
    /// Pantallas, ventanas y cámaras visibles en las demás escenas. En directo
    /// (o grabando) siguen abiertas: al cambiar de escena ya tienen imagen.
    standby: Mutex<Vec<CaptureKey>>,
    capture_slots: Mutex<Arc<CaptureSlots>>,
    /// El celular como cámara.
    phone: Arc<Phone>,
    audio_sessions: Mutex<AudioSessions>,
    /// Mientras haya alguna página web con sonido.
    page_audio: Mutex<Option<Arc<dyn Any + Send + Sync>>>,
    /// Último preview de cada lienzo.
    preview: Mutex<[Option<PixelBuffer>; 2]>,
    /// Tamaño en pantalla del preview de cada lienzo.
    preview_size: Mutex<[(u32, u32); 2]>,
    /// Mensaje del chat que muestran las fuentes «Chat individual».
    chat_highlight: Mutex<Option<Arc<crate::config::ChatHighlight>>>,
    /// Alerta que muestran las fuentes «Alertas de Twitch».
    twitch_alert: Mutex<Option<Arc<crate::config::TwitchAlert>>>,
    /// Últimos mensajes, para las fuentes «Chat».
    chat_messages: Mutex<Arc<Vec<crate::config::ChatMessage>>>,
    /// Lo que suena en el equipo, para las fuentes «Canción».
    #[cfg(windows)]
    now_playing: Arc<super::now_playing::NowPlaying>,
    /// Última vez (ns) que la UI pintó el preview; si deja de pintarse (ventana
    /// oculta, pantalla bloqueada) el motor deja de renderizarlo.
    preview_seen_ns: AtomicU64,
    preview_tx: async_channel::Sender<()>,
    native_sizes: Mutex<HashMap<u64, (f32, f32)>>,
    /// Dónde está el mensaje del chat en cada lienzo (ver `Compositor::chat_rect`).
    chat_rects: Mutex<[Option<(f32, f32, f32, f32)>; 2]>,
    mixer: Arc<Mixer>,
    /// Serializa la creación y precalentamiento de codificadores fuera de `session.lock()`
    /// para que `Engine::stats()` en la UI nunca espere a VideoToolbox.
    pipeline_init: Mutex<()>,
    session: Mutex<Option<Session>>,
    render_session: Mutex<Option<Arc<RenderSession>>>,
    output_workers: OutputWorkers,
    stream_started: Mutex<Option<Instant>>,
    record_started: Mutex<Option<Instant>>,
    last_record_path: Mutex<Option<PathBuf>>,
    last_record_error: Mutex<Arc<Mutex<Option<String>>>>,
    render_fps_x100: AtomicU32,
    frames_lagged: AtomicU64,
    running: AtomicBool,
    cpu: Mutex<CpuSampler>,
    gpu: Mutex<GpuSampler>,
    /// Con qué compone el compositor (lo actualiza su hilo).
    renderer: Mutex<Renderer>,
    enhanced: enhanced_session::Shared,
}

#[derive(Default)]
struct AudioSessions {
    mic: Option<(Option<String>, Arc<dyn Any + Send + Sync>)>,
    system: Option<Arc<dyn Any + Send + Sync>>,
    /// Los que se separan y la captura de cada programa (ver `sync_app_audio`).
    apps: Option<(Vec<String>, Arc<dyn Any + Send + Sync>)>,
    settings: AudioSettings,
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

/// ¿Se ve la fuente en algún lienzo activo?
fn shown(source: &Source, vertical: bool) -> bool {
    source.visible || (vertical && source.layout(Canvas::Vertical).visible)
}

/// ¿Alguna escena tiene la fuente «Canción»?
#[cfg(windows)]
fn plays_songs(scenes: &[Scene]) -> bool {
    scenes.iter().flat_map(|s| &s.sources).any(|s| matches!(s.kind, SourceKind::NowPlaying(_)))
}

/// ¿Alguna escena tiene la fuente «Celular»?
fn has_phone(scenes: &[Scene]) -> bool {
    scenes.iter().flat_map(|s| &s.sources).any(|s| s.kind == SourceKind::Phone)
}

/// Capturas que conviene tener abiertas en directo aunque no se vean: las que
/// tardan en dar su primera imagen (abrir una pantalla o una cámara lleva de
/// 0,2 a 1 s, más que una transición). Los vídeos y las páginas no: sonarían o
/// gastarían CPU sin verse.
fn standby_captures(scenes: &[Scene], vertical: bool) -> Vec<CaptureKey> {
    let mut keys = Vec::new();
    for source in scenes.iter().flat_map(|s| &s.sources).filter(|s| shown(s, vertical)) {
        let warm = matches!(source.kind, SourceKind::Display { .. } | SourceKind::Window { .. } | SourceKind::Camera { .. });
        if let Some(key) = CaptureKey::for_source(&source.kind).filter(|k| warm && !keys.contains(k)) {
            keys.push(key);
        }
    }
    keys
}

impl Inner {
    /// Llamar con el cerrojo de sesión tomado para publicar los cambios en orden.
    fn publish_encoders(&self, session: Option<&Session>) {
        if let Some(session) = session {
            session.place_replay(self.replay_secs.load(Ordering::Relaxed), *self.replay_formats.lock());
        }
        let next = session.filter(|s| !s.is_empty()).map(|s| Arc::new(RenderSession {
            encoders: s.canvas_encoders(),
            started: s.started,
        }));
        let previous = std::mem::replace(&mut *self.render_session.lock(), next);
        // El último Arc puede drenar VideoToolbox al soltarse, fuera del cerrojo de render.
        drop(previous);
    }

    /// Vuelve a abrir la captura `key` conservando su hueco de frames: la fuente
    /// sigue mostrando la última imagen hasta que llegue la primera nueva. La
    /// anterior se cierra antes (en otro hilo: cerrarla bloquea un rato), por si
    /// el dispositivo no admite dos sesiones a la vez.
    fn reopen_capture(self: &Arc<Self>, key: &CaptureKey) {
        let old = {
            let mut captures = self.captures.lock();
            let Some(entry) = captures.get_mut(key) else { return };
            std::mem::replace(&mut entry._session, Arc::new(Reopening))
        };
        let inner = Arc::downgrade(self);
        let key = key.clone();
        platform::process::spawn_detached("midulive-reopen", move || {
            drop(old);
            let Some(inner) = inner.upgrade() else { return };
            let video = inner.video.lock().clone();
            let mut captures = inner.captures.lock();
            // Si entretanto la escena dejó de necesitarla (o se volvió a crear), nada que hacer.
            let Some(entry) = captures.get_mut(&key) else { return };
            if entry._session.downcast_ref::<Reopening>().is_none() {
                return;
            }
            entry._session = super::start_capture(&key, entry.slot.clone(), &video, entry.video.clone(), &inner.consuming, &inner.phone);
        });
    }

    /// Arranca las capturas que necesitan la escena (y la saliente, durante una
    /// transición) y suelta las demás. Lo mismo con la segmentación de personas.
    /// Lo que suena en las páginas web, mientras haya alguna con sonido.
    fn sync_page_audio(&self, wanted: bool) {
        let mut audio = self.page_audio.lock();
        if !wanted {
            *audio = None;
        } else if audio.is_none() {
            *audio = super::start_page_audio(&self.mixer);
        }
    }

    fn sync_captures(&self) {
        // Cerrándose, la ventana aún puede pedir cambios: ya no se abre nada.
        if !self.running.load(Ordering::Relaxed) {
            return;
        }
        let scene = self.scene.lock().clone();
        let from = self.active_transition.lock().as_ref().map(|t| t.from.clone());
        let staged = self.staged.lock().clone();
        let video = self.video.lock().clone();
        let vertical = self.vertical.lock().is_some();
        let sources: Vec<&Source> = scene
            .sources
            .iter()
            .chain(from.iter().chain(&staged).flat_map(|s| s.sources.iter()))
            .filter(|s| shown(s, vertical))
            .collect();
        let mut needed: Vec<CaptureKey> = sources.iter().filter_map(|s| CaptureKey::for_source(&s.kind)).collect();
        if self.stream_started.lock().is_some() || self.record_started.lock().is_some() {
            for key in self.standby.lock().iter() {
                if !needed.contains(key) {
                    needed.push(key.clone());
                }
            }
        }
        // Salir de su escena no desconecta al celular, pero deja de oírse.
        self.phone.set_on_air(scene.sources.iter().any(|s| s.kind == SourceKind::Phone && shown(s, vertical)));
        if self.phone.wanted() && !needed.contains(&CaptureKey::Phone) {
            needed.push(CaptureKey::Phone);
        }
        // Captura → calidad del recorte (rápida sólo si todas sus fuentes la piden)
        // y cuánto desenfocar el fondo (lo que pida la que más).
        let mut segmented: HashMap<CaptureKey, (bool, f32)> = HashMap::new();
        for source in sources.iter().filter(|s| s.effects.remove_background && s.kind.supports_background_removal()) {
            if let Some(key) = CaptureKey::for_source(&source.kind) {
                let (fast, blur) = segmented.entry(key).or_insert((true, 0.0));
                *fast &= source.effects.fast_cutout;
                *blur = blur.max(source.effects.background_blur);
            }
        }
        let sounds = needed.iter().any(|key| matches!(key, CaptureKey::Browser(source) if source.sound));
        self.sync_page_audio(sounds);
        let mut captures = self.captures.lock();
        let unused: Vec<CaptureKey> = captures.keys().filter(|key| !needed.contains(key)).cloned().collect();
        let removed: Vec<CaptureEntry> = unused.iter().filter_map(|key| captures.remove(key)).collect();
        if !removed.is_empty() {
            // Cerrar una cámara o una captura puede tardar: nunca en el hilo de
            // composición (al acabar una transición) ni en el de la interfaz.
            platform::process::spawn_detached("midulive-close-capture", move || drop(removed));
        }
        for key in needed {
            if captures.contains_key(&key) {
                continue;
            }
            let slot = Arc::new(FrameSlot::default());
            let control = matches!(key, CaptureKey::Video(_)).then(|| {
                let control = Arc::new(VideoControl::default());
                self.mixer.add_input(&control.audio);
                control
            });
            let session = super::start_capture(&key, slot.clone(), &video, control.clone(), &self.consuming, &self.phone);
            captures.insert(key, CaptureEntry { slot, video: control, segmenter: None, _session: session });
        }
        for (key, entry) in captures.iter_mut() {
            let wanted = segmented.get(key).copied();
            if entry.segmenter.as_ref().map(|s| s.fast) != wanted.map(|(fast, _)| fast) {
                entry.segmenter = wanted.map(|(fast, _)| Segmenter::start(entry.slot.clone(), fast, self.consuming.clone()));
            }
            if let (Some(segmenter), Some((_, blur))) = (&entry.segmenter, wanted) {
                segmenter.set_blur(blur);
            }
        }
        // Varias fuentes pueden compartir un vídeo: suena si alguna no está
        // silenciada y se repite si alguna lo pide.
        for (key, entry) in captures.iter() {
            let (CaptureKey::Video(path), Some(control)) = (key, &entry.video) else { continue };
            let (mut muted, mut looping) = (true, false);
            for source in &sources {
                if let SourceKind::Video { path: p, looping: l, muted: m } = &source.kind
                    && p == path
                {
                    muted &= *m;
                    looping |= *l;
                }
            }
            control.audio.set_muted(muted);
            control.looping.store(looping, Ordering::Relaxed);
        }
        // El render lee una instantánea inmutable, incluso mientras se abre una captura nueva.
        *self.capture_slots.lock() = Arc::new(captures.iter().map(|(key, entry)| {
            (key.clone(), CaptureSlot { raw: entry.slot.clone(), mask: entry.segmenter.as_ref().map(|s| s.output.clone()) })
        }).collect());
    }

    /// Progreso de la transición en curso. Si acaba de terminar, la quita y
    /// devuelve `ended = true`. `at`: hasta cuándo enseñar imágenes del vídeo.
    fn transition_progress(&self, at: Instant) -> (Option<Crossing>, bool) {
        let mut active = self.active_transition.lock();
        let Some(transition) = active.as_mut() else { return (None, false) };
        if let Some(stinger) = &mut transition.stinger {
            stinger.slot.present_through(at);
            let overlay = stinger.slot.get();
            if stinger.started.is_none() && overlay.is_some() {
                stinger.started = Some(Instant::now());
            }
            let (t, over) = match stinger.started {
                Some(started) => {
                    let t = started.elapsed().as_secs_f32() / transition.duration.as_secs_f32().max(0.001);
                    (f32::from(t * 100.0 >= stinger.settings.cut_percent as f32), t >= 1.0)
                }
                None => (0.0, transition.start.elapsed() >= STINGER_WAIT),
            };
            if over {
                if stinger.started.is_none() {
                    log::warn!("El vídeo de la transición no se ha podido abrir: cambio sin él");
                }
                *active = None;
                return (None, true);
            }
            let key = stinger.settings.green.then_some(0x00FF00);
            let overlay = overlay.map(|frame| (frame, key));
            let from = transition.from.clone();
            return (Some(Crossing { from, t, kind: transition.kind, overlay, #[cfg(windows)] animation: None }), false);
        }
        let t = transition.start.elapsed().as_secs_f32() / transition.duration.as_secs_f32().max(0.001);
        if t >= 1.0 {
            *active = None;
            return (None, true);
        }
        let crossing = Crossing {
            from: transition.from.clone(),
            t,
            kind: transition.kind,
            overlay: None,
            #[cfg(windows)]
            animation: transition.animation.clone(),
        };
        (Some(crossing), false)
    }
}

impl Engine {
    /// Crea el motor y arranca el hilo de composición. Devuelve también el canal
    /// que avisa a la UI de que hay un frame de preview nuevo.
    pub fn new(config: &Config) -> (Self, async_channel::Receiver<()>) {
        // Antes de abrir ninguna captura: la primera ya sale sin los avisos.
        super::devices::set_hide_notifications(config.hide_notifications);
        let (preview_tx, preview_rx) = async_channel::bounded(1);
        let vertical = config.vertical.enabled.then_some((config.vertical.width, config.vertical.height));
        let inner = Arc::new(Inner {
            scene: Mutex::new(Arc::new(config.active_scene().clone())),
            scene_version: AtomicU64::new(1),
            expression: AtomicU64::new(0),
            video: Mutex::new(config.video.clone()),
            vertical: Mutex::new(vertical),
            staged: Mutex::new(None),
            program_preview: Mutex::new([None, None]),
            virtual_camera: Mutex::new(None),
            transition: Mutex::new(config.transition),
            stinger: Mutex::new(config.stinger.clone()),
            #[cfg(windows)]
            animations: Mutex::default(),
            active_transition: Mutex::new(None),
            preview_canvases: Mutex::new([true, false]),
            consuming: Arc::new(AtomicBool::new(true)),
            captures: Mutex::new(HashMap::new()),
            standby: Mutex::new(standby_captures(&config.scenes, vertical.is_some())),
            capture_slots: Mutex::default(),
            phone: Arc::default(),
            audio_sessions: Mutex::new(AudioSessions::default()),
            page_audio: Mutex::default(),
            preview: Mutex::new([None, None]),
            preview_size: Mutex::new([(960, 540), (540, 960)]),
            chat_highlight: Mutex::new(None),
            twitch_alert: Mutex::new(None),
            chat_messages: Mutex::default(),
            #[cfg(windows)]
            now_playing: Arc::default(),
            replay_secs: AtomicU32::new(config.output.replay_secs),
            replay_formats: Mutex::new(config.formats(config.output.replay_formats)),
            preview_seen_ns: AtomicU64::new(super::sys::now_ns()),
            preview_tx,
            native_sizes: Mutex::new(HashMap::new()),
            chat_rects: Mutex::default(),
            mixer: Mixer::start(),
            pipeline_init: Mutex::new(()),
            session: Mutex::new(None),
            render_session: Mutex::new(None),
            output_workers: OutputWorkers::default(),
            stream_started: Mutex::new(None),
            record_started: Mutex::new(None),
            last_record_path: Mutex::new(None),
            last_record_error: Default::default(),
            render_fps_x100: AtomicU32::new(0),
            frames_lagged: AtomicU64::new(0),
            running: AtomicBool::new(true),
            cpu: Mutex::new(CpuSampler::default()),
            gpu: Mutex::new(GpuSampler::default()),
            renderer: Mutex::new(Renderer::Pending),
            enhanced: enhanced_session::Shared::default(),
        });
        #[cfg(windows)]
        inner.now_playing.want(plays_songs(&config.scenes));
        inner.phone.set_wanted(has_phone(&config.scenes));
        inner.mixer.add_input(&inner.phone.audio);
        inner.phone.set_sound(config.phone_camera.volume, config.phone_camera.muted);
        inner.phone.set_clean(config.phone_camera.clean);
        inner.phone.set_link(config.phone_camera.link());
        // VideoToolbox puede tardar en aplicar un bitrate. El compositor sólo
        // avisa al hilo de control y nunca espera a que termine ese ajuste.
        let (adapt_tx, adapt_rx) = crossbeam_channel::bounded(1);
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("midulive-bitrate".into())
            .spawn(move || {
                let mut next_revive = Instant::now();
                while adapt_rx.recv().is_ok() {
                    let Some(inner) = weak.upgrade() else { break };
                    let now = Instant::now();
                    adapt_bitrate(&inner, now);
                    if now >= next_revive {
                        next_revive = now + Duration::from_secs(1);
                        Engine { inner }.revive_enhanced();
                    }
                }
            })
            .expect("spawn bitrate thread");
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("midulive-compositor".into())
            .spawn(move || compositor_loop(weak, adapt_tx))
            .expect("spawn compositor thread");
        let engine = Self { inner };
        engine.inner.sync_captures();
        engine.apply_audio(&config.audio);
        engine.set_animation(&config.animation, config.transition.kind == TransitionKind::Animation);
        (engine, preview_rx)
    }

    pub fn mixer(&self) -> &Arc<Mixer> {
        &self.inner.mixer
    }

    // ----- escena y captura -----

    /// Los programas que tienen música puesta, para elegir uno.
    #[cfg(windows)]
    pub fn playing_apps(&self) -> Vec<String> {
        self.inner.now_playing.apps()
    }

    /// Últimos mensajes del chat, en orden, para las fuentes «Chat».
    pub fn set_chat_messages(&self, messages: Vec<crate::config::ChatMessage>) {
        *self.inner.chat_messages.lock() = Arc::new(messages);
    }

    #[cfg(test)]
    pub fn chat_messages(&self) -> Arc<Vec<crate::config::ChatMessage>> {
        self.inner.chat_messages.lock().clone()
    }

    /// Muestra (o quita) un mensaje del chat en las fuentes «Chat individual».
    pub fn set_chat_highlight(&self, chat: Option<crate::config::ChatHighlight>) {
        *self.inner.chat_highlight.lock() = chat.map(Arc::new);
        self.inner.scene_version.fetch_add(1, Ordering::Release);
    }

    /// Muestra (o quita) una alerta en las fuentes «Alertas de Twitch»: sólo la
    /// reciben los codificadores de Twitch (y el preview).
    pub fn set_twitch_alert(&self, alert: Option<crate::config::TwitchAlert>) {
        *self.inner.twitch_alert.lock() = alert.map(Arc::new);
        self.inner.scene_version.fetch_add(1, Ordering::Release);
    }

    /// Cambia la escena. Si es otra escena (no una edición de la misma), el
    /// cambio se hace con la transición configurada.
    pub fn set_scene(&self, scene: &Scene) {
        let next = Arc::new(scene.clone());
        {
            let mut current = self.inner.scene.lock();
            if current.id != next.id {
                self.begin_transition(current.clone());
            }
            *current = next;
        }
        self.inner.scene_version.fetch_add(1, Ordering::Release);
        self.inner.sync_captures();
    }

    /// Repite la transición sin cambiar de escena (p. ej. la de la granada en
    /// pleno directo). Con «Corte» no hay nada que ver: devuelve `false`.
    /// Pone la expresión `id` en los PNGtuber que la tengan (`None`, ninguna).
    pub fn set_expression(&self, id: Option<u64>) {
        let id = id.unwrap_or(0);
        if self.inner.expression.swap(id, Ordering::AcqRel) != id {
            self.inner.scene_version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn expression(&self) -> Option<u64> {
        Some(self.inner.expression.load(Ordering::Acquire)).filter(|id| *id != 0)
    }

    pub fn replay_transition(&self) -> bool {
        let current = self.inner.scene.lock().clone();
        self.begin_transition(current);
        let playing = self.inner.active_transition.lock().is_some();
        self.inner.scene_version.fetch_add(1, Ordering::Release);
        playing
    }

    /// Empieza la transición configurada desde `from` hasta la escena actual.
    fn begin_transition(&self, from: Arc<Scene>) {
                let settings = *self.inner.transition.lock();
                let stinger = (settings.kind == TransitionKind::Video).then(|| self.play_stinger());
                #[cfg(windows)]
                let animation = (settings.kind == TransitionKind::Animation).then(|| self.play_animation()).flatten();
                #[cfg(windows)]
                let length = animation.as_ref().map(|a| a.duration);
                #[cfg(not(windows))]
                let length: Option<Duration> = None;
                let duration = match &stinger {
                    _ if length.is_some() => length.unwrap_or_default(),
                    Some(Some(play)) => Duration::from_millis(play.settings.duration_ms.into()),
                    Some(None) => Duration::ZERO,
                    None => settings.duration(),
                };
                *self.inner.active_transition.lock() = (!duration.is_zero()).then(|| Transition {
                    from,
                    start: Instant::now(),
                    duration,
                    kind: settings.kind,
                    stinger: stinger.flatten(),
                    #[cfg(windows)]
                    animation,
                });
    }

    #[cfg(test)]
    pub fn scene(&self) -> Arc<Scene> {
        self.inner.scene.lock().clone()
    }

    /// Empieza el vídeo de la transición, o `None` si no se ha elegido.
    fn play_stinger(&self) -> Option<StingerPlay> {
        let settings = self.inner.stinger.lock().clone();
        if !settings.is_set() {
            return None;
        }
        let slot = Arc::new(FrameSlot::default());
        let control = Arc::new(VideoControl::default());
        control.looping.store(false, Ordering::Relaxed);
        self.inner.mixer.add_input(&control.audio);
        let video = self.inner.video.lock().clone();
        let key = CaptureKey::Video(settings.path.clone());
        let session = super::start_capture(&key, slot.clone(), &video, Some(control.clone()), &self.inner.consuming, &self.inner.phone);
        Some(StingerPlay { slot, settings, started: None, _control: control, _session: session })
    }

    /// La animación que toca, ya sonando. `None` si no hay ninguna cargada: se
    /// cambia con un fundido.
    #[cfg(windows)]
    fn play_animation(&self) -> Option<Arc<Animation>> {
        let mut animations = self.inner.animations.lock();
        let animation = animations.pick()?;
        if animations.sound && let Some(sound) = &animation.sound {
            super::chime::start(sound.clone(), Some(self.inner.mixer.clone()));
        }
        Some(animation)
    }

    /// Elige las animaciones; `on`: son la transición en uso, así que se dejan
    /// preparadas. Se leen en otro hilo.
    #[cfg(windows)]
    pub fn set_animation(&self, settings: &AnimationSettings, on: bool) {
        let mut animations = self.inner.animations.lock();
        animations.sound = settings.sound;
        animations.wanted += 1;
        let wanted = animations.wanted;
        if !on {
            animations.ready.clear();
            return;
        }
        let names = if settings.name.is_empty() { animation::list() } else { vec![settings.name.clone()] };
        if animations.ready.iter().map(|a| &a.name).eq(&names) {
            return;
        }
        animations.ready.retain(|a| names.contains(&a.name));
        drop(animations);
        let inner = self.inner.clone();
        let folder = animation::folder();
        platform::process::spawn_detached("midulive-animations", move || {
            let ready: Vec<_> = names
                .iter()
                .filter_map(|name| match Animation::load(&folder, name) {
                    Ok(animation) => Some(Arc::new(animation)),
                    Err(e) => {
                        log::warn!("Transición «{name}»: {e:#}");
                        None
                    }
                })
                .collect();
            let mut animations = inner.animations.lock();
            if animations.wanted == wanted {
                animations.ready = ready;
            }
        });
    }

    /// Su carpeta ha cambiado: la próxima vez se lee otra vez.
    #[cfg(windows)]
    pub fn forget_animation(&self, name: &str) {
        self.inner.animations.lock().ready.retain(|a| a.name != name);
    }

    #[cfg(not(windows))]
    pub fn set_animation(&self, _: &AnimationSettings, _: bool) {}

    pub fn set_stinger(&self, stinger: &Stinger) {
        *self.inner.stinger.lock() = stinger.clone();
    }

    /// Modo estudio: la escena que se prepara, que ocupa el preview sin salir
    /// en el directo. `None`: el preview enseña lo que sale.
    pub fn stage(&self, scene: Option<&Scene>) {
        let next = scene.map(|s| Arc::new(s.clone()));
        if next.is_none() && self.inner.staged.lock().is_none() {
            return;
        }
        *self.inner.staged.lock() = next;
        self.inner.scene_version.fetch_add(1, Ordering::Release);
        self.inner.sync_captures();
    }

    /// Enciende o apaga la cámara virtual, que lleva lo que sale en horizontal.
    pub fn set_virtual_camera(&self, on: bool) -> Result<()> {
        if !on {
            *self.inner.virtual_camera.lock() = None;
        } else if !self.has_virtual_camera() {
            let video = self.inner.video.lock().clone();
            let output = super::virtual_camera::Output::start((video.width, video.height), video.fps)?;
            *self.inner.virtual_camera.lock() = Some(Arc::new(output));
        }
        Ok(())
    }

    pub fn has_virtual_camera(&self) -> bool {
        self.inner.virtual_camera.lock().is_some()
    }

    /// Lo que sale, en pequeño, mientras se prepara otra escena.
    pub fn program_frame(&self, canvas: Canvas) -> Option<PixelBuffer> {
        self.inner.program_preview.lock()[ix(canvas)].clone()
    }

    /// Todas las escenas. En directo, sus pantallas, ventanas y cámaras siguen
    /// abiertas (ver `standby_captures`); se aplica en el siguiente `set_scene`.
    pub fn set_scenes(&self, scenes: &[Scene]) {
        let vertical = self.inner.vertical.lock().is_some();
        *self.inner.standby.lock() = standby_captures(scenes, vertical);
        #[cfg(windows)]
        self.inner.now_playing.want(plays_songs(scenes));
        self.inner.phone.set_wanted(has_phone(scenes));
    }

    /// Un arrastre sólo cambia la geometría. Los lectores conservan su escena
    /// y varios movimientos entre dos fotogramas pueden editar la misma copia.
    pub fn set_source_geometry(&self, id: u64, canvas: Canvas, rect: crate::config::Rect, crop: crate::config::Crop) {
        let mut staged = self.inner.staged.lock();
        let mut program = self.inner.scene.lock();
        let scene = staged.as_mut().unwrap_or(&mut program);
        if let Some(source) = Arc::make_mut(scene).sources.iter_mut().find(|s| s.id == id) {
            source.set_geometry(canvas, rect, crop);
        }
    }

    /// Oculta (o deja de ocultar) los avisos de macOS en las capturas de pantalla
    /// y del audio del sistema. Las que están en marcha se reabren al momento.
    pub fn set_hide_notifications(&self, on: bool) {
        super::devices::set_hide_notifications(on);
    }

    pub fn set_transition(&self, transition: TransitionSettings) {
        *self.inner.transition.lock() = transition;
    }

    /// ¿Hay una transición en curso? (Para pruebas e interfaz.)
    pub fn in_transition(&self) -> bool {
        self.inner.active_transition.lock().is_some()
    }

    /// Cambia resolución/fps. Se ignora el tamaño mientras hay una sesión activa.
    pub fn set_video(&self, video: &VideoSettings) {
        let live = self.inner.session.lock().is_some() || self.is_streaming() || self.is_recording();
        let mut current = self.inner.video.lock();
        let mut next = video.clone();
        if live {
            next.width = current.width;
            next.height = current.height;
            next.fps = current.fps;
        }
        let restart_captures = (current.width, current.height, current.fps) != (next.width, next.height, next.fps);
        *current = next;
        drop(current);
        self.inner.scene_version.fetch_add(1, Ordering::Release);
        if restart_captures {
            let old: Vec<_> = self.inner.captures.lock().drain().map(|(_, v)| v).collect();
            if !old.is_empty() {
                platform::process::spawn_detached("midulive-close-capture", move || drop(old));
            }
            self.inner.sync_captures();
        }
    }

    /// Activa (con su tamaño) o desactiva el lienzo vertical. Mientras se emite
    /// en vertical, el tamaño no cambia.
    pub fn set_vertical(&self, size: Option<(u32, u32)>) {
        let vertical_live = self.inner.session.lock().as_ref().is_some_and(|s| {
            s.pipelines[1].is_some() || s.enhanced.as_ref().is_some_and(|e| e.uses_vertical())
        });
        if vertical_live {
            return;
        }
        let mut current = self.inner.vertical.lock();
        if *current != size {
            *current = size;
            drop(current);
            self.inner.scene_version.fetch_add(1, Ordering::Release);
            self.inner.sync_captures();
        }
    }

    /// Lienzos que se ven en el preview (al menos uno; sin ninguno, el principal).
    pub fn set_preview_canvases(&self, canvases: &[Canvas]) {
        let mut wanted = [false; 2];
        for canvas in canvases {
            wanted[ix(*canvas)] = true;
        }
        if wanted == [false; 2] {
            wanted[ix(Canvas::Main)] = true;
        }
        let mut current = self.inner.preview_canvases.lock();
        *current = wanted;
    }

    pub fn phone(&self) -> &Arc<Phone> {
        &self.inner.phone
    }

    /// Con qué se espera al celular. Al cambiar, el que estuviera se corta.
    pub fn set_phone_link(&self, link: Option<LinkSettings>) {
        if self.inner.phone.set_link(link) {
            self.restart_capture(&SourceKind::Phone);
        }
    }

    /// Cierra y vuelve a abrir la captura de una fuente (recargar una página).
    pub fn restart_capture(&self, kind: &SourceKind) {
        if let Some(key) = CaptureKey::for_source(kind) {
            if let Some(removed) = self.inner.captures.lock().remove(&key) {
                platform::process::spawn_detached("midulive-close-capture", move || drop(removed));
            }
            self.inner.sync_captures();
        }
    }

    /// Graba `length` del micrófono con sus efectos y lo reproduce en este
    /// equipo; no sale en el directo. Bloqueante. `false`: no llegó sonido.
    pub fn try_voice(mixer: &Arc<Mixer>, length: Duration) -> bool {
        mixer.mic.start_sample(length);
        std::thread::sleep(length + Duration::from_millis(100));
        let samples = mixer.mic.take_sample();
        let heard = samples.iter().any(|x| x.abs() > 0.001);
        if heard {
            super::chime::play_here(&samples);
        }
        heard
    }

    pub fn apply_audio(&self, audio: &AudioSettings) {
        if !self.inner.running.load(Ordering::Relaxed) {
            return;
        }
        let mixer = &self.inner.mixer;
        mixer.mic.set_volume(audio.mic_volume);
        mixer.mic.set_muted(audio.mic_muted);
        mixer.mic.set_voice_processing(audio.voice_processing);
        mixer.mic.set_noise_reduction(audio.noise_reduction);
        mixer.mic.set_effects(audio.mic_effects);
        mixer.system.set_volume(audio.system_volume);
        mixer.system.set_muted(audio.system_muted);
        let mut sessions = self.inner.audio_sessions.lock();
        // Micrófono
        let want_mic = audio.mic_enabled.then(|| audio.mic_device.clone());
        let have_mic = sessions.mic.as_ref().map(|(device, _)| device.clone());
        if want_mic != have_mic {
            if let Some((_, old)) = sessions.mic.take() {
                platform::process::spawn_detached("midulive-close-capture", move || drop(old));
            }
            mixer.mic.clear();
            if let Some(device) = want_mic
                && let Some(session) = super::start_mic(device.as_deref(), mixer.mic.clone())
            {
                sessions.mic = Some((device, session));
            }
        }
        // Audio del sistema
        if audio.system_enabled != sessions.system.is_some() {
            if let Some(old) = sessions.system.take() {
                platform::process::spawn_detached("midulive-close-capture", move || drop(old));
            }
            mixer.system.clear();
            if audio.system_enabled {
                sessions.system = super::start_system_audio(mixer.system.clone());
            }
        }
        sessions.settings = audio.clone();
        drop(sessions);
        self.sync_app_audio();
    }

    /// Captura los programas por separado sólo si alguno tiene su volumen, o
    /// mientras haga falta la música aparte.
    fn sync_app_audio(&self) {
        if !self.inner.running.load(Ordering::Relaxed) {
            return;
        }
        let mixer = &self.inner.mixer;
        let mut sessions = self.inner.audio_sessions.lock();
        let audio = sessions.settings.clone();
        let needed = audio.splits_apps() || (!audio.music_apps.is_empty() && mixer.needs_music_apart());
        let want = (audio.system_enabled && needed).then(|| audio.apart());
        if want.as_ref() != sessions.apps.as_ref().map(|(apps, _)| apps) {
            sessions.apps = want.and_then(|apps| {
                let capture = super::start_app_audio(&apps, mixer)?;
                Some((apps, capture))
            });
        }
        mixer.set_apart(sessions.apps.is_some(), &audio);
    }

    /// Reabre el micrófono y las cámaras cuando su dispositivo deja de ser el
    /// adecuado o deja de funcionar (ver `AvCapture::needs_restart`): sigue al
    /// micro elegido cuando se enchufa, vuelve al predeterminado si se
    /// desenchufa y recupera una cámara que se desconecta, se para o se cuelga.
    /// En directo no cambia al nuevo predeterminado del sistema mientras el
    /// abierto funcione. Las consultas a CoreAudio/AVFoundation se hacen fuera
    /// de los cerrojos del motor para no frenar el compositor ni la interfaz.
    pub fn check_audio_devices(&self) {
        use super::devices::AvCapture;
        if !self.inner.running.load(Ordering::Relaxed) {
            return;
        }
        let follow_default = !(self.is_streaming() || self.is_recording());
        let mixer = &self.inner.mixer;
        let mic_snapshot = self.inner.audio_sessions.lock().mic.clone();
        if let Some((device, session)) = mic_snapshot
            && session.downcast_ref::<AvCapture>().is_some_and(|c| c.needs_restart(follow_default))
        {
            let mut sessions = self.inner.audio_sessions.lock();
            if sessions.mic.as_ref().is_some_and(|(_, cur)| Arc::ptr_eq(cur, &session)) {
                log::info!("Reabriendo el micrófono ({})", device.as_deref().unwrap_or("predeterminado del sistema"));
                let old = sessions.mic.take();
                mixer.mic.clear();
                if let Some(fresh) = super::start_mic(device.as_deref(), mixer.mic.clone()) {
                    sessions.mic = Some((device, fresh));
                }
                drop(sessions);
                if let Some((_, old)) = old {
                    platform::process::spawn_detached("midulive-close-capture", move || drop(old));
                }
            }
        }
        let cameras: Vec<(CaptureKey, Arc<dyn Any + Send + Sync>)> = self
            .inner
            .captures
            .lock()
            .iter()
            .filter(|(key, _)| matches!(key, CaptureKey::Camera(_)))
            .map(|(key, entry)| (key.clone(), entry._session.clone()))
            .collect();
        for (key, session) in cameras {
            if session.downcast_ref::<AvCapture>().is_some_and(|c| c.is_camera() && c.needs_restart(follow_default)) {
                log::info!("Reabriendo la cámara ({key:?})");
                self.inner.reopen_capture(&key);
            }
        }
    }

    /// Cómo está la imagen de cada fuente con captura de `scene` que se ve
    /// (para avisar antes de emitir).
    pub fn frame_health(&self, scene: &Scene) -> Vec<(u64, FrameHealth)> {
        let vertical = self.inner.vertical.lock().is_some();
        let captures = self.inner.captures.lock();
        scene
            .sources
            .iter()
            .filter(|s| shown(s, vertical))
            .filter_map(|source| {
                let key = CaptureKey::for_source(&source.kind)?;
                let health = match captures.get(&key).and_then(|entry| entry.slot.get()) {
                    None => FrameHealth::Missing,
                    // Una página puede ser transparente a propósito.
                    // Un avatar es casi todo transparente: no es una imagen negra.
                    Some(_) if matches!(source.kind, SourceKind::Browser(_) | SourceKind::Spout { .. }) => FrameHealth::Ok,
                    Some(frame) if super::sys::is_black(&frame) => FrameHealth::Black,
                    Some(_) => FrameHealth::Ok,
                };
                Some((source.id, health))
            })
            .collect()
    }

    // ----- preview -----

    pub fn preview_frame(&self, canvas: Canvas) -> Option<PixelBuffer> {
        self.inner.preview.lock()[ix(canvas)].clone()
    }

    pub fn set_preview_size(&self, canvas: Canvas, width: u32, height: u32) {
        let size = (width.clamp(64, 3840), height.clamp(64, 3840));
        let mut current = self.inner.preview_size.lock();
        current[ix(canvas)] = size;
    }

    /// La UI lo llama cada vez que dibuja el preview.
    pub fn preview_seen(&self) {
        self.inner.preview_seen_ns.store(super::sys::now_ns(), Ordering::Relaxed);
    }

    /// ¿Se está pintando el preview (ventana visible)?
    pub fn preview_visible(&self) -> bool {
        super::sys::now_ns().saturating_sub(self.inner.preview_seen_ns.load(Ordering::Relaxed)) < PREVIEW_STALE_NS
    }

    /// Dónde está el mensaje del chat en un lienzo (x, y, ancho, alto), si se ve.
    pub fn chat_rect(&self, canvas: Canvas) -> Option<(f32, f32, f32, f32)> {
        self.inner.chat_rects.lock()[ix(canvas)]
    }

    pub fn native_size(&self, source_id: u64) -> Option<(f32, f32)> {
        self.inner.native_sizes.lock().get(&source_id).copied()
    }

    // ----- sesión -----

    /// La sesión de codificación (audio incluido), creándola si hace falta.
    fn ensure_session<'a>(&self, guard: &'a mut Option<Session>, config: &Config) -> Result<&'a mut Session> {
        if guard.is_none() {
            let audio = Arc::new(AudioFanout::default());
            let sink = audio.clone();
            let started = self.inner.mixer.start_encoding(config.output.audio_bitrate_kbps, Box::new(move |pkt| sink.push(pkt)))?;
            *guard = Some(Session { pipelines: [None, None, None], recording: None, enhanced: None, audio, started });
        }
        Ok(guard.as_mut().expect("sesión creada"))
    }

    /// Codifica el audio también como lo pide cada destino: a otra frecuencia
    /// (ver `Platform::audio_rate`) o sin la música. Necesita la sesión ya creada.
    fn ensure_audio_tracks(&self, destinations: &[Destination], config: &Config) -> Result<()> {
        // Twitch con la música sólo en directo: también la mezcla sin ella, para el vídeo guardado.
        let vod = destinations.iter().filter(|d| d.vod_track).map(|_| (SAMPLE_RATE, true));
        for (rate, clean) in destinations
            .iter()
            .map(|d| (d.platform.audio_rate(), d.no_music))
            .chain(vod)
            .filter(|v| *v != (SAMPLE_RATE, false))
        {
            let Some(audio) = self.inner.session.lock().as_ref().map(|s| s.audio.clone()) else { return Ok(()) };
            self.inner.mixer.add_track(rate, if clean { Bus::Clean } else { Bus::Full }, config.output.audio_bitrate_kbps, Box::new(move |pkt| audio.push(pkt)))?;
        }
        self.sync_app_audio();
        Ok(())
    }

    /// Codifica aparte el micrófono, el equipo y la música (si se separa).
    fn ensure_stems(&self, config: &Config) -> Result<()> {
        let audio = &config.audio;
        let wanted = [
            (Bus::Mic, audio.mic_enabled),
            (Bus::Desktop, audio.system_enabled),
            (Bus::Music, audio.separates_music()),
        ];
        for (bus, _) in wanted.into_iter().filter(|(_, on)| *on) {
            let Some(fanout) = self.inner.session.lock().as_ref().map(|s| s.audio.clone()) else { return Ok(()) };
            self.inner.mixer.add_track(SAMPLE_RATE, bus, config.output.audio_bitrate_kbps, Box::new(move |pkt| fanout.push(pkt)))?;
        }
        self.sync_app_audio();
        Ok(())
    }

    /// Codificador y reparto de `feed`, creándolos si hace falta.
    /// El codificador se abre y precalienta fuera de `session.lock()` para no
    /// bloquear las consultas de estadísticas desde la interfaz.
    fn ensure_pipeline(&self, feed: Feed, config: &Config) -> Result<Arc<Hub>> {
        let canvas = feed.canvas();
        let _init = self.inner.pipeline_init.lock();
        {
            let guard = self.inner.session.lock();
            if let Some(session) = guard.as_ref()
                && let Some(pipeline) = &session.pipelines[feed_ix(feed)]
            {
                return Ok(pipeline.hub.clone());
            }
        }
        let video = self.inner.video.lock().clone();
        let out = &config.output;
        let mut vertical_changed = false;
        let canvas_size = match canvas {
            Canvas::Main => (video.width, video.height),
            Canvas::Vertical => {
                let size = (config.vertical.width, config.vertical.height);
                let mut v = self.inner.vertical.lock();
                if *v != Some(size) {
                    *v = Some(size);
                    vertical_changed = true;
                }
                size
            }
        };
        if vertical_changed {
            self.inner.sync_captures();
        }
        let (width, height) = match feed {
            Feed::YouTube => out.youtube_quality.size(canvas_size),
            _ => canvas_size,
        };
        // Las plataformas verticales no aceptan HEVC: el vertical va siempre en H.264.
        let kind = match canvas {
            Canvas::Vertical if out.encoder.is_hevc() => EncoderKind::H264Hardware,
            _ => out.encoder,
        };
        let video_kbps = config.stream_bitrate(feed);
        if video_kbps < config.feed_bitrate(feed) {
            log::info!("{width}×{height}: {video_kbps} kbps, el máximo que admiten todos sus destinos");
        }
        let info = SessionInfo {
            width,
            height,
            fps: video.fps,
            video_kbps,
            audio_kbps: out.audio_bitrate_kbps,
            hevc: kind.is_hevc(),
        };
        let hub = Arc::new(Hub::default());
        hub.push(&flv::metadata_packet(&info.stream_info()));
        let encoder_cfg = VideoEncoderConfig {
            width,
            height,
            fps: video.fps,
            bitrate_kbps: video_kbps,
            keyframe_sec: out.keyframe_interval_sec,
            kind,
            profile: out.profile,
            rate_control: out.rate_control,
            real_time: true,
            quality: None,
        };
        let sink_hub = hub.clone();
        let encoder = Arc::new(VideoEncoder::new(&encoder_cfg, Box::new(move |pkt| sink_hub.push(&pkt)))?);
        let mut guard = self.inner.session.lock();
        let session = self.ensure_session(&mut guard, config)?;
        session.audio.add(&hub);
        let governor = out.dynamic_bitrate.then(|| Mutex::new(Governor::new(video_kbps, 1)));
        session.pipelines[feed_ix(feed)] = Some(Pipeline { encoder, kind, hub: hub.clone(), info, canvas: canvas_size, governor });
        self.inner.publish_encoders(Some(session));
        drop(guard);
        // Fuerza recomposición a resolución completa en el siguiente tick.
        self.inner.scene_version.fetch_add(1, Ordering::Release);
        Ok(hub)
    }

    /// Suelta los lienzos que ya no emiten ni graban (y la sesión si no queda
    /// ninguno). El vertical sigue mientras haga falta para su repetición.
    fn end_idle_pipelines(&self) {
        let mut guard = self.inner.session.lock();
        let Some(session) = guard.as_mut() else { return };
        let busy = session.enhanced.is_some()
            || session.pipelines.iter().chain(std::iter::once(&session.recording)).flatten().any(|p| !p.hub.idle());
        let keep_vertical = busy && self.wants_vertical_replay();
        for (i, slot) in session.pipelines.iter_mut().chain(std::iter::once(&mut session.recording)).enumerate() {
            if slot.as_ref().is_some_and(|p| p.hub.idle())
                && !(keep_vertical && i == feed_ix(Feed::Vertical))
                && let Some(pipeline) = slot.take()
            {
                session.audio.remove(&pipeline.hub);
            }
        }
        if session.is_empty() {
            self.inner.mixer.stop_encoding();
            *guard = None;
        }
        self.sync_app_audio();
        self.inner.publish_encoders(guard.as_ref());
        self.inner.scene_version.fetch_add(1, Ordering::Release);
    }

    fn wants_vertical_replay(&self) -> bool {
        self.inner.replay_secs.load(Ordering::Relaxed) > 0 && self.inner.replay_formats.lock().1
    }

    /// Con el directo o la grabación en marcha, abre el lienzo vertical si la
    /// repetición también se guarda en vertical. Si no se puede, sigue sin él.
    fn ensure_replay_pipeline(&self, config: &Config) {
        if self.wants_vertical_replay()
            && let Err(e) = self.ensure_pipeline(Feed::Vertical, config)
        {
            log::warn!("La repetición va sin el vertical: {e:#}");
        }
    }

    /// Codificador propio de grabación (calidad independiente del directo).
    fn ensure_recording_pipeline(&self, config: &Config) -> Result<(Arc<Hub>, StreamInfo, KeyframeRequester)> {
        let video = self.inner.video.lock().clone();
        let Some(video_kbps) = config.output.record_quality.bitrate_kbps(video.width, video.height, video.fps) else {
            let hub = self.ensure_pipeline(Feed::Main, config)?;
            let info = self.inner.session.lock().as_ref()
                .and_then(|s| s.pipelines[0].as_ref())
                .map(|p| p.info.stream_info());
            let Some(info) = info else { bail!(tr("No hay sesión de codificación", "No encoding session")) };
            return Ok((hub, info, self.keyframe_requester(Feed::Main)));
        };
        let _init = self.inner.pipeline_init.lock();
        {
            let guard = self.inner.session.lock();
            if let Some(session) = guard.as_ref()
                && let Some(pipeline) = &session.recording
            {
                return Ok((pipeline.hub.clone(), pipeline.info.stream_info(), requester_for(&pipeline.encoder)));
            }
        }
        let out = &config.output;
        let kind = out.record_codec.encoder_kind();
        let info = SessionInfo {
            width: video.width,
            height: video.height,
            fps: video.fps,
            video_kbps,
            audio_kbps: out.audio_bitrate_kbps,
            hevc: kind.is_hevc(),
        };
        let hub = Arc::new(Hub::default());
        hub.push(&flv::metadata_packet(&info.stream_info()));
        let encoder_cfg = VideoEncoderConfig {
            width: video.width,
            height: video.height,
            fps: video.fps,
            bitrate_kbps: video_kbps,
            keyframe_sec: out.keyframe_interval_sec,
            kind,
            profile: H264Profile::High,
            rate_control: RateControl::Abr,
            real_time: false,
            quality: out.record_quality.vt_quality(),
        };
        let sink_hub = hub.clone();
        let encoder = Arc::new(VideoEncoder::new(&encoder_cfg, Box::new(move |pkt| sink_hub.push(&pkt)))?);
        let mut guard = self.inner.session.lock();
        let session = self.ensure_session(&mut guard, config)?;
        session.audio.add(&hub);
        let requester = requester_for(&encoder);
        let stream_info = info.stream_info();
        session.recording = Some(Pipeline { encoder, kind, hub: hub.clone(), info, canvas: (video.width, video.height), governor: None });
        self.inner.publish_encoders(Some(session));
        drop(guard);
        self.inner.scene_version.fetch_add(1, Ordering::Release);
        Ok((hub, stream_info, requester))
    }

    fn keyframe_requester(&self, feed: Feed) -> KeyframeRequester {
        let encoder = self.inner.session.lock().as_ref()
            .and_then(|s| s.pipelines[feed_ix(feed)].as_ref())
            .map(|p| Arc::downgrade(&p.encoder));
        Arc::new(move |_, need| {
            if let Some(encoder) = encoder.as_ref().and_then(Weak::upgrade) {
                encoder.request(need);
            }
        })
    }

    fn hub(&self, feed: Feed) -> Option<Arc<Hub>> {
        self.inner.session.lock().as_ref().and_then(|s| s.pipelines[feed_ix(feed)].as_ref()).map(|p| p.hub.clone())
    }

    /// Lo que lleva el directo; 0 si no lo hay.
    pub fn live_secs(&self) -> u64 {
        self.inner.stream_started.lock().map_or(0, |t| t.elapsed().as_secs())
    }

    pub fn is_streaming(&self) -> bool {
        self.inner.stream_started.lock().is_some()
    }

    pub fn is_recording(&self) -> bool {
        self.inner.record_started.lock().is_some()
    }

    pub fn start_stream(&self, config: &Config) -> Result<()> {
        if !self.inner.running.load(Ordering::Relaxed) {
            bail!(tr("NEXARA LIVE se está cerrando", "NEXARA LIVE is closing"));
        }
        if self.is_streaming() {
            return Ok(());
        }
        let destinations: Vec<_> =
            config.destinations.iter().filter(|d| d.enabled && d.is_configured()).map(|d| config.for_stream(d)).collect();
        if destinations.is_empty() {
            bail!(tr(
                "No hay destinos activos con servidor y clave. Configúralos en Ajustes → Emisión.",
                "No active destinations with a server and stream key. Set them up in Settings → Stream.",
            ));
        }
        // Twitch con Enhanced Broadcasting va por su cuenta (su servidor lo da Twitch).
        let (enhanced, destinations): (Vec<_>, Vec<_>) =
            destinations.into_iter().partition(|d| d.uses_enhanced(config));
        for dest in &destinations {
            super::rtmp::parse_url(&dest.server).map_err(|e| anyhow::anyhow!("{}: {e}", dest.name))?;
        }
        let groups: Vec<(Feed, Vec<_>)> = Feed::ALL
            .into_iter()
            .map(|feed| (feed, destinations.iter().filter(|d| config.dest_feed(d) == feed).cloned().collect::<Vec<_>>()))
            .filter(|(_, dests)| !dests.is_empty())
            .collect();
        let mut hubs = Vec::with_capacity(groups.len());
        for (feed, _) in &groups {
            match self.ensure_pipeline(*feed, config) {
                Ok(hub) => hubs.push(hub),
                Err(e) => {
                    self.end_idle_pipelines();
                    return Err(e);
                }
            }
        }
        if let Err(e) = self.ensure_audio_tracks(&destinations, config) {
            self.end_idle_pipelines();
            return Err(e);
        }
        for ((feed, dests), hub) in groups.iter().zip(hubs) {
            let headers = hub.headers.lock().clone();
            let broadcaster = Broadcaster::start(
                self.inner.output_workers.clone(),
                dests,
                self.broadcast_options(*feed, config),
                headers,
                self.keyframe_requester(*feed),
            );
            *hub.broadcaster.write() = Some(broadcaster);
            hub.sync_headers();
        }
        *self.inner.stream_started.lock() = Some(Instant::now());
        self.inner.sync_captures();
        let names: Vec<&str> = destinations.iter().chain(&enhanced).map(|d| d.name.as_str()).collect();
        let video = self.inner.video.lock().clone();
        log::info!(
            "Emisión iniciada: {} · {}×{}@{} · {} {} kbps · audio {} kbps",
            names.join(", "), video.width, video.height, video.fps,
            config.output.encoder.label(), config.output.video_bitrate_kbps, config.output.audio_bitrate_kbps,
        );
        for (feed, dests) in &groups {
            let names: Vec<&str> = dests.iter().map(|d| d.name.as_str()).collect();
            log::info!("Codificación {feed:?}: {} kbps → {}", config.stream_bitrate(*feed), names.join(", "));
        }
        if let Some(dest) = enhanced.first() {
            self.start_enhanced(dest, config);
        }
        self.ensure_replay_pipeline(config);
        Ok(())
    }

    fn broadcast_options(&self, feed: Feed, config: &Config) -> BroadcastOptions {
        let hevc = self
            .inner
            .session
            .lock()
            .as_ref()
            .and_then(|s| s.pipelines[feed_ix(feed)].as_ref())
            .is_some_and(|p| p.info.hevc);
        BroadcastOptions {
            hevc,
            auto_reconnect: config.output.auto_reconnect,
            // Un directo no se da por perdido: si la red o el servidor vuelven
            // dentro de una hora, el destino vuelve como mucho 10 s después.
            max_reconnect_attempts: None,
            video_tracks: 1,
        }
    }

    /// Suma un destino a la emisión en curso. Si es el primero de su lienzo,
    /// arranca el codificador de ese lienzo.
    pub fn add_destination(&self, dest: &Destination, config: &Config) -> Result<()> {
        if !self.is_streaming() {
            return Ok(());
        }
        if !dest.is_configured() {
            bail!("{}", trf!("{}: falta el servidor o la clave", "{}: missing server or stream key", dest.name));
        }
        let dest = &config.for_stream(dest);
        if dest.uses_enhanced(config) {
            self.start_enhanced(dest, config);
            return Ok(());
        }
        self.add_regular_destination(dest, config)
    }

    /// Como [`Self::add_destination`], sin Enhanced Broadcasting.
    fn add_regular_destination(&self, dest: &Destination, config: &Config) -> Result<()> {
        if !self.is_streaming() {
            return Ok(());
        }
        super::rtmp::parse_url(&dest.server).map_err(|e| anyhow::anyhow!("{}: {e}", dest.name))?;
        let feed = config.dest_feed(dest);
        let hub = self.ensure_pipeline(feed, config)?;
        if let Err(e) = self.ensure_audio_tracks(std::slice::from_ref(dest), config) {
            self.end_idle_pipelines();
            return Err(e);
        }
        self.limit_bitrate(feed, dest.platform.max_bitrate_kbps());
        let options = self.broadcast_options(feed, config);
        let requester = self.keyframe_requester(feed);
        let mut broadcaster = hub.broadcaster.write();
        match broadcaster.as_mut() {
            Some(b) => b.add(dest),
            None => {
                let headers = hub.headers.lock().clone();
                *broadcaster = Some(Broadcaster::start(
                    self.inner.output_workers.clone(), std::slice::from_ref(dest), options, headers, requester,
                ));
            }
        }
        Ok(())
    }

    /// Baja el bitrate de un lienzo que ya emite si supera `max` (el de un
    /// destino que se suma en pleno directo).
    fn limit_bitrate(&self, feed: Feed, max: u32) {
        let guard = self.inner.session.lock();
        let Some(pipeline) = guard.as_ref().and_then(|s| s.pipelines[feed_ix(feed)].as_ref()) else { return };
        if let Some(governor) = &pipeline.governor {
            governor.lock().limit(max);
        }
        let current = pipeline.encoder.bitrate_kbps();
        if current > max && pipeline.encoder.set_bitrate(max) {
            log::info!("Bitrate limitado por un destino nuevo: {current} → {max} kbps");
        }
    }

    /// Quita un destino de la emisión en curso. Si su lienzo se queda sin
    /// destinos (y no se graba), se para su codificador.
    pub fn remove_destination(&self, id: u64) {
        if self.remove_enhanced(id) {
            self.end_idle_pipelines();
            return;
        }
        let mut emptied = false;
        for feed in Feed::ALL {
            let Some(hub) = self.hub(feed) else { continue };
            let mut slot = hub.broadcaster.write();
            if let Some(b) = slot.as_mut()
                && b.remove(id)
                && b.is_empty()
            {
                slot.take();
                emptied = true;
            }
        }
        if emptied {
            self.end_idle_pipelines();
        }
    }

    /// Recupera un punto común de audio y vídeo en las publicaciones conectadas.
    pub fn resync_stream(&self) -> bool {
        let guard = self.inner.session.lock();
        let Some(session) = guard.as_ref() else { return false };
        let now = Instant::now();
        let cutoff = now.saturating_duration_since(session.started).as_millis() as u32;
        let hubs = session.pipelines.iter().flatten().map(|p| &p.hub)
            .chain(session.enhanced.iter().map(|e| &e.hub));
        let mut requested = false;
        for hub in hubs {
            if let Some(b) = hub.broadcaster.read().as_ref() {
                requested |= b.resync(cutoff);
            }
        }
        if requested { self.inner.mixer.resync(now); }
        requested
    }

    pub fn stop_stream(&self) {
        let _install = self.inner.enhanced.installing.lock();
        self.inner.enhanced.reset();
        if let Some(session) = self.inner.session.lock().as_mut() {
            session.stop_enhanced();
        }
        for feed in Feed::ALL {
            if let Some(hub) = self.hub(feed)
                && let Some(b) = hub.broadcaster.write().take()
            {
                b.stop();
            }
        }
        if let Some(started) = self.inner.stream_started.lock().take() {
            log::info!("Emisión detenida tras {} s", started.elapsed().as_secs());
        }
        self.end_idle_pipelines();
        self.inner.sync_captures();
    }

    /// Graba los lienzos que pide `record_formats`, un archivo por lienzo.
    /// Devuelve el primero (el horizontal si se graba).
    pub fn start_record(&self, config: &Config) -> Result<PathBuf> {
        if !self.inner.running.load(Ordering::Relaxed) {
            bail!(tr("NEXARA LIVE se está cerrando", "NEXARA LIVE is closing"));
        }
        if let Some(path) = self.inner.last_record_path.lock().clone().filter(|_| self.is_recording()) {
            return Ok(path);
        }
        let (horizontal, vertical) = config.formats(config.output.record_formats);
        let mut targets = Vec::new();
        if horizontal {
            match self.ensure_recording_pipeline(config) {
                Ok(target) => targets.push((target, "")),
                Err(e) => {
                    self.end_idle_pipelines();
                    return Err(e);
                }
            }
        }
        if vertical {
            let target = self.ensure_pipeline(Feed::Vertical, config).and_then(|hub| {
                let info = self.inner.session.lock().as_ref()
                    .and_then(|s| s.pipelines[feed_ix(Feed::Vertical)].as_ref())
                    .map(|p| p.info.stream_info());
                let Some(info) = info else { bail!(tr("No hay sesión de codificación", "No encoding session")) };
                Ok((hub, info, self.keyframe_requester(Feed::Vertical)))
            });
            match target {
                Ok(target) => targets.push((target, "vertical ")),
                // Con el horizontal en marcha, mejor grabar sólo ése que nada.
                Err(e) if !targets.is_empty() => log::warn!("La grabación va sin el vertical: {e:#}"),
                Err(e) => {
                    self.end_idle_pipelines();
                    return Err(e);
                }
            }
        }
        if config.output.record_tracks
            && let Err(e) = self.ensure_stems(config)
        {
            // La grabación vale más que sus pistas sueltas.
            log::warn!("La grabación va sin pistas separadas: {e:#}");
        }
        let (mut paths, mut failure) = (Vec::new(), None);
        for ((hub, info, requester), what) in targets {
            let headers = hub.headers.lock().clone();
            match Recorder::start(&config.output.record_dir, what, info, headers, requester.clone(), &self.inner.output_workers) {
                Ok(recorder) => {
                    if paths.is_empty() {
                        *self.inner.last_record_error.lock() = recorder.error.clone();
                    }
                    paths.push(recorder.path.clone());
                    *hub.recorder.write() = Some(recorder);
                    hub.sync_headers();
                    requester(None, KeyframeNeed::Now);
                }
                Err(e) => {
                    log::warn!("No se pudo grabar el lienzo {}: {e:#}", if what.is_empty() { "horizontal" } else { "vertical" });
                    failure.get_or_insert(e);
                }
            }
        }
        let Some(path) = paths.into_iter().next() else {
            self.end_idle_pipelines();
            return Err(failure.unwrap_or_else(|| anyhow::anyhow!(tr("No hay nada que grabar", "Nothing to record"))));
        };
        *self.inner.record_started.lock() = Some(Instant::now());
        *self.inner.last_record_path.lock() = Some(path.clone());
        self.inner.sync_captures();
        self.ensure_replay_pipeline(config);
        Ok(path)
    }

    /// Aplica la duración y los lienzos de la repetición de `config` (0 s:
    /// ninguna). Con otra duración se empieza de nuevo.
    pub fn set_replay(&self, config: &Config) {
        let secs = config.output.replay_secs;
        let formats = config.formats(config.output.replay_formats);
        let new_secs = self.inner.replay_secs.swap(secs, Ordering::Relaxed) != secs;
        let new_formats = std::mem::replace(&mut *self.inner.replay_formats.lock(), formats) != formats;
        if !new_secs && !new_formats {
            return;
        }
        if new_secs && let Some(session) = self.inner.session.lock().as_ref() {
            session.place_replay(0, formats);
        }
        if self.inner.session.lock().is_some() {
            self.ensure_replay_pipeline(config);
            // Suelta el vertical si ya no hace falta y coloca la repetición.
            self.end_idle_pipelines();
        }
    }

    /// ¿Se está guardando una repetición? Sólo con el directo o la grabación en marcha.
    pub fn replay_ready(&self) -> bool {
        self.inner.session.lock().as_ref().is_some_and(|s| s.replay_pipelines().any(|p| p.hub.replay.lock().is_some()))
    }

    /// Toma la repetición tal como está ahora, de cada lienzo que la guarda. Lo
    /// que devuelve la escribe en `dir` (un archivo por lienzo): ejecutarlo
    /// fuera del hilo de la interfaz.
    pub fn take_replay(&self, dir: &str) -> Result<impl FnOnce() -> Result<Vec<PathBuf>> + Send + 'static> {
        let take = |p: &Pipeline, what: &'static str| {
            let packets = p.hub.replay.lock().as_ref()?.packets();
            (!packets.is_empty()).then(|| (what, p.info.stream_info(), p.hub.headers.lock().clone(), packets))
        };
        let found: Vec<_> = self.inner.session.lock().as_ref().map(|s| {
            let horizontal = s.replay_pipelines().find_map(|p| take(p, tr("repetición ", "replay ")));
            let vertical = s.pipelines[feed_ix(Feed::Vertical)].as_ref().and_then(|p| take(p, tr("repetición vertical ", "vertical replay ")));
            horizontal.into_iter().chain(vertical).collect()
        }).unwrap_or_default();
        if found.is_empty() {
            bail!(tr("La repetición necesita que estés en directo o grabando", "Replays need you to be live or recording"));
        }
        let dir = dir.to_string();
        Ok(move || {
            let (mut saved, mut failure) = (Vec::new(), None);
            for (what, info, headers, packets) in found {
                match recorder::save_clip(&dir, what, &info, &headers, &packets) {
                    Ok(path) => saved.push(path),
                    Err(e) => {
                        log::warn!("No se pudo guardar la {what}: {e:#}");
                        failure.get_or_insert(e);
                    }
                }
            }
            match failure {
                Some(e) if saved.is_empty() => Err(e),
                _ => Ok(saved),
            }
        })
    }

    /// El archivo que se está grabando y los segundos que lleva.
    pub fn recording(&self) -> Option<(PathBuf, u64)> {
        let secs = self.inner.record_started.lock().as_ref()?.elapsed().as_secs();
        Some((self.inner.last_record_path.lock().clone()?, secs))
    }

    /// Para la grabación y devuelve sus archivos (el horizontal primero).
    pub fn stop_record(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let hubs: Vec<Arc<Hub>> = {
            let guard = self.inner.session.lock();
            guard.as_ref().map(|s| {
                s.recording.iter().chain(&s.pipelines[0]).chain(&s.pipelines[1]).map(|p| p.hub.clone()).collect()
            }).unwrap_or_default()
        };
        for hub in hubs {
            if let Some(r) = hub.recorder.write().take() {
                // Al cerrarse el canal, el grabador drena la cola y finaliza el archivo.
                paths.push(r.path);
            }
        }
        *self.inner.record_started.lock() = None;
        self.inner.mixer.remove_stems();
        self.end_idle_pipelines();
        self.inner.sync_captures();
        paths
    }

    /// Picos de audio desde la última lectura (para los vúmetros).
    pub fn levels(&self) -> Levels {
        let mixer = &self.inner.mixer;
        Levels {
            mic: mixer.mic.take_peak(),
            system: mixer.system.take_peak(),
            master: mixer.take_master_peak(),
            mic_live: mixer.mic.is_live(),
            system_live: mixer.system.is_live(),
            mic_clipping: mixer.mic.clipping(),
        }
    }

    pub fn stats(&self) -> Stats {
        let inner = &self.inner;
        // Cada lock en su propia sentencia: los temporales de un literal de struct
        // viven hasta el final de la expresión y se bloquearían entre sí.
        let stream_started = *inner.stream_started.lock();
        let record_started = *inner.record_started.lock();
        let mut stats = Stats {
            render_fps: inner.render_fps_x100.load(Ordering::Relaxed) as f32 / 100.0,
            frames_lagged: inner.frames_lagged.load(Ordering::Relaxed),
            stream_secs: stream_started.map(|t| t.elapsed().as_secs()).unwrap_or(0),
            record_secs: record_started.map(|t| t.elapsed().as_secs()).unwrap_or(0),
            streaming: stream_started.is_some(),
            recording: record_started.is_some(),
            ..Stats::default()
        };
        let session = inner.session.lock();
        self.enhanced_stats(session.as_ref(), &mut stats);
        if let Some(session) = session.as_ref() {
            for (feed, pipeline) in Feed::ALL.into_iter().zip(&session.pipelines) {
                let Some(pipeline) = pipeline else { continue };
                stats.frames_encoded += pipeline.encoder.frames_encoded();
                stats.frames_failed += pipeline.encoder.frames_failed();
                stats.encoders.push(EncoderStatus {
                    canvas: feed.canvas(),
                    kind: pipeline.kind,
                    hardware: pipeline.encoder.hardware(),
                    detail: (feed == Feed::YouTube).then(|| "YouTube".into()),
                });
                stats.bitrates.push(FeedBitrate {
                    feed,
                    current: pipeline.encoder.bitrate_kbps(),
                    target: pipeline.info.video_kbps,
                });
                if let Some(b) = pipeline.hub.broadcaster.read().as_ref() {
                    for status in b.statuses() {
                        let kbps = status.kbps.load(Ordering::Relaxed);
                        stats.total_kbps += kbps;
                        stats.dests.push(DestStats {
                            id: status.id,
                            state: Some(status.state()),
                            kbps,
                            dropped_frames: status.dropped_frames.load(Ordering::Relaxed),
                            late_frames: status.late_frames.load(Ordering::Relaxed),
                            total_frames: status.total_frames.load(Ordering::Relaxed),
                            target_kbps: pipeline.info.video_kbps + pipeline.info.audio_kbps,
                            reduced: b.behind(status.id) || pipeline.encoder.bitrate_kbps() < pipeline.info.video_kbps * 95 / 100,
                            qp: pipeline.encoder.qp(),
                        });
                    }
                }
                if let Some(r) = pipeline.hub.recorder.read().as_ref() {
                    stats.record_bytes = r.bytes.load(Ordering::Relaxed);
                }
            }
            if let Some(recording) = &session.recording {
                if session.pipelines[0].is_none() {
                    stats.frames_encoded += recording.encoder.frames_encoded();
                }
                stats.frames_failed += recording.encoder.frames_failed();
                stats.encoders.push(EncoderStatus {
                    canvas: Canvas::Main,
                    kind: recording.kind,
                    hardware: recording.encoder.hardware(),
                    detail: Some(tr("Grabación", "Recording").into()),
                });
                if let Some(r) = recording.hub.recorder.read().as_ref() {
                    stats.record_bytes = r.bytes.load(Ordering::Relaxed);
                }
            }
        }
        drop(session);
        stats.record_error = inner.last_record_error.lock().lock().clone();
        let (pc, cpu, mem) = inner.cpu.lock().sample();
        (stats.pc_cpu_percent, stats.cpu_percent) = (pc, cpu);
        stats.mem_mb = mem;
        let renderer = inner.renderer.lock().clone();
        stats.gpu = inner.gpu.lock().sample(&renderer);
        stats
    }

    /// Espera a que terminen las salidas y, en Windows, a soltar el micrófono y
    /// las demás capturas: salir con ellas abiertas puede colgar el servicio de audio.
    pub fn wait_for_outputs(&self) {
        self.inner.output_workers.wait();
        #[cfg(windows)]
        if !self.inner.running.load(Ordering::Relaxed) {
            let started = Instant::now();
            // Se sueltan de una en una: con varios programas sonando, son varias.
            let left = platform::wasapi::wait_closed(Duration::from_secs(10));
            if left.is_empty() {
                log::info!("Audio soltado al cerrar en {} ms", started.elapsed().as_millis());
            } else {
                log::warn!("El audio no se soltó a tiempo al cerrar: {}", left.join("; "));
            }
        }
    }

    pub fn shutdown(&self) {
        self.stop_stream();
        self.stop_record();
        self.inner.running.store(false, Ordering::Relaxed);
        #[cfg(windows)]
        platform::wasapi::set_closing(true);
        self.inner.mixer.shutdown();
        *self.inner.page_audio.lock() = None;
        self.inner.captures.lock().clear();
        *self.inner.capture_slots.lock() = Arc::default();
        *self.inner.audio_sessions.lock() = AudioSessions::default();
    }
}

// =====================================================================
// Bitrate dinámico
// =====================================================================

const ADAPT_INTERVAL: Duration = Duration::from_millis(250);

struct Governor {
    target: u32,
    minimum: u32,
    last_sample: Option<Instant>,
    last_change: Option<Instant>,
    calm_since: Option<Instant>,
    previous: HashMap<u64, QueueSample>,
}

impl Governor {
    fn new(target: u32, tracks: usize) -> Self {
        let minimum = (tracks as u32 * 100).max(300).min(target);
        Self { target, minimum, last_sample: None, last_change: None, calm_since: None, previous: HashMap::new() }
    }

    /// No volver a subir por encima de `max`.
    fn limit(&mut self, max: u32) {
        self.target = self.target.min(max);
        self.minimum = self.minimum.min(self.target);
    }

    /// Con varios destinos manda el más sano: si la subida no da abasto se
    /// saturan todos y se baja; si sólo uno va lento (su servidor, su ruta),
    /// él descarta frames sin rebajar la calidad de los demás.
    fn step(&mut self, samples: &[QueueSample], current: u32, now: Instant) -> Option<u32> {
        let interval = self.last_sample.replace(now).map(|t| now.saturating_duration_since(t));
        let since_change = self.last_change.map_or(Duration::MAX, |t| now.saturating_duration_since(t));
        let mut next: Option<u32> = None;
        let mut calm = false;
        self.previous.retain(|id, _| samples.iter().any(|s| s.id == *id));
        for &sample in samples {
            let previous = self.previous.insert(sample.id, sample);
            let full = previous.map_or(sample.overflows > 0, |p| sample.overflows > p.overflows);
            calm |= !full && sample.fill <= 0.05;
            let draining = previous.is_some_and(|p| sample.fill + 0.02 < p.fill);
            let sustained = sample.fill >= 0.16 && previous.is_some_and(|p| p.fill >= 0.10);
            let throughput = previous.zip(interval).filter(|(_, dt)| !dt.is_zero()).map(|(p, dt)| {
                let bytes = sample.video_bytes.saturating_sub(p.video_bytes);
                (bytes as f64 * 8.0 * 0.90 / (1000.0 * dt.as_secs_f64())) as u32
            });
            let surge = previous.is_some_and(|p| sample.fill - p.fill > 0.10)
                && throughput.is_some_and(|kbps| kbps < current / 3);
            let urgent = full || surge || sample.fill >= 0.55;
            let proposal = 'proposal: {
                if !full && (draining || !(sustained || urgent)) {
                    break 'proposal current;
                }
                let cooldown = if urgent { Duration::from_millis(500) } else { Duration::from_secs(1) };
                if since_change < cooldown {
                    break 'proposal current;
                }
                // Sólo una cola con trabajo pendiente permite estimar la capacidad de subida.
                let measured = throughput.filter(|_| surge || previous.is_some_and(|p| p.fill >= 0.10));
                // Tras una bajada pueden quedar fotogramas grandes en la cola. Si ya sale
                // vídeo al ritmo necesario, deja que se vacíe antes de recortar más calidad.
                if !full && measured.is_some_and(|kbps| kbps >= current * 95 / 100) {
                    break 'proposal current;
                }
                let ceiling = current * 3 / 4;
                let (bitrate, floor) = match measured {
                    Some(0) => (current / 2, self.target / 4),
                    Some(kbps) => (kbps, self.minimum),
                    None => (ceiling, self.target / 4),
                };
                bitrate.min(if full { ceiling } else { current }).max(floor).max(self.minimum).min(current)
            };
            next = Some(next.map_or(proposal, |n| n.max(proposal)));
        }
        let mut next = next.unwrap_or(current);
        if !calm {
            self.calm_since = None;
        } else {
            let since = *self.calm_since.get_or_insert(now);
            if current < self.target && now.saturating_duration_since(since) >= Duration::from_secs(10)
                && since_change >= Duration::from_secs(5) {
                next = (current + (self.target / 10).max(100)).min(self.target);
            }
        }
        if next == current {
            return None;
        }
        self.last_change = Some(now);
        Some(next)
    }
}

fn adapt_bitrate(inner: &Inner, now: Instant) {
    let Some(session) = inner.session.try_lock() else { return };
    let Some(session) = session.as_ref() else { return };
    enhanced_session::adapt_enhanced(session, now);
    for pipeline in session.pipelines.iter().flatten() {
        let Some(governor) = &pipeline.governor else { continue };
        let broadcaster = pipeline.hub.broadcaster.read();
        let Some(broadcaster) = broadcaster.as_ref() else { continue };
        let samples = broadcaster.queue_samples();
        let current = pipeline.encoder.bitrate_kbps();
        if let Some(kbps) = governor.lock().step(&samples, current, now)
            && pipeline.encoder.set_bitrate(kbps)
        {
            log::info!("Bitrate dinámico: {current} → {kbps} kbps ({}×{})", pipeline.info.width, pipeline.info.height);
        }
    }
}

// =====================================================================
// Hilo de composición
// =====================================================================

const PREVIEW_STALE_NS: u64 = 1_500_000_000;
const PREVIEW_POKE_NS: u64 = 700_000_000;

/// Suavizado de las transiciones (entra y sale despacio).
pub(super) fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

struct RenderInput {
    slot: CaptureSlot,
    generation: (u64, u64),
    size_only: bool,
    last_size: Option<(usize, usize)>,
}

impl RenderInput {
    fn changed(&mut self) -> bool {
        let generation = self.slot.generation();
        if std::mem::replace(&mut self.generation, generation) == generation {
            return false;
        }
        if !self.size_only {
            return true;
        }
        // Aunque no aporte píxeles, el editor necesita el tamaño nativo para el recorte.
        let size = self.slot.frame().map(|s| (s.frame.width(), s.frame.height()));
        std::mem::replace(&mut self.last_size, size) != size
    }
}

/// Entradas resueltas para una escena y un lienzo. Sólo las fuentes que se ven
/// invalidan el frame. Una fuente con máscara sigue la generación del par
/// (imagen, máscara) en cuanto Vision entrega su primer resultado.
struct RenderScene {
    original: Arc<Scene>,
    layout: Arc<Scene>,
    size: (u32, u32),
    frames: HashMap<usize, RenderInput>,
    /// Final (ms UNIX) y segundos visibles en la última comprobación.
    clocks: Vec<(u64, u64)>,
}

impl RenderScene {
    fn resolve(original: &Arc<Scene>, canvas: Canvas, size: (u32, u32), slots: &CaptureSlots) -> Self {
        let layout = match canvas {
            Canvas::Main => original.clone(),
            Canvas::Vertical => Arc::new(original.for_canvas(canvas)),
        };
        let (w, h) = (size.0 as f32, size.1 as f32);
        let background = layout.sources.iter().rposition(|s| {
            s.visible && matches!(s.kind, SourceKind::Color { .. }) && s.opacity >= 1.0
                && s.x <= 0.0 && s.y <= 0.0 && s.x + s.w >= w && s.y + s.h >= h
        });
        let mut frames = HashMap::new();
        let mut clocks = Vec::new();
        for (i, source) in layout.sources.iter().enumerate() {
            if !source.visible || source.w < 1.0 || source.h < 1.0 || source.opacity <= 0.001 {
                continue;
            }
            if let Some(key) = CaptureKey::for_source(&source.kind)
                && let Some(mut slot) = slots.get(&key).cloned()
            {
                if !source.effects.remove_background {
                    slot.mask = None;
                }
                let outside = source.x >= w || source.y >= h || source.x + source.w <= 0.0 || source.y + source.h <= 0.0;
                let size_only = background.is_some_and(|bg| i < bg) || (outside && !source.effects.shadow);
                frames.insert(i, RenderInput { slot, generation: (0, 0), size_only, last_size: None });
            }
            if let SourceKind::Countdown(c) = &source.kind
                && let CountdownState::Running { ends_at_ms } = c.state
            {
                clocks.push((ends_at_ms, u64::MAX));
            }
        }
        Self { original: original.clone(), layout, size, frames, clocks }
    }

    fn changed(&mut self, now_ms: u64) -> bool {
        let mut changed = false;
        for input in self.frames.values_mut() {
            changed |= input.changed();
        }
        if !self.clocks.is_empty() {
            for (end, previous) in &mut self.clocks {
                let seconds = end.saturating_sub(now_ms).div_ceil(1000);
                changed |= std::mem::replace(previous, seconds) != seconds;
            }
        }
        changed
    }

    fn layers(&self, comp: &mut Compositor, now_ms: u64) -> Vec<super::compositor::Layer> {
        comp.compose_at(&self.layout, now_ms, |i| self.frames.get(&i)?.slot.frame())
    }
}

/// Encola todos los pases del lienzo en Metal (`commit`) sin bloquear la CPU aún.
fn submit_scene(
    comp: &mut Compositor,
    scene: &RenderScene,
    from: Option<(&RenderScene, &Crossing)>,
    now_ms: u64,
    target: Target,
    preview_size: Option<(u32, u32)>,
) -> Option<(super::compositor::PendingRender, Option<Vec<super::compositor::Layer>>)> {
    // Las de un `compose` anterior ya no valen.
    comp.take_twitch_layers();
    let Some((from, crossing)) = from else {
        let mut layers = scene.layers(comp, now_ms);
        on_top_in_preview(comp, target, &mut layers);
        let pending = comp
            .submit_frame(&layers, target, preview_size)
            .or_else(|| preview_size.and_then(|_| comp.submit_frame(&layers, target, None)))?;
        return Some((pending, Some(layers)));
    };
    let (t, overlay) = (crossing.t, &crossing.overlay);
    let (mut first, mut second, opacity) = match crossing.kind {
        #[cfg(windows)]
        TransitionKind::Animation if let Some(animation) = &crossing.animation => {
            let mut layers = if t < animation.cut { from } else { scene }.layers(comp, now_ms);
            layers.extend(comp.animation_layers(animation, t));
            (layers, None, 1.0)
        }
        TransitionKind::FadeToBlack => {
            let (shown, opacity) = if t < 0.5 { (from, 1.0 - ease(t * 2.0)) } else { (scene, ease(t * 2.0 - 1.0)) };
            (shown.layers(comp, now_ms), None, opacity)
        }
        TransitionKind::Video => {
            let mut layers = if t < 0.5 { from } else { scene }.layers(comp, now_ms);
            layers.extend(overlay.as_ref().map(|(frame, key)| comp.stinger_layer(frame.clone(), *key)));
            (layers, None, 1.0)
        }
        TransitionKind::Move => {
            let (mixed, origins) = super::motion::blend(&from.layout, &scene.layout, t);
            let layers = comp.compose_at(&mixed, now_ms, |i| {
                let (scene, i) = match origins[i] {
                    Origin::From(i) => (from, i),
                    Origin::To(i) => (scene, i),
                };
                scene.frames.get(&i)?.slot.frame()
            });
            (layers, None, 1.0)
        }
        TransitionKind::Fade | TransitionKind::Cut | TransitionKind::Animation => {
            (from.layers(comp, now_ms), Some(scene.layers(comp, now_ms)), ease(t))
        }
    };
    on_top_in_preview(comp, target, second.as_mut().unwrap_or(&mut first));
    let mut submit = |preview| comp.submit_transition(&first, second.as_deref(), opacity, target, preview);
    let pending = submit(preview_size).or_else(|| preview_size.and_then(|_| submit(None)))?;
    Some((pending, None))
}

/// En el preview sin emisión, lo que sólo va a Twitch se pinta encima de todo,
/// como en la copia para Twitch. En la salida de programa se queda en `comp`.
fn on_top_in_preview(comp: &mut Compositor, target: Target, layers: &mut Vec<super::compositor::Layer>) {
    if matches!(target, Target::Preview(..))
        && let Some(twitch) = comp.take_twitch_layers()
    {
        layers.extend(twitch.layers);
    }
}

/// La salida que se ve en el preview: la que lleva lo de Twitch, si la hay.
fn shown_output<'a>(twitch: &'a Option<(PixelBuffer, bool)>, out: &'a Option<PixelBuffer>) -> Option<&'a PixelBuffer> {
    twitch.as_ref().map(|(frame, _)| frame).or(out.as_ref())
}

/// Peticiones de keyframe a un codificador de una sola pista (sin retenerlo).
fn requester_for(encoder: &Arc<VideoEncoder>) -> KeyframeRequester {
    let weak = Arc::downgrade(encoder);
    Arc::new(move |_, need| {
        if let Some(encoder) = weak.upgrade() {
            encoder.request(need);
        }
    })
}

fn lcm(a: u64, b: u64) -> u64 {
    fn gcd(a: u64, b: u64) -> u64 { if b == 0 { a } else { gcd(b, a % b) } }
    (a / gcd(a, b).max(1)).saturating_mul(b)
}

fn time_stage<T>(enabled: bool, elapsed: &mut Duration, work: impl FnOnce() -> T) -> T {
    let Some(start) = enabled.then(Instant::now) else { return work() };
    let result = work();
    *elapsed += start.elapsed();
    result
}

/// Indica a macOS que la sesión tiene plazos de audio/vídeo también cuando
/// la ventana pasa al fondo. Impide el reposo por inactividad mientras haya
/// codificación; la pantalla puede apagarse y el token se libera al parar.
/// Con una pantalla o ventana capturada en directo, impide también que se
/// apague la pantalla: apagada, la captura se queda en negro o congelada (y
/// muchos monitores externos se desconectan y paran la captura).
struct LiveActivity {
    _activity: platform::process::Activity,
    keeps_display: bool,
}

impl LiveActivity {
    #[cfg(windows)]
    fn start(keep_display: bool) -> Self {
        let activity = platform::process::Activity::begin(keep_display, "Recording or streaming in progress");
        Self { _activity: activity, keeps_display: keep_display }
    }

    #[cfg(target_os = "macos")]
    fn start(keep_display: bool) -> Self {
        use objc2_foundation::{NSActivityOptions, ns_string};
        let mut options = NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical;
        if keep_display {
            options |= NSActivityOptions::IdleDisplaySleepDisabled;
        }
        let activity = platform::process::Activity::begin(options, ns_string!("Grabación o transmisión en curso"));
        Self { _activity: activity, keeps_display: keep_display }
    }
}

fn compositor_loop(weak: Weak<Inner>, adapt_tx: crossbeam_channel::Sender<()>) {
    // Cada frame tiene plazo: sin QoS interactiva el `sleep` hasta el siguiente
    // tick despierta ~2 ms tarde por la holgura de temporizadores de macOS.
    platform::process::set_thread_qos(platform::process::ThreadQos::UserInteractive);
    // Prepara los pipelines una vez, antes de poner en marcha el reloj.
    // El vertical comparte Metal y sólo reserva sus buffers cuando se usa.
    let metal = loop {
        let Some(inner) = weak.upgrade() else { return };
        if !inner.running.load(Ordering::Relaxed) {
            return;
        }
        if let Some(metal) = crate::autoreleasepool(|| MetalResources::prepare()) {
            break metal;
        }
        *inner.renderer.lock() = Renderer::Failed;
        drop(inner);
        std::thread::sleep(Duration::from_millis(500));
    };
    // Los dos lienzos y, detrás, los mismos para la escena que se prepara.
    let mut comps = [0; 4].map(|_| Compositor::new(metal.clone()));
    let [main_comp, others @ ..] = &mut comps;
    others.iter_mut().for_each(|comp| comp.share_images(main_comp));
    if let Some(inner) = weak.upgrade() {
        *inner.renderer.lock() = comps[0].renderer();
    }
    let mut outputs: [Option<PixelBuffer>; 2] = [None, None];
    // La salida con las capas que sólo van a Twitch encima, y si es sólo para el
    // preview (una prueba). Sin alerta a la vista, `None`.
    let mut twitch_outputs: [Option<(PixelBuffer, bool)>; 2] = [None, None];
    let mut next = Instant::now();
    let mut last_started = None;
    let mut live_activity = None;
    let mut previous_tick = None;
    let mut frame_index = 0u64;
    let mut last_version = 0u64;
    let mut last_slots = Arc::<CaptureSlots>::default();
    let mut scenes: [Option<RenderScene>; 2] = [None, None];
    let mut outgoing: [Option<RenderScene>; 2] = [None, None];
    let mut staged_scenes: [Option<RenderScene>; 2] = [None, None];
    let mut last_stage_size = [(0, 0); 2];
    let mut was_live = [false; 2];
    let mut was_preview = [false; 2];
    let mut last_preview_size = [(0, 0); 2];
    let mut last_poke_ns = 0u64;
    let mut fps_window = Instant::now();
    let mut fps_frames = 0u32;
    let mut next_adapt = Instant::now();
    let mut render_failures = 0u64;
    let profile = super::frame_timings_enabled();

    loop {
        let Some(inner) = weak.upgrade() else { break };
        if !inner.running.load(Ordering::Relaxed) {
            break;
        }
        let begin = profile.then(Instant::now);
        let video = inner.video.lock().clone();
        let vertical = *inner.vertical.lock();
        let session = inner.render_session.lock().clone();
        let live = session.as_ref().map_or(&[None, None], |s| &s.encoders);
        let started = session.as_ref().map(|s| s.started);
        // La cámara virtual necesita la salida aunque no se emita ni se grabe.
        let camera = inner.virtual_camera.lock().clone();
        let any_live = live.iter().any(Option::is_some) || camera.is_some();
        let keep_display = any_live
            && last_slots.iter().any(|(key, _)| matches!(key, CaptureKey::Display { .. } | CaptureKey::Window(_)));
        if any_live != live_activity.is_some()
            || live_activity.as_ref().is_some_and(|a: &LiveActivity| a.keeps_display != keep_display)
        {
            // La nueva antes de soltar la anterior: el sistema no ve un hueco.
            let next = crate::autoreleasepool(|| any_live.then(|| LiveActivity::start(keep_display)));
            live_activity = next;
        }
        let now_ns = super::sys::now_ns();
        let preview_enabled =
            now_ns.saturating_sub(inner.preview_seen_ns.load(Ordering::Relaxed)) < PREVIEW_STALE_NS;
        if !preview_enabled && now_ns.saturating_sub(last_poke_ns) >= PREVIEW_POKE_NS {
            // Nadie está pintando el preview. Se avisa de vez en cuando: si la ventana
            // vuelve a ser visible, pintará, marcará `preview_seen` y se reanuda.
            last_poke_ns = now_ns;
            let _ = inner.preview_tx.try_send(());
        }
        inner.consuming.store(any_live || preview_enabled, Ordering::Relaxed);

        if !any_live && !preview_enabled {
            // Nada que renderizar: ventana oculta y sin emisión.
            if was_live.contains(&true) || was_preview.contains(&true) {
                outputs = [None, None];
                twitch_outputs = [None, None];
                *inner.preview.lock() = [None, None];
                *inner.program_preview.lock() = [None, None];
                comps[0].clear_images();
                scenes = [None, None];
                staged_scenes = [None, None];
                outgoing = [None, None];
                last_slots = Arc::default();
                for comp in &mut comps {
                    comp.release_unused_pools(false, false);
                }
            }
            was_preview = [false; 2];
            was_live = [false; 2];
            drop(inner);
            std::thread::sleep(Duration::from_millis(100));
            next = Instant::now();
            previous_tick = None;
            continue;
        }

        let fps = if any_live || !video.eco_preview { video.fps } else { video.fps.min(30) }.max(1);
        let interval = Duration::from_nanos(1_000_000_000 / fps as u64);
        let now = Instant::now();
        if started.is_some() && started != last_started {
            next = now;
            previous_tick = None;
            frame_index = 0;
            fps_window = now;
            fps_frames = 0;
        }
        last_started = started;
        if next > now {
            drop(inner);
            std::thread::sleep(next - now);
            continue;
        }
        let (index, tick, following) = super::sys::video_ticks(now, fps);
        next = following;
        if started.is_some_and(|start| tick < start) {
            continue;
        }
        let skipped = match previous_tick.replace((fps, index)) {
            Some((old_fps, last)) if old_fps == fps => index.saturating_sub(last + 1),
            _ => 0,
        };
        if skipped > 0 {
            inner.frames_lagged.fetch_add(skipped, Ordering::Relaxed);
        }
        frame_index += skipped;

        let (transition, transition_ended) = inner.transition_progress(tick + interval / 2);
        if transition_ended {
            // Ya no hacen falta las capturas de la escena saliente.
            inner.sync_captures();
        }
        let version = inner.scene_version.load(Ordering::Acquire);
        let scene = inner.scene.lock().clone();
        let staged = inner.staged.lock().clone();
        let slots = inner.capture_slots.lock().clone();
        let slots_changed = !Arc::ptr_eq(&last_slots, &slots);
        last_slots = slots;
        for (_, slot) in last_slots.iter() {
            slot.raw.present_through(tick + interval / 2);
        }
        // El vertical sólo se puede ver si existe; si no queda ninguno, el principal.
        let mut preview_target = *inner.preview_canvases.lock();
        preview_target[ix(Canvas::Vertical)] &= vertical.is_some() || live[1].is_some();
        if preview_target == [false; 2] {
            preview_target[ix(Canvas::Main)] = true;
        }
        let preview_target = preview_target.map(|wanted| wanted && preview_enabled);
        let is_live = [live[0].is_some() || camera.is_some(), live[1].is_some()];
        let settings_changed = version != last_version;
        last_version = version;
        comps.iter_mut().for_each(|comp| comp.set_clock(tick));
        if settings_changed || transition_ended || was_live != is_live || was_preview != preview_target {
            let mut keep = HashMap::new();
            let sources = scene
                .sources
                .iter()
                .chain(transition.iter().map(|c| &c.from).chain(&staged).flat_map(|s| s.sources.iter()));
            for source in sources {
                let rasterized = matches!(source.kind, SourceKind::Image { .. } | SourceKind::Text { .. }
                    | SourceKind::Chat(_) | SourceKind::ChatFeed(_) | SourceKind::Countdown(_)
                    | SourceKind::TwitchAlerts(_) | SourceKind::NowPlaying(_) | SourceKind::Goal(_)
                    | SourceKind::Widget(_) | SourceKind::Avatar(_));
                let visible = ((is_live[0] || preview_target[0]) && source.visible)
                    || ((is_live[1] || preview_target[1]) && source.layout(Canvas::Vertical).visible);
                *keep.entry(source.id).or_default() |= rasterized && visible;
            }
            let chat = inner.chat_highlight.lock().clone();
            let alert = inner.twitch_alert.lock().clone();
            for comp in &mut comps {
                comp.retain_sources(&keep, chat.clone());
                comp.set_twitch_alert(alert.clone());
            }
        }
        let chat_messages = inner.chat_messages.lock().clone();
        let feeds_changed = comps.each_mut().map(|comp| comp.update_feeds(&chat_messages, any_live));
        #[cfg(windows)]
        let feeds_changed = {
            let songs = inner.now_playing.songs();
            let voice = inner.mixer.mic.voice_level();
            let expression = Some(inner.expression.load(Ordering::Acquire)).filter(|id| *id != 0);
            let mut changed = feeds_changed;
            for (comp, changed) in comps.iter_mut().zip(&mut changed) {
                *changed |= comp.update_songs(&songs, any_live);
                *changed |= comp.update_voice(voice, expression);
                *changed |= comp.goals_moving() | comp.widgets_moving() | comp.alert_gif_moving();
            }
            changed
        };
        let stage_size = *inner.preview_size.lock();
        // Con una escena en preparación, lo que sale se ve en pequeño.
        let preview_size = if staged.is_some() { stage_size.map(|(w, h)| (w / 4, h / 4)) } else { stage_size };
        let mut new_preview: [Option<PixelBuffer>; 2] = [None, None];
        let mut new_staged: [Option<PixelBuffer>; 2] = [None, None];
        let mut sizes: [Option<(u32, u32)>; 2] = [None, None];

        let mut program = Duration::ZERO;
        let mut preview = Duration::ZERO;
        let mut submit = Duration::ZERO;

        // Sin este pool, los objetos autoliberados de CoreImage (y con ellos los
        // frames que referencian) se acumularían para siempre en este hilo.
        crate::autoreleasepool(|| {
            let wall_ms = crate::config::now_ms();
            enum Submitted {
                None,
                Program {
                    pending: super::compositor::PendingRender,
                    fallback_layers: Option<Vec<super::compositor::Layer>>,
                    wants_preview: bool,
                },
                ProgramFailed { wants_preview: bool },
                PreviewOnly(super::compositor::PendingRender),
            }
            let mut submitted: [Submitted; 2] = [Submitted::None, Submitted::None];

            // Fase 1: preparar y enviar (`commit`) ambos lienzos a Metal sin esperar,
            // de modo que la GPU encadene el vertical detrás del principal sin huecos.
            for canvas in Canvas::ALL {
                let i = ix(canvas);
                let encoder = &live[i];
                let wants_preview = preview_target[i];
                if was_live[i] != is_live[i] || was_preview[i] != wants_preview {
                    comps[i].release_unused_pools(is_live[i], wants_preview);
                }
                if !is_live[i] && !wants_preview {
                    outputs[i] = None;
                    twitch_outputs[i] = None;
                    scenes[i] = None;
                    outgoing[i] = None;
                    continue;
                }
                let size = match (encoder, canvas) {
                    (Some((_, size)), _) => size.canvas,
                    (None, Canvas::Main) => (video.width, video.height),
                    (None, Canvas::Vertical) => match vertical {
                        Some(size) => size,
                        None => continue,
                    },
                };
                sizes[i] = Some(size);
                let comp = &mut comps[i];
                comp.set_canvas(size.0, size.1);
                // La escena se coloca igual; sólo se compone con más píxeles si
                // alguna codificación los pide.
                #[cfg(windows)]
                comp.set_output(encoder.as_ref().map_or(size, |(_, size)| size.output));
                let refresh = slots_changed || scenes[i].as_ref().is_none_or(|s| s.size != size || !Arc::ptr_eq(&s.original, &scene));
                if refresh {
                    scenes[i] = Some(RenderScene::resolve(&scene, canvas, size, &last_slots));
                }
                let shown = scenes[i].as_mut().unwrap();
                let inputs_changed = shown.changed(wall_ms);
                let from = transition.as_ref().map(|crossing| {
                    let from = &crossing.from;
                    if slots_changed || outgoing[i].as_ref().is_none_or(|s| s.size != size || !Arc::ptr_eq(&s.original, from)) {
                        outgoing[i] = Some(RenderScene::resolve(from, canvas, size, &last_slots));
                    }
                    (outgoing[i].as_ref().unwrap(), crossing)
                });
                let rerender = inputs_changed || refresh || settings_changed || transition_ended || from.is_some()
                    || was_live[i] != is_live[i] || (is_live[i] && outputs[i].is_none())
                    || comp.waiting_for_images() || comp.has_fresh_images()
                    || comp.animating() || comp.needs_chat_settle() || feeds_changed[i];
                let preview_changed = wants_preview && (!was_preview[i] || preview_size[i] != last_preview_size[i]);
                if rerender || preview_changed {
                    if is_live[i] {
                        if rerender {
                            // VT retiene los frames en vuelo. Suelta nuestra referencia antes de
                            // pedir otro IOSurface para que el pool pueda volver a usarlo.
                            outputs[i] = None;
                            twitch_outputs[i] = None;
                            // Con una alerta de Twitch, el preview sale de la copia que la lleva.
                            let scaled = (wants_preview && !comp.shows_twitch_alert()).then_some(preview_size[i]);
                            let enqueued = time_stage(profile, &mut program, || {
                                submit_scene(comp, shown, from, wall_ms, Target::Program, scaled)
                            });
                            submitted[i] = match enqueued {
                                Some((pending, fallback_layers)) => {
                                    Submitted::Program { pending, fallback_layers, wants_preview }
                                }
                                None => Submitted::ProgramFailed { wants_preview },
                            };
                        } else if wants_preview && let Some(out) = shown_output(&twitch_outputs[i], &outputs[i]) {
                            let (w, h) = preview_size[i];
                            let layer = comp.full_layer(out.clone(), 1.0);
                            if let Some(pending) = time_stage(profile, &mut preview, || {
                                comp.submit_frame(&[layer], Target::Preview(w, h), None)
                            }) {
                                submitted[i] = Submitted::PreviewOnly(pending);
                            }
                        }
                    } else {
                        outputs[i] = None;
                        twitch_outputs[i] = None;
                        let target = Target::Preview(preview_size[i].0, preview_size[i].1);
                        if let Some((pending, _)) = time_stage(profile, &mut preview, || {
                            submit_scene(comp, shown, from, wall_ms, target, None)
                        }) {
                            submitted[i] = Submitted::PreviewOnly(pending);
                        }
                    }
                }
            }

            for canvas in Canvas::ALL {
                let i = ix(canvas);
                let (Some(staged), Some(size), true) = (&staged, sizes[i], preview_target[i]) else {
                    staged_scenes[i] = None;
                    continue;
                };
                let comp = &mut comps[2 + i];
                comp.set_canvas(size.0, size.1);
                let refresh = slots_changed
                    || staged_scenes[i].as_ref().is_none_or(|s| s.size != size || !Arc::ptr_eq(&s.original, staged));
                if refresh {
                    staged_scenes[i] = Some(RenderScene::resolve(staged, canvas, size, &last_slots));
                }
                let shown = staged_scenes[i].as_mut().unwrap();
                let render = shown.changed(wall_ms) || refresh || settings_changed || !was_preview[i]
                    || stage_size[i] != last_stage_size[i] || comp.waiting_for_images() || comp.has_fresh_images()
                    || comp.animating() || comp.needs_chat_settle() || feeds_changed[2 + i];
                if render {
                    let target = Target::Preview(stage_size[i].0, stage_size[i].1);
                    new_staged[i] = time_stage(profile, &mut preview, || {
                        let (pending, _) = submit_scene(comp, shown, None, wall_ms, target, None)?;
                        comp.complete_render(pending).map(|(frame, _)| frame)
                    });
                }
            }

            // Los GOP empiezan en ticks que reciben todos los codificadores de
            // ambos lienzos (mcm de sus divisores): las calidades de Twitch
            // pueden repartirse entre los dos.
            let align = live.iter().flatten().flat_map(|(encoders, _)| encoders)
                .fold(1u64, |acc, (_, d, _)| lcm(acc, u64::from((*d).max(1))));
            // Fase 2: esperar la finalización en GPU y enviar las salidas a VideoToolbox.
            for (canvas, sub) in Canvas::ALL.into_iter().zip(submitted) {
                let i = ix(canvas);
                let encoder = &live[i];
                let comp = &mut comps[i];
                match sub {
                    Submitted::None => {}
                    Submitted::Program { pending, fallback_layers, wants_preview } => {
                        let completed = time_stage(profile, &mut program, || comp.complete_render(pending))
                            .or_else(|| {
                                fallback_layers.and_then(|layers| {
                                    time_stage(profile, &mut program, || {
                                        comp.render(&layers, Target::Program).map(|f| (f, None))
                                    })
                                })
                            });
                        if let Some((output, scaled)) = completed {
                            outputs[i] = Some(output);
                            new_preview[i] = scaled;
                        } else {
                            render_failures += 1;
                            if render_failures.is_power_of_two() {
                                log::warn!("La composición del lienzo {canvas:?} falló ({render_failures} veces)");
                            }
                        }
                        // Lo que sólo va a Twitch, encima de la salida común y en otro
                        // buffer: los demás destinos y la grabación no lo reciben.
                        let twitch = comp.take_twitch_layers();
                        let for_twitch = encoder.as_ref().is_some_and(|(encoders, _)| encoders.iter().any(|e| e.2));
                        if let (Some(twitch), Some(out)) = (twitch, &outputs[i])
                            && (wants_preview || (for_twitch && !twitch.preview_only))
                        {
                            let mut layers = Vec::with_capacity(twitch.layers.len() + 1);
                            layers.push(comp.full_layer(out.clone(), 1.0));
                            layers.extend(twitch.layers);
                            let scaled = wants_preview.then_some(preview_size[i]);
                            let variant = time_stage(profile, &mut program, || {
                                comp.render_frame(&layers, Target::Program, scaled)
                            });
                            if let Some((variant, scaled)) = variant {
                                twitch_outputs[i] = Some((variant, twitch.preview_only));
                                new_preview[i] = scaled.or(new_preview[i].take());
                            }
                        }
                        if wants_preview && new_preview[i].is_none() && let Some(out) = shown_output(&twitch_outputs[i], &outputs[i]) {
                            let (w, h) = preview_size[i];
                            new_preview[i] = time_stage(profile, &mut preview, || comp.render_preview_from_output(out, w, h));
                        }
                    }
                    Submitted::ProgramFailed { wants_preview } => {
                        render_failures += 1;
                        if render_failures.is_power_of_two() {
                            log::warn!("La composición del lienzo {canvas:?} falló ({render_failures} veces)");
                        }
                        comp.take_twitch_layers();
                        if wants_preview && let Some(out) = shown_output(&twitch_outputs[i], &outputs[i]) {
                            let (w, h) = preview_size[i];
                            new_preview[i] = time_stage(profile, &mut preview, || comp.render_preview_from_output(out, w, h));
                        }
                    }
                    Submitted::PreviewOnly(pending) => {
                        new_preview[i] = time_stage(profile, &mut preview, || {
                            comp.complete_render(pending).map(|(frame, _)| frame)
                        });
                    }
                }
                // También sin cambios: si no le llega nada, la cámara se da por apagada.
                if let (Some(camera), Some(out), Canvas::Main) = (&camera, &outputs[i], canvas) {
                    camera.slot.publish(out.clone());
                }
                if let (Some((encoders, _)), Some(out), Some(started)) = (encoder, &outputs[i], started) {
                    let pts = tick.saturating_duration_since(started).as_millis() as u64;
                    let tick = FrameTick { index: frame_index, fps, align };
                    let twitch = match &twitch_outputs[i] {
                        Some((variant, false)) => variant,
                        _ => out,
                    };
                    time_stage(profile, &mut submit, || {
                        for (encoder, divisor, for_twitch) in encoders {
                            let divisor = (*divisor).max(1) as u64;
                            if frame_index % divisor == 0 {
                                let frame = if *for_twitch { twitch } else { out };
                                encoder.encode_at(frame, pts, 1000 * divisor / fps as u64, tick);
                            }
                        }
                    });
                }
            }
        });

        if transition_ended {
            for comp in &comps {
                comp.finish_transition();
            }
        }
        let preview_removed = [0, 1].map(|i| was_preview[i] && !preview_target[i]);
        last_preview_size = preview_size;
        last_stage_size = stage_size;
        was_preview = preview_target;
        was_live = is_live;
        if transition.is_none() {
            outgoing = [None, None];
        }
        let shown = if staged.is_some() { 2 } else { 0 };
        *inner.chat_rects.lock() = [comps[shown].chat_rect, comps[shown + 1].chat_rect];
        let sizes_changed = comps.each_mut().map(Compositor::take_sizes_changed);
        if sizes_changed.contains(&true) {
            let mut merged: HashMap<u64, (f32, f32)> = HashMap::new();
            for comp in comps.iter().rev() {
                merged.extend(comp.native_sizes.iter().map(|(k, v)| (*k, *v)));
            }
            let mut sizes = inner.native_sizes.lock();
            if *sizes != merged {
                *sizes = merged;
            }
        }
        // `new_preview` es lo que sale; con una escena en preparación va a su recuadro.
        let mut program_changed = false;
        if staged.is_some() {
            let program = std::mem::replace(&mut new_preview, new_staged);
            let mut stored = inner.program_preview.lock();
            for (slot, frame) in stored.iter_mut().zip(program) {
                if frame.is_some() {
                    *slot = frame;
                    program_changed = true;
                }
            }
        } else {
            *inner.program_preview.lock() = [None, None];
        }
        if program_changed || preview_removed.contains(&true) || new_preview.iter().any(Option::is_some) {
            let mut stored = inner.preview.lock();
            for ((slot, preview), removed) in stored.iter_mut().zip(new_preview).zip(preview_removed) {
                if removed || preview.is_some() {
                    *slot = preview;
                }
            }
            drop(stored);
            let _ = inner.preview_tx.try_send(());
        }

        frame_index += 1;
        fps_frames += 1;
        let elapsed = fps_window.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let fps_now = fps_frames as f32 / elapsed.as_secs_f32();
            inner.render_fps_x100.store((fps_now * 100.0) as u32, Ordering::Relaxed);
            fps_window = Instant::now();
            fps_frames = 0;
        }
        let now = Instant::now();
        if any_live && now >= next_adapt {
            next_adapt = now + ADAPT_INTERVAL;
            let _ = adapt_tx.try_send(());
        }
        if let Some(begin) = begin {
            let end = Instant::now();
            let total = end.saturating_duration_since(begin);
            let other = total.saturating_sub(program).saturating_sub(preview).saturating_sub(submit);
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            log::info!(
                "frame live={is_live:?} saltados={skipped} programa={:.2} preview={:.2} envío_vt={:.2} otros={:.2} total={:.2} margen={:.2} ms",
                ms(program),
                ms(preview),
                ms(submit),
                ms(other),
                ms(total),
                ms(interval) - ms(end.saturating_duration_since(tick)),
            );
        }
    }
}

#[cfg(test)]
#[test]
fn recording_quality_uses_dedicated_high_bitrate_encoder_and_releases_cleanly() {
    use crate::config::{RecordCodec, RecordQuality};
    let files = tempfile::tempdir().unwrap();
    for (codec, expected_kind) in [
        (RecordCodec::Hevc, EncoderKind::HevcHardware),
        (RecordCodec::H264, EncoderKind::H264Hardware),
    ] {
        let mut cfg = Config::default();
        cfg.audio.mic_enabled = false;
        cfg.audio.system_enabled = false;
        cfg.video.width = 1280;
        cfg.video.height = 720;
        cfg.video.fps = 30;
        cfg.output.video_bitrate_kbps = 2500;
        cfg.output.record_dir = files.path().to_str().unwrap().to_owned();
        cfg.output.record_quality = RecordQuality::High;
        cfg.output.record_codec = codec;

        let (engine, _preview) = Engine::new(&cfg);
        let path = engine.start_record(&cfg).unwrap();
        {
            let guard = engine.inner.session.lock();
            let session = guard.as_ref().unwrap();
            assert!(session.pipelines[0].is_none(), "no crea pipeline de emisión sólo por grabar");
            let rec = session.recording.as_ref().expect("codificador dedicado de grabación");
            assert_eq!(rec.kind, expected_kind);
            assert_eq!(rec.info.hevc, codec == RecordCodec::Hevc);
            assert_eq!(rec.info.video_kbps, RecordQuality::High.bitrate_kbps(1280, 720, 30).unwrap());
            assert!(rec.info.video_kbps > cfg.output.video_bitrate_kbps);
            assert!(rec.governor.is_none(), "el bitrate dinámico de red no debe degradar la grabación");
        }
        let stats = engine.stats();
        assert!(stats.encoders.iter().any(|e| e.detail.as_deref() == Some("Grabación") && e.kind == expected_kind));
        std::thread::sleep(Duration::from_millis(200));
        engine.stop_record();
        engine.wait_for_outputs();
        assert!(engine.inner.session.lock().is_none(), "al parar la grabación se suelta la sesión");
        assert!(engine.stats().record_error.is_none());
        assert!(path.metadata().unwrap().len() > 0);
        engine.shutdown();
    }
}

/// Mezcla, micrófono, equipo y música: cada una en su pista, y al parar no
/// queda ninguna codificándose.
#[cfg(test)]
#[test]
fn a_recording_can_carry_separate_audio_tracks() {
    let files = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    // En las pruebas no se abre ningún dispositivo: son pistas en silencio.
    (cfg.audio.mic_enabled, cfg.audio.system_enabled) = (true, true);
    cfg.audio.music_apps = vec!["Spotify.exe".into()];
    cfg.output.record_dir = files.path().to_str().unwrap().to_owned();
    cfg.output.record_tracks = true;
    let (engine, _preview) = Engine::new(&cfg);
    let path = engine.start_record(&cfg).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    engine.stop_record();
    engine.wait_for_outputs();
    assert!(engine.stats().record_error.is_none());
    let data = std::fs::read(&path).unwrap();
    let count = |tag: &[u8]| data.windows(tag.len()).filter(|w| *w == tag).count();
    assert_eq!((count(b"tkhd"), count(b"soun")), (5, 4));
    if let Some(keep) = std::env::var_os("KEEP_TRACKS") {
        std::fs::copy(&path, keep).unwrap();
    }
    cfg.output.record_tracks = false;
    let path = engine.start_record(&cfg).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    engine.stop_record();
    engine.wait_for_outputs();
    let data = std::fs::read(&path).unwrap();
    assert_eq!(data.windows(4).filter(|w| *w == b"soun").count(), 1);
    engine.shutdown();
}

#[cfg(test)]
#[test]
#[ignore = "50 ciclos con codificación de hardware, MP4 y RTMP local"]
fn repeated_publications_release_native_sessions() {
    use crate::config::Platform;
    let files = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.audio.mic_enabled = false;
    cfg.audio.system_enabled = false;
    cfg.output.record_dir = files.path().to_str().unwrap().to_owned();
    let mut destination = Destination::new(Platform::Custom);
    destination.key = "selftest".into();
    destination.enabled = true;
    cfg.destinations = vec![destination];
    let (engine, _preview) = Engine::new(&cfg);
    for _ in 0..50 {
        let (port, received) = fake_server();
        cfg.destinations[0].server = format!("rtmp://127.0.0.1:{port}/live");
        let recording = engine.start_record(&cfg).unwrap();
        engine.start_stream(&cfg).unwrap();
        let (encoder, hub) = {
            let guard = engine.inner.session.lock();
            let pipeline = guard.as_ref().unwrap().pipelines[0].as_ref().unwrap();
            (Arc::downgrade(&pipeline.encoder), Arc::downgrade(&pipeline.hub))
        };
        let mut media = [false; 2];
        let deadline = Instant::now() + Duration::from_secs(5);
        while !media.iter().all(|seen| *seen) {
            let m = received.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
            if m.payload.get(1) == Some(&1) {
                media[0] |= m.type_id == 9;
                media[1] |= m.type_id == 8;
            }
        }
        engine.stop_stream();
        engine.stop_record();
        engine.wait_for_outputs();
        assert!(engine.stats().record_error.is_none());
        assert!(recording.metadata().unwrap().len() > 0);
        // El compositor puede conservar el último snapshot hasta su siguiente tick.
        let deadline = Instant::now() + Duration::from_secs(2);
        while encoder.strong_count() != 0 || hub.strong_count() != 0 {
            assert!(Instant::now() < deadline, "la sesión detenida aún retiene el codificador o sus salidas");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    engine.shutdown();
}

#[cfg(test)]
#[test]
fn only_visible_inputs_and_completed_masks_invalidate_each_canvas() {
    use super::sys::{BufferPool, ColorMatrix};
    #[cfg(target_os = "macos")]
    use objc2_core_video::kCVPixelFormatType_32BGRA;
    #[cfg(windows)]
    use platform::cv::formats::kCVPixelFormatType_32BGRA;

    let size = (1280, 720);
    let mut scene = Scene::new("Captura compartida");
    let mut raw = Source::new("Original", SourceKind::Window { window_id: 1, title: String::new() }, size);
    let mut masked = Source::new("Recortada", raw.kind.clone(), size);
    let mut hidden = raw.layout(Canvas::Main);
    hidden.visible = false;
    raw.set_layout(Canvas::Vertical, hidden);
    masked.effects.remove_background = true;
    masked.set_layout(Canvas::Vertical, masked.layout(Canvas::Main));
    masked.visible = false;
    scene.sources.extend([raw, masked]);
    let scene = Arc::new(scene);
    let raw = Arc::<FrameSlot>::default();
    let mask = Arc::<MaskedSlot>::default();
    let slots = HashMap::from([(CaptureKey::Window(1), CaptureSlot { raw: raw.clone(), mask: Some(mask.clone()) })]);
    let mut main = RenderScene::resolve(&scene, Canvas::Main, size, &slots);
    let mut vertical = RenderScene::resolve(&scene, Canvas::Vertical, size, &slots);
    let frame = BufferPool::new(16, 16, kCVPixelFormatType_32BGRA, ColorMatrix::Bt709).unwrap().next().unwrap();
    raw.publish(frame.clone());
    assert!(main.changed(0) && vertical.changed(0), "hasta la primera máscara ambos usan el original");
    assert!(!main.changed(0) && !vertical.changed(0));
    mask.publish(frame.clone(), frame.clone(), None);
    assert!(!main.changed(0) && vertical.changed(0));
    raw.publish(frame.clone());
    assert!(main.changed(0) && !vertical.changed(0));
    mask.publish(frame.clone(), frame, None);
    assert!(!main.changed(0) && vertical.changed(0));
}

#[cfg(test)]
#[test]
fn covered_capture_only_invalidates_on_resize_and_resumes_on_reveal() {
    use super::sys::{BufferPool, ColorMatrix};
    #[cfg(target_os = "macos")]
    use objc2_core_video::kCVPixelFormatType_32BGRA;
    #[cfg(windows)]
    use platform::cv::formats::kCVPixelFormatType_32BGRA;

    let size = (128, 72);
    let mut scene = Scene::new("Cartela sobre vídeo");
    scene.sources.push(Source::new("Vídeo", SourceKind::Window { window_id: 1, title: String::new() }, size));
    scene.sources.push(Source::new("Cartela", SourceKind::Color { rgb: 0 }, size));
    let raw = Arc::<FrameSlot>::default();
    let slots = HashMap::from([(CaptureKey::Window(1), CaptureSlot { raw: raw.clone(), mask: None })]);
    let mut scene = Arc::new(scene);
    let mut render = RenderScene::resolve(&scene, Canvas::Main, size, &slots);
    let frame = |w| BufferPool::new(w, 16, kCVPixelFormatType_32BGRA, ColorMatrix::Bt709).unwrap().next().unwrap();
    raw.publish(frame(16));
    assert!(render.changed(0));
    raw.publish(frame(16));
    assert!(!render.changed(0));
    raw.publish(frame(24));
    assert!(render.changed(0), "el editor recibe los cambios de tamaño");
    Arc::make_mut(&mut scene).sources[1].opacity = 0.99;
    let mut render = RenderScene::resolve(&scene, Canvas::Main, size, &slots);
    assert!(render.changed(0));
    raw.publish(frame(24));
    assert!(render.changed(0), "la transparencia vuelve a mostrar la captura");
}

#[cfg(test)]
#[test]
fn frame_grid_recovers_after_a_stall_without_losing_phase() {
    for fps in [24, 30, 60] {
        let (_, _, start) = super::sys::video_ticks(Instant::now(), fps);
        let (idx, current, next) = super::sys::video_ticks(start, fps);
        assert_eq!(current, start);
        assert_eq!(super::sys::video_ticks(next - Duration::from_nanos(1), fps).0, idx);
        let hour = Duration::from_secs(3600);
        assert_eq!(super::sys::video_ticks(start + hour, fps), (idx + 3600 * u64::from(fps), start + hour, next + hour));
    }
}

#[cfg(test)]
mod governor_tests {
    use super::{ADAPT_INTERVAL, Governor, QueueSample};
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    fn sample(fill: f32, overflows: u64, video_bytes: u64) -> QueueSample {
        QueueSample { id: 1, fill, overflows, video_bytes }
    }

    #[test]
    fn lowers_on_sustained_backlog_and_recovers_slowly() {
        let start = Instant::now();
        let mut g = Governor::new(6000, 1);
        let mut step = |tick, fill, overflows, bytes, current| {
            g.step(&[sample(fill, overflows, bytes)], current, start + ADAPT_INTERVAL * tick)
        };
        assert_eq!(step(0, 0.0, 0, 0, 6000), None);
        assert_eq!(step(1, 0.3, 0, 100_000, 6000), None, "tolera una ráfaga");
        assert_eq!(step(2, 0.4, 0, 225_000, 6000), Some(3600), "90 % de los 4000 kbps enviados");
        assert_eq!(step(3, 0.6, 1, 225_000, 3600), None, "no baja dos veces seguidas");
        assert_eq!(step(4, 0.8, 2, 225_000, 3600), Some(1800));
        assert_eq!(step(8, 0.4, 2, 500_000, 1800), None, "ya está vaciándose");
        let mut current = 1800;
        let mut raises = Vec::new();
        for tick in 9..200 {
            if let Some(next) = step(tick, 0.0, 2, 500_000, current) {
                raises.push((tick, next));
                current = next;
            }
        }
        assert_eq!(raises[0], (49, 2400));
        assert_eq!(raises[1], (69, 3000));
        assert_eq!(current, 6000);
    }

    #[test]
    fn one_slow_destination_does_not_lower_the_others() {
        let start = Instant::now();
        let mut g = Governor::new(10_000, 1);
        let at = |tick| start + ADAPT_INTERVAL * tick;
        let slow = |fill, overflows| QueueSample { id: 1, fill, overflows, video_bytes: 0 };
        let healthy = |bytes| QueueSample { id: 2, fill: 0.0, overflows: 0, video_bytes: bytes };
        let mut current = 10_000;
        for tick in 0..120u32 {
            let fill = (0.2 + tick as f32 * 0.05).min(1.0);
            if let Some(next) = g.step(&[slow(fill, u64::from(tick / 4)), healthy(u64::from(tick) * 300_000)], current, at(tick)) {
                current = next;
            }
        }
        assert_eq!(current, 10_000, "un servidor lento no debe rebajar al resto");
        // Si todos se saturan (la subida no da abasto), sí baja.
        let both = |tick: u32| [slow(0.6, u64::from(tick)), QueueSample { id: 2, fill: 0.6, overflows: u64::from(tick), video_bytes: 0 }];
        let lowered = (120..130).find_map(|tick| g.step(&both(tick), current, at(tick)));
        assert!(lowered.is_some_and(|kbps| kbps < 10_000));
    }

    #[test]
    fn ignores_offline_destinations_and_respects_floor() {
        let start = Instant::now();
        let mut g = Governor::new(2000, 1);
        let mut current = 2000;
        for i in 0..16 {
            current = g.step(&[sample(0.9, i, 0)], current, start + ADAPT_INTERVAL * i as u32).unwrap_or(current);
        }
        assert_eq!(current, 500);
        for i in 16..100 {
            assert_eq!(g.step(&[], current, start + ADAPT_INTERVAL * i), None);
        }
    }

    #[test]
    fn handles_an_uplink_drop_with_three_tracks() {
        for (fps, uplink_kbps) in [(30, 4000), (60, 2000), (60, 4000), (60, 8000), (60, 16000)] {
            simulate_uplink(fps, uplink_kbps);
        }
    }

    // Cola FIFO con tres calidades y AAC. Limita la lectura durante 5 s y
    // cuenta los bytes de vídeo al terminar cada paquete, como el emisor RTMP.
    fn simulate_uplink(track_fps: u32, uplink_kbps: u32) {
        let start = Instant::now();
        let mut governor = Governor::new(12000, 3);
        let mut current = 12000;
        let mut queue = VecDeque::<(u64, u64)>::new();
        let mut sent_video = 0u64;
        let mut lost = 0;
        let mut peak = 0;
        let mut lowest = current;
        let mut recovered_peak = 0;
        // Tres pistas de vídeo: la cola de la conexión multipista es tres veces la de una.
        const CAPACITY: usize = super::super::output::QUEUE_CAPACITY * 3;
        for ms in 0..9000u32 {
            for (fps, share) in [(track_fps, 65), (track_fps, 25), (track_fps, 10), (47, 0)] {
                if (ms + 1) * fps / 1000 == ms * fps / 1000 { continue; }
                let bytes = if share == 0 { 160000 / 8 / fps } else { current * 1000 * share / 100 / 8 / fps };
                if queue.len() == CAPACITY { lost += 1; } else { queue.push_back((bytes as u64, if share == 0 { 0 } else { bytes as u64 })); }
            }
            let mut budget = if (1000..6000).contains(&ms) { u64::from(uplink_kbps) / 8 } else { 2000 };
            while let Some((bytes, video)) = queue.front_mut() {
                let n = budget.min(*bytes);
                budget -= n;
                *bytes -= n;
                if *bytes == 0 {
                    sent_video += *video;
                    queue.pop_front();
                }
                if budget == 0 { break; }
            }
            peak = peak.max(queue.len());
            if ms >= 8000 { recovered_peak = recovered_peak.max(queue.len()); }
            if ms % 250 == 0 {
                let input = sample(queue.len() as f32 / CAPACITY as f32, lost, sent_video);
                if let Some(next) = governor.step(&[input], current, start + Duration::from_millis(ms as u64)) {
                    current = next;
                    lowest = lowest.min(current);
                }
            }
        }
        println!("{track_fps} fps, subida {uplink_kbps} kbps: cola {peak}/{CAPACITY}, descartes {lost}, bitrate mínimo {lowest}");
        assert_eq!(lost, 0);
        if uplink_kbps < 12000 {
            assert!(lowest < uplink_kbps);
        } else {
            assert_eq!(lowest, 12000, "un enlace sano conserva la calidad configurada");
        }
        assert!(recovered_peak <= 4, "tras recuperarse el enlace sólo queda la ráfaga de un frame");
    }
}

/// Uso del procesador (sobre todos sus núcleos, como el Administrador de
/// tareas) del PC y del proceso, y memoria física del proceso.
#[derive(Default)]
struct CpuSampler {
    /// Cuándo, y segundos del proceso, del PC ocupado y del PC en total.
    last: Option<(Instant, f64, f64, f64)>,
    pc: f32,
    cpu: f32,
    mem: f32,
}

impl CpuSampler {
    fn sample(&mut self) -> (f32, f32, f32) {
        let now = Instant::now();
        if self.last.is_some_and(|(t, ..)| now.saturating_duration_since(t) < Duration::from_millis(900)) {
            return (self.pc, self.cpu, self.mem);
        }
        let app = platform::process::cpu_time_secs();
        if let Some((busy, total)) = platform::process::system_cpu_secs() {
            if let Some((_, app_before, busy_before, total_before)) = self.last {
                let all = total - total_before;
                if all > 0.0 {
                    let part = |used: f64| (used / all * 100.0).clamp(0.0, 100.0) as f32;
                    (self.pc, self.cpu) = (part(busy - busy_before), part(app - app_before));
                }
            }
            self.last = Some((now, app, busy, total));
        }
        if let Some(footprint) = platform::process::phys_footprint() {
            self.mem = footprint as f32 / (1024.0 * 1024.0);
        }
        (self.pc, self.cpu, self.mem)
    }
}

#[cfg(test)]
#[test]
fn processor_use_is_out_of_every_core() {
    let mut sampler = CpuSampler::default();
    sampler.sample();
    // Un hilo a tope no llega ni a la mitad de un procesador de varios núcleos.
    let end = Instant::now() + Duration::from_millis(950);
    while Instant::now() < end {
        std::hint::spin_loop();
    }
    let (pc, app, _) = sampler.sample();
    assert!(app > 0.5 && app <= pc + 1.0 && pc <= 100.0, "app {app}, PC {pc}");
}

#[cfg(test)]
#[test]
fn live_keeps_captures_of_other_scenes_open() {
    let mut cfg = Config::default();
    cfg.audio.mic_enabled = false;
    cfg.audio.system_enabled = false;
    let window = |id| Source::new("Ventana", SourceKind::Window { window_id: id, title: String::new() }, (1920, 1080));
    let mut hidden = window(3);
    hidden.visible = false;
    let mut other = Scene::new("Otra");
    other.sources = vec![window(2), hidden, Source::new("Fondo", SourceKind::Color { rgb: 0 }, (1920, 1080))];
    cfg.scenes[0].sources.push(window(1));
    cfg.scenes.push(other);
    let (engine, _preview) = Engine::new(&cfg);
    let open = || {
        let mut keys: Vec<_> = engine.inner.captures.lock().keys().cloned().collect();
        keys.sort_by_key(|k| format!("{k:?}"));
        keys
    };
    engine.set_scene(&cfg.scenes[0]);
    assert_eq!(open(), [CaptureKey::Window(1)]);
    // En directo también la de la otra escena (no la oculta); al terminar se cierra.
    *engine.inner.stream_started.lock() = Some(Instant::now());
    engine.set_scenes(&cfg.scenes);
    engine.set_scene(&cfg.scenes[0]);
    assert_eq!(open(), [CaptureKey::Window(1), CaptureKey::Window(2)]);
    engine.set_scene(&cfg.scenes[1]);
    assert_eq!(open(), [CaptureKey::Window(1), CaptureKey::Window(2)]);
    engine.stop_stream();
    while engine.in_transition() {
        std::thread::sleep(Duration::from_millis(10));
    }
    engine.inner.sync_captures();
    assert_eq!(open(), [CaptureKey::Window(2)]);
    engine.shutdown();
}

/// Lo que enseña `frame` en (x, y), de 0 a 1: rojo, verde y azul.
#[cfg(all(test, windows))]
fn color_at(frame: &PixelBuffer, x: f32, y: f32) -> [u8; 3] {
    let bgra = super::compositor::to_bgra(frame).unwrap();
    let (w, h) = (frame.width(), frame.height());
    let i = ((h as f32 * y) as usize * w + (w as f32 * x) as usize) * 4;
    [bgra[i + 2], bgra[i + 1], bgra[i]]
}

#[cfg(all(test, windows))]
fn color_scenes(colors: [u32; 2]) -> Config {
    let mut cfg = Config::default();
    cfg.audio.mic_enabled = false;
    cfg.audio.system_enabled = false;
    cfg.scenes = colors
        .map(|rgb| {
            let mut scene = Scene::new(format!("{rgb:06X}"));
            scene.sources = vec![Source::new("Fondo", SourceKind::Color { rgb }, (1920, 1080))];
            scene
        })
        .to_vec();
    cfg.active_scene = cfg.scenes[0].id;
    cfg
}

/// Espera a que se cumpla `done`, con el preview a la vista.
#[cfg(all(test, windows))]
fn wait_preview(engine: &Engine, what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        engine.preview_seen();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Modo estudio: el preview enseña la escena que se prepara y lo que sale no
/// cambia hasta pasarla al directo.
#[cfg(all(test, windows))]
#[test]
fn a_staged_scene_stays_off_air() {
    let cfg = color_scenes([0xFF0000, 0x0000FF]);
    let (engine, _preview) = Engine::new(&cfg);
    engine.set_preview_size(Canvas::Main, 640, 360);
    let is = |frame: Option<PixelBuffer>, channel: usize| {
        frame.is_some_and(|f| color_at(&f, 0.5, 0.5)[channel] > 200 && color_at(&f, 0.5, 0.5)[2 - channel] < 60)
    };
    wait_preview(&engine, "sin modo estudio, sale lo que se ve", || is(engine.preview_frame(Canvas::Main), 0));
    assert!(engine.program_frame(Canvas::Main).is_none());
    engine.stage(Some(&cfg.scenes[1]));
    wait_preview(&engine, "el preview enseña la que se prepara", || is(engine.preview_frame(Canvas::Main), 2));
    wait_preview(&engine, "y el recuadro, la que sale", || is(engine.program_frame(Canvas::Main), 0));
    assert_eq!(engine.program_frame(Canvas::Main).unwrap().width(), 160);
    engine.set_scene(&cfg.scenes[1]);
    wait_preview(&engine, "al pasarla al directo, sale", || is(engine.program_frame(Canvas::Main), 2));
    engine.set_scene(&cfg.scenes[0]);
    engine.stage(None);
    wait_preview(&engine, "al salir del modo, el preview es lo que sale", || {
        is(engine.preview_frame(Canvas::Main), 0) && engine.program_frame(Canvas::Main).is_none()
    });
    engine.shutdown();
}

/// Transición con vídeo: pasa por delante, su verde es transparente y la escena
/// cambia detrás a la mitad. Sin el archivo, se cambia sin él.
#[cfg(all(test, windows))]
#[test]
fn sources_in_both_scenes_travel_between_their_places() {
    let mut cfg = color_scenes([0x000000, 0x000000]);
    for (scene, x) in cfg.scenes.iter_mut().zip([0.0, 1440.0]) {
        let mut square = Source::new("Cuadro", SourceKind::Color { rgb: 0xFF0000 }, (1920, 1080));
        square.set_rect((x, 0.0, 480.0, 1080.0));
        scene.sources.push(square);
    }
    cfg.transition = TransitionSettings { kind: TransitionKind::Move, duration_ms: 1500 };
    let (engine, _preview) = Engine::new(&cfg);
    engine.set_preview_size(Canvas::Main, 640, 360);
    let red = |x: f32| engine.preview_frame(Canvas::Main).is_some_and(|f| color_at(&f, x, 0.5)[0] > 200);
    wait_preview(&engine, "a la izquierda", || red(0.1) && !red(0.5) && !red(0.9));
    engine.set_scene(&cfg.scenes[1]);
    wait_preview(&engine, "por el medio, y sólo ahí", || red(0.5) && !red(0.02) && !red(0.98));
    wait_preview(&engine, "a la derecha", || red(0.9) && !red(0.5) && !red(0.1) && !engine.in_transition());
    engine.shutdown();
}

#[cfg(all(test, windows))]
#[test]
fn an_animation_covers_the_scene_change_and_goes() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = color_scenes([0xFF0000, 0x0000FF]);
    crate::config::use_test_dir(dir.path().to_path_buf());
    let own = animation::folder().join("Verde");
    std::fs::create_dir_all(&own).unwrap();
    let green: Vec<u8> = [0u8, 255, 0, 255].repeat(16);
    platform::wic::write_png(&own.join("v.png").to_string_lossy(), 4, 4, &green).unwrap();
    // La mitad izquierda, verde; la derecha enseña la escena de detrás.
    let json = r#"{"duration_ms": 1600, "cut": 0.5, "layers": [
        {"images": ["v.png"], "fit": "stretch", "keys": [{"t": 0, "x": 0.25, "w": 0.5}, {"t": 1, "x": 0.25, "w": 0.5}]}]}"#;
    std::fs::write(own.join("transicion.json"), json).unwrap();
    assert_eq!(animation::list(), ["Verde"]);
    cfg.transition.kind = TransitionKind::Animation;
    let (engine, _preview) = Engine::new(&cfg);
    engine.set_preview_size(Canvas::Main, 640, 360);
    let now = || engine.preview_frame(Canvas::Main).map(|f| (color_at(&f, 0.25, 0.5), color_at(&f, 0.75, 0.5)));
    wait_preview(&engine, "cargada, y la primera escena", || {
        !engine.inner.animations.lock().ready.is_empty() && now().is_some_and(|(l, r)| l[0] > 200 && r[0] > 200)
    });
    engine.set_scene(&cfg.scenes[1]);
    let green = |c: [u8; 3]| c[1] > 200 && c[0] < 60 && c[2] < 60;
    wait_preview(&engine, "la animación sobre la primera", || now().is_some_and(|(l, r)| green(l) && r[0] > 200));
    wait_preview(&engine, "la animación sobre la segunda", || now().is_some_and(|(l, r)| green(l) && r[2] > 200));
    wait_preview(&engine, "sin animación", || now().is_some_and(|(l, r)| l[2] > 200 && r[2] > 200 && !green(l)));
    engine.shutdown();
}

#[cfg(all(test, windows))]
#[test]
fn a_video_covers_the_scene_change() {
    let dir = tempfile::tempdir().unwrap();
    // El vídeo lo graba el propio motor: verde, con la mitad izquierda blanca.
    let mut clip = color_scenes([0x00FF00, 0]);
    let mut bar = Source::new("Barra", SourceKind::Color { rgb: 0xFFFFFF }, (1920, 1080));
    bar.set_rect((0.0, 0.0, 960.0, 1080.0));
    clip.scenes[0].sources.push(bar);
    clip.output.record_dir = dir.path().to_str().unwrap().to_owned();
    let (recorder, _preview) = Engine::new(&clip);
    let path = recorder.start_record(&clip).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    recorder.stop_record();
    recorder.wait_for_outputs();
    recorder.shutdown();
    let mut cfg = color_scenes([0xFF0000, 0x0000FF]);
    let length = super::video_length(path.to_str().unwrap()).unwrap();
    cfg.transition.kind = TransitionKind::Video;
    cfg.stinger = Stinger {
        path: path.to_string_lossy().into(),
        duration_ms: length.as_millis() as u32,
        ..Default::default()
    };
    let (engine, _preview) = Engine::new(&cfg);
    engine.set_preview_size(Canvas::Main, 640, 360);
    let now = || engine.preview_frame(Canvas::Main).map(|f| (color_at(&f, 0.25, 0.5), color_at(&f, 0.75, 0.5)));
    wait_preview(&engine, "la primera escena", || now().is_some_and(|(l, r)| l[0] > 200 && r[0] > 200 && l[1] < 60));
    engine.set_scene(&cfg.scenes[1]);
    let white = |c: [u8; 3]| c.iter().all(|v| *v > 220);
    wait_preview(&engine, "el vídeo, con la primera escena detrás", || now().is_some_and(|(l, r)| white(l) && r[0] > 200 && r[1] < 60));
    wait_preview(&engine, "el vídeo, con la segunda detrás", || now().is_some_and(|(l, r)| white(l) && r[2] > 200 && r[1] < 60));
    wait_preview(&engine, "sin vídeo", || now().is_some_and(|(l, r)| l[2] > 200 && r[2] > 200 && l[0] < 60));
    assert!(!engine.in_transition());
    engine.set_stinger(&Stinger { path: "C:/no/existe.mp4".into(), ..cfg.stinger });
    engine.set_scene(&cfg.scenes[0]);
    wait_preview(&engine, "sin el archivo también se cambia", || now().is_some_and(|(l, _)| l[0] > 200 && l[2] < 60));
    engine.shutdown();
}

#[cfg(all(test, windows))]
#[test]
fn a_web_page_is_seen_in_the_scene() {
    let mut cfg = color_scenes([0x000000, 0x0000FF]);
    let page = crate::config::BrowserSource {
        url: "data:text/html,<body><script>setInterval(()=>document.body.textContent=Date.now(),50)</script>".into(),
        width: 320,
        height: 180,
        ..Default::default()
    };
    cfg.scenes[0].sources.push(crate::config::Source::new("Web", SourceKind::Browser(page), (320, 180)));
    let (engine, _preview) = Engine::new(&cfg);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        engine.preview_seen();
        let health = engine.frame_health(&cfg.scenes[0]);
        if health.iter().any(|(_, h)| *h == FrameHealth::Ok) {
            break;
        }
        assert!(Instant::now() < deadline, "{health:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// La cámara virtual lleva lo que sale aunque no se emita, y al apagarla el
/// motor deja de componer para ella.
#[cfg(all(test, windows))]
#[test]
fn the_virtual_camera_shows_the_program_without_streaming() {
    let Some(camera) = platform::dshow::cameras().into_iter().find(|c| c.name.starts_with("OBS Virtual Camera")) else {
        eprintln!("sin OBS: no se prueba");
        return;
    };
    let cfg = color_scenes([0xFF0000, 0x0000FF]);
    let (engine, _preview) = Engine::new(&cfg);
    engine.set_virtual_camera(true).unwrap();
    // Su filtro no se conecta hasta que hay una primera imagen.
    std::thread::sleep(Duration::from_millis(500));
    let mut reader = platform::dshow::Camera::open(&camera.id, 1080, 60.0).unwrap();
    let mut wait_for = |channel: usize| {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = [0; 3];
        while !(seen[channel] > 200 && seen[2 - channel] < 60) {
            assert!(Instant::now() < deadline, "se ve {seen:?}");
            let _ = reader.read(|f| {
                let i = f.height as usize / 2 * f.stride + f.width as usize / 2 * 4;
                seen = [f.data[i + 2], f.data[i + 1], f.data[i]];
            });
        }
    };
    wait_for(0);
    // Quieta un buen rato: no se puede dar por apagada.
    std::thread::sleep(Duration::from_millis(700));
    wait_for(0);
    engine.set_scene(&cfg.scenes[1]);
    wait_for(2);
    engine.set_virtual_camera(false).unwrap();
    assert!(!engine.has_virtual_camera());
    engine.shutdown();
}
