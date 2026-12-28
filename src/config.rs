//! Configuración persistente: escenas, fuentes, destinos y ajustes de salida.

use crate::i18n::tr;
use crate::widgets::{Boss, WidgetStyle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);
static NEXT_SAVE_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn next_save_seq() -> u64 {
    NEXT_SAVE_SEQ.fetch_add(1, Ordering::Relaxed)
}

pub fn new_id() -> u64 {
    let seed = NEXT_ID.load(Ordering::Relaxed);
    if seed == 0 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as u64)
            .unwrap_or(1);
        let _ = NEXT_ID.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
    }
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum Platform {
    YouTube,
    Twitch,
    Kick,
    Instagram,
    TikTok,
    X,
    Facebook,
    Custom,
}

impl Platform {
    pub const ALL: [Platform; 8] = [
        Platform::YouTube,
        Platform::Twitch,
        Platform::Kick,
        Platform::Instagram,
        Platform::TikTok,
        Platform::X,
        Platform::Facebook,
        Platform::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Platform::YouTube => "YouTube",
            Platform::Twitch => "Twitch",
            Platform::Kick => "Kick",
            Platform::Instagram => "Instagram",
            Platform::TikTok => "TikTok",
            Platform::X => "X",
            Platform::Facebook => "Facebook",
            Platform::Custom => tr("RTMP personalizado", "Custom RTMP"),
        }
    }

    /// Servidor de ingesta por defecto. Vacío = el usuario debe pegarlo.
    pub fn default_server(self) -> &'static str {
        match self {
            Platform::YouTube => "rtmps://a.rtmps.youtube.com:443/live2",
            Platform::Twitch => "rtmps://live.twitch.tv:443/app",
            Platform::Kick => "rtmps://fa723fc1b171.global-contribute.live-video.net:443/app",
            Platform::Instagram => "rtmps://live-upload.instagram.com:443/rtmp",
            Platform::TikTok => "",
            Platform::X => "rtmps://va.pscp.tv:443/x",
            // Sólo acepta RTMPS: por RTMP sin cifrar rechaza la conexión.
            Platform::Facebook => "rtmps://live-api-s.facebook.com:443/rtmp",
            Platform::Custom => "",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Platform::YouTube => tr(
                "YouTube Studio → Emitir en directo → Clave de emisión",
                "YouTube Studio → Go live → Stream key",
            ),
            Platform::Twitch => tr(
                "Panel de control del creador → Configuración → Emisión",
                "Creator Dashboard → Settings → Stream",
            ),
            Platform::Kick => "Dashboard → Settings → Stream URL & Key",
            Platform::Instagram => tr(
                "Instagram web → Crear → Vídeo en directo → Clave de stream",
                "Instagram web → Create → Live video → Stream key",
            ),
            Platform::TikTok => tr(
                "TikTok LIVE Studio / LIVE Producer → URL del servidor y clave (requiere acceso RTMP)",
                "TikTok LIVE Studio / LIVE Producer → Server URL and key (requires RTMP access)",
            ),
            Platform::X => tr(
                "Media Studio → Producer → Sources → RTMP (requiere Premium)",
                "Media Studio → Producer → Sources → RTMP (requires Premium)",
            ),
            Platform::Facebook => tr(
                "Live Producer → Software de streaming → Clave de transmisión",
                "Live Producer → Streaming software → Stream key",
            ),
            Platform::Custom => tr("Cualquier servidor RTMP o RTMPS", "Any RTMP or RTMPS server"),
        }
    }

    /// Lo que pide la plataforma para emitir desde un programa, si pide algo
    /// que no todas las cuentas tienen. Se avisa al activarla.
    pub fn requirement(self) -> Option<&'static str> {
        Some(match self {
            Platform::TikTok => tr(
                "1000 seguidores y permiso para emitir desde un programa (la clave sale en LIVE Center). Sin eso, TikTok rechaza la emisión.",
                "1,000 followers and permission to stream from software (the key is in LIVE Center). Without it, TikTok rejects the stream.",
            ),
            Platform::Instagram => tr(
                "Cuenta profesional y 1000 seguidores. La clave cambia en cada directo y la sesión se corta a la hora.",
                "A professional account and 1,000 followers. The key changes every stream and the session ends after about an hour.",
            ),
            Platform::Facebook => tr(
                "Página o perfil en modo profesional con al menos 60 días y 100 seguidores.",
                "A Page or professional-mode profile at least 60 days old with 100 followers.",
            ),
            Platform::X => tr(
                "Suscripción a X Premium. Emite como mucho en 1080p a 30 fps.",
                "An X Premium subscription. It streams at most 1080p at 30 fps.",
            ),
            Platform::YouTube | Platform::Twitch | Platform::Kick | Platform::Custom => return None,
        })
    }

    /// Página web donde se prepara el directo.
    pub fn live_page(self) -> Option<&'static str> {
        match self {
            // Con sesión iniciada se usa `YouTubeAccount::live_page`.
            Platform::YouTube => Some("https://studio.youtube.com/"),
            // Con sesión iniciada se usa `User::edit_stream_info_url`.
            Platform::Twitch => Some("https://dashboard.twitch.tv/stream-manager"),
            Platform::Kick => Some("https://dashboard.kick.com/stream"),
            // Sin enlace directo a Live Producer: Crear → Vídeo en directo.
            Platform::Instagram => Some("https://www.instagram.com/"),
            Platform::TikTok => Some("https://livecenter.tiktok.com/producer"),
            Platform::X => Some("https://x.com/i/live-studio"),
            Platform::Facebook => Some("https://www.facebook.com/live/producer"),
            Platform::Custom => None,
        }
    }

    /// Bitrate de vídeo máximo recomendado (kbps).
    pub fn max_bitrate_kbps(self) -> u32 {
        match self {
            Platform::YouTube => 51_000,
            Platform::Twitch => 8_500,
            Platform::Kick => 8_000,
            Platform::Instagram => 6_000,
            Platform::TikTok => 6_000,
            Platform::X => 12_000,
            // Lo que recomienda Facebook para 1080p a 60 fps.
            Platform::Facebook => 9_000,
            Platform::Custom => u32::MAX,
        }
    }

    /// Frecuencia del audio (Hz) que espera la plataforma. Instagram documenta
    /// 44,1 kHz; a 48 kHz la voz puede sonar más grave y lenta.
    pub fn audio_rate(self) -> u32 {
        match self {
            Platform::Instagram => 44_100,
            _ => 48_000,
        }
    }

    pub fn supports_hevc(self) -> bool {
        matches!(self, Platform::YouTube | Platform::Custom)
    }

    /// Plataformas pensadas para vídeo vertical.
    pub fn is_vertical(self) -> bool {
        matches!(self, Platform::Instagram | Platform::TikTok)
    }
}

/// Lienzo de salida: el principal (horizontal) o el vertical opcional, que se
/// compone y codifica aparte con sus propias posiciones de fuentes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Canvas {
    #[default]
    Main,
    Vertical,
}

impl Canvas {
    pub const ALL: [Canvas; 2] = [Canvas::Main, Canvas::Vertical];

    pub fn label(self) -> &'static str {
        match self {
            Canvas::Main => "Horizontal",
            Canvas::Vertical => "Vertical",
        }
    }
}

/// Resolución de una codificación propia respecto a su lienzo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamQuality {
    /// La del lienzo.
    #[default]
    Canvas,
    Qhd,
}

impl StreamQuality {
    /// Tamaño del vídeo con un lienzo de `canvas`: el mismo encuadre con más
    /// píxeles. Sólo en horizontal, y nunca por debajo del lienzo.
    pub fn size(self, (w, h): (u32, u32)) -> (u32, u32) {
        match self {
            StreamQuality::Qhd if w > h && h < 1440 => ((w * 1440 / h.max(1)) & !1, 1440),
            _ => (w, h),
        }
    }
}

/// Vídeo codificado que recibe un destino: el de su lienzo o, si se separa, el
/// propio de YouTube (misma imagen que el principal, con otro bitrate).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feed {
    Main,
    Vertical,
    YouTube,
}

impl Feed {
    pub const ALL: [Feed; 3] = [Feed::Main, Feed::Vertical, Feed::YouTube];

    /// Lienzo del que sale la imagen.
    pub fn canvas(self) -> Canvas {
        match self {
            Feed::Main | Feed::YouTube => Canvas::Main,
            Feed::Vertical => Canvas::Vertical,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Destination {
    pub id: u64,
    pub platform: Platform,
    pub name: String,
    pub enabled: bool,
    pub server: String,
    #[serde(with = "crate::sealed")]
    pub key: String,
    /// Lienzo que recibe (sólo cuenta con el lienzo vertical activado).
    #[serde(default)]
    pub canvas: Canvas,
    /// Twitch Enhanced Broadcasting: Midulive codifica las calidades que pide
    /// Twitch y las envía juntas por una sola conexión.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enhanced: bool,
    /// Con Enhanced Broadcasting, envía también el lienzo vertical (Dual Format).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enhanced_vertical: bool,
    /// Con Enhanced Broadcasting, ofrece a Twitch el lienzo principal a 1440p.
    /// Twitch decide si lo acepta (sólo Afiliados y Partners).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enhanced_qhd: bool,
    /// Twitch: modo prueba (`bandwidthtest`). Twitch recibe la emisión pero no
    /// la publica ni avisa a los seguidores.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bandwidth_test: bool,
    /// Recibe el audio sin los programas de la música (`AudioSettings::music_apps`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_music: bool,
    /// Twitch: la música queda también en el vídeo guardado y en los clips. De
    /// fábrica no: se oye en directo y el vídeo guardado lleva la pista sin ella.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vod_music: bool,
    /// Al conectar: manda a Twitch la pista sin la música para el vídeo
    /// guardado (ver [`Config::for_stream`]).
    #[serde(skip)]
    pub vod_track: bool,
}

impl Destination {
    pub fn new(platform: Platform) -> Self {
        Self {
            id: new_id(),
            platform,
            name: platform.label().to_string(),
            enabled: false,
            server: platform.default_server().to_string(),
            key: String::new(),
            canvas: if platform.is_vertical() { Canvas::Vertical } else { Canvas::Main },
            enhanced: false,
            enhanced_vertical: false,
            enhanced_qhd: false,
            bandwidth_test: false,
            no_music: false,
            vod_music: false,
            vod_track: false,
        }
    }

    /// Tamaño al que se ofrece el lienzo principal a Twitch.
    pub fn enhanced_size(&self, config: &Config) -> (u32, u32) {
        let quality = if self.enhanced_qhd { StreamQuality::Qhd } else { StreamQuality::Canvas };
        quality.size(config.canvas_size(Canvas::Main))
    }

    /// Emisión de prueba de Twitch: no sale en directo.
    pub fn test_mode(&self) -> bool {
        self.platform == Platform::Twitch && self.bandwidth_test
    }

    /// El destino tal como se conecta: en modo prueba, la clave lleva
    /// `bandwidthtest=true` (también con Enhanced Broadcasting).
    pub fn for_stream(&self) -> Destination {
        let mut dest = self.clone();
        let key = dest.key.trim();
        if self.test_mode() && !key.contains("bandwidthtest") {
            let sep = if key.contains('?') { '&' } else { '?' };
            dest.key = format!("{key}{sep}bandwidthtest=true");
        }
        dest
    }

    /// Usa Enhanced Broadcasting (sólo Twitch, en el lienzo principal). Sin
    /// música no: esa conexión lleva siempre la mezcla normal.
    pub fn uses_enhanced(&self, config: &Config) -> bool {
        self.platform == Platform::Twitch && self.enhanced && !self.no_music && config.dest_canvas(self) == Canvas::Main
    }

    /// Twitch en horizontal y vertical a la vez (Dual Format).
    pub fn both_canvases(&self) -> bool {
        self.platform == Platform::Twitch && self.canvas == Canvas::Main && self.enhanced && self.enhanced_vertical
    }

    /// Elige los dos lienzos a la vez o, con `Some`, uno solo. Al volver a uno
    /// se apaga Enhanced Broadcasting, salvo que se use también para 1440p.
    pub fn choose_canvas(&mut self, only: Option<Canvas>) {
        let had_both = self.both_canvases();
        self.canvas = only.unwrap_or_default();
        match only {
            None => (self.enhanced, self.enhanced_vertical) = (true, true),
            Some(_) if had_both => (self.enhanced, self.enhanced_vertical) = (self.enhanced_qhd, false),
            Some(_) => {}
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.server.trim().is_empty() && !self.key.trim().is_empty()
    }

    /// Puesto a propósito en el lienzo vertical sin que su plataforma lo sea
    /// (una segunda señal de YouTube, por ejemplo): sólo tiene sentido con el
    /// lienzo vertical activo, que se enciende y apaga con él.
    pub fn needs_vertical(&self) -> bool {
        self.canvas == Canvas::Vertical && !self.platform.is_vertical()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncoderKind {
    /// H.264 por hardware (VideoToolbox, Apple Silicon / Intel QSV).
    H264Hardware,
    /// H.264 por software (VideoToolbox, sin aceleración).
    H264Software,
    /// HEVC por hardware (Enhanced RTMP; sólo algunas plataformas).
    HevcHardware,
}

impl EncoderKind {
    pub const ALL: [EncoderKind; 3] =
        [EncoderKind::H264Hardware, EncoderKind::H264Software, EncoderKind::HevcHardware];

    #[cfg(windows)]
    pub fn label(self) -> &'static str {
        match self {
            EncoderKind::H264Hardware => "Media Foundation H.264 (hardware)",
            EncoderKind::H264Software => "Media Foundation H.264 (software)",
            EncoderKind::HevcHardware => "Media Foundation HEVC (hardware, Enhanced RTMP)",
        }
    }

    #[cfg(not(windows))]
    pub fn label(self) -> &'static str {
        match self {
            EncoderKind::H264Hardware => "Apple VT H.264 (hardware)",
            EncoderKind::H264Software => "Apple VT H.264 (software)",
            EncoderKind::HevcHardware => "Apple VT HEVC (hardware, Enhanced RTMP)",
        }
    }

    pub fn is_hevc(self) -> bool {
        matches!(self, EncoderKind::HevcHardware)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum H264Profile {
    Baseline,
    Main,
    High,
}

impl H264Profile {
    pub const ALL: [H264Profile; 3] = [H264Profile::Baseline, H264Profile::Main, H264Profile::High];
    pub fn label(self) -> &'static str {
        match self {
            H264Profile::Baseline => "Baseline",
            H264Profile::Main => "Main",
            H264Profile::High => "High",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RateControl {
    /// Bitrate constante (recomendado para streaming).
    Cbr,
    /// Bitrate medio con picos limitados.
    Abr,
}

impl RateControl {
    pub const ALL: [RateControl; 2] = [RateControl::Cbr, RateControl::Abr];
    pub fn label(self) -> &'static str {
        match self {
            RateControl::Cbr => tr("CBR (constante)", "CBR (constant)"),
            RateControl::Abr => tr("ABR (medio)", "ABR (average)"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordQuality {
    /// Reutiliza el vídeo ya codificado para el directo (sin segundo codificador).
    SameAsStream,
    /// Alta calidad en un codificador por hardware propio (recomendado).
    #[default]
    High,
    /// Calidad muy alta (archivos más grandes, máxima nitidez para texto y edición).
    Indistinguishable,
}

impl RecordQuality {
    pub const ALL: [RecordQuality; 3] =
        [RecordQuality::High, RecordQuality::Indistinguishable, RecordQuality::SameAsStream];

    pub fn label(self) -> &'static str {
        match self {
            RecordQuality::SameAsStream => tr("Igual que la emisión", "Same as stream"),
            RecordQuality::High => tr("Alta calidad (recomendado)", "High quality (recommended)"),
            RecordQuality::Indistinguishable => tr("Calidad muy alta (archivos grandes)", "Very high quality (large files)"),
        }
    }

    /// Calidad constante de VideoToolbox (`kVTCompressionPropertyKey_Quality`, 0..1)
    /// para grabación local: mantiene QP bajo desde el primer fotograma clave.
    /// `None` cuando reutiliza el codificador de emisión.
    pub fn vt_quality(self) -> Option<f32> {
        match self {
            RecordQuality::SameAsStream => None,
            RecordQuality::High => Some(0.84),
            RecordQuality::Indistinguishable => Some(0.92),
        }
    }

    /// Bitrate objetivo de respaldo (y para metadatos FLV/MP4) escalado según resolución y fps.
    /// `None` cuando reutiliza el codificador de emisión.
    pub fn bitrate_kbps(self, width: u32, height: u32, fps: u32) -> Option<u32> {
        let base = match self {
            RecordQuality::SameAsStream => return None,
            RecordQuality::High => 18_000.0,
            RecordQuality::Indistinguishable => 35_000.0,
        };
        let pixels = (f64::from(width.max(1)) * f64::from(height.max(1))) / (1920.0 * 1080.0);
        let rate = (f64::from(fps.max(1)) / 30.0).powf(0.7);
        let kbps = (base * pixels * rate / 500.0).round() as u32 * 500;
        Some(kbps.clamp(4_000, 120_000))
    }
}

/// En qué lienzos se graba o se guarda la repetición.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Formats {
    Horizontal,
    Vertical,
    /// Un archivo por lienzo, a la vez.
    #[default]
    Both,
}

impl Formats {
    pub const ALL: [Formats; 3] = [Formats::Both, Formats::Horizontal, Formats::Vertical];

    pub fn label(self) -> &'static str {
        match self {
            Formats::Both => tr("Horizontal y vertical", "Horizontal and vertical"),
            Formats::Horizontal => tr("Sólo horizontal", "Horizontal only"),
            Formats::Vertical => tr("Sólo vertical", "Vertical only"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordCodec {
    /// HEVC (H.265) por hardware: mejor definición en texto y archivos más pequeños.
    #[default]
    Hevc,
    /// H.264 por hardware: máxima compatibilidad en cualquier reproductor o app.
    H264,
}

impl RecordCodec {
    pub const ALL: [RecordCodec; 2] = [RecordCodec::Hevc, RecordCodec::H264];

    pub fn label(self) -> &'static str {
        match self {
            RecordCodec::Hevc => tr("HEVC (H.265, recomendado)", "HEVC (H.265, recommended)"),
            RecordCodec::H264 => tr("H.264 (máxima compatibilidad)", "H.264 (maximum compatibility)"),
        }
    }

    pub fn encoder_kind(self) -> EncoderKind {
        match self {
            RecordCodec::Hevc => EncoderKind::HevcHardware,
            RecordCodec::H264 => EncoderKind::H264Hardware,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Limita el preview a 30 fps cuando no se emite ni se graba.
    pub eco_preview: bool,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self { width: 1920, height: 1080, fps: 30, eco_preview: true }
    }
}

/// Resoluciones del lienzo con su nombre en español y en inglés. `iter()` da
/// `(ancho, alto, nombre)` con el nombre en el idioma actual.
#[derive(Clone, Copy)]
pub struct Resolutions(&'static [(u32, u32, &'static str, &'static str)]);

impl Resolutions {
    pub fn iter(self) -> impl Iterator<Item = (&'static u32, &'static u32, &'static str)> {
        self.0.iter().map(|(w, h, es, en)| (w, h, tr(es, en)))
    }
}

pub const RESOLUTIONS: Resolutions = Resolutions(&[
    (1280, 720, "1280×720 (720p)", "1280×720 (720p)"),
    (1920, 1080, "1920×1080 (1080p)", "1920×1080 (1080p)"),
    (2560, 1440, "2560×1440 (1440p)", "2560×1440 (1440p)"),
    (3840, 2160, "3840×2160 (4K)", "3840×2160 (4K)"),
    (720, 1280, "720×1280 (vertical 720p)", "720×1280 (vertical 720p)"),
    (1080, 1920, "1080×1920 (vertical 1080p)", "1080×1920 (vertical 1080p)"),
    (1080, 1080, "1080×1080 (cuadrado)", "1080×1080 (square)"),
]);

pub const FRAME_RATES: [u32; 5] = [24, 25, 30, 50, 60];

/// Segundo lienzo, vertical, que se emite a la vez que el principal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerticalSettings {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub bitrate_kbps: u32,
}

impl Default for VerticalSettings {
    fn default() -> Self {
        Self { enabled: false, width: 1080, height: 1920, bitrate_kbps: 6000 }
    }
}

pub const VERTICAL_RESOLUTIONS: [(u32, u32, &str); 3] = [
    (720, 1280, "720×1280 (720p)"),
    (1080, 1920, "1080×1920 (1080p)"),
    (1080, 1350, "1080×1350 (4:5)"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransitionKind {
    /// Cambio instantáneo.
    Cut,
    /// Fundido cruzado entre las dos escenas.
    #[default]
    Fade,
    /// La escena saliente se funde a negro y la entrante aparece desde negro.
    FadeToBlack,
    /// Lo que está en las dos escenas viaja de un sitio a otro.
    Move,
    /// Un vídeo pasa por delante y tapa el cambio (ver [`Stinger`]).
    Video,
    /// Una animación propia (ver [`AnimationSettings`]).
    Animation,
}

impl TransitionKind {
    /// Las de serie; las animaciones se listan por su nombre.
    pub const ALL: [TransitionKind; 5] =
        [TransitionKind::Cut, TransitionKind::Fade, TransitionKind::Move, TransitionKind::FadeToBlack, TransitionKind::Video];

    pub fn label(self) -> &'static str {
        match self {
            TransitionKind::Cut => tr("Corte", "Cut"),
            TransitionKind::Fade => tr("Fundido", "Fade"),
            TransitionKind::FadeToBlack => tr("Fundido a negro", "Fade to black"),
            TransitionKind::Move => tr("Movimiento", "Move"),
            TransitionKind::Video => tr("Vídeo", "Video"),
            TransitionKind::Animation => tr("Animación", "Animation"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransitionSettings {
    pub kind: TransitionKind,
    pub duration_ms: u32,
}

impl Default for TransitionSettings {
    fn default() -> Self {
        Self { kind: TransitionKind::Fade, duration_ms: 300 }
    }
}

/// Vídeo de la transición «Vídeo».
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stinger {
    pub path: String,
    /// Lo que dura el vídeo.
    pub duration_ms: u32,
    /// En qué punto del vídeo (%) cambia la escena de detrás.
    pub cut_percent: u32,
    /// El fondo verde es transparente.
    pub green: bool,
}

impl Default for Stinger {
    fn default() -> Self {
        Self { path: String::new(), duration_ms: 0, cut_percent: 50, green: true }
    }
}

impl Stinger {
    pub fn is_set(&self) -> bool {
        !self.path.is_empty() && self.duration_ms > 0
    }
}

/// Transición con una de las animaciones de la carpeta `transiciones`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationSettings {
    /// El nombre de su carpeta. Vacío: una al azar cada vez.
    pub name: String,
    pub sound: bool,
}

impl Default for AnimationSettings {
    fn default() -> Self {
        Self { name: String::new(), sound: true }
    }
}

pub const STINGER_CUTS: [u32; 7] = [20, 30, 40, 50, 60, 70, 80];

pub const TRANSITION_DURATIONS: [u32; 6] = [150, 300, 500, 750, 1000, 1500];

impl TransitionSettings {
    /// Duración efectiva (cero para el corte).
    pub fn duration(&self) -> std::time::Duration {
        match self.kind {
            TransitionKind::Cut => std::time::Duration::ZERO,
            _ => std::time::Duration::from_millis(self.duration_ms.clamp(50, 5000) as u64),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputSettings {
    pub encoder: EncoderKind,
    pub rate_control: RateControl,
    pub profile: H264Profile,
    pub video_bitrate_kbps: u32,
    /// YouTube recibe su propia codificación, a `youtube_bitrate_kbps`, y los
    /// demás destinos horizontales comparten la otra.
    pub youtube_separate: bool,
    pub youtube_bitrate_kbps: u32,
    /// Resolución de la codificación propia de YouTube.
    pub youtube_quality: StreamQuality,
    pub keyframe_interval_sec: u32,
    pub audio_bitrate_kbps: u32,
    pub record_dir: String,
    pub record_quality: RecordQuality,
    pub record_codec: RecordCodec,
    /// Segundos que se guardan en memoria para la repetición (0: apagada).
    pub replay_secs: u32,
    /// Lienzos que se graban (el vertical sólo si está activado).
    pub record_formats: Formats,
    /// Lienzos de los que sale la repetición (el vertical sólo si está activado).
    pub replay_formats: Formats,
    /// Graba también el micrófono, el equipo y la música en pistas aparte.
    pub record_tracks: bool,
    /// Reintentar la conexión automáticamente si un destino se cae.
    pub auto_reconnect: bool,
    /// Reintentos de la conexión de Twitch Enhanced antes de pedir a Twitch
    /// otra configuración. Los demás destinos reintentan mientras dure el directo.
    pub max_reconnect_attempts: u32,
    /// Baja el bitrate de vídeo mientras algún destino está saturado y lo
    /// recupera poco a poco cuando la red se normaliza.
    pub dynamic_bitrate: bool,
}

impl Default for OutputSettings {
    fn default() -> Self {
        let record_dir = dirs::video_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .to_string_lossy()
            .to_string();
        Self {
            encoder: EncoderKind::H264Hardware,
            rate_control: RateControl::Cbr,
            profile: H264Profile::High,
            video_bitrate_kbps: 6000,
            youtube_separate: false,
            // Lo que recomienda YouTube para 1080p a 60 fps en H.264.
            youtube_bitrate_kbps: 17_000,
            youtube_quality: StreamQuality::Canvas,
            keyframe_interval_sec: 2,
            audio_bitrate_kbps: 160,
            record_dir,
            record_quality: RecordQuality::High,
            record_codec: RecordCodec::Hevc,
            replay_secs: 30,
            record_formats: Formats::Both,
            replay_formats: Formats::Both,
            record_tracks: false,
            auto_reconnect: true,
            // ≈10 minutos de reintentos (ver `output::retry_delay`).
            max_reconnect_attempts: 60,
            dynamic_bitrate: true,
        }
    }
}

pub const AUDIO_BITRATES: [u32; 5] = [96, 128, 160, 192, 256];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub mic_enabled: bool,
    /// uniqueID del dispositivo; None = micrófono por defecto del sistema.
    pub mic_device: Option<String>,
    pub mic_volume: f32,
    pub mic_muted: bool,
    /// Filtro de graves y compresor en el micrófono (evitan los golpes de aire
    /// y que la voz sature al acercarse o subir el tono).
    pub voice_processing: bool,
    /// Quita el ruido de fondo del micrófono (RNNoise).
    pub noise_reduction: bool,
    /// Efectos del micrófono (ver `crate::engine::mic_effects`).
    pub mic_effects: MicEffects,
    /// Los últimos puestos a mano, para volver a ellos tras probar una voz ya hecha.
    pub own_voice: Option<MicEffects>,
    pub system_enabled: bool,
    pub system_volume: f32,
    pub system_muted: bool,
    /// Ejecutables de la música («Spotify.exe»), que no se envían a los destinos
    /// con `no_music`. Vacío: no se separa. Antes era uno solo (`music_app`).
    #[serde(alias = "music_app", deserialize_with = "one_or_many")]
    pub music_apps: Vec<String>,
    /// Programas con su propio volumen. Vacío: todos al del sistema.
    pub app_volumes: Vec<AppVolume>,
    /// Lo que baja solo mientras hablas: un ejecutable o `DUCK_ALL`. Vacío: nada.
    pub duck_app: String,
    /// A qué parte de su volumen baja (0-1).
    pub duck_to: f32,
}

/// «Todo el sonido del equipo» en `AudioSettings::duck_app`.
pub const DUCK_ALL: &str = "*";

/// Efectos del micrófono; de fábrica, ninguno.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MicEffects {
    /// Calla el micrófono por debajo de `gate_db`.
    pub gate: bool,
    pub gate_db: f32,
    /// Ecualizador (dB).
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    /// Cuánto se bajan las eses (0-1).
    pub de_esser: f32,
    /// Tono, en semitonos.
    pub pitch: f32,
    pub radio: bool,
    /// Eco de sala (0-1).
    pub room: f32,
}

impl Default for MicEffects {
    fn default() -> Self {
        Self { gate: false, gate_db: -45.0, bass: 0.0, mid: 0.0, treble: 0.0, de_esser: 0.0, pitch: 0.0, radio: false, room: 0.0 }
    }
}

impl MicEffects {
    /// Puntos de partida. La puerta no es cosa suya: depende de cada cuarto.
    pub fn presets() -> [(&'static str, MicEffects); 8] {
        let none = MicEffects::default();
        [
            (tr("Natural (sin efectos)", "Natural (no effects)"), none),
            (tr("Locutor", "Broadcaster"), MicEffects { bass: 4.0, mid: -2.0, treble: 3.0, de_esser: 0.5, ..none }),
            (tr("Clara", "Clear"), MicEffects { bass: -3.0, mid: 1.5, treble: 4.0, de_esser: 0.6, ..none }),
            (tr("Cálida", "Warm"), MicEffects { bass: 3.0, mid: 0.0, treble: -3.0, de_esser: 0.3, ..none }),
            (tr("Radio táctica", "Tactical radio"), MicEffects { radio: true, ..none }),
            (tr("Voz grave", "Deep voice"), MicEffects { pitch: -5.0, bass: 2.0, ..none }),
            (tr("Voz aguda", "High voice"), MicEffects { pitch: 6.0, ..none }),
            (tr("Sala grande", "Large room"), MicEffects { room: 0.7, ..none }),
        ]
    }

    /// ¿Es una de las ya hechas?
    fn is_preset(&self) -> bool {
        Self::presets().iter().any(|(_, p)| p.with_gate_of(self) == *self)
    }

    /// Lo mismo con la puerta de `other`.
    pub fn with_gate_of(self, other: &MicEffects) -> Self {
        Self { gate: other.gate, gate_db: other.gate_db, ..self }
    }
}

impl AudioSettings {
    /// Las voces que se pueden elegir, con la propia al final si la hay.
    pub fn voices(&self) -> Vec<(&'static str, MicEffects)> {
        let mut voices = MicEffects::presets().to_vec();
        let own = if self.mic_effects.is_preset() { self.own_voice } else { Some(self.mic_effects) };
        voices.extend(own.map(|fx| (tr("A mi gusto", "Custom"), fx)));
        voices
    }

    /// El puesto en [`Self::voices`] de la que está puesta.
    pub fn voice(&self) -> usize {
        let fx = self.mic_effects;
        self.voices().iter().position(|(_, v)| v.with_gate_of(&fx) == fx).unwrap_or(0)
    }

    /// Pone una voz sin tocar la puerta de ruido y guarda la que hubiera a mano.
    pub fn set_voice(&mut self, voice: MicEffects) {
        if !self.mic_effects.is_preset() {
            self.own_voice = Some(self.mic_effects);
        }
        self.mic_effects = voice.with_gate_of(&self.mic_effects);
    }
}

/// Volumen de un programa («Discord.exe»), además del que tenga el sistema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppVolume {
    pub app: String,
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
}

impl AudioSettings {
    /// ¿Baja un solo programa al hablar?
    pub fn ducks_one(&self) -> bool {
        !self.duck_app.is_empty() && self.duck_app != DUCK_ALL
    }

    /// `exe` es uno de los programas de la música.
    #[cfg(test)]
    pub fn is_music(&self, exe: &str) -> bool {
        self.music_apps.iter().any(|m| m.eq_ignore_ascii_case(exe))
    }

    /// Hay música que separar: algún programa elegido y el audio del sistema activado.
    pub fn separates_music(&self) -> bool {
        self.system_enabled && !self.music_apps.is_empty()
    }

    /// ¿Hace falta separar los programas para oírlos como se pide?
    pub fn splits_apps(&self) -> bool {
        !self.app_volumes.is_empty() || self.ducks_one()
    }

    /// Los programas que hay que capturar por separado.
    pub fn apart(&self) -> Vec<String> {
        let mut apps: Vec<String> = Vec::new();
        let ducked = self.ducks_one().then_some(&self.duck_app);
        for app in self.music_apps.iter().chain(self.app_volumes.iter().map(|v| &v.app)).chain(ducked) {
            if !app.is_empty() && !apps.iter().any(|a| a.eq_ignore_ascii_case(app)) {
                apps.push(app.clone());
            }
        }
        apps
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            mic_enabled: true,
            mic_device: None,
            mic_volume: 1.0,
            mic_muted: false,
            voice_processing: true,
            noise_reduction: false,
            mic_effects: MicEffects::default(),
            own_voice: None,
            // Desactivado de serie: requiere el permiso de grabación de pantalla y
            // es mejor pedirlo cuando el usuario lo activa, no al primer arranque.
            system_enabled: false,
            system_volume: 1.0,
            system_muted: false,
            music_apps: Vec::new(),
            app_volumes: Vec::new(),
            duck_app: String::new(),
            duck_to: 0.25,
        }
    }
}

/// Milisegundos desde la época UNIX (reloj de pared: sobrevive a reinicios de la app).
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Tipografía de la cuenta atrás. Todas usan cifras de ancho fijo para que el
/// número no «baile» al cambiar cada segundo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CountdownFont {
    #[default]
    System,
    Rounded,
    Serif,
    Mono,
    /// Estrecha y recta, de rótulo técnico.
    Technical,
}

impl CountdownFont {
    pub const ALL: [CountdownFont; 5] = [
        CountdownFont::System,
        CountdownFont::Rounded,
        CountdownFont::Serif,
        CountdownFont::Mono,
        CountdownFont::Technical,
    ];
    pub fn label(self) -> &'static str {
        match self {
            CountdownFont::System => tr("Sistema", "System"),
            CountdownFont::Rounded => tr("Redondeada", "Rounded"),
            CountdownFont::Serif => "Serif",
            CountdownFont::Mono => tr("Monoespaciada", "Monospaced"),
            CountdownFont::Technical => tr("Técnica", "Technical"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CountdownWeight {
    Regular,
    Semibold,
    #[default]
    Bold,
    Black,
}

impl CountdownWeight {
    pub const ALL: [CountdownWeight; 4] =
        [CountdownWeight::Regular, CountdownWeight::Semibold, CountdownWeight::Bold, CountdownWeight::Black];
    pub fn label(self) -> &'static str {
        match self {
            CountdownWeight::Regular => tr("Normal", "Regular"),
            CountdownWeight::Semibold => tr("Seminegrita", "Semibold"),
            CountdownWeight::Bold => tr("Negrita", "Bold"),
            CountdownWeight::Black => tr("Extra negrita", "Black"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CountdownFormat {
    /// H:MM:SS si queda al menos una hora; si no, MM:SS.
    #[default]
    Auto,
    HoursMinutesSeconds,
    MinutesSeconds,
    Seconds,
}

impl CountdownFormat {
    pub const ALL: [CountdownFormat; 4] = [
        CountdownFormat::Auto,
        CountdownFormat::HoursMinutesSeconds,
        CountdownFormat::MinutesSeconds,
        CountdownFormat::Seconds,
    ];
    pub fn label(self) -> &'static str {
        match self {
            CountdownFormat::Auto => tr("Automático", "Automatic"),
            CountdownFormat::HoursMinutesSeconds => "HH:MM:SS",
            CountdownFormat::MinutesSeconds => "MM:SS",
            CountdownFormat::Seconds => tr("Segundos", "Seconds"),
        }
    }

    pub fn format(self, secs: u64) -> String {
        let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
        match self {
            CountdownFormat::Auto if h > 0 => format!("{h}:{m:02}:{s:02}"),
            CountdownFormat::Auto => format!("{m:02}:{s:02}"),
            CountdownFormat::HoursMinutesSeconds => format!("{h:02}:{m:02}:{s:02}"),
            CountdownFormat::MinutesSeconds => format!("{:02}:{s:02}", secs / 60),
            CountdownFormat::Seconds => secs.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CountdownStyle {
    /// Tamaño de letra en píxeles de lienzo.
    pub size: f32,
    pub rgb: u32,
    pub font: CountdownFont,
    pub weight: CountdownWeight,
    pub format: CountdownFormat,
    /// Texto delante del tiempo, p. ej. «Empezamos en ».
    pub prefix: String,
    /// Texto al llegar a cero; vacío = se queda el tiempo a cero.
    pub end_text: String,
    /// Caja redondeada detrás del texto.
    pub background: bool,
    pub bg_rgb: u32,
    pub bg_opacity: f32,
    pub bg_radius: f32,
    pub bg_padding: f32,
}

impl Default for CountdownStyle {
    fn default() -> Self {
        Self {
            size: 120.0,
            rgb: 0xFFFFFF,
            font: CountdownFont::default(),
            weight: CountdownWeight::default(),
            format: CountdownFormat::default(),
            prefix: String::new(),
            end_text: String::new(),
            background: true,
            bg_rgb: 0x000000,
            bg_opacity: 0.6,
            bg_radius: 28.0,
            bg_padding: 36.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CountdownState {
    /// Parada: muestra la duración completa.
    #[default]
    Stopped,
    /// En marcha: llega a cero en este instante (ms UNIX).
    Running { ends_at_ms: u64 },
    Paused { remaining_ms: u64 },
}

/// Mayor duración admitida: 99:59:59.
pub const COUNTDOWN_MAX_SECS: u64 = 99 * 3600 + 59 * 60 + 59;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Countdown {
    pub duration_secs: u64,
    pub state: CountdownState,
    pub style: CountdownStyle,
    /// Se pone en marcha al pasar a verse (mostrarla o cambiar a su escena).
    pub auto_start: bool,
    /// Vuelve a la duración completa al pasar a verse.
    pub auto_reset: bool,
}

impl Default for Countdown {
    fn default() -> Self {
        Self {
            duration_secs: 5 * 60,
            state: CountdownState::Stopped,
            style: CountdownStyle::default(),
            auto_start: true,
            auto_reset: true,
        }
    }
}

impl Countdown {
    pub fn remaining_ms(&self, now: u64) -> u64 {
        match self.state {
            CountdownState::Stopped => self.duration_secs.saturating_mul(1000),
            CountdownState::Running { ends_at_ms } => ends_at_ms.saturating_sub(now),
            CountdownState::Paused { remaining_ms } => remaining_ms,
        }
    }

    /// Segundos a mostrar: se redondea hacia arriba, así el cero sólo aparece al terminar.
    pub fn remaining_secs(&self, now: u64) -> u64 {
        self.remaining_ms(now).div_ceil(1000)
    }

    pub fn is_running(&self, now: u64) -> bool {
        matches!(self.state, CountdownState::Running { .. }) && self.remaining_ms(now) > 0
    }

    pub fn is_finished(&self, now: u64) -> bool {
        !matches!(self.state, CountdownState::Stopped) && self.remaining_ms(now) == 0
    }

    /// Arranca o reanuda. Si ya había terminado, vuelve a empezar desde la duración completa.
    pub fn start(&mut self, now: u64) {
        let remaining = match self.state {
            CountdownState::Running { .. } if self.is_running(now) => return,
            CountdownState::Paused { remaining_ms } if remaining_ms > 0 => remaining_ms,
            _ => self.duration_secs.saturating_mul(1000),
        };
        self.state = CountdownState::Running { ends_at_ms: now.saturating_add(remaining) };
    }

    pub fn pause(&mut self, now: u64) {
        if self.is_running(now) {
            self.state = CountdownState::Paused { remaining_ms: self.remaining_ms(now) };
        }
    }

    pub fn toggle(&mut self, now: u64) {
        if self.is_running(now) { self.pause(now) } else { self.start(now) }
    }

    pub fn reset(&mut self) {
        self.state = CountdownState::Stopped;
    }

    /// Lo que hace al pasar a verse, según `auto_reset` y `auto_start`.
    pub fn on_shown(&mut self, now: u64) {
        if self.auto_reset {
            self.reset();
        }
        if self.auto_start {
            self.start(now);
        }
    }

    /// Sólo el tiempo, sin prefijo ni texto final.
    pub fn clock_text(&self, now: u64) -> String {
        self.style.format.format(self.remaining_secs(now))
    }

    /// El prefijo (si lo hay) y el tiempo, separados por un espacio.
    fn with_prefix(&self, clock: String) -> String {
        match self.style.prefix.trim_end() {
            "" => clock,
            prefix => format!("{prefix} {clock}"),
        }
    }

    /// Lo que se ve en pantalla en el instante `now`.
    pub fn display_text(&self, now: u64) -> String {
        if self.is_finished(now) && !self.style.end_text.trim().is_empty() {
            return self.style.end_text.clone();
        }
        self.with_prefix(self.clock_text(now))
    }

    /// Textos que determinan el tamaño de la caja: la duración completa y el texto final.
    pub fn layout_texts(&self) -> Vec<String> {
        let mut texts = vec![self.with_prefix(self.style.format.format(self.duration_secs))];
        if !self.style.end_text.trim().is_empty() {
            texts.push(self.style.end_text.clone());
        }
        texts
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SourceKind {
    Display {
        display_id: u32,
        show_cursor: bool,
        /// UUID de la pantalla. El id cambia si se apaga y vuelve (un monitor que
        /// se suspende, otro cable): con el UUID se vuelve a encontrar.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uuid: Option<String>,
    },
    Window { window_id: u32, title: String },
    Camera { device_id: String },
    /// El celular emparejado (ver `PhoneCamera`).
    Phone,
    Image { path: String },
    /// Archivo de vídeo; su audio entra en la mezcla salvo que esté silenciado.
    Video {
        path: String,
        #[serde(default = "yes")]
        looping: bool,
        #[serde(default)]
        muted: bool,
    },
    Color { rgb: u32 },
    Text { text: String, size: f32, rgb: u32 },
    Countdown(Countdown),
    /// «Chat individual»: el mensaje elegido en el panel de chat para mostrarlo en el directo.
    Chat(ChatOverlayStyle),
    /// «Chat»: los últimos mensajes de las plataformas elegidas.
    ChatFeed(ChatFeed),
    /// Página web (overlays, alertas). Sólo se carga mientras se ve.
    Browser(BrowserSource),
    /// Suscripciones y regalos de Twitch: sólo salen en la emisión de Twitch.
    TwitchAlerts(TwitchAlertStyle),
    /// «Canción»: lo que suena en el equipo.
    NowPlaying(SongStyle),
    /// «Meta»: una barra que avanza con los seguidores, los subs o las donaciones.
    Goal(GoalStyle),
    /// Ruleta, jefe, créditos… (ver `crate::widgets`).
    Widget(WidgetStyle),
    /// «PNGtuber»: un personaje dibujado que abre la boca cuando hablas.
    Avatar(AvatarStyle),
    /// Lo que manda otro programa por Spout2 (VTube Studio, VSeeFace…), con su
    /// transparencia. `sender` vacío: el que esté activo en Spout.
    Spout { sender: String },
}

/// Fuente «PNGtuber». Las imágenes son archivos PNG (mejor con fondo
/// transparente), todas del mismo tamaño.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AvatarStyle {
    /// Callado, con los ojos abiertos. Sin ella no se ve nada.
    pub idle: String,
    /// Hablando. Vacía: siempre `idle`.
    pub talking: String,
    /// Callado con los ojos cerrados. Vacía: no parpadea.
    pub blink: String,
    /// Hablando con los ojos cerrados. Vacía: mientras habla no parpadea.
    pub blink_talking: String,
    /// 0-1: cuánto tiene que sonar el micrófono para que cuente como voz.
    pub sensitivity: f32,
    /// Da un saltito al empezar a hablar.
    pub bounce: bool,
    /// Otras imágenes para cada expresión (ver `Expression`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub looks: Vec<AvatarLook>,
}

/// Las imágenes del PNGtuber con una expresión puesta.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AvatarLook {
    pub expression: u64,
    pub idle: String,
    /// Vacía: la misma que `idle`.
    pub talking: String,
}

impl Default for AvatarStyle {
    fn default() -> Self {
        Self {
            idle: String::new(),
            talking: String::new(),
            blink: String::new(),
            blink_talking: String::new(),
            sensitivity: 0.5,
            bounce: true,
            looks: Vec::new(),
        }
    }
}

impl AvatarStyle {
    pub fn normalize(&mut self) {
        self.sensitivity = if self.sensitivity.is_finite() { self.sensitivity.clamp(0.0, 1.0) } else { 0.5 };
    }

    /// Nivel del micrófono (0-1) a partir del que cuenta como voz: de -20 dBFS
    /// (poco sensible) a -50 dBFS (muy sensible).
    pub fn threshold(&self) -> f32 {
        10f32.powf((-20.0 - 30.0 * self.sensitivity.clamp(0.0, 1.0)) / 20.0)
    }

    /// Las imágenes de la expresión `expression`, si tiene.
    pub fn look(&self, expression: Option<u64>) -> Option<&AvatarLook> {
        let id = expression?;
        self.looks.iter().find(|l| l.expression == id && !l.idle.is_empty())
    }

    /// La imagen que toca con una expresión puesta (sin parpadeo: los ojos
    /// son parte de la expresión) o sin ella.
    pub fn image_with(&self, talking: bool, blinking: bool, expression: Option<u64>) -> &str {
        match self.look(expression) {
            Some(look) if talking && !look.talking.is_empty() => &look.talking,
            Some(look) => &look.idle,
            None => self.image(talking, blinking),
        }
    }

    /// La imagen que toca.
    pub fn image(&self, talking: bool, blinking: bool) -> &str {
        fn or<'a>(a: &'a str, b: &'a str) -> &'a str {
            if a.is_empty() { b } else { a }
        }
        let talking_image = or(&self.talking, &self.idle);
        match (talking, blinking) {
            (true, true) => or(&self.blink_talking, talking_image),
            (true, false) => talking_image,
            (false, true) => or(&self.blink, &self.idle),
            (false, false) => &self.idle,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserSource {
    /// URL http(s) o ruta de un archivo HTML local.
    pub url: String,
    /// Tamaño de la página en píxeles CSS.
    pub width: u32,
    pub height: u32,
    /// Fotogramas por segundo a los que se captura la página.
    pub fps: u32,
    /// CSS que se inyecta en la página (fondo transparente por defecto).
    pub css: String,
    /// Lo que suena en la página se oye en el directo y en las grabaciones.
    pub sound: bool,
}

pub const BROWSER_DEFAULT_CSS: &str = "body { background-color: rgba(0, 0, 0, 0); margin: 0 auto; overflow: hidden; }";
pub const BROWSER_FPS: [u32; 5] = [10, 15, 24, 30, 60];

impl Default for BrowserSource {
    fn default() -> Self {
        Self { url: String::new(), width: 1920, height: 1080, fps: 30, css: BROWSER_DEFAULT_CSS.into(), sound: true }
    }
}

impl BrowserSource {
    /// URL lista para cargar: añade `https://` si falta y acepta rutas locales.
    pub fn resolved_url(&self) -> Option<String> {
        let url = self.url.trim();
        if url.is_empty() {
            return None;
        }
        let drive = matches!(url.as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic());
        if url.starts_with('/') || url.starts_with('~') || drive {
            let path = if let Some(rest) = url.strip_prefix("~/") {
                dirs::home_dir()?.join(rest).to_string_lossy().to_string()
            } else {
                url.to_string()
            };
            // Windows paths (`C:\Users\...`) become `/C:/Users/...`, the form a file URL expects.
            let path = path.replace('\\', "/");
            let slash = if path.starts_with('/') { "" } else { "/" };
            return Some(format!("file://{slash}{path}"));
        }
        if url.contains("://") || url.starts_with("about:") || url.starts_with("data:") {
            return Some(url.to_string());
        }
        Some(format!("https://{url}"))
    }
}

/// Forma de la máscara de una fuente.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mask {
    #[default]
    None,
    Rounded,
    Circle,
}

impl Mask {
    pub const ALL: [Mask; 3] = [Mask::None, Mask::Rounded, Mask::Circle];

    pub fn label(self) -> &'static str {
        match self {
            Mask::None => tr("Rectangular", "Rectangle"),
            Mask::Rounded => tr("Esquinas redondeadas", "Rounded corners"),
            Mask::Circle => tr("Círculo", "Circle"),
        }
    }
}

/// Cómo es el marco de una fuente. Los dibujados siguen su forma y necesitan
/// grosor: `Solid` con grosor 0 es «Ninguno».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameStyle {
    #[default]
    Solid,
    Gradient,
    Neon,
    Double,
    /// La imagen de `Effects::frame_path`, encima de la fuente.
    Image,
}

impl FrameStyle {
    pub const ALL: [FrameStyle; 5] =
        [FrameStyle::Solid, FrameStyle::Gradient, FrameStyle::Neon, FrameStyle::Double, FrameStyle::Image];

    pub fn label(self) -> &'static str {
        match self {
            FrameStyle::Solid => tr("Color", "Color"),
            FrameStyle::Gradient => tr("Degradado", "Gradient"),
            FrameStyle::Neon => tr("Neón", "Neon"),
            FrameStyle::Double => tr("Doble", "Double"),
            FrameStyle::Image => tr("Mi imagen", "My image"),
        }
    }
}

/// Efectos de las fuentes con imagen: quitar el fondo (cámara), máscara,
/// marco y sombra. Se aplican en la GPU al componer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    /// Recorta a la persona con Vision (sin croma).
    pub remove_background: bool,
    /// Con `remove_background`: en vez de quitarlo, lo desenfoca (0-1; 0, no).
    pub background_blur: f32,
    /// Recorte más ligero: la mitad de CPU a cambio de bordes algo peores.
    pub fast_cutout: bool,
    pub mask: Mask,
    /// Radio de las esquinas redondeadas, en píxeles de lienzo.
    pub radius: f32,
    /// Grosor del borde en píxeles de lienzo (0 = sin borde).
    pub border_width: f32,
    pub border_rgb: u32,
    pub frame: FrameStyle,
    /// El segundo color del degradado, el neón y el doble.
    pub frame_rgb2: u32,
    /// Luz alrededor del neón (0-1).
    pub frame_glow: f32,
    /// Los colores del degradado y del neón dan vueltas.
    pub frame_animated: bool,
    pub frame_path: String,
    /// Tamaño de la imagen del marco respecto a la fuente, y cuánto se aparta
    /// de su centro (en fracciones de la fuente: vale en los dos lienzos).
    pub frame_scale: f32,
    pub frame_x: f32,
    pub frame_y: f32,
    pub shadow: bool,
    /// Quita un color (pantalla verde).
    pub chroma_key: bool,
    pub chroma_rgb: u32,
    /// Cuánto se puede apartar un color de `chroma_rgb` y seguir quitándose (0-1).
    pub chroma_similarity: f32,
    /// Suavidad del borde que deja (0-1).
    pub chroma_smoothness: f32,
    /// De -1 a 1; 0 no cambia nada.
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            remove_background: false,
            background_blur: 0.0,
            fast_cutout: false,
            mask: Mask::None,
            radius: 32.0,
            border_width: 0.0,
            border_rgb: 0xFFFFFF,
            frame: FrameStyle::Solid,
            frame_rgb2: 0x22D3EE,
            frame_glow: 0.6,
            frame_animated: true,
            frame_path: String::new(),
            frame_scale: 1.0,
            frame_x: 0.0,
            frame_y: 0.0,
            shadow: false,
            chroma_key: false,
            chroma_rgb: 0x00FF00,
            chroma_similarity: 0.4,
            chroma_smoothness: 0.08,
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
        }
    }
}

impl Effects {
    pub fn is_default(&self) -> bool {
        *self == Effects::default()
    }

    pub fn has_frame(&self) -> bool {
        self.frame == FrameStyle::Image || self.border_width > 0.0
    }

    /// Pone un marco (`None`, ninguno) sin perder sus colores ni la imagen.
    pub fn set_frame(&mut self, style: Option<FrameStyle>) {
        self.frame = style.unwrap_or_default();
        match style {
            None => self.border_width = 0.0,
            Some(FrameStyle::Image) => {}
            Some(_) if self.border_width <= 0.0 => self.border_width = 8.0,
            Some(_) => {}
        }
    }
}

/// Posición, tamaño, recorte y visibilidad de una fuente en un lienzo.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default)]
    pub crop: Crop,
    #[serde(default = "yes")]
    pub visible: bool,
}

impl Layout {
    /// Lleva una caja del lienzo `from` al lienzo `to` encajando el primero
    /// entero en el segundo (centrado, sin deformar).
    pub fn mapped(&self, from: (u32, u32), to: (u32, u32)) -> Layout {
        let (fw, fh) = (from.0.max(1) as f32, from.1.max(1) as f32);
        let ((ox, oy, _, _), scale) = contain((0.0, 0.0, to.0 as f32, to.1 as f32), (fw, fh));
        Layout {
            x: (ox + self.x * scale).round(),
            y: (oy + self.y * scale).round(),
            w: (self.w * scale).round().max(1.0),
            h: (self.h * scale).round().max(1.0),
            ..*self
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatOverlayStyle {
    /// Tamaño de letra del mensaje en píxeles de lienzo (el nombre va algo menor).
    pub size: f32,
}

impl ChatOverlayStyle {
    const SIZE: f32 = 40.0;
    /// Tamaño por defecto anterior. No se puede cambiar desde la interfaz, así
    /// que una fuente guardada con él se pasa al actual.
    const OLD_SIZE: f32 = 34.0;
}

impl Default for ChatOverlayStyle {
    fn default() -> Self {
        Self { size: ChatOverlayStyle::SIZE }
    }
}

/// Qué chats muestra una fuente «Chat».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatPlatforms {
    #[default]
    Both,
    Twitch,
    YouTube,
}

impl ChatPlatforms {
    pub const ALL: [ChatPlatforms; 3] = [ChatPlatforms::Both, ChatPlatforms::Twitch, ChatPlatforms::YouTube];

    pub fn label(self) -> &'static str {
        match self {
            ChatPlatforms::Both => tr("Todos", "All"),
            ChatPlatforms::Twitch => "Twitch",
            ChatPlatforms::YouTube => "YouTube",
        }
    }

    pub fn includes(self, platform: Platform) -> bool {
        match self {
            ChatPlatforms::Both => true,
            ChatPlatforms::Twitch => platform == Platform::Twitch,
            ChatPlatforms::YouTube => platform == Platform::YouTube,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatBackground {
    None,
    /// Una caja por mensaje.
    #[default]
    Bubbles,
    /// Una sola caja del tamaño de la fuente.
    Panel,
}

impl ChatBackground {
    pub const ALL: [ChatBackground; 3] = [ChatBackground::Bubbles, ChatBackground::Panel, ChatBackground::None];

    pub fn label(self) -> &'static str {
        match self {
            ChatBackground::None => tr("Sin fondo", "No background"),
            ChatBackground::Bubbles => tr("Burbujas", "Bubbles"),
            ChatBackground::Panel => "Panel",
        }
    }
}

/// Fuente «Chat». Las medidas van en píxeles de lienzo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatFeed {
    pub platforms: ChatPlatforms,
    /// Tamaño de letra.
    pub size: f32,
    pub font: CountdownFont,
    pub rgb: u32,
    /// Color de los nombres; sin él, el de cada autor.
    pub name_rgb: Option<u32>,
    /// Logo de la plataforma delante de cada mensaje.
    pub logos: bool,
    /// Sombra del texto, para que se lea sin fondo.
    pub shadow: bool,
    pub background: ChatBackground,
    pub bg_rgb: u32,
    pub bg_opacity: f32,
    pub bg_radius: f32,
    /// Separación entre mensajes.
    pub gap: f32,
}

impl Default for ChatFeed {
    fn default() -> Self {
        Self {
            platforms: ChatPlatforms::default(),
            size: 28.0,
            font: CountdownFont::default(),
            rgb: 0xFFFFFF,
            name_rgb: None,
            logos: true,
            shadow: false,
            background: ChatBackground::default(),
            bg_rgb: 0x101116,
            bg_opacity: 0.8,
            bg_radius: 14.0,
            gap: 8.0,
        }
    }
}

/// Lo que cambia un estilo respecto al de por defecto.
pub type ChatPreset = fn(ChatFeed) -> ChatFeed;

impl ChatFeed {
    /// Estilos listos para usar, con su nombre.
    pub const PRESETS: [(&'static str, ChatPreset); 4] = [
        ("Burbujas", |base| base),
        ("Panel", |base| ChatFeed { background: ChatBackground::Panel, bg_opacity: 0.65, bg_radius: 20.0, gap: 10.0, ..base }),
        ("Transparente", |base| ChatFeed { background: ChatBackground::None, shadow: true, gap: 4.0, ..base }),
        ("Claro", |base| ChatFeed {
            rgb: 0x1B1C22,
            name_rgb: Some(0x6D28D9),
            bg_rgb: 0xFFFFFF,
            bg_opacity: 0.94,
            bg_radius: 18.0,
            ..base
        }),
    ];

    /// La fuente con un estilo de `PRESETS`. Conserva las plataformas, el tamaño
    /// de letra y los logos.
    pub fn with_preset(&self, preset: ChatPreset) -> ChatFeed {
        preset(ChatFeed { platforms: self.platforms, size: self.size, logos: self.logos, ..ChatFeed::default() })
    }
}

/// Mensaje para las fuentes «Chat». Es estado de la sesión: no se guarda.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    pub platform: Platform,
    pub content: ChatHighlight,
}

/// Mensaje del chat que se está mostrando en el directo. Es estado de la
/// sesión: no se guarda ni entra en deshacer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatHighlight {
    /// Identifica el mensaje: si sólo cambia lo demás (llega el avatar), no
    /// vuelve a animarse.
    pub key: u64,
    pub name: String,
    pub color: u32,
    /// Super Chat: su color de fondo; todo el texto va entonces en `color`.
    pub background: Option<u32>,
    pub text: String,
    /// Foto del autor (los bytes del archivo).
    pub avatar: Option<std::sync::Arc<[u8]>>,
    /// Emojis con imagen: qué parte de `text` sustituyen (en bytes) y su archivo.
    pub emotes: Vec<(std::ops::Range<usize>, std::sync::Arc<[u8]>)>,
}

/// De qué avisa una alerta de Twitch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TwitchAlertEvent {
    #[default]
    Subscription,
    /// Renueva su suscripción.
    Resubscription,
    /// Regala una o varias suscripciones.
    Gift,
    Follow,
    /// Donaciones, fuera de las plataformas.
    Money,
    /// Los de Twitch.
    Bits,
    /// Los de YouTube.
    SuperChat,
    /// Los de Kick.
    Kicks,
    Raid,
}

impl TwitchAlertEvent {
    /// Las que se personalizan por separado en Ajustes → Alertas.
    pub const KINDS: [Self; 9] = [
        Self::Follow,
        Self::Subscription,
        Self::Resubscription,
        Self::Gift,
        Self::Bits,
        Self::SuperChat,
        Self::Kicks,
        Self::Money,
        Self::Raid,
    ];

    pub fn icon(self) -> &'static str {
        match self {
            Self::Subscription | Self::Resubscription => "⭐",
            Self::Gift => "🎁",
            Self::Follow => "💜",
            Self::Money => "💰",
            Self::Bits => "💎",
            Self::SuperChat => "💬",
            Self::Kicks => "⚡",
            Self::Raid => "🚀",
        }
    }
}

/// Sonido de una alerta (ver `engine::chime`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlertSound {
    None,
    #[default]
    Chime,
    Coin,
    Fanfare,
    Pop,
    Drone,
    Radio,
    Reload,
    Metal,
    Defuser,
    Breach,
    /// El de `AlertLook::sound_file`.
    File,
}

impl AlertSound {
    pub const ALL: [Self; 12] = [
        Self::None,
        Self::Chime,
        Self::Coin,
        Self::Fanfare,
        Self::Pop,
        Self::Drone,
        Self::Radio,
        Self::Reload,
        Self::Metal,
        Self::Defuser,
        Self::Breach,
        Self::File,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => tr("Sin sonido", "No sound"),
            Self::Chime => tr("Campanas", "Chime"),
            Self::Coin => tr("Moneda", "Coin"),
            Self::Fanfare => tr("Fanfarria", "Fanfare"),
            Self::Pop => "Pop",
            Self::Drone => tr("Dron", "Drone"),
            Self::Radio => "Radio",
            Self::Reload => tr("Recarga", "Reload"),
            Self::Metal => tr("Refuerzo metálico", "Metal reinforcement"),
            Self::Defuser => tr("Desactivador", "Defuser"),
            Self::Breach => tr("Brecha", "Breach"),
            Self::File => tr("Archivo propio", "Own file"),
        }
    }
}

/// Dibujo de la app que ocupa el sitio de la inicial. Es oscuro y va sobre el
/// color de la alerta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlertBadge {
    #[default]
    None,
    Drone,
    Operator,
    Wall,
    Crate,
    Ammo,
    Radio,
    Gadget,
    Defuser,
    Breach,
}

impl AlertBadge {
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::Drone,
        Self::Operator,
        Self::Wall,
        Self::Crate,
        Self::Ammo,
        Self::Radio,
        Self::Gadget,
        Self::Defuser,
        Self::Breach,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => tr("Inicial del nombre", "Name initial"),
            Self::Drone => tr("Dron", "Drone"),
            Self::Operator => tr("Operador", "Operator"),
            Self::Wall => tr("Pared reforzada", "Reinforced wall"),
            Self::Crate => tr("Suministros", "Supplies"),
            Self::Ammo => tr("Munición", "Ammo"),
            Self::Radio => "Radio",
            Self::Gadget => "Gadget",
            Self::Defuser => tr("Desactivador", "Defuser"),
            Self::Breach => tr("Brecha", "Breach"),
        }
    }

    /// El archivo PNG.
    pub fn image(self) -> Option<&'static [u8]> {
        Some(match self {
            Self::None => return None,
            Self::Drone => include_bytes!("../resources/alerts/drone.png"),
            Self::Operator => include_bytes!("../resources/alerts/operator.png"),
            Self::Wall => include_bytes!("../resources/alerts/wall.png"),
            Self::Crate => include_bytes!("../resources/alerts/crate.png"),
            Self::Ammo => include_bytes!("../resources/alerts/ammo.png"),
            Self::Radio => include_bytes!("../resources/alerts/radio.png"),
            Self::Gadget => include_bytes!("../resources/alerts/gadget.png"),
            Self::Defuser => include_bytes!("../resources/alerts/defuser.png"),
            Self::Breach => include_bytes!("../resources/alerts/breach.png"),
        })
    }
}

/// Qué se lee en voz alta de una alerta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlertRead {
    #[default]
    Nothing,
    /// Lo que ha escrito quien la provoca.
    Message,
    /// El texto principal y el mensaje.
    Title,
    /// Las dos líneas y el mensaje.
    All,
}

impl AlertRead {
    pub const ALL: [Self; 4] = [Self::Nothing, Self::Message, Self::Title, Self::All];

    pub fn label(self) -> &'static str {
        match self {
            Self::Nothing => tr("No leer", "Don't read"),
            Self::Message => tr("Sólo el mensaje", "Message only"),
            Self::Title => tr("Texto principal y mensaje", "Main text and message"),
            Self::All => tr("Todo", "Everything"),
        }
    }
}

/// Forma de la tarjeta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlertShape {
    #[default]
    Classic,
    /// Franja del color de la alerta, dibujo cuadrado, marcas en las esquinas y
    /// el texto principal en mayúsculas.
    Tactical,
}

impl AlertShape {
    pub const ALL: [Self; 2] = [Self::Classic, Self::Tactical];

    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => tr("Clásica", "Classic"),
            Self::Tactical => tr("Táctica", "Tactical"),
        }
    }
}

/// Por dónde entra una alerta (y por dónde se va).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlertEntrance {
    #[default]
    Below,
    Above,
    Left,
    Right,
    Fade,
}

impl AlertEntrance {
    pub const ALL: [Self; 5] = [Self::Below, Self::Above, Self::Left, Self::Right, Self::Fade];

    pub fn label(self) -> &'static str {
        match self {
            Self::Below => tr("Desde abajo", "From below"),
            Self::Above => tr("Desde arriba", "From above"),
            Self::Left => tr("Desde la izquierda", "From the left"),
            Self::Right => tr("Desde la derecha", "From the right"),
            Self::Fade => tr("Sólo aparecer", "Just fade in"),
        }
    }

    /// Hacia dónde está desplazada antes de entrar.
    pub fn offset(self) -> (f32, f32) {
        match self {
            Self::Below => (0.0, 1.0),
            Self::Above => (0.0, -1.0),
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
            Self::Fade => (0.0, 0.0),
        }
    }
}

/// Lo propio de cada tipo de alerta.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertLook {
    pub enabled: bool,
    /// Con `{nombre}`, `{detalle}` y `{plataforma}`.
    pub title: String,
    pub text: String,
    /// Emoji antes de la segunda línea; vacío, ninguno.
    pub icon: String,
    pub rgb: u32,
    pub badge: AlertBadge,
    /// Archivo que sustituye al dibujo o a la inicial.
    pub image: String,
    /// Archivo detrás del texto; se funde con el fondo hacia la izquierda.
    pub background: String,
    pub sound: AlertSound,
    pub sound_file: String,
    pub read: AlertRead,
}

impl AlertLook {
    fn new(event: TwitchAlertEvent, rgb: u32, sound: AlertSound) -> Self {
        Self { icon: event.icon().into(), rgb, sound, ..Self::default() }
    }

    /// Cambia las variables de `template`. Lo que quede suelto en los extremos
    /// («Donación · » sin plataforma) se quita.
    pub fn fill(template: &str, name: &str, detail: &str, platform: &str) -> String {
        let mut out = String::new();
        let mut rest = template;
        // De una pasada: un nombre como «{detalle}» no se vuelve a cambiar.
        while let Some(start) = rest.find('{') {
            let Some(end) = rest[start..].find('}') else { break };
            out.push_str(&rest[..start]);
            let variable = &rest[start..=start + end];
            out.push_str(match variable {
                "{nombre}" | "{name}" => name,
                "{detalle}" | "{detail}" => detail,
                "{plataforma}" | "{platform}" => platform,
                other => other,
            });
            rest = &rest[start + end + 1..];
        }
        out.push_str(rest);
        out.trim_matches([' ', '·', '-', '|']).to_string()
    }
}

impl Default for AlertLook {
    fn default() -> Self {
        Self {
            enabled: true,
            title: "{nombre}".into(),
            text: "{detalle} · {plataforma}".into(),
            icon: String::new(),
            rgb: 0xBF94FF,
            badge: AlertBadge::None,
            image: String::new(),
            background: String::new(),
            sound: AlertSound::Chime,
            sound_file: String::new(),
            read: AlertRead::Nothing,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertLooks {
    pub follow: AlertLook,
    pub subscription: AlertLook,
    pub resubscription: AlertLook,
    pub gift: AlertLook,
    pub bits: AlertLook,
    pub super_chat: AlertLook,
    pub kicks: AlertLook,
    pub money: AlertLook,
    pub raid: AlertLook,
}

impl AlertLooks {
    /// Con motivos de los shooters tácticos por equipos.
    fn tactical() -> Self {
        use {AlertBadge as B, AlertSound as S};
        let look = |rgb, badge, sound, text: &str| AlertLook { rgb, badge, sound, text: text.into(), ..AlertLook::default() };
        Self {
            follow: look(0x4FB3FF, B::Drone, S::Drone, tr("Dron detectó un nuevo aliado · {plataforma}", "Drone spotted a new ally · {platform}")),
            subscription: look(0xFF9A2E, B::Operator, S::Reload, tr("Nuevo operador · {detalle}", "New operator · {detail}")),
            resubscription: look(0xE3C48B, B::Wall, S::Metal, tr("Pared reforzada · {detalle}", "Wall reinforced · {detail}")),
            gift: look(0x7ED957, B::Crate, S::Reload, tr("Suministros para el equipo · {detalle}", "Team supplies · {detail}")),
            bits: look(0xB98CFF, B::Ammo, S::Reload, tr("Munición recibida · {detalle}", "Ammo received · {detail}")),
            super_chat: look(0xFF5C5C, B::Radio, S::Radio, tr("Mensaje por radio · {detalle}", "Radio message · {detail}")),
            kicks: look(0x53FC18, B::Gadget, S::Radio, tr("Gadget desplegado · {detalle}", "Gadget deployed · {detail}")),
            money: look(0xFFD23F, B::Defuser, S::Defuser, tr("Desactivador plantado · {detalle}", "Defuser planted · {detail}")),
            raid: look(0xFF6A2B, B::Breach, S::Breach, tr("¡Brecha abierta! · {detalle}", "Wall breached! · {detail}")),
        }
    }
}

impl Default for AlertLooks {
    fn default() -> Self {
        use TwitchAlertEvent as E;
        Self {
            follow: AlertLook::new(E::Follow, 0x5E9BFF, AlertSound::Pop),
            subscription: AlertLook::new(E::Subscription, 0xBF94FF, AlertSound::Chime),
            resubscription: AlertLook::new(E::Resubscription, 0xBF94FF, AlertSound::Chime),
            gift: AlertLook::new(E::Gift, 0xFF7EB6, AlertSound::Chime),
            bits: AlertLook::new(E::Bits, 0xA970FF, AlertSound::Coin),
            super_chat: AlertLook::new(E::SuperChat, 0xFF5C5C, AlertSound::Coin),
            kicks: AlertLook::new(E::Kicks, 0x53FC18, AlertSound::Coin),
            money: AlertLook::new(E::Money, 0xFFCA28, AlertSound::Coin),
            raid: AlertLook::new(E::Raid, 0x4CD9A0, AlertSound::Fanfare),
        }
    }
}

/// A qué lado se pega la canción dentro de su caja: 0, al principio; 1, al final.
pub fn song_anchor(center: f32, canvas: f32) -> f32 {
    match center / canvas.max(1.0) {
        c if c < 0.4 => 0.0,
        c if c > 0.6 => 1.0,
        _ => 0.5,
    }
}

/// Cómo se reparte la fuente «Canción».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SongLook {
    /// Carátula a la izquierda y los textos al lado.
    #[default]
    Card,
    /// Como la tarjeta, con la raya y las esquinas de las alertas tácticas.
    Tactical,
    /// Todo en una línea.
    Slim,
    /// Carátula grande y los textos debajo.
    Poster,
}

impl SongLook {
    pub const ALL: [Self; 4] = [Self::Card, Self::Tactical, Self::Slim, Self::Poster];

    pub fn label(self) -> &'static str {
        match self {
            Self::Card => tr("Tarjeta", "Card"),
            Self::Tactical => tr("Táctica", "Tactical"),
            Self::Slim => tr("Una línea", "One line"),
            Self::Poster => tr("Carátula grande", "Big cover"),
        }
    }
}

/// Fuente «Canción». Las medidas van en píxeles de lienzo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SongStyle {
    pub look: SongLook,
    /// El programa («Spotify»); vacío, cualquiera que suene.
    pub app: String,
    /// Tamaño de letra del título (el resto va en proporción).
    pub size: f32,
    pub font: CountdownFont,
    pub rgb: u32,
    /// El de la barra, las rayas y el rótulo.
    pub accent: u32,
    /// En vez de `accent`, el color más vivo de la carátula.
    pub cover_accent: bool,
    pub bg_rgb: u32,
    pub bg_opacity: f32,
    /// La carátula, borrosa, detrás de todo.
    pub cover_background: bool,
    pub radius: f32,
    /// Encima del título; vacío, nada.
    pub label: String,
    pub cover: bool,
    pub artist: bool,
    /// La barra de por dónde va.
    pub progress: bool,
    /// Las rayas que se mueven.
    pub bars: bool,
    /// Lo que se queda a la vista al empezar cada canción; 0, siempre.
    pub seconds: u32,
    pub entrance: AlertEntrance,
    /// Quita «(Video Oficial)» y parecidos.
    pub clean: bool,
}

impl Default for SongStyle {
    fn default() -> Self {
        Self {
            look: SongLook::Card,
            app: String::new(),
            size: 28.0,
            font: CountdownFont::System,
            rgb: 0xFFFFFF,
            accent: 0x378ADD,
            cover_accent: true,
            bg_rgb: 0x14141C,
            bg_opacity: 0.86,
            cover_background: false,
            radius: 18.0,
            label: tr("Sonando ahora", "Now playing").into(),
            cover: true,
            artist: true,
            progress: true,
            bars: true,
            seconds: 0,
            entrance: AlertEntrance::Left,
            clean: true,
        }
    }
}

impl SongStyle {
    pub const MAX_SECONDS: u32 = 600;

    /// Este aspecto, con lo elegido que no depende de él.
    pub fn with_look(&self, look: SongLook) -> Self {
        let base = Self {
            app: self.app.clone(),
            size: self.size,
            label: self.label.clone(),
            seconds: self.seconds,
            entrance: self.entrance,
            clean: self.clean,
            look,
            ..Self::default()
        };
        match look {
            SongLook::Card => base,
            SongLook::Tactical => Self {
                font: CountdownFont::Technical,
                bg_rgb: 0x12161C,
                bg_opacity: 0.94,
                radius: 4.0,
                accent: 0xFF9A2E,
                cover_accent: false,
                ..base
            },
            SongLook::Slim => Self { radius: 200.0, ..base },
            SongLook::Poster => Self { cover_background: true, bg_opacity: 0.95, radius: 24.0, ..base },
        }
    }

    /// La caja en la que cabe.
    pub fn box_size(&self) -> (f32, f32) {
        let (w, h) = match self.look {
            SongLook::Card | SongLook::Tactical => (20.0, 5.4),
            SongLook::Slim => (22.0, 2.6),
            SongLook::Poster => (11.0, 16.0),
        };
        ((w * self.size).round(), (h * self.size).round())
    }

    /// El título sin los añadidos de los vídeos, y el artista sin los del canal.
    pub fn texts(&self, title: &str, artist: &str) -> (String, String) {
        const EXTRA: [&str; 13] = [
            "official", "oficial", "video", "vídeo", "audio", "lyric", "letra", "visualizer", "visualizador", "explicit", "hd", "hq", "4k",
        ];
        if !self.clean {
            return (title.trim().into(), artist.trim().into());
        }
        let artist = artist.trim();
        let artist = artist.strip_suffix(" - Topic").or(artist.strip_suffix("VEVO")).unwrap_or(artist).trim();
        let mut rest = title.trim();
        let mut out = String::new();
        while let Some(open) = rest.find(['(', '[']) {
            let close = if rest[open..].starts_with('(') { ')' } else { ']' };
            let Some(end) = rest[open..].find(close).map(|i| open + i + 1) else { break };
            let inside = rest[open..end].to_lowercase();
            let extra = inside.split(|c: char| !c.is_alphanumeric()).any(|word| EXTRA.iter().any(|e| word.strip_suffix('s').unwrap_or(word) == *e));
            out.push_str(&rest[..if extra { open } else { end }]);
            rest = &rest[end..];
        }
        out.push_str(rest);
        let mut clean = out.split_whitespace().collect::<Vec<_>>().join(" ");
        // «Artista - Título», con el artista ya al lado.
        if let Some((before, after)) = clean.split_once(" - ")
            && !after.trim().is_empty()
            && before.trim().to_lowercase() == artist.to_lowercase()
        {
            clean = after.trim().into();
        }
        (if clean.is_empty() { title.trim().into() } else { clean }, artist.into())
    }

    fn normalize(&mut self) {
        let default = Self::default();
        let clamp = |v: f32, default: f32, min: f32, max: f32| if v.is_finite() { v.clamp(min, max) } else { default };
        self.size = clamp(self.size, default.size, 8.0, 200.0);
        self.bg_opacity = clamp(self.bg_opacity, default.bg_opacity, 0.0, 1.0);
        self.radius = clamp(self.radius, default.radius, 0.0, 400.0);
        self.seconds = self.seconds.min(Self::MAX_SECONDS);
    }
}

/// Qué cuenta una meta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GoalKind {
    #[default]
    Followers,
    /// Los que tiene el canal, al día ([`GoalStyle::from`]).
    Total,
    /// Suscripciones, también las regaladas.
    Subs,
    /// Las donaciones en [`GoalStyle::currency`].
    Money,
}

impl GoalKind {
    pub const ALL: [Self; 4] = [Self::Total, Self::Followers, Self::Subs, Self::Money];

    pub fn label(self) -> &'static str {
        match self {
            Self::Total => tr("Total de seguidores", "Total followers"),
            Self::Followers => tr("Seguidores nuevos", "New followers"),
            Self::Subs => tr("Suscripciones", "Subscriptions"),
            Self::Money => tr("Donaciones", "Donations"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GoalLook {
    /// El texto encima de una barra fina.
    #[default]
    Card,
    /// El texto dentro de la barra.
    Bar,
    /// El total y, debajo, cada plataforma con su logo, su barra y su meta.
    /// Sólo con [`GoalKind::Total`]; si no, como la tarjeta.
    Platforms,
    /// Lo mismo sin el total: sólo la meta de cada plataforma.
    Each,
}

impl GoalLook {
    /// Los que enseñan la meta general sola.
    pub const GENERAL: [Self; 2] = [Self::Card, Self::Bar];

    /// ¿Lleva una fila por plataforma?
    pub fn by_platform(self) -> bool {
        matches!(self, Self::Platforms | Self::Each)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Card => tr("Tarjeta", "Card"),
            Self::Bar => tr("Barra", "Bar"),
            Self::Platforms => tr("Las dos", "Both"),
            Self::Each => tr("Por plataforma", "By platform"),
        }
    }
}

/// Dónde sale el título de una meta. Lo que lleva va al otro lado; con el
/// título en el centro, a continuación; sin título, en el centro.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GoalTitle {
    #[default]
    Left,
    Center,
    Right,
    Hidden,
}

impl GoalTitle {
    pub const ALL: [Self; 4] = [Self::Left, Self::Center, Self::Right, Self::Hidden];

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => tr("Izquierda", "Left"),
            Self::Center => tr("Centro", "Center"),
            Self::Right => tr("Derecha", "Right"),
            Self::Hidden => tr("Sin título", "No title"),
        }
    }
}

/// Fuente «Meta». Las medidas van en píxeles de lienzo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GoalStyle {
    pub counts: GoalKind,
    /// De qué plataforma es el total; `None`, la suma de las conectadas.
    pub from: Option<Platform>,
    pub look: GoalLook,
    pub title: GoalTitle,
    /// Vacío, el nombre de lo que cuenta.
    pub label: String,
    /// Lo que pone al llegar; vacío, sigue el título.
    pub done: String,
    pub goal: f64,
    /// La meta de cada plataforma, por su nombre; sin ella, la pone [`next_goal`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub each: BTreeMap<String, f64>,
    /// Las que no salen ni suman, con el total de todas o por plataforma.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<Platform>,
    /// Lo que ya se llevaba: se suma a lo que llega.
    pub reached: f64,
    /// Cada directo empieza otra vez en `reached`. Si no, lo que llega se va
    /// sumando a `reached` y la meta sigue de un directo a otro.
    pub per_stream: bool,
    pub currency: String,
    pub size: f32,
    pub font: CountdownFont,
    pub rgb: u32,
    pub accent: u32,
    pub bg_rgb: u32,
    pub bg_opacity: f32,
    pub radius: f32,
    /// Por dónde va ahora; lo pone la ventana al pasar la escena al motor.
    #[serde(skip)]
    pub now: f64,
    /// Y por dónde va cada plataforma conectada, también de la ventana.
    #[serde(skip)]
    pub by: Vec<(Platform, f64)>,
}

/// Quita de una fuente, o devuelve, una de las plataformas.
pub fn show_platform(hidden: &mut Vec<Platform>, platform: Platform, on: bool) {
    hidden.retain(|p| *p != platform);
    if !on {
        hidden.push(platform);
    }
}

/// Entre qué cifras está de verdad un total de YouTube, que da sólo las tres
/// primeras y redondea hacia abajo.
pub fn youtube_range(total: u64) -> std::ops::RangeInclusive<u64> {
    let step = 10u64.pow(total.to_string().len().saturating_sub(3) as u32);
    total..=total + step - 1
}

/// La siguiente cifra redonda: 10, 25, 50, 100, 250…
pub fn next_goal(now: f64) -> f64 {
    (1..9).flat_map(|power| [1.0, 2.5, 5.0].map(|n| n * 10f64.powi(power))).find(|goal| *goal > now).unwrap_or(GoalStyle::MAX)
}

impl Default for GoalStyle {
    fn default() -> Self {
        Self {
            counts: GoalKind::Followers,
            from: None,
            look: GoalLook::Card,
            title: GoalTitle::Left,
            label: String::new(),
            done: tr("¡Meta cumplida!", "Goal reached!").into(),
            goal: 50.0,
            each: BTreeMap::new(),
            hidden: Vec::new(),
            reached: 0.0,
            per_stream: true,
            currency: "ARS".into(),
            size: 30.0,
            font: CountdownFont::System,
            rgb: 0xFFFFFF,
            accent: 0x378ADD,
            bg_rgb: 0x14141C,
            bg_opacity: 0.86,
            radius: 18.0,
            now: 0.0,
            by: Vec::new(),
        }
    }
}

impl GoalStyle {
    pub const MAX: f64 = 1_000_000_000.0;

    /// Alto de lo que va encima de las filas, en letras.
    pub fn head(&self) -> f32 {
        match (self.only_each(), self.title) {
            (false, _) => 2.9,
            (true, GoalTitle::Hidden) => 0.3,
            (true, _) => 1.7,
        }
    }

    /// ¿Va sin la meta general?
    pub fn only_each(&self) -> bool {
        self.look == GoalLook::Each && self.counts == GoalKind::Total
    }

    /// ¿Se quitó esta plataforma? Con el total de una sola no hay qué quitar.
    pub fn hides(&self, platform: Platform) -> bool {
        (self.from.is_none() || self.only_each()) && self.hidden.contains(&platform)
    }

    /// La caja en la que cabe.
    pub fn box_size(&self) -> (f32, f32) {
        let (w, h) = match self.look {
            GoalLook::Each if self.only_each() => (18.0, self.head() + self.rows().len().max(1) as f32 * 1.5 + 0.3),
            GoalLook::Card | GoalLook::Each => (18.0, 2.9),
            GoalLook::Bar => (18.0, 2.0),
            GoalLook::Platforms => (18.0, self.head() + if self.rows().is_empty() { 0.0 } else { self.rows().len() as f32 * 1.5 + 0.3 }),
        };
        ((w * self.size).round(), (h * self.size).round())
    }

    /// Las filas de [`GoalLook::Platforms`]: plataforma, cuántos lleva y su meta.
    pub fn rows(&self) -> Vec<(Platform, f64, f64)> {
        if !self.look.by_platform() || self.counts != GoalKind::Total {
            return Vec::new();
        }
        // Sin la general salen todas: no hay de quién elegir el total.
        let from = self.from.filter(|_| !self.only_each());
        let shown = self.by.iter().filter(|(platform, _)| from.is_none_or(|from| from == *platform));
        shown
            .map(|(platform, now)| {
                let own = if from.is_some() { Some(self.goal) } else { self.each.get(platform.label()).copied() };
                (*platform, *now, own.unwrap_or_else(|| next_goal(*now)))
            })
            .collect()
    }

    /// De 0 a 1; sin la meta general, 0.
    pub fn part(&self) -> f32 {
        if self.only_each() {
            return 0.0;
        }
        if self.goal > 0.0 { (self.now / self.goal).clamp(0.0, 1.0) as f32 } else { 0.0 }
    }

    /// Lo de la izquierda y lo de la derecha.
    pub fn texts(&self) -> (String, String) {
        let label = match self.label.trim() {
            "" if matches!(self.counts, GoalKind::Total | GoalKind::Followers) => tr("Seguidores", "Followers"),
            "" => self.counts.label(),
            own => own,
        };
        let rows = self.rows();
        let reached = if self.only_each() { !rows.is_empty() && rows.iter().all(|(_, now, goal)| now >= goal) } else { self.now >= self.goal };
        let title = if reached && !self.done.trim().is_empty() { self.done.trim() } else { label };
        let number = |v: f64| if v.fract().abs() < 0.005 { format!("{v:.0}") } else { format!("{v:.2}") };
        let unit = if self.counts == GoalKind::Money { format!(" {}", self.currency) } else { String::new() };
        (title.into(), trf!("{} de {}{unit}", "{} of {}{unit}", number(self.now), number(self.goal)))
    }

    /// Suma lo que acaba de llegar, si la meta sigue de un directo a otro.
    pub fn add(&mut self, amount: f64) -> bool {
        let adds = !self.per_stream && amount > 0.0 && self.counts != GoalKind::Total;
        if adds {
            self.reached = (self.reached + amount).min(Self::MAX);
        }
        adds
    }

    fn normalize(&mut self) {
        let default = Self::default();
        let clamp = |v: f32, default: f32, min: f32, max: f32| if v.is_finite() { v.clamp(min, max) } else { default };
        self.size = clamp(self.size, default.size, 8.0, 200.0);
        self.bg_opacity = clamp(self.bg_opacity, default.bg_opacity, 0.0, 1.0);
        self.radius = clamp(self.radius, default.radius, 0.0, 400.0);
        self.each.retain(|_, goal| (1.0..=Self::MAX).contains(goal));
        self.goal = if self.goal.is_finite() { self.goal.clamp(1.0, Self::MAX) } else { default.goal };
        self.reached = if self.reached.is_finite() { self.reached.clamp(0.0, Self::MAX) } else { 0.0 };
    }
}

/// Fuente «Alertas»: lo que llega a «Actividad» de todas las plataformas, en
/// todas las salidas ([`Self::everywhere`]); o «Alertas de Twitch»: sus
/// suscripciones y regalos, sólo en la emisión de Twitch. Las medidas van en
/// píxeles de lienzo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TwitchAlertStyle {
    /// Tamaño de letra del nombre (el resto va en proporción).
    pub size: f32,
    pub font: CountdownFont,
    pub rgb: u32,
    pub bg_rgb: u32,
    pub bg_opacity: f32,
    /// Lo que se queda cada alerta a la vista.
    pub duration_secs: u32,
    /// El mensaje que escribe quien se suscribe.
    pub message: bool,
    pub subscriptions: bool,
    pub resubscriptions: bool,
    pub gifts: bool,
    /// De todas las plataformas y en todas las salidas; si no, sólo de Twitch y
    /// en Twitch.
    pub everywhere: bool,
    // El resto, sólo con `everywhere` (se editan en Ajustes → Alertas).
    pub looks: AlertLooks,
    pub shape: AlertShape,
    pub entrance: AlertEntrance,
    /// Tamaño del dibujo o imagen: 1, el normal.
    pub picture_scale: f32,
    /// Sin valor, en proporción a la letra.
    pub radius: Option<f32>,
    pub volume: f32,
    /// Voz de Windows; vacía, la del sistema.
    pub voice: String,
    /// 1, la velocidad normal.
    pub voice_rate: f32,
    /// Palabras que no se leen, separadas por comas.
    pub muted_words: String,
}

impl Default for TwitchAlertStyle {
    fn default() -> Self {
        Self {
            size: 40.0,
            font: CountdownFont::default(),
            rgb: 0xFFFFFF,
            bg_rgb: 0x9146FF,
            bg_opacity: 1.0,
            duration_secs: 8,
            message: true,
            subscriptions: true,
            resubscriptions: true,
            gifts: true,
            everywhere: false,
            looks: AlertLooks::default(),
            shape: AlertShape::default(),
            entrance: AlertEntrance::default(),
            picture_scale: 1.0,
            radius: None,
            volume: 0.6,
            voice: String::new(),
            voice_rate: 1.0,
            muted_words: String::new(),
        }
    }
}

impl TwitchAlertStyle {
    pub const DURATION_SECS: std::ops::RangeInclusive<u32> = 2..=60;
    pub const PICTURE_SCALE: std::ops::RangeInclusive<f32> = 0.5..=3.0;

    /// La de la fuente «Alertas», con los colores de la app.
    pub fn everywhere() -> Self {
        Self { everywhere: true, bg_rgb: 0x1B1B2F, bg_opacity: 0.92, radius: Some(18.0), ..Self::default() }
    }

    /// Estilo táctico completo: forma, textos, dibujos, colores y sonidos.
    pub fn tactical() -> Self {
        Self {
            shape: AlertShape::Tactical,
            font: CountdownFont::Technical,
            bg_rgb: 0x12161C,
            bg_opacity: 0.94,
            radius: Some(4.0),
            entrance: AlertEntrance::Left,
            looks: AlertLooks::tactical(),
            ..Self::everywhere()
        }
    }

    pub fn look(&self, event: TwitchAlertEvent) -> &AlertLook {
        match event {
            TwitchAlertEvent::Follow => &self.looks.follow,
            TwitchAlertEvent::Subscription => &self.looks.subscription,
            TwitchAlertEvent::Resubscription => &self.looks.resubscription,
            TwitchAlertEvent::Gift => &self.looks.gift,
            TwitchAlertEvent::Bits => &self.looks.bits,
            TwitchAlertEvent::SuperChat => &self.looks.super_chat,
            TwitchAlertEvent::Kicks => &self.looks.kicks,
            TwitchAlertEvent::Money => &self.looks.money,
            TwitchAlertEvent::Raid => &self.looks.raid,
        }
    }

    pub fn look_mut(&mut self, event: TwitchAlertEvent) -> &mut AlertLook {
        match event {
            TwitchAlertEvent::Follow => &mut self.looks.follow,
            TwitchAlertEvent::Subscription => &mut self.looks.subscription,
            TwitchAlertEvent::Resubscription => &mut self.looks.resubscription,
            TwitchAlertEvent::Gift => &mut self.looks.gift,
            TwitchAlertEvent::Bits => &mut self.looks.bits,
            TwitchAlertEvent::SuperChat => &mut self.looks.super_chat,
            TwitchAlertEvent::Kicks => &mut self.looks.kicks,
            TwitchAlertEvent::Money => &mut self.looks.money,
            TwitchAlertEvent::Raid => &mut self.looks.raid,
        }
    }

    /// Valores que un archivo editado a mano pudiera traer fuera de rango.
    fn normalize(&mut self) {
        let default = Self::default();
        let clamp = |v: f32, default: f32, min: f32, max: f32| if v.is_finite() { v.clamp(min, max) } else { default };
        self.size = clamp(self.size, default.size, 8.0, 400.0);
        self.bg_opacity = clamp(self.bg_opacity, default.bg_opacity, 0.0, 1.0);
        self.picture_scale = clamp(self.picture_scale, 1.0, *Self::PICTURE_SCALE.start(), *Self::PICTURE_SCALE.end());
        self.voice_rate = clamp(self.voice_rate, 1.0, 0.5, 3.0);
        self.volume = clamp(self.volume, default.volume, 0.0, 1.0);
        self.radius = self.radius.map(|r| clamp(r, 18.0, 0.0, 400.0));
        self.duration_secs = self.duration_secs.clamp(*Self::DURATION_SECS.start(), *Self::DURATION_SECS.end());
    }

    pub fn shows(&self, event: TwitchAlertEvent) -> bool {
        match event {
            _ if self.everywhere => self.look(event).enabled,
            TwitchAlertEvent::Subscription => self.subscriptions,
            TwitchAlertEvent::Resubscription => self.resubscriptions,
            TwitchAlertEvent::Gift => self.gifts,
            // Sólo de las de todas las plataformas.
            _ => false,
        }
    }
}

/// Alerta de Twitch que se está mostrando. Es estado de la sesión: no se guarda.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TwitchAlert {
    /// Identifica la alerta: si sólo cambia lo demás (llega el avatar), no
    /// vuelve a animarse.
    pub key: u64,
    pub event: TwitchAlertEvent,
    pub name: String,
    /// El del autor en el chat: su círculo, si no hay foto.
    pub color: u32,
    /// «Suscripción de nivel 1 · 5 meses», «Regala 5 suscripciones»…
    pub title: String,
    /// Lo que ha escrito (puede estar vacío).
    pub text: String,
    pub avatar: Option<std::sync::Arc<[u8]>>,
    /// Emojis con imagen: qué parte de `text` sustituyen (en bytes) y su archivo.
    pub emotes: Vec<(std::ops::Range<usize>, std::sync::Arc<[u8]>)>,
    /// Prueba desde el editor de la fuente: se ve en el preview, pero no se emite.
    pub test: bool,
    /// Para las fuentes «Alertas»; si no, para las «Alertas de Twitch».
    pub everywhere: bool,
    /// El de su `AlertLook`, con `everywhere`.
    pub icon: String,
    /// Los bytes de `AlertLook::background`.
    pub background: Option<std::sync::Arc<[u8]>>,
}

impl TwitchAlert {
    pub fn shows_in(&self, style: &TwitchAlertStyle) -> bool {
        self.test || (self.everywhere == style.everywhere && style.shows(self.event))
    }
}

impl SourceKind {
    /// «Alertas», de todas las plataformas.
    pub fn is_alerts(&self) -> bool {
        matches!(self, SourceKind::TwitchAlerts(style) if style.everywhere)
    }

    /// Sólo sale en la emisión de Twitch (y en el preview, marcada).
    pub fn twitch_only(&self) -> bool {
        matches!(self, SourceKind::TwitchAlerts(style) if !style.everywhere)
    }

    /// Las fuentes con contenido propio admiten recorte. El color sólido no tiene
    /// imagen y la cuenta atrás cambia de tamaño según el texto que muestra.
    /// El tamaño con el que cuenta una imagen suya para encajarla y recortarla. El
    /// celular baja de tamaño con mala señal: cuenta siempre como si fuera grande,
    /// para que el recorte no cambie el encuadre.
    pub fn native_size(&self, (w, h): (f32, f32)) -> (f32, f32) {
        if !matches!(self, Self::Phone) || w < 1.0 || h < 1.0 {
            return (w, h);
        }
        const LONG: f32 = 1920.0;
        // 854 x 480 no es 16:9 exacto.
        let short = LONG * w.min(h) / w.max(h);
        let short = if (short - 1080.0).abs() < 8.0 { 1080.0 } else { short.round() };
        if w >= h { (LONG, short) } else { (short, LONG) }
    }

    pub fn supports_crop(&self) -> bool {
        !matches!(
            self,
            SourceKind::Color { .. }
                | SourceKind::Countdown(_)
                | SourceKind::Chat(_)
                | SourceKind::ChatFeed(_)
                | SourceKind::TwitchAlerts(_)
                | SourceKind::NowPlaying(_)
                | SourceKind::Goal(_)
                | SourceKind::Widget(_)
                | SourceKind::Avatar(_)
        )
    }

    /// Fuentes con imagen propia: admiten máscara, borde y sombra.
    pub fn supports_effects(&self) -> bool {
        matches!(
            self,
            SourceKind::Display { .. }
                | SourceKind::Window { .. }
                | SourceKind::Camera { .. }
                | SourceKind::Phone
                | SourceKind::Image { .. }
                | SourceKind::Video { .. }
                | SourceKind::Browser(_)
                | SourceKind::Spout { .. }
        )
    }

    /// Quitar el fondo sólo tiene sentido con una persona delante de la cámara.
    pub fn supports_background_removal(&self) -> bool {
        matches!(self, SourceKind::Camera { .. } | SourceKind::Phone | SourceKind::Video { .. })
    }

    /// Un personaje: el PNGtuber o lo que llega por Spout (VTube Studio…).
    pub fn is_avatar(&self) -> bool {
        matches!(self, SourceKind::Avatar(_) | SourceKind::Spout { .. })
    }

    /// Dónde va un personaje en un lienzo vertical de `cw`×`ch`: grande, abajo
    /// y en el centro. Lo de Spout es una ventana apaisada con el personaje en
    /// medio: su caja se sale por los lados (que son transparentes) para que el
    /// personaje llene el ancho.
    pub fn portrait_avatar_rect(&self, cw: f32, ch: f32) -> (f32, f32, f32, f32) {
        if let SourceKind::Spout { .. } = self {
            let h = (ch * 0.62).round();
            let w = (h * 16.0 / 9.0).round();
            (((cw - w) / 2.0).round(), ch - h, w, h)
        } else {
            let side = (cw * 0.9).round();
            (((cw - side) / 2.0).round(), ch - side, side, side)
        }
    }

    pub fn type_label(&self) -> &'static str {
        match self {
            SourceKind::Display { .. } => tr("Pantalla", "Screen"),
            SourceKind::Window { .. } => tr("Ventana", "Window"),
            SourceKind::Camera { .. } => tr("Cámara", "Camera"),
            SourceKind::Phone => tr("Celular", "Phone"),
            SourceKind::Image { .. } => tr("Imagen", "Image"),
            SourceKind::Video { .. } => tr("Vídeo", "Video"),
            SourceKind::Color { .. } => "Color",
            SourceKind::Text { .. } => tr("Texto", "Text"),
            SourceKind::Countdown(_) => tr("Cuenta atrás", "Countdown"),
            SourceKind::Chat(_) => tr("Chat individual", "Chat message"),
            SourceKind::ChatFeed(_) => "Chat",
            SourceKind::Browser(_) => tr("Navegador", "Browser"),
            SourceKind::TwitchAlerts(style) if style.everywhere => tr("Alertas", "Alerts"),
            SourceKind::TwitchAlerts(_) => tr("Alertas de Twitch", "Twitch alerts"),
            SourceKind::NowPlaying(_) => tr("Canción", "Song"),
            SourceKind::Goal(_) => tr("Meta", "Goal"),
            SourceKind::Widget(style) => style.kind.label(),
            SourceKind::Avatar(_) => "PNGtuber",
            SourceKind::Spout { .. } => "Spout2",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: u64,
    pub name: String,
    pub kind: SourceKind,
    pub visible: bool,
    pub locked: bool,
    /// Rectángulo en coordenadas del lienzo principal (origen arriba-izquierda).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default)]
    pub crop: Crop,
    /// Disposición en el lienzo vertical (`None` hasta que se activa).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical: Option<Layout>,
    /// Oculta en los dos lienzos: el único donde se veía, para volver sólo a él.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Canvas>,
    #[serde(default, skip_serializing_if = "Effects::is_default")]
    pub effects: Effects,
}

fn one() -> f32 {
    1.0
}

/// Caja por defecto del mensaje del chat en un lienzo de `cw`×`ch`. En
/// horizontal, la mitad del ancho abajo a la izquierda (el mensaje crece hacia
/// arriba desde el borde inferior); en vertical, centrada (y el compositor
/// centra en ella la tarjeta).
fn chat_rect(cw: f32, ch: f32) -> Rect {
    if ch > cw {
        let (w, h) = ((cw * 0.9).round(), (ch * 0.4).round());
        (((cw - w) / 2.0).round(), ((ch - h) / 2.0).round(), w, h)
    } else {
        let (w, h) = ((cw * 0.5).round(), (ch * 0.42).round());
        ((cw * 0.03).round(), (ch - h - ch * 0.06).round(), w, h)
    }
}

/// Caja por defecto de la fuente «Chat»: en horizontal, una columna arriba a la
/// derecha (encima de donde se pone la cámara); en vertical, sobre la zona que
/// tapan los botones de cada plataforma.
fn chat_feed_rect(cw: f32, ch: f32) -> Rect {
    if ch > cw {
        ((cw * 0.05).round(), (ch * 0.5).round(), (cw * 0.72).round(), (ch * 0.28).round())
    } else {
        let w = (cw * 0.28).round();
        (cw - w - 32.0, 32.0, w, (ch * 0.6).round())
    }
}

/// Caja por defecto de la fuente «Alertas de Twitch»: arriba, centrada.
fn twitch_alerts_rect(cw: f32, ch: f32) -> Rect {
    let (w, h) = if ch > cw { ((cw * 0.9).round(), (ch * 0.2).round()) } else { ((cw * 0.42).round(), (ch * 0.3).round()) };
    (((cw - w) / 2.0).round(), (ch * 0.06).round(), w, h)
}

/// Caja por defecto de la fuente «Canción»: abajo a la izquierda; en vertical,
/// centrada arriba, donde no la tapan los botones de cada plataforma.
fn song_rect(style: &SongStyle, cw: f32, ch: f32) -> Rect {
    let (w, h) = style.box_size();
    let fit = (cw * 0.94 / w).min(1.0);
    let (w, h) = ((w * fit).round(), (h * fit).round());
    if ch > cw {
        (((cw - w) / 2.0).round(), (ch * 0.12).round(), w, h)
    } else {
        ((cw * 0.03).round(), (ch - h - ch * 0.06).round(), w, h)
    }
}

/// Caja por defecto de la fuente «Meta»: arriba, centrada.
fn goal_rect(style: &GoalStyle, cw: f32, ch: f32) -> Rect {
    let (w, h) = style.box_size();
    let w = w.min((cw * 0.9).round());
    (((cw - w) / 2.0).round(), (ch * if ch > cw { 0.12 } else { 0.04 }).round(), w, h)
}

/// La caja que se le daba antes en cualquier lienzo: un tercio del ancho, abajo
/// a la izquierda.
fn old_chat_rect(cw: f32, ch: f32) -> Rect {
    let (w, h) = ((cw * 0.34).round(), (ch * 0.42).round());
    ((cw * 0.03).round(), (ch - h - ch * 0.06).round(), w, h)
}

fn yes() -> bool {
    true
}

/// Rectángulo (x, y, ancho, alto) en coordenadas de lienzo.
pub type Rect = (f32, f32, f32, f32);

/// Píxeles que siempre quedan visibles por eje, por mucho que se recorte.
pub const MIN_VISIBLE: f32 = 8.0;

/// Recorte en píxeles de la imagen original de la fuente (antes de escalarla).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Crop {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// "Contain": rectángulo y escala (lienzo / original) con que `content` cabe
/// centrado dentro de `rect` sin deformarse.
pub fn contain(rect: Rect, content: (f32, f32)) -> (Rect, f32) {
    let (x, y, w, h) = rect;
    let scale = (w / content.0.max(1.0)).min(h / content.1.max(1.0));
    let (cw, ch) = (content.0 * scale, content.1 * scale);
    ((x + (w - cw) / 2.0, y + (h - ch) / 2.0, cw, ch), scale)
}

impl Crop {
    pub fn is_empty(&self) -> bool {
        *self == Crop::default()
    }

    /// Recorte válido para una imagen de tamaño `native`: valores enteros, no
    /// negativos y dejando al menos `MIN_VISIBLE` píxeles por eje.
    pub fn clamped(self, native: (f32, f32)) -> Self {
        let axis = |a: f32, b: f32, size: f32| {
            let room = (size - MIN_VISIBLE.min(size)).max(0.0);
            let a = a.round().clamp(0.0, room);
            (a, b.round().clamp(0.0, room - a))
        };
        let (left, right) = axis(self.left, self.right, native.0);
        let (top, bottom) = axis(self.top, self.bottom, native.1);
        Self { left, top, right, bottom }
    }

    /// Tamaño de la parte visible de una imagen de tamaño `native`.
    pub fn visible(&self, native: (f32, f32)) -> (f32, f32) {
        let c = self.clamped(native);
        (native.0 - c.left - c.right, native.1 - c.top - c.bottom)
    }

    /// Región visible normalizada (u0, v0, u1, v1) para muestrear la textura.
    pub fn uv(&self, native: (f32, f32)) -> [f32; 4] {
        let c = self.clamped(native);
        let (w, h) = (native.0.max(1.0), native.1.max(1.0));
        [c.left / w, c.top / h, 1.0 - c.right / w, 1.0 - c.bottom / h]
    }

    /// Caja que corresponde a pasar de este recorte a `to` sin cambiar la escala
    /// ni la posición en el lienzo de lo que ya se veía.
    pub fn recrop_rect(&self, to: Crop, rect: Rect, native: (f32, f32)) -> Rect {
        let from = self.clamped(native);
        let to = to.clamped(native);
        let ((x, y, _, _), scale) = contain(rect, from.visible(native));
        let (vw, vh) = to.visible(native);
        (
            (x + (to.left - from.left) * scale).round(),
            (y + (to.top - from.top) * scale).round(),
            (vw * scale).round().max(1.0),
            (vh * scale).round().max(1.0),
        )
    }
}

impl Source {
    /// Da a la fuente «Canción» la caja de su aspecto, sin moverla del borde del
    /// lienzo en el que está.
    pub fn fit_song(&mut self, canvas: (u32, u32)) {
        let SourceKind::NowPlaying(style) = &self.kind else { return };
        let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
        let (w, h) = style.box_size();
        let fit = (cw * 0.94 / w).min(ch * 0.94 / h).min(1.0);
        let (w, h) = ((w * fit).round(), (h * fit).round());
        let x = song_anchor(self.x + self.w / 2.0, cw);
        let y = song_anchor(self.y + self.h / 2.0, ch);
        self.x = (self.x + (self.w - w) * x).round();
        self.y = (self.y + (self.h - h) * y).round();
        (self.w, self.h) = (w, h);
    }

    /// Disposición en `canvas`. Sin disposición vertical propia se usa la principal.
    /// Pone el personaje en el lienzo vertical de `size` como si se añadiera
    /// ahora (ver `SourceKind::portrait_avatar_rect`), y a la vista.
    pub fn place_in_vertical(&mut self, size: (u32, u32)) {
        let layout = Source::new("", self.kind.clone(), size).layout(Canvas::Main);
        self.vertical = Some(Layout { visible: true, ..layout });
    }

    pub fn layout(&self, canvas: Canvas) -> Layout {
        let main = Layout { x: self.x, y: self.y, w: self.w, h: self.h, crop: self.crop, visible: self.visible };
        match canvas {
            Canvas::Main => main,
            Canvas::Vertical => self.vertical.unwrap_or(main),
        }
    }

    pub fn set_layout(&mut self, canvas: Canvas, layout: Layout) {
        match canvas {
            Canvas::Main => {
                (self.x, self.y, self.w, self.h) = (layout.x, layout.y, layout.w, layout.h);
                self.crop = layout.crop;
                self.visible = layout.visible;
            }
            Canvas::Vertical => self.vertical = Some(layout),
        }
    }

    pub fn set_visible(&mut self, canvas: Canvas, visible: bool) {
        let mut vertical = self.layout(Canvas::Vertical);
        match canvas {
            Canvas::Main => self.visible = visible,
            Canvas::Vertical => vertical.visible = visible,
        }
        self.vertical = Some(vertical);
        self.only = None;
    }

    /// Oculta la fuente en todos los lienzos o la devuelve a donde se veía.
    /// Sin lienzo vertical en uso sólo cuenta el principal.
    pub fn toggle_visible(&mut self, vertical: bool) {
        if !vertical {
            self.visible = !self.visible;
            return;
        }
        let on = Canvas::ALL.map(|c| self.layout(c).visible);
        let only = self.only;
        let (next, remember) = match on {
            [false, false] => (Canvas::ALL.map(|c| only.is_none_or(|only| only == c)), None),
            [true, true] => ([false; 2], None),
            [main, _] => ([false; 2], Some(if main { Canvas::Main } else { Canvas::Vertical })),
        };
        for (canvas, visible) in Canvas::ALL.into_iter().zip(next) {
            self.set_visible(canvas, visible);
        }
        self.only = remember;
    }

    pub fn set_geometry(&mut self, canvas: Canvas, rect: Rect, crop: Crop) -> bool {
        let mut layout = self.layout(canvas);
        if (layout.x, layout.y, layout.w, layout.h) == rect && layout.crop == crop {
            return false;
        }
        (layout.x, layout.y, layout.w, layout.h) = rect;
        layout.crop = crop;
        self.set_layout(canvas, layout);
        true
    }

    /// Copia de la fuente tal como está en `canvas`: los campos de posición,
    /// recorte y visibilidad pasan a ser los de ese lienzo.
    pub fn view(&self, canvas: Canvas) -> Source {
        let mut view = self.clone();
        if canvas != Canvas::Main {
            view.set_layout(Canvas::Main, self.layout(canvas));
        }
        view
    }

    /// Guarda una vista editada (ver [`Source::view`]) en la fuente.
    pub fn apply_view(&mut self, canvas: Canvas, view: Source) {
        match canvas {
            Canvas::Main => *self = view,
            Canvas::Vertical => {
                let main = self.layout(Canvas::Main);
                let layout = view.layout(Canvas::Main);
                *self = view;
                self.set_layout(Canvas::Main, main);
                self.vertical = Some(layout);
            }
        }
    }

    pub fn rect(&self) -> Rect {
        (self.x, self.y, self.w, self.h)
    }

    pub fn set_rect(&mut self, rect: Rect) {
        (self.x, self.y, self.w, self.h) = rect;
    }

    /// Aplica un recorte manteniendo en su sitio y a su escala lo que ya se veía.
    /// Pone al día la pantalla de una captura con las conectadas (`(id, uuid)`):
    /// con UUID, el id que tiene ahora; sin él, el UUID de la que tiene su id.
    /// Devuelve si ha cambiado algo.
    pub fn sync_display(&mut self, displays: &[(u32, String)]) -> bool {
        let SourceKind::Display { display_id, uuid, .. } = &mut self.kind else { return false };
        match uuid {
            Some(known) => match displays.iter().find(|(_, u)| u.eq_ignore_ascii_case(known)) {
                Some((id, _)) if id != display_id => {
                    *display_id = *id;
                    true
                }
                _ => false,
            },
            None => match displays.iter().find(|(id, u)| id == display_id && !u.is_empty()) {
                Some((_, u)) => {
                    *uuid = Some(u.clone());
                    true
                }
                None => false,
            },
        }
    }

    /// Sin tamaño original conocido sólo se guarda el recorte.
    pub fn set_crop(&mut self, crop: Crop, native: Option<(f32, f32)>) {
        match native {
            Some(native) => {
                let rect = self.crop.recrop_rect(crop, self.rect(), native);
                self.set_rect(rect);
                self.crop = crop.clamped(native);
            }
            None => {
                self.crop = Crop {
                    left: crop.left.round().max(0.0),
                    top: crop.top.round().max(0.0),
                    right: crop.right.round().max(0.0),
                    bottom: crop.bottom.round().max(0.0),
                };
            }
        }
    }

    pub fn new(name: impl Into<String>, kind: SourceKind, canvas: (u32, u32)) -> Self {
        let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
        let (x, y, w, h) = match &kind {
            SourceKind::Camera { .. } | SourceKind::Phone => {
                let w = (cw * 0.28).round();
                let h = (w * 9.0 / 16.0).round();
                (cw - w - 32.0, ch - h - 32.0, w, h)
            }
            SourceKind::Text { size, text, .. } => {
                (48.0, 48.0, (text.chars().count() as f32 * size * 0.6).max(64.0), size * 1.3)
            }
            SourceKind::Countdown(countdown) => {
                // Estimación; la UI la sustituye por la medida real del texto.
                let style = &countdown.style;
                let pad = if style.background { style.bg_padding.max(0.0) * 2.0 } else { 0.0 };
                let chars = countdown.layout_texts().iter().map(|t| t.chars().count()).max().unwrap_or(5);
                let (w, h) = ((chars as f32 * style.size * 0.62).max(64.0) + pad, style.size * 1.25 + pad);
                (((cw - w) / 2.0).round(), ((ch - h) / 2.0).round(), w.round(), h.round())
            }
            SourceKind::Chat(_) => chat_rect(cw, ch),
            SourceKind::ChatFeed(_) => chat_feed_rect(cw, ch),
            SourceKind::TwitchAlerts(_) => twitch_alerts_rect(cw, ch),
            SourceKind::NowPlaying(style) => song_rect(style, cw, ch),
            SourceKind::Goal(style) => goal_rect(style, cw, ch),
            SourceKind::Widget(style) => style.rect(cw, ch),
            _ if kind.is_avatar() && ch > cw => kind.portrait_avatar_rect(cw, ch),
            // Abajo a la izquierda, como un personaje junto al juego.
            SourceKind::Avatar(_) => ((cw * 0.02).round(), (ch * 0.4).round(), (ch * 0.58).round(), (ch * 0.58).round()),
            _ => (0.0, 0.0, cw, ch),
        };
        Self {
            id: new_id(),
            name: name.into(),
            kind,
            visible: true,
            locked: false,
            x,
            y,
            w,
            h,
            opacity: 1.0,
            crop: Crop::default(),
            vertical: None,
            only: None,
            effects: Effects::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub id: u64,
    pub name: String,
    /// Orden de pintado: el primero queda al fondo.
    pub sources: Vec<Source>,
}

impl Scene {
    pub fn new(name: impl Into<String>) -> Self {
        Self { id: new_id(), name: name.into(), sources: Vec::new() }
    }

    /// Pone la fuente `id` en el sitio de `onto`: delante de ella si venía de
    /// detrás y detrás si venía de delante. Devuelve si se ha movido.
    pub fn move_source(&mut self, id: u64, onto: u64) -> bool {
        let find = |id| self.sources.iter().position(|s| s.id == id);
        let (Some(from), Some(to)) = (find(id), find(onto)) else { return false };
        if from == to {
            return false;
        }
        let source = self.sources.remove(from);
        self.sources.insert(to, source);
        true
    }

    /// La escena tal como se ve en `canvas` (ver [`Source::view`]).
    pub fn for_canvas(&self, canvas: Canvas) -> Scene {
        match canvas {
            Canvas::Main => self.clone(),
            Canvas::Vertical => Scene {
                id: self.id,
                name: self.name.clone(),
                sources: self.sources.iter().map(|s| s.view(canvas)).collect(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub video: VideoSettings,
    /// Lienzo vertical simultáneo (TikTok, Instagram, Shorts).
    pub vertical: VerticalSettings,
    pub transition: TransitionSettings,
    pub stinger: Stinger,
    pub animation: AnimationSettings,
    pub output: OutputSettings,
    pub audio: AudioSettings,
    pub destinations: Vec<Destination>,
    pub scenes: Vec<Scene>,
    pub active_scene: u64,
    pub ui: UiSettings,
    /// Título y categoría del último directo.
    pub live_info: LiveInfo,
    /// Cuenta de Twitch conectada con «Conectar con Twitch».
    pub twitch: Option<TwitchAccount>,
    /// Canal de YouTube conectado con «Conectar con YouTube».
    pub youtube: Option<YouTubeAccount>,
    /// Cliente OAuth de Google con el que se inicia sesión en YouTube.
    pub youtube_client: YouTubeClient,
    /// Client ID de Twitch pegado en Ajustes, para las copias compiladas sin uno.
    pub twitch_client: String,
    /// Canal de Kick cuyo chat y actividad se muestran (ver `crate::kick`).
    pub kick_channel: String,
    /// Último total de seguidores que dijo cada plataforma, por su nombre.
    pub follower_totals: BTreeMap<String, u64>,
    /// Los suscriptores de YouTube sin redondear: los que puso el usuario más los
    /// que fueron llegando, siempre dentro de [`youtube_range`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub youtube_exact: Option<u64>,
    /// App y cuenta de Kick con las que se cambian título y categoría.
    pub kick_client: KickClient,
    pub kick: Option<KickAccount>,
    /// Token de StreamElements con el que llegan las donaciones (ver `crate::tips`).
    #[serde(with = "crate::sealed")]
    pub streamelements_token: String,
    /// Página de donaciones propia (ver `crate::donations`).
    pub donations: DonationSettings,
    /// Las alertas del directo; las fuentes «Alertas» llevan una copia.
    pub alerts: TwitchAlertStyle,
    /// Bot de los chats (ver `crate::bot`).
    pub bot: BotSettings,
    /// Los canjes de Twitch que hacen algo más que avisar.
    pub twitch_rewards: Vec<TwitchReward>,
    /// Lo que pasa solo durante el directo (ver `crate::ui::show`).
    pub show: ShowSettings,
    /// Control externo (ver `crate::control`).
    pub control: ControlSettings,
    /// Control desde el celular (ver `crate::phone`).
    pub phone: PhoneSettings,
    /// El celular como cámara (ver `crate::engine::phone`).
    pub phone_camera: PhoneCamera,
    /// Botones extra del ratón asignados en Ajustes → Ratón. Funcionan aunque
    /// la app esté en segundo plano (con el permiso de Accesibilidad).
    pub mouse_buttons: Vec<MouseBinding>,
    /// Los avisos de macOS no salen en las capturas de pantalla ni en el audio
    /// del sistema (Ajustes → General). Activado por defecto.
    pub hide_notifications: bool,
    /// Buscar versiones nuevas al abrir la app y cada pocas horas (Ajustes →
    /// General). Activado por defecto; sólo se instalan al pedirlo.
    pub check_updates: bool,
    /// Enseñar el resumen al terminar un directo.
    pub stream_summary: bool,
    /// Última versión de Midulive que abrió este perfil. Al abrirlo una más
    /// nueva, enseña las novedades de las que hay en medio.
    #[serde(default = "version_before_whats_new")]
    pub last_version: String,
}

/// Un perfil guardado sin `last_version` viene de una versión que todavía no
/// lo anotaba: la 0.4.0 o una anterior.
fn version_before_whats_new() -> String {
    "0.4.0".into()
}

/// El celular como cámara.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhoneCamera {
    /// La del código QR. Vacía hasta emparejar por primera vez.
    #[serde(with = "crate::sealed::strict")]
    pub key: String,
    /// Minutos sin señal tras los que termina el directo; 0: nunca.
    pub end_after: u32,
    /// Escena que sale si se corta la señal; sin ella, «Ya vuelvo» en la fuente.
    pub cut_scene: Option<u64>,
    pub volume: f32,
    pub muted: bool,
    /// Quitar el ruido de fondo e igualar la voz: el micrófono del teléfono lo oye todo.
    pub clean: bool,
    /// En la calle, silenciar el micrófono del PC (vuelve a como estaba al volver).
    pub mute_pc_outside: bool,
    /// Ya se conectó alguna vez por internet: la calle está probada.
    pub tested_outside: bool,
}

impl Default for PhoneCamera {
    fn default() -> Self {
        Self {
            key: String::new(),
            end_after: 30,
            cut_scene: None,
            volume: 1.0,
            muted: false,
            clean: true,
            mute_pc_outside: true,
            tested_outside: false,
        }
    }
}

impl PhoneCamera {
    pub const END_AFTER: [u32; 4] = [0, 10, 30, 60];

    /// Cómo se le espera, si ya hay clave.
    pub fn link(&self) -> Option<crate::engine::phone::LinkSettings> {
        (!self.key.is_empty())
            .then(|| crate::engine::phone::LinkSettings { port: phone_camera::pairing::VIDEO_PORT, key: self.key.clone() })
    }
}

/// La página de donaciones: cómo entrar en ella y lo que enseña.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DonationSettings {
    /// Dirección y clave: «https://…#clave».
    #[serde(with = "crate::sealed")]
    pub code: String,
    /// Última donación ya anunciada; `None` hasta conectarse por primera vez.
    pub seen: Option<u64>,
    pub title: String,
    pub text: String,
    /// Montos que se ofrecen, separados por comas.
    pub ars: String,
    pub usd: String,
}

impl DonationSettings {
    /// La dirección para el público, sin la clave.
    pub fn url(&self) -> Option<String> {
        crate::donations::parse_code(&self.code).map(|(url, _)| url.to_string())
    }
}

/// Órdenes desde un Stream Deck u otro programa de este equipo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlSettings {
    pub enabled: bool,
    pub port: u16,
    /// Va en cada dirección; se crea al activarlo.
    #[serde(with = "crate::sealed")]
    pub key: String,
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self { enabled: false, port: crate::control::PORT, key: String::new() }
    }
}

/// Página para el celular, en la red de casa. Apagada de fábrica.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhoneSettings {
    pub enabled: bool,
    pub port: u16,
    #[serde(with = "crate::sealed")]
    pub key: String,
}

impl Default for PhoneSettings {
    fn default() -> Self {
        Self { enabled: false, port: crate::phone::PORT, key: String::new() }
    }
}

/// Lo que pasa en el directo sin que nadie lo haga a mano.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShowSettings {
    /// Los que se activan escribiendo «!nombre» en el chat.
    pub sounds: Vec<ChatSound>,
    pub sounds_on: bool,
    /// Segundos que descansa cada sonido antes de volver a sonar.
    pub sound_rest: u32,
    /// Lo que se resta a una marca: se pulsa cuando ya ha pasado.
    pub mark_back: u32,
    /// Los moderadores pueden escribir «!marca» y «!ruleta».
    pub mods: bool,
    pub raid: RaidSettings,
    pub boss: Boss,
    /// Cada mensaje del chat también golpea al jefe.
    pub boss_chat: bool,
    pub clips: AutoClips,
    pub caption_model: crate::captions::Model,
    /// «es», «en» o «pt».
    pub caption_language: String,
    /// Las del PNGtuber y los atajos de VTube Studio (ver `Expression`).
    pub expressions: Vec<Expression>,
    pub vtube_studio: VtubeStudioSettings,
}

/// Una expresión del vtuber: cambia las imágenes del PNGtuber que la tenga y
/// lanza un atajo de VTube Studio. Se lanza con un atajo, desde el celular o
/// con un canje de Twitch.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Expression {
    pub id: u64,
    pub name: String,
    /// Segundos que dura; 0, hasta lanzarla otra vez (o lanzar otra).
    pub secs: u32,
    /// El atajo de VTube Studio que lanza, por su id; vacío, ninguno.
    pub vts_hotkey: String,
    /// Su nombre, para enseñarlo aunque VTube Studio esté cerrado.
    pub vts_name: String,
    /// Es de los que ponen y quitan una expresión: al acabar se pulsa otra vez.
    pub vts_toggle: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VtubeStudioSettings {
    pub enabled: bool,
    pub port: u16,
    /// La llave que dio VTube Studio al aceptar (no se enseña nunca).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token: String,
}

impl Default for VtubeStudioSettings {
    fn default() -> Self {
        Self { enabled: false, port: crate::vtube_studio::PORT, token: String::new() }
    }
}

impl Default for ShowSettings {
    fn default() -> Self {
        Self {
            sounds: Vec::new(),
            sounds_on: true,
            sound_rest: 8,
            mark_back: 10,
            mods: true,
            raid: RaidSettings::default(),
            boss: Boss::default(),
            boss_chat: true,
            clips: AutoClips::default(),
            caption_model: Default::default(),
            caption_language: if crate::i18n::is_english() { "en" } else { "es" }.into(),
            expressions: Vec::new(),
            vtube_studio: VtubeStudioSettings::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatSound {
    pub id: u64,
    /// Sin «!» y en minúsculas.
    pub name: String,
    pub file: String,
    /// Imagen o GIF que sale en la fuente «GIF de los sonidos»; vacío, ninguno.
    pub image: String,
    pub volume: f32,
    /// En puntos del bot; 0, gratis.
    pub cost: u64,
    /// Sólo el dueño, los moderadores y los VIP.
    pub trusted: bool,
}

impl Default for ChatSound {
    fn default() -> Self {
        Self { id: 0, name: String::new(), file: String::new(), image: String::new(), volume: 0.7, cost: 0, trusted: false }
    }
}

/// Lo que se hace cuando llega una raid. Apagado de fábrica.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RaidSettings {
    /// La escena a la que se cambia.
    pub scene: Option<u64>,
    /// Cuánto se queda en ella.
    pub secs: u32,
    pub greet: bool,
    /// Con {nombre} y {espectadores}.
    pub text: String,
    /// El anuncio oficial de Twitch de su canal.
    pub shoutout: bool,
    /// Con menos espectadores no se hace nada.
    pub min: u32,
}

impl Default for RaidSettings {
    fn default() -> Self {
        Self {
            scene: None,
            secs: 20,
            greet: false,
            text: tr("¡Gracias por la raid, {nombre}! Bienvenidos todos", "Thanks for the raid, {nombre}! Welcome everyone").into(),
            shoutout: false,
            min: 1,
        }
    }
}

/// Qué guarda un momento por su cuenta. Apagado de fábrica.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoClips {
    pub shout: bool,
    pub burst: bool,
    /// Los dB que hay que subir la voz.
    pub margin: f32,
    /// En este equipo, con la repetición.
    pub replay: bool,
    pub twitch: bool,
}

impl Default for AutoClips {
    fn default() -> Self {
        Self { shout: false, burst: false, margin: 9.0, replay: true, twitch: false }
    }
}

/// Bot de los chats. Apagado de fábrica: escribe en público.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BotSettings {
    pub enabled: bool,
    pub commands: Vec<BotCommand>,
    pub timers: Vec<BotTimer>,
    pub block_links: bool,
    pub block_caps: bool,
    pub block_repeats: bool,
    /// Cuánto del mensaje tiene que estar en mayúsculas, en tanto por ciento.
    pub caps_percent: u32,
    /// A la cuántas se borra el mismo mensaje.
    pub repeats: u32,
    /// Separadas por comas.
    pub blocked_words: String,
    pub points: bool,
    /// Los que gana por minuto quien escribe.
    pub points_each: u64,
    pub rewards: Vec<BotReward>,
    /// Lo que se escribe para entrar en un sorteo.
    pub raffle_word: String,
    /// Peticiones de canciones con «!cancion».
    pub songs: bool,
    /// «!dado», «!8ball» y, con los puntos encendidos, «!duelo».
    pub games: bool,
}

impl Default for BotSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            commands: Vec::new(),
            timers: Vec::new(),
            block_links: false,
            block_caps: false,
            block_repeats: false,
            caps_percent: 80,
            repeats: 3,
            blocked_words: String::new(),
            points: false,
            points_each: 10,
            rewards: Vec::new(),
            raffle_word: "!participar".into(),
            songs: false,
            games: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BotCommand {
    /// Sin «!» y en minúsculas.
    pub name: String,
    pub reply: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BotTimer {
    pub text: String,
    pub minutes: u32,
}

/// Algo que se canjea con puntos.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BotReward {
    pub name: String,
    pub cost: u64,
}

/// Un botón extra del ratón y lo que hace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseBinding {
    /// `buttonNumber` de macOS: 2 es la rueda, 3 y 4 los laterales.
    pub button: i64,
    pub action: MouseAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseAction {
    NextScene,
    PreviousScene,
    /// La escena que estaba en pantalla antes de la actual: pulsando otra vez, se alterna.
    LastScene,
    /// Una escena concreta, por su id.
    Scene(u64),
    ToggleMic,
    ToggleSystemAudio,
    /// Inicia o pausa las cuentas atrás de la escena activa.
    ToggleCountdowns,
    ClearChatHighlight,
    /// Guarda en un archivo los últimos segundos del directo o de la grabación.
    SaveReplay,
    /// Modo estudio: pasa al directo la escena que se está preparando.
    GoOnAir,
    /// Crea un clip en Twitch y copia su enlace.
    TwitchClip,
    /// Apunta este momento del directo o de la grabación.
    Marker,
    /// Gira la ruleta que haya en pantalla.
    SpinWheel,
    /// Uno de los sonidos del chat, por su id.
    Sound(u64),
    /// Repite la transición sin cambiar de escena.
    ReplayTransition,
    /// Pone (o quita) una expresión del vtuber, por su id.
    Expression(u64),
}

/// Lo que hace un canje de puntos del canal de Twitch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewardAction {
    /// Lee en voz alta quién lo canjea y lo que escribió.
    Speak,
    Do(MouseAction),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TwitchReward {
    /// El que le da Twitch.
    pub id: String,
    pub title: String,
    pub action: RewardAction,
}

/// Duraciones de la repetición que se ofrecen (s).
pub const REPLAY_SECS: [u32; 5] = [15, 30, 60, 120, 300];

/// Cliente OAuth «App de escritorio» de Google Cloud, pegado en Ajustes → Emisión.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct YouTubeClient {
    pub id: String,
    #[serde(with = "crate::sealed")]
    pub secret: String,
}

/// App propia de kick.com/settings/developer, pegada en Ajustes → Emisión.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KickClient {
    pub id: String,
    #[serde(with = "crate::sealed")]
    pub secret: String,
}

/// Sesión de Kick (OAuth), para cambiar el título y la categoría y escribir en el chat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KickAccount {
    pub slug: String,
    #[serde(with = "crate::sealed")]
    pub access_token: String,
    #[serde(with = "crate::sealed")]
    pub refresh_token: String,
    /// Tiene permiso para escribir en el chat; las sesiones antiguas, no.
    #[serde(default)]
    pub can_chat: bool,
}

/// Sesión de YouTube (OAuth de Google). Se guarda con permisos 600, como el resto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct YouTubeAccount {
    pub channel_id: String,
    pub title: String,
    #[serde(with = "crate::sealed")]
    pub access_token: String,
    #[serde(with = "crate::sealed")]
    pub refresh_token: String,
}

impl YouTubeAccount {
    /// Página de YouTube Studio donde se prepara el directo de este canal.
    pub fn live_page(&self) -> Option<String> {
        let id = self.channel_id.trim();
        (!id.is_empty()).then(|| format!("https://studio.youtube.com/channel/{id}/livestreaming"))
    }
}

/// Sesión de Twitch (OAuth, flujo de código de dispositivo). Se guarda con el
/// resto de la configuración, que ya tiene permisos 600.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TwitchAccount {
    pub user_id: String,
    pub login: String,
    pub display_name: String,
    #[serde(with = "crate::sealed")]
    pub access_token: String,
    #[serde(with = "crate::sealed")]
    pub refresh_token: String,
}

/// Lo último que se puso en la ventana «Título y categoría» (ver `ui::go_live`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveInfo {
    pub title: String,
    /// Id de categoría de YouTube («20»: Videojuegos).
    pub youtube_category: String,
    /// `public`, `unlisted` o `private`.
    pub youtube_privacy: String,
}

impl Default for LiveInfo {
    fn default() -> Self {
        Self { title: String::new(), youtube_category: "20".into(), youtube_privacy: "public".into() }
    }
}

/// Preferencias de la ventana que se recuerdan entre sesiones.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    /// Anchos (px) de las columnas del panel inferior, de izquierda a derecha.
    /// Vacío: los anchos por defecto.
    pub dock_columns: Vec<f32>,
    /// Altura (px) del panel inferior, sin la barra de estado. 0: la de por defecto.
    pub dock_height: f32,
    /// Panel lateral de Twitch (chat e información del stream) visible.
    pub twitch_panel: bool,
    /// Pasos del 10 % que se ha agrandado (o reducido) la letra del chat.
    pub chat_zoom: i32,
    /// Insignias de Twitch (suscriptor, moderador…) junto a cada mensaje del chat.
    pub twitch_badges: bool,
    /// Lienzos ocultos en el preview cuando hay lienzo vertical (siempre se ve alguno).
    pub hidden_canvases: Vec<Canvas>,
    /// Vista previa apagada, para dejarle la GPU al juego. La emisión sigue igual.
    pub preview_off: bool,
    /// Modo estudio: lo que se edita no sale hasta pasarlo al directo.
    pub studio: bool,
    /// Idioma de la interfaz.
    pub language: crate::i18n::Language,
    /// Modo simple: pantalla, cámara, micro, destinos y el botón de emitir (ver
    /// `ui::simple`). Los perfiles nuevos empiezan en él (ver [`Config::load`]).
    pub simple: bool,
    /// Falta enseñar la guía de la primera vez (ver `ui::guide`).
    pub guide: bool,
    /// La ventana de la app no sale en las capturas de pantalla, ni en las suyas
    /// ni en las de otros programas (sólo Windows).
    pub hide_window: bool,
    /// Paneles sacados a su propia ventana (ver `ui::floating`).
    pub floating: Vec<FloatingPanel>,
    /// Lo que mide la ventana de Ajustes: siempre se abre centrada en la principal.
    pub settings_window: Option<SavedBounds>,
    /// Orden de los paneles inferiores, de izquierda a derecha. Los que falten
    /// van detrás, en el de por defecto (ver [`UiSettings::ordered_panels`]).
    pub panel_order: Vec<DockPanel>,
}

impl UiSettings {
    /// Todos los paneles, en el orden elegido.
    pub fn ordered_panels(&self) -> Vec<DockPanel> {
        let mut order = Vec::new();
        for panel in self.panel_order.iter().copied().chain([DockPanel::Setup]).chain(DockPanel::ALL) {
            if !order.contains(&panel) {
                order.push(panel);
            }
        }
        order
    }

    /// Pone `panel` justo delante de `before`, o el último.
    pub fn move_panel(&mut self, panel: DockPanel, before: Option<DockPanel>) {
        if before == Some(panel) {
            return;
        }
        let mut order = self.ordered_panels();
        order.retain(|p| *p != panel);
        let at = before.and_then(|b| order.iter().position(|p| *p == b)).unwrap_or(order.len());
        order.insert(at, panel);
        self.panel_order = order;
    }

    pub fn is_floating(&self, panel: DockPanel) -> bool {
        self.floating.iter().any(|f| f.panel == panel)
    }
}

/// Paneles de la parte inferior de la ventana.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum DockPanel {
    Scenes,
    Sources,
    Mixer,
    Destinations,
    /// Seguidores, suscripciones, regalos… (ver `ui::activity`).
    Activity,
    Controls,
    /// Sólo en el modo simple (ver `ui::simple::setup_body`).
    Setup,
    /// El chat y la información del stream no van abajo, sino en el panel
    /// lateral (ver `ui::live_panel`). Aquí sólo para sacarlos a su ventana.
    Chat,
    StreamInfo,
}

/// Sitio de una ventana (px lógicos del escritorio).
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct SavedBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl From<gpui_kit::Bounds<gpui_kit::Pixels>> for SavedBounds {
    fn from(b: gpui_kit::Bounds<gpui_kit::Pixels>) -> Self {
        Self { x: b.origin.x.into(), y: b.origin.y.into(), width: b.size.width.into(), height: b.size.height.into() }
    }
}

impl SavedBounds {
    /// Al ocultarse o cerrarse, una ventana puede decir que no mide nada: eso
    /// no es un sitio donde volver a abrirla.
    pub fn is_usable(self) -> bool {
        self.width >= 120. && self.height >= 80.
    }
}

impl From<SavedBounds> for gpui_kit::Bounds<gpui_kit::Pixels> {
    fn from(b: SavedBounds) -> Self {
        use gpui_kit::{point, px, size};
        Self { origin: point(px(b.x), px(b.y)), size: size(px(b.width), px(b.height)) }
    }
}

/// Un panel en su propia ventana, y dónde está (px lógicos del escritorio).
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct FloatingPanel {
    pub panel: DockPanel,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl FloatingPanel {
    pub fn new(panel: DockPanel, bounds: gpui_kit::Bounds<gpui_kit::Pixels>) -> Self {
        Self {
            panel,
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        }
    }

    pub fn bounds(&self) -> gpui_kit::Bounds<gpui_kit::Pixels> {
        use gpui_kit::{point, px, size};
        gpui_kit::Bounds { origin: point(px(self.x), px(self.y)), size: size(px(self.width), px(self.height)) }
    }
}

impl Default for Config {
    fn default() -> Self {
        let scene = Scene::new(tr("Escena", "Scene"));
        let active_scene = scene.id;
        Self {
            video: VideoSettings::default(),
            vertical: VerticalSettings::default(),
            transition: TransitionSettings::default(),
            stinger: Stinger::default(),
            show: ShowSettings::default(),
            phone: PhoneSettings::default(),
            phone_camera: PhoneCamera::default(),
            animation: AnimationSettings::default(),
            output: OutputSettings::default(),
            audio: AudioSettings::default(),
            destinations: Platform::ALL
                .iter()
                .filter(|p| **p != Platform::Custom)
                .map(|p| Destination::new(*p))
                .collect(),
            scenes: vec![scene],
            active_scene,
            ui: UiSettings::default(),
            live_info: LiveInfo::default(),
            twitch: None,
            youtube: None,
            youtube_client: YouTubeClient::default(),
            twitch_client: String::new(),
            kick_channel: String::new(),
            follower_totals: BTreeMap::new(),
            youtube_exact: None,
            kick_client: KickClient::default(),
            kick: None,
            streamelements_token: String::new(),
            twitch_rewards: Vec::new(),
            donations: DonationSettings::default(),
            alerts: TwitchAlertStyle::everywhere(),
            bot: BotSettings::default(),
            control: ControlSettings::default(),
            mouse_buttons: Vec::new(),
            hide_notifications: true,
            check_updates: true,
            stream_summary: true,
            // Un perfil nuevo no tiene novedades que contar.
            last_version: env!("CARGO_PKG_VERSION").into(),
        }
    }
}

/// Perfil de las pruebas (en vez de `MIDULIVE_CONFIG_DIR`: cambiar el entorno
/// con otros hilos en marcha no es seguro).
#[cfg(test)]
static TEST_DIR: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

#[cfg(test)]
thread_local! {
    /// Perfil de la prueba que corre en este hilo: las pruebas en paralelo no
    /// se pisan el archivo (el planificador de GPUI de los tests ejecuta las
    /// tareas en segundo plano en el mismo hilo).
    static THREAD_TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Las pruebas guardan la configuración en `dir` (en una carpeta propia de su
/// hilo), nunca en el perfil real.
#[cfg(test)]
pub fn use_test_dir(dir: PathBuf) {
    let thread = format!("{:?}", std::thread::current().id()).replace(|c: char| !c.is_ascii_alphanumeric(), "");
    THREAD_TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.join(thread)));
    *TEST_DIR.write().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

impl Config {
    pub fn path() -> PathBuf {
        #[cfg(test)]
        if let Some(dir) = THREAD_TEST_DIR.with(|d| d.borrow().clone()) {
            return dir.join("config.json");
        }
        #[cfg(test)]
        if let Some(dir) = TEST_DIR.read().unwrap_or_else(|e| e.into_inner()).clone() {
            return dir.join("config.json");
        }
        // MIDULIVE_CONFIG_DIR permite perfiles alternativos (y pruebas sin tocar el real).
        if let Some(dir) = std::env::var_os("MIDULIVE_CONFIG_DIR") {
            return PathBuf::from(dir).join("config.json");
        }
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("NexaraLive").join("config.json")
    }

    /// Perfil con el que se estrena la app: el de por defecto, en modo simple.
    fn first_run() -> Self {
        let mut config = Config::default();
        config.ui.simple = true;
        config.ui.guide = true;
        config
    }

    pub fn load() -> Self {
        let path = Self::path();
        let mut cfg: Config = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(cfg) => {
                    if crate::sealed::take_failed() {
                        // Las claves que falten se perderían al guardar: el
                        // archivo sigue sirviendo en el PC del que vino.
                        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                        let backup = path.with_extension(format!("json.otro-pc-{stamp}"));
                        let copied = std::fs::copy(&path, &backup).is_ok();
                        log::error!("Hay claves que Windows no pudo descifrar (copia guardada: {copied})");
                    }
                    cfg
                }
                Err(e) => {
                    // Se arranca con la configuración por defecto, pero el primer
                    // guardado sobrescribiría escenas, destinos y claves: se aparta
                    // antes una copia del archivo que no se pudo leer.
                    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                    let backup = path.with_extension(format!("json.unreadable-{stamp}"));
                    match std::fs::copy(&path, &backup) {
                        Ok(_) => log::error!("No se pudo leer {} ({e}); copia en {}", path.display(), backup.display()),
                        Err(copy) => log::error!("No se pudo leer {} ({e}) ni copiarlo: {copy}", path.display()),
                    }
                    Config::default()
                }
            },
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::error!("No se pudo abrir {}: {e}", path.display());
                }
                Self::first_run()
            }
        };
        cfg.normalize();
        cfg
    }

    /// Garantiza invariantes: al menos una escena, valores finitos y una escena activa válida.
    pub fn normalize(&mut self) {
        self.alerts.everywhere = true;
        self.alerts.normalize();
        fn finite_clamp(v: f32, default: f32, min: f32, max: f32) -> f32 {
            if v.is_finite() { v.clamp(min, max) } else { default }
        }
        fn sanitize_crop(crop: &mut Crop) {
            crop.left = finite_clamp(crop.left, 0.0, 0.0, 32768.0);
            crop.top = finite_clamp(crop.top, 0.0, 0.0, 32768.0);
            crop.right = finite_clamp(crop.right, 0.0, 0.0, 32768.0);
            crop.bottom = finite_clamp(crop.bottom, 0.0, 0.0, 32768.0);
        }
        if self.scenes.is_empty() {
            self.scenes.push(Scene::new(tr("Escena", "Scene")));
        }
        self.video.fps = self.video.fps.clamp(1, 120);
        self.video.width = self.video.width.clamp(160, 7680) & !1;
        self.video.height = self.video.height.clamp(90, 4320) & !1;
        self.vertical.width = self.vertical.width.clamp(160, 4320) & !1;
        self.vertical.height = self.vertical.height.clamp(160, 7680) & !1;
        self.vertical.bitrate_kbps = self.vertical.bitrate_kbps.clamp(200, 100_000);
        self.output.video_bitrate_kbps = self.output.video_bitrate_kbps.clamp(200, 150_000);
        self.output.youtube_bitrate_kbps =
            self.output.youtube_bitrate_kbps.clamp(200, Platform::YouTube.max_bitrate_kbps());
        self.output.keyframe_interval_sec = self.output.keyframe_interval_sec.clamp(1, 30);
        self.output.replay_secs = self.output.replay_secs.min(300);
        for v in &mut self.audio.app_volumes {
            v.volume = if v.volume.is_finite() { v.volume.clamp(0.0, 2.0) } else { 1.0 };
        }
        self.audio.duck_to = finite_clamp(self.audio.duck_to, 0.25, 0.0, 1.0);
        if !AUDIO_BITRATES.contains(&self.output.audio_bitrate_kbps) {
            self.output.audio_bitrate_kbps = 160;
        }
        self.audio.mic_volume = finite_clamp(self.audio.mic_volume, 1.0, 0.0, 2.0);
        self.audio.system_volume = finite_clamp(self.audio.system_volume, 1.0, 0.0, 2.0);
        self.ui.dock_height = if self.ui.dock_height.is_finite() && self.ui.dock_height > 0.0 {
            self.ui.dock_height.clamp(100.0, 2000.0)
        } else {
            0.0
        };
        if self.ui.dock_columns.len() == 5 {
            // De antes de que existiera «Actividad».
            self.ui.dock_columns.insert(DockPanel::Activity as usize, 240.0);
        }
        for col in &mut self.ui.dock_columns {
            *col = finite_clamp(*col, 220.0, 80.0, 2000.0);
        }

        // Asegura que NEXT_ID supera cualquier id cargado antes de reparar duplicados.
        let initial_max = self
            .scenes
            .iter()
            .flat_map(|s| std::iter::once(s.id).chain(s.sources.iter().map(|x| x.id)))
            .chain(self.destinations.iter().map(|d| d.id))
            .max()
            .unwrap_or(0);
        new_id();
        NEXT_ID.fetch_max(initial_max.saturating_add(1), Ordering::Relaxed);

        // Cada plataforma tiene su destino principal, que no se puede borrar. Un
        // perfil guardado antes de que existiera una plataforma la recibe
        // desactivada, detrás de las demás y antes de los personalizados.
        for platform in Platform::ALL {
            if platform == Platform::Custom || self.destinations.iter().any(|d| d.platform == platform) {
                continue;
            }
            let at = self.destinations.iter().rposition(|d| d.platform != Platform::Custom).map_or(0, |ix| ix + 1);
            self.destinations.insert(at, Destination::new(platform));
        }

        let mut seen_ids = std::collections::HashSet::new();
        for dest in &mut self.destinations {
            if dest.id == 0 || !seen_ids.insert(dest.id) {
                dest.id = new_id();
                seen_ids.insert(dest.id);
            }
        }
        for scene in &mut self.scenes {
            if scene.id == 0 || !seen_ids.insert(scene.id) {
                scene.id = new_id();
                seen_ids.insert(scene.id);
            }
            for source in &mut scene.sources {
                if source.id == 0 || !seen_ids.insert(source.id) {
                    source.id = new_id();
                    seen_ids.insert(source.id);
                }
                source.x = finite_clamp(source.x, 0.0, -32768.0, 32768.0);
                source.y = finite_clamp(source.y, 0.0, -32768.0, 32768.0);
                source.w = finite_clamp(source.w, 64.0, 1.0, 32768.0);
                source.h = finite_clamp(source.h, 64.0, 1.0, 32768.0);
                source.opacity = finite_clamp(source.opacity, 1.0, 0.0, 1.0);
                sanitize_crop(&mut source.crop);
                if let Some(v) = &mut source.vertical {
                    v.x = finite_clamp(v.x, 0.0, -32768.0, 32768.0);
                    v.y = finite_clamp(v.y, 0.0, -32768.0, 32768.0);
                    v.w = finite_clamp(v.w, 64.0, 1.0, 32768.0);
                    v.h = finite_clamp(v.h, 64.0, 1.0, 32768.0);
                    sanitize_crop(&mut v.crop);
                }
                source.effects.radius = finite_clamp(source.effects.radius, 32.0, 0.0, 8192.0);
                source.effects.border_width = finite_clamp(source.effects.border_width, 0.0, 0.0, 512.0);
                source.effects.frame_glow = finite_clamp(source.effects.frame_glow, 0.6, 0.0, 1.0);
                source.effects.frame_scale = finite_clamp(source.effects.frame_scale, 1.0, 0.5, 2.0);
                source.effects.frame_x = finite_clamp(source.effects.frame_x, 0.0, -0.5, 0.5);
                source.effects.frame_y = finite_clamp(source.effects.frame_y, 0.0, -0.5, 0.5);
                match &mut source.kind {
                    SourceKind::Text { size, .. } => *size = finite_clamp(*size, 48.0, 4.0, 2000.0),
                    SourceKind::Chat(style) => style.size = finite_clamp(style.size, ChatOverlayStyle::SIZE, 8.0, 500.0),
                    SourceKind::ChatFeed(feed) => {
                        let default = ChatFeed::default();
                        feed.size = finite_clamp(feed.size, default.size, 8.0, 400.0);
                        feed.bg_opacity = finite_clamp(feed.bg_opacity, default.bg_opacity, 0.0, 1.0);
                        feed.bg_radius = finite_clamp(feed.bg_radius, default.bg_radius, 0.0, 1000.0);
                        feed.gap = finite_clamp(feed.gap, default.gap, 0.0, 500.0);
                    }
                    SourceKind::Browser(b) => {
                        b.width = b.width.clamp(1, 8192);
                        b.height = b.height.clamp(1, 8192);
                        b.fps = b.fps.clamp(1, 60);
                    }
                    SourceKind::TwitchAlerts(style) => {
                        style.normalize();
                    }
                    SourceKind::NowPlaying(style) => style.normalize(),
                    SourceKind::Goal(style) => style.normalize(),
                    SourceKind::Widget(style) => style.normalize(),
                    SourceKind::Avatar(style) => style.normalize(),
                    SourceKind::Countdown(c) => {
                        c.duration_secs = c.duration_secs.clamp(1, COUNTDOWN_MAX_SECS);
                        c.style.size = finite_clamp(c.style.size, 120.0, 8.0, 2000.0);
                        c.style.bg_opacity = finite_clamp(c.style.bg_opacity, 0.6, 0.0, 1.0);
                        c.style.bg_radius = finite_clamp(c.style.bg_radius, 28.0, 0.0, 2000.0);
                        c.style.bg_padding = finite_clamp(c.style.bg_padding, 36.0, 0.0, 1000.0);
                    }
                    _ => {}
                }
            }
        }

        let phone = &mut self.phone_camera;
        phone.volume = finite_clamp(phone.volume, 1.0, 0.0, 2.0);
        if !PhoneCamera::END_AFTER.contains(&phone.end_after) {
            phone.end_after = PhoneCamera::default().end_after;
        }
        if !self.scenes.iter().any(|s| Some(s.id) == phone.cut_scene) {
            phone.cut_scene = None;
        }

        let show = &mut self.show;
        show.mark_back = show.mark_back.min(120);
        show.raid.secs = show.raid.secs.clamp(5, 600);
        show.clips.margin = finite_clamp(show.clips.margin, 9.0, 3.0, 30.0);
        show.sounds.iter_mut().for_each(|s| s.volume = finite_clamp(s.volume, 0.7, 0.0, 1.0));
        if !matches!(show.caption_language.as_str(), "es" | "en" | "pt") {
            show.caption_language = "es".into();
        }
        if !self.scenes.iter().any(|s| s.id == self.active_scene) {
            self.active_scene = self.scenes[0].id;
        }
        self.ensure_vertical_layouts();
        self.update_chat_defaults();
    }

    /// Guarda de forma atómica y con permisos 0600 (contiene claves de emisión).
    pub fn save(&self) -> std::io::Result<()> {
        self.save_seq(next_save_seq())
    }

    /// Guarda sólo si ningún estado posterior (`seq` mayor) se ha guardado ya en la misma ruta.
    pub fn save_seq(&self, seq: u64) -> std::io::Result<()> {
        use std::io::Write;
        #[cfg(unix)]
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Un guardado de fondo y el de salir pueden coincidir: con el mismo
        // temporal, uno truncaría el que el otro está a punto de renombrar, o un
        // clon antiguo en segundo plano pisaría uno más reciente.
        static SAVING: std::sync::LazyLock<parking_lot::Mutex<std::collections::BTreeMap<PathBuf, u64>>> =
            std::sync::LazyLock::new(|| parking_lot::Mutex::new(std::collections::BTreeMap::new()));
        let data = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let path = Self::path();
        let mut latest = SAVING.lock();
        if latest.get(&path).is_some_and(|&done| seq < done) {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&tmp)?;
        #[cfg(unix)]
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        file.write_all(&data)?;
        file.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        latest.insert(path, seq);
        Ok(())
    }

    pub fn active_scene(&self) -> &Scene {
        self.scenes.iter().find(|s| s.id == self.active_scene).unwrap_or(&self.scenes[0])
    }

    pub fn active_scene_mut(&mut self) -> &mut Scene {
        let id = self.active_scene;
        let idx = self.scenes.iter().position(|s| s.id == id).unwrap_or(0);
        &mut self.scenes[idx]
    }

    /// Tamaño de un lienzo.
    pub fn canvas_size(&self, canvas: Canvas) -> (u32, u32) {
        match canvas {
            Canvas::Main => (self.video.width, self.video.height),
            Canvas::Vertical => (self.vertical.width, self.vertical.height),
        }
    }

    /// Tamaño del vídeo de `feed`: el de su lienzo, salvo en el propio de YouTube.
    pub fn feed_size(&self, feed: Feed) -> (u32, u32) {
        let canvas = self.canvas_size(feed.canvas());
        if feed == Feed::YouTube { self.output.youtube_quality.size(canvas) } else { canvas }
    }

    /// Tamaño del vídeo que recibe YouTube en el lienzo principal.
    pub fn youtube_size(&self) -> (u32, u32) {
        self.feed_size(if self.output.youtube_separate { Feed::YouTube } else { Feed::Main })
    }

    /// Lienzo que recibe un destino: con el vertical desactivado, todos el principal.
    /// Destino principal de una plataforma, al que se vincula su cuenta: el
    /// primero en horizontal o, si no hay, el primero.
    pub fn primary_destination(&self, platform: Platform) -> Option<&Destination> {
        let mut of_platform = self.destinations.iter().filter(|d| d.platform == platform);
        let first = of_platform.clone().next();
        of_platform.find(|d| d.canvas == Canvas::Main).or(first)
    }

    /// Cuenta `app` como música, o deja de contarlo si ya lo era. De entrada
    /// sólo YouTube se queda sin ella: puede cortar un directo por la música.
    pub fn toggle_music_app(&mut self, app: &str) {
        let first = self.audio.music_apps.is_empty();
        let before = self.audio.music_apps.len();
        self.audio.music_apps.retain(|m| !m.eq_ignore_ascii_case(app));
        if self.audio.music_apps.len() == before && !app.is_empty() {
            self.audio.music_apps.push(app.to_string());
        }
        let off = self.audio.music_apps.is_empty();
        for dest in &mut self.destinations {
            if off {
                dest.no_music = false;
            } else if first {
                dest.no_music = dest.platform == Platform::YouTube;
            }
        }
    }

    /// Deja de separar la música.
    pub fn clear_music_apps(&mut self) {
        for app in self.audio.music_apps.clone() {
            self.toggle_music_app(&app);
        }
    }

    /// El destino tal como se conecta (ver [`Destination::for_stream`]), y si
    /// Twitch recibe aparte la pista sin la música para el vídeo guardado.
    pub fn for_stream(&self, dest: &Destination) -> Destination {
        let mut dest = dest.for_stream();
        dest.vod_track = dest.platform == Platform::Twitch && !dest.no_music && !dest.vod_music && self.audio.separates_music();
        dest
    }

    /// La segunda señal de YouTube, la del vertical, que va con su propia clave.
    pub fn youtube_vertical(&self) -> Option<&Destination> {
        let primary = self.primary_destination(Platform::YouTube)?.id;
        self.destinations.iter().find(|d| d.platform == Platform::YouTube && d.id != primary && d.canvas == Canvas::Vertical)
    }

    /// Añade, desactivada, una segunda señal de `platform` para el lienzo vertical.
    pub fn add_vertical_destination(&mut self, platform: Platform) -> Destination {
        let mut dest = Destination::new(platform);
        dest.name = format!("{} vertical", platform.label());
        dest.canvas = Canvas::Vertical;
        // Justo detrás de los de su plataforma, para que se vean juntos.
        let at = self.destinations.iter().rposition(|d| d.platform == platform).map_or(self.destinations.len(), |ix| ix + 1);
        self.destinations.insert(at, dest.clone());
        dest
    }

    pub fn dest_canvas(&self, dest: &Destination) -> Canvas {
        if self.vertical.enabled { dest.canvas } else { Canvas::Main }
    }

    /// Bitrate de vídeo de un lienzo.
    pub fn canvas_bitrate(&self, canvas: Canvas) -> u32 {
        match canvas {
            Canvas::Main => self.output.video_bitrate_kbps,
            Canvas::Vertical => self.vertical.bitrate_kbps,
        }
    }

    /// Vídeo codificado que recibe un destino (sin contar Enhanced Broadcasting).
    pub fn dest_feed(&self, dest: &Destination) -> Feed {
        match self.dest_canvas(dest) {
            Canvas::Vertical => Feed::Vertical,
            Canvas::Main if self.output.youtube_separate && dest.platform == Platform::YouTube => Feed::YouTube,
            Canvas::Main => Feed::Main,
        }
    }

    /// Las plataformas conectadas y su último total de seguidores, si ya lo dijeron.
    pub fn follower_counts(&self) -> Vec<(Platform, Option<u64>)> {
        let connected = [
            (Platform::Twitch, self.twitch.is_some()),
            (Platform::YouTube, self.youtube.is_some()),
            (Platform::Kick, !self.kick_channel.is_empty() || self.kick.is_some()),
        ];
        connected
            .into_iter()
            .filter(|(_, on)| *on)
            .map(|(platform, _)| {
                let exact = self.youtube_exact.filter(|_| platform == Platform::YouTube);
                (platform, exact.or_else(|| self.follower_totals.get(platform.label()).copied()))
            })
            .collect()
    }

    /// Entre qué cifras dice YouTube que está el canal, si ya lo dijo.
    pub fn youtube_says(&self) -> Option<std::ops::RangeInclusive<u64>> {
        self.follower_totals.get(Platform::YouTube.label()).map(|total| youtube_range(*total))
    }

    /// Suma suscriptores a la cuenta exacta, si la hay, sin salirse de lo que
    /// dice YouTube. Con 0, sólo la corrige.
    pub fn add_youtube_exact(&mut self, new: u64) {
        let says = self.youtube_says();
        if let Some(exact) = &mut self.youtube_exact {
            *exact += new;
            if let Some(says) = says {
                *exact = (*exact).clamp(*says.start(), *says.end());
            }
        }
    }

    /// Pone en una meta de total por dónde va cada plataforma.
    pub fn count_goal(&self, style: &mut GoalStyle) {
        let counts = self.follower_counts().into_iter().filter(|(platform, _)| !style.hides(*platform));
        style.by = counts.map(|(platform, n)| (platform, n.unwrap_or(0) as f64)).collect();
        style.now = style.by.iter().filter(|(platform, _)| style.from.is_none_or(|from| from == *platform)).map(|(_, n)| n).sum();
    }

    /// El total de una plataforma, o la suma de las que siguen conectadas.
    pub fn followers_on(&self, from: Option<Platform>) -> u64 {
        self.follower_counts().into_iter().filter(|(platform, _)| from.is_none_or(|from| from == *platform)).filter_map(|(_, n)| n).sum()
    }

    /// Bitrate configurado de una codificación.
    pub fn feed_bitrate(&self, feed: Feed) -> u32 {
        match feed {
            Feed::YouTube => self.output.youtube_bitrate_kbps,
            Feed::Main | Feed::Vertical => self.canvas_bitrate(feed.canvas()),
        }
    }

    /// Bitrate con el que se emite una codificación: el suyo, sin pasar del máximo
    /// de ninguno de sus destinos activos (todos reciben el mismo vídeo y Kick, por
    /// ejemplo, puede cortar la emisión si lo supera).
    pub fn stream_bitrate(&self, feed: Feed) -> u32 {
        self.destinations
            .iter()
            .filter(|d| d.enabled && d.is_configured() && !d.uses_enhanced(self) && self.dest_feed(d) == feed)
            .map(|d| d.platform.max_bitrate_kbps())
            .fold(self.feed_bitrate(feed), u32::min)
    }

    /// Con el lienzo vertical activo, da a cada fuente sin disposición vertical
    /// la del lienzo principal encajada en el vertical.
    /// Las fuentes del chat que siguen con el tamaño de letra y las cajas por
    /// defecto anteriores pasan a las actuales (ninguna de las dos cosas se
    /// distingue de una elección del usuario salvo por coincidir exactamente).
    fn update_chat_defaults(&mut self) {
        let sizes = Canvas::ALL.map(|canvas| {
            let (w, h) = self.canvas_size(canvas);
            (w as f32, h as f32)
        });
        for source in self.scenes.iter_mut().flat_map(|scene| scene.sources.iter_mut()) {
            let SourceKind::Chat(style) = &mut source.kind else { continue };
            // El nombre que se le ponía antes.
            if source.name == "Mensaje del chat" {
                source.name = tr("Chat individual", "Chat message").into();
            }
            if style.size == ChatOverlayStyle::OLD_SIZE {
                style.size = ChatOverlayStyle::SIZE;
            }
            for (canvas, (cw, ch)) in Canvas::ALL.into_iter().zip(sizes) {
                let layout = match canvas {
                    Canvas::Main => source.layout(canvas),
                    Canvas::Vertical => match source.vertical {
                        Some(layout) => layout,
                        None => continue,
                    },
                };
                if (layout.x, layout.y, layout.w, layout.h) == old_chat_rect(cw, ch) {
                    source.set_geometry(canvas, chat_rect(cw, ch), layout.crop);
                }
            }
        }
    }

    /// Qué lienzos se usan de verdad: `(horizontal, vertical)`. Sin el lienzo
    /// vertical activado sólo queda el horizontal, así que nunca son ninguno.
    pub fn formats(&self, formats: Formats) -> (bool, bool) {
        let vertical = self.vertical.enabled && formats != Formats::Horizontal;
        (formats != Formats::Vertical || !vertical, vertical)
    }

    pub fn ensure_vertical_layouts(&mut self) {
        if !self.vertical.enabled {
            return;
        }
        let (main, vertical) = (self.canvas_size(Canvas::Main), self.canvas_size(Canvas::Vertical));
        for source in self.scenes.iter_mut().flat_map(|s| s.sources.iter_mut()) {
            if source.vertical.is_none() {
                source.vertical = Some(if source.kind.is_avatar() {
                    // Encogido entero quedaría diminuto: va como si se añadiera ahora.
                    Layout { visible: source.visible, ..Source::new("", source.kind.clone(), vertical).layout(Canvas::Main) }
                } else {
                    source.layout(Canvas::Main).mapped(main, vertical)
                });
            }
        }
    }

    /// Alguna escena muestra las alertas de todas las plataformas.
    pub fn has_alerts_source(&self) -> bool {
        self.scenes.iter().flat_map(|s| &s.sources).any(|s| s.kind.is_alerts())
    }

    /// Alguna escena tiene fuentes que sólo salen en Twitch.
    pub fn has_twitch_only_sources(&self) -> bool {
        self.scenes.iter().flat_map(|s| &s.sources).any(|s| s.kind.twitch_only())
    }

    /// Fuente nueva con su disposición por defecto en cada lienzo.
    pub fn new_source(&self, name: impl Into<String>, kind: SourceKind) -> Source {
        let mut source = Source::new(name, kind.clone(), self.canvas_size(Canvas::Main));
        if self.vertical.enabled {
            let vertical = Source::new("", kind, self.canvas_size(Canvas::Vertical));
            source.vertical = Some(vertical.layout(Canvas::Main));
        }
        source
    }
}

/// Una lista, o un solo texto de una versión anterior (vacío: ninguno).
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) if s.is_empty() => Vec::new(),
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn avatars_fill_the_vertical_canvas_from_below() {
        let mut config = Config::default();
        let spout = SourceKind::Spout { sender: String::new() };
        let png = SourceKind::Avatar(AvatarStyle::default());
        // Añadidos sin el vertical; al encenderlo, no se encogen hasta ser diminutos.
        let scene = config.active_scene_mut();
        scene.sources = vec![Source::new("Spout", spout.clone(), (1920, 1080)), Source::new("Png", png.clone(), (1920, 1080))];
        config.vertical.enabled = true;
        config.ensure_vertical_layouts();
        let (cw, ch) = (config.vertical.width as f32, config.vertical.height as f32);
        let sources = &config.active_scene().sources;
        let v = sources[0].layout(Canvas::Vertical);
        assert_eq!(v.y + v.h, ch, "apoyado abajo");
        assert!(v.w > cw && (v.x + v.w / 2.0 - cw / 2.0).abs() <= 1.0, "más ancho que la pantalla y centrado: {v:?}");
        assert!((v.w / v.h - 16.0 / 9.0).abs() < 0.01, "sin deformar la ventana de VTube Studio");
        let p = sources[1].layout(Canvas::Vertical);
        assert!(p.x >= 0.0 && p.x + p.w <= cw && p.y + p.h == ch && p.w == p.h, "el PNGtuber cabe: {p:?}");
        // Las de siempre siguen encogiéndose enteras.
        let mut other = config.clone();
        other.active_scene_mut().sources = vec![Source::new("Imagen", SourceKind::Image { path: "x.png".into() }, (1920, 1080))];
        other.ensure_vertical_layouts();
        assert!(other.active_scene().sources[0].layout(Canvas::Vertical).w <= cw);
        // El botón: grande abajo y a la vista aunque estuviera oculto.
        let mut moved = sources[0].clone();
        moved.vertical = Some(Layout { x: 5.0, y: 5.0, w: 10.0, h: 10.0, crop: Crop::default(), visible: false });
        moved.place_in_vertical(config.canvas_size(Canvas::Vertical));
        assert_eq!(moved.layout(Canvas::Vertical), Layout { visible: true, ..v });
        assert_eq!(moved.layout(Canvas::Main), sources[0].layout(Canvas::Main), "el horizontal no se toca");
    }

    #[test]
    fn avatar_picks_the_image_that_exists() {
        let only = AvatarStyle { idle: "a".into(), ..AvatarStyle::default() };
        for (talking, blinking) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(only.image(talking, blinking), "a", "con una sola imagen, siempre esa");
        }
        let all = AvatarStyle { idle: "a".into(), talking: "b".into(), blink: "c".into(), blink_talking: "d".into(), ..only.clone() };
        assert_eq!([all.image(false, false), all.image(true, false), all.image(false, true), all.image(true, true)], ["a", "b", "c", "d"]);
        let no_blink_talking = AvatarStyle { blink_talking: String::new(), ..all.clone() };
        assert_eq!(no_blink_talking.image(true, true), "b", "hablando sin esa imagen, ojos abiertos");
        // Más sensible, menos voz hace falta: de -20 a -50 dBFS.
        let at = |sensitivity| AvatarStyle { sensitivity, ..AvatarStyle::default() }.threshold();
        assert!((at(0.0) - 0.1).abs() < 1e-4 && (at(1.0) - 0.003_162).abs() < 1e-5);
        assert!(at(0.8) < at(0.5) && at(0.5) < at(0.2));
        let mut wild = AvatarStyle { sensitivity: f32::NAN, ..AvatarStyle::default() };
        wild.normalize();
        assert_eq!(wild.sensitivity, 0.5);
        // Con una expresión que tiene imágenes, ésas (sin parpadear); con otra, las de siempre.
        let looks = AvatarStyle {
            looks: vec![AvatarLook { expression: 7, idle: "e".into(), talking: String::new() }, AvatarLook { expression: 8, ..Default::default() }],
            ..all.clone()
        };
        assert_eq!([looks.image_with(false, true, Some(7)), looks.image_with(true, false, Some(7))], ["e", "e"], "sin «hablando», la misma");
        assert_eq!(looks.image_with(true, true, Some(8)), "d", "sin imágenes, como sin expresión");
        assert_eq!(looks.image_with(false, false, None), "a");
        let saved: AvatarStyle = serde_json::from_str(r#"{"idle":"x.png"}"#).unwrap();
        assert!(saved.bounce && saved.sensitivity == 0.5, "lo que falta, por defecto");
    }

    #[test]
    fn formats_never_leave_nothing_to_record() {
        let mut config = Config::default();
        assert_eq!(config.output.record_formats, Formats::Both);
        assert_eq!(config.formats(Formats::Both), (true, false), "sin lienzo vertical, sólo el horizontal");
        assert_eq!(config.formats(Formats::Vertical), (true, false));
        config.vertical.enabled = true;
        assert_eq!(config.formats(Formats::Both), (true, true));
        assert_eq!(config.formats(Formats::Horizontal), (true, false));
        assert_eq!(config.formats(Formats::Vertical), (false, true));
        let old: OutputSettings = serde_json::from_str(r#"{"replay_secs": 60}"#).unwrap();
        assert_eq!((old.replay_secs, old.replay_formats), (60, Formats::Both), "los ajustes de antes siguen valiendo");
    }

    #[test]
    fn platforms_with_requirements_say_so() {
        use super::Platform;
        let with: Vec<_> = Platform::ALL.into_iter().filter(|p| p.requirement().is_some()).collect();
        assert_eq!(with, [Platform::Instagram, Platform::TikTok, Platform::X, Platform::Facebook]);
    }

    #[test]
    fn song_titles_lose_what_videos_add() {
        let style = SongStyle::default();
        let texts = |title, artist| style.texts(title, artist);
        assert_eq!(texts("Bad Bunny - Tití Me Preguntó (Video Oficial) | x", "Bad Bunny").0, "Tití Me Preguntó | x");
        assert_eq!(texts("Tema [Official Music Video] (feat. Ana)", "AnaVEVO"), ("Tema (feat. Ana)".into(), "Ana".into()));
        assert_eq!(texts("Tema (Lyrics)", "Ana - Topic"), ("Tema".into(), "Ana".into()));
        // Lo demás se queda: «(Remix)», otro artista o un paréntesis sin cerrar.
        assert_eq!(texts("Otro - Tema (Remix) (", "Ana").0, "Otro - Tema (Remix) (");
        assert_eq!(texts("(Video)", "").0, "(Video)");
        let raw = SongStyle { clean: false, ..style.clone() };
        assert_eq!(raw.texts("Tema (Audio)", "Ana - Topic"), ("Tema (Audio)".into(), "Ana - Topic".into()));
    }

    #[test]
    fn the_song_box_stays_at_its_edge() {
        for canvas in [(1920, 1080), (1080, 1920)] {
            let mut source = Source::new("Canción", SourceKind::NowPlaying(SongStyle::default()), canvas);
            (source.x, source.y) = (canvas.0 as f32 - source.w, canvas.1 as f32 - source.h);
            let SourceKind::NowPlaying(style) = &mut source.kind else { unreachable!() };
            *style = style.with_look(SongLook::Poster);
            source.fit_song(canvas);
            assert!((source.y + source.h - canvas.1 as f32).abs() <= 1.0, "{canvas:?}");
            assert!(source.x >= 0.0 && source.h > source.w);
            let saved = serde_json::to_string(&source.kind).unwrap();
            assert_eq!(serde_json::from_str::<SourceKind>(&saved).unwrap(), source.kind);
        }
    }

    #[test]
    fn a_handmade_voice_survives_trying_the_others() {
        let mut audio = AudioSettings::default();
        let natural = audio.voice();
        assert_eq!((natural, audio.voices().len()), (0, 8), "sin nada a mano, sólo las ya hechas");
        let own = MicEffects { gate: true, pitch: -2.0, ..MicEffects::default() };
        audio.mic_effects = own;
        assert_eq!(audio.voice(), 8);
        let (_, radio) = audio.voices()[4];
        audio.set_voice(radio);
        assert!(audio.mic_effects.radio && audio.mic_effects.gate, "la puerta no cambia");
        assert_eq!((audio.voice(), audio.voices().len()), (4, 9));
        audio.set_voice(audio.voices()[8].1);
        assert_eq!(audio.mic_effects, own);
    }

    #[test]
    fn separating_the_music_starts_with_youtube_only() {
        let mut config = Config { destinations: [Platform::Twitch, Platform::YouTube, Platform::Kick].map(Destination::new).into(), ..Config::default() };
        let without = |c: &Config| c.destinations.iter().filter(|d| d.no_music).map(|d| d.platform).collect::<Vec<_>>();
        config.toggle_music_app("Spotify.exe");
        assert_eq!(without(&config), [Platform::YouTube]);
        // Añadir otro programa respeta lo elegido después.
        config.destinations[2].no_music = true;
        config.toggle_music_app("chrome.exe");
        assert_eq!(config.audio.music_apps, ["Spotify.exe", "chrome.exe"]);
        assert_eq!(without(&config), [Platform::YouTube, Platform::Kick]);
        assert!(config.audio.is_music("SPOTIFY.EXE") && !config.audio.is_music("Discord.exe"));
        config.toggle_music_app("spotify.exe");
        assert_eq!(config.audio.music_apps, ["chrome.exe"], "quitar uno deja los demás");
        assert_eq!(without(&config), [Platform::YouTube, Platform::Kick]);
        config.clear_music_apps();
        assert!(config.audio.music_apps.is_empty() && without(&config).is_empty());
    }

    #[test]
    fn the_old_single_music_program_still_loads() {
        let old: AudioSettings = serde_json::from_str(r#"{"music_app":"Spotify.exe"}"#).unwrap();
        assert_eq!(old.music_apps, ["Spotify.exe"]);
        let none: AudioSettings = serde_json::from_str(r#"{"music_app":""}"#).unwrap();
        assert!(none.music_apps.is_empty());
        let new: AudioSettings = serde_json::from_str(r#"{"music_apps":["a.exe","b.exe"]}"#).unwrap();
        assert_eq!(new.music_apps, ["a.exe", "b.exe"]);
        let saved = serde_json::to_string(&new).unwrap();
        assert!(saved.contains("\"music_apps\":[\"a.exe\",\"b.exe\"]"), "{saved}");
    }

    #[test]
    fn twitch_keeps_the_music_out_of_its_saved_video() {
        let mut config = Config { destinations: [Platform::Twitch, Platform::Kick].map(Destination::new).into(), ..Config::default() };
        config.audio.system_enabled = true;
        let vod = |c: &Config| c.destinations.iter().map(|d| c.for_stream(d).vod_track).collect::<Vec<_>>();
        assert_eq!(vod(&config), [false, false], "sin música que separar no hace falta");
        config.toggle_music_app("Spotify.exe");
        assert_eq!(vod(&config), [true, false], "de fábrica, en Twitch sólo en directo; Kick no tiene esa pista");
        config.destinations[0].vod_music = true;
        assert_eq!(vod(&config), [false, false], "también en el vídeo guardado");
        config.destinations[0].vod_music = false;
        config.destinations[0].no_music = true;
        assert_eq!(vod(&config), [false, false], "sin música no hay nada que quitar");
        config.destinations[0].no_music = false;
        config.audio.system_enabled = false;
        assert_eq!(vod(&config), [false, false]);
    }

    #[test]
    fn alert_texts_replace_their_variables() {
        let fill = |template: &str, platform: &str| AlertLook::fill(template, "{detalle}", "Donación · 5 USD", platform);
        assert_eq!(fill("¡Gracias, {nombre}!", "Kick"), "¡Gracias, {detalle}!", "el nombre no se vuelve a cambiar");
        assert_eq!(fill("{detail} · {platform}", "Kick"), "Donación · 5 USD · Kick");
        assert_eq!(fill("{detalle} · {plataforma}", ""), "Donación · 5 USD");
        assert_eq!(fill("{otra} {sin cerrar", ""), "{otra} {sin cerrar");
        // Un perfil de antes, o con sólo algún dato, completa el resto.
        let config: Config = serde_json::from_str(r#"{"alerts":{"looks":{"money":{"title":"x"}}}}"#).unwrap();
        assert_eq!((config.alerts.looks.money.title.as_str(), config.alerts.looks.raid.sound), ("x", AlertSound::Fanfare));
    }

    #[test]
    fn only_new_profiles_start_in_simple_mode() {
        assert!(Config::first_run().ui.simple && Config::first_run().ui.guide);
        assert!(!Config::default().ui.guide);
        let saved: Config = serde_json::from_str(r#"{"ui":{"chat_zoom":1}}"#).unwrap();
        assert!(!saved.ui.simple, "un perfil anterior conserva la interfaz completa");
    }

    #[test]
    fn youtube_live_page_is_the_connected_channel() {
        assert_eq!(Platform::YouTube.live_page(), Some("https://studio.youtube.com/"), "sin sesión, ningún canal fijo");
        let mut account = YouTubeAccount {
            channel_id: "UCcanal".into(),
            title: "Canal".into(),
            access_token: String::new(),
            refresh_token: String::new(),
        };
        assert_eq!(account.live_page().as_deref(), Some("https://studio.youtube.com/channel/UCcanal/livestreaming"));
        account.channel_id.clear();
        assert_eq!(account.live_page(), None);
    }

    #[test]
    fn stream_bitrate_respects_every_active_destination() {
        let mut config = Config::default();
        config.output.video_bitrate_kbps = 10_000;
        config.vertical.enabled = true;
        for d in &mut config.destinations {
            d.enabled = matches!(d.platform, Platform::YouTube | Platform::X);
            (d.server, d.key) = ("rtmps://servidor/app".into(), "clave".into());
        }
        assert_eq!(config.stream_bitrate(Feed::Main), 10_000);
        config.destinations.iter_mut().find(|d| d.platform == Platform::Kick).unwrap().enabled = true;
        assert_eq!(config.stream_bitrate(Feed::Main), 8_000);
        assert_eq!(config.stream_bitrate(Feed::Vertical), config.vertical.bitrate_kbps, "cada lienzo, los suyos");
    }

    #[test]
    fn only_the_separate_video_gets_more_resolution() {
        let mut config = Config::default();
        (config.video.width, config.video.height) = (1920, 1080);
        assert_eq!(config.youtube_size(), (1920, 1080), "de fábrica, 1080p");
        config.output.youtube_quality = StreamQuality::Qhd;
        assert_eq!(config.youtube_size(), (1920, 1080), "compartiendo vídeo no cambia");
        config.output.youtube_separate = true;
        assert_eq!(config.youtube_size(), (2560, 1440));
        assert_eq!(config.feed_size(Feed::Main), (1920, 1080), "los demás siguen igual");
        let mut twitch = Destination::new(Platform::Twitch);
        assert_eq!(twitch.enhanced_size(&config), (1920, 1080));
        twitch.enhanced_qhd = true;
        assert_eq!(twitch.enhanced_size(&config), (2560, 1440));
        assert_eq!(StreamQuality::Qhd.size((3840, 2160)), (3840, 2160), "nunca achica");
        assert_eq!(StreamQuality::Qhd.size((1080, 1920)), (1080, 1920), "ni toca el vertical");
    }

    #[test]
    fn separate_youtube_keeps_its_own_bitrate() {
        let mut config = Config::default();
        config.output.video_bitrate_kbps = 10_000;
        for d in &mut config.destinations {
            d.enabled = matches!(d.platform, Platform::YouTube | Platform::Twitch | Platform::Kick);
            (d.server, d.key) = ("rtmps://servidor/app".into(), "clave".into());
        }
        let feed = |config: &Config, p| config.dest_feed(config.primary_destination(p).unwrap());
        assert_eq!(feed(&config, Platform::YouTube), Feed::Main, "por defecto se comparte");
        config.output.youtube_separate = true;
        assert_eq!(feed(&config, Platform::YouTube), Feed::YouTube);
        assert_eq!(feed(&config, Platform::Twitch), Feed::Main);
        assert_eq!(feed(&config, Platform::Kick), Feed::Main);
        assert_eq!(config.stream_bitrate(Feed::YouTube), 17_000, "el tope de Kick no le afecta");
        assert_eq!(config.stream_bitrate(Feed::Main), 8_000);
        // Una señal vertical de YouTube sigue con la del lienzo vertical.
        config.vertical.enabled = true;
        let vertical = config.add_vertical_destination(Platform::YouTube);
        assert_eq!(config.dest_feed(&vertical), Feed::Vertical);
    }

    #[test]
    fn twitch_test_mode_key() {
        let mut d = Destination::new(Platform::Twitch);
        d.key = " live_abc ".into();
        assert_eq!(d.for_stream().key, " live_abc ", "sin modo prueba no cambia");
        d.bandwidth_test = true;
        assert_eq!(d.for_stream().key, "live_abc?bandwidthtest=true");
        d.key = "live_abc?foo=1".into();
        assert_eq!(d.for_stream().key, "live_abc?foo=1&bandwidthtest=true");
        d.key = "live_abc?bandwidthtest=true".into();
        assert_eq!(d.for_stream().key, "live_abc?bandwidthtest=true", "no se duplica");
        let mut k = Destination::new(Platform::Kick);
        k.key = "x".into();
        k.bandwidth_test = true;
        assert_eq!(k.for_stream().key, "x", "sólo existe en Twitch");
    }
    use super::*;

    #[test]
    fn chat_sources_with_the_old_defaults_take_the_new_ones() {
        let mut cfg = Config::default();
        cfg.vertical.enabled = true;
        let (main, vertical) = ((1920.0, 1080.0), (1080.0, 1920.0));
        let old = |source: &mut Source| {
            source.kind = SourceKind::Chat(ChatOverlayStyle { size: 34.0 });
            source.set_geometry(Canvas::Main, old_chat_rect(main.0, main.1), Crop::default());
            source.set_geometry(Canvas::Vertical, old_chat_rect(vertical.0, vertical.1), Crop::default());
        };
        let mut untouched = cfg.new_source("Chat", SourceKind::Chat(Default::default()));
        old(&mut untouched);
        let mut moved = untouched.clone();
        moved.x += 10.0;
        cfg.scenes[0].sources = vec![untouched, moved];
        cfg.normalize();
        let [default, custom] = &cfg.scenes[0].sources[..] else { panic!() };
        let rect = |l: Layout| (l.x, l.y, l.w, l.h);
        assert_eq!(rect(default.layout(Canvas::Main)), chat_rect(main.0, main.1));
        assert_eq!(rect(default.layout(Canvas::Vertical)), chat_rect(vertical.0, vertical.1));
        assert_eq!(default.layout(Canvas::Main).w, 960.0, "la mitad del ancho");
        let v = default.layout(Canvas::Vertical);
        assert_eq!((v.x + v.w / 2.0, v.y + v.h / 2.0), (540.0, 960.0), "centrada en vertical");
        // Movida a mano en horizontal: se respeta; en vertical seguía por defecto.
        assert_eq!(custom.x, old_chat_rect(main.0, main.1).0 + 10.0);
        assert_eq!(rect(custom.layout(Canvas::Vertical)), chat_rect(vertical.0, vertical.1));
        assert!(cfg.scenes[0].sources.iter().all(|s| s.kind == SourceKind::Chat(ChatOverlayStyle::default())));
    }

    const FULL_HD: (f32, f32) = (1920.0, 1080.0);

    #[test]
    fn video_source_defaults_to_looping_with_sound() {
        let kind: SourceKind = serde_json::from_str(r#"{"Video":{"path":"/clip.mp4"}}"#).unwrap();
        assert_eq!(kind, SourceKind::Video { path: "/clip.mp4".into(), looping: true, muted: false });
        assert_eq!(kind.type_label(), "Vídeo");
        assert!(kind.supports_crop());
    }

    #[test]
    fn unreadable_config_is_kept_aside_before_defaults_overwrite_it() {
        let dir = tempfile::tempdir().unwrap();
        use_test_dir(dir.path().to_path_buf());
        let path = Config::path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // P. ej. un campo que cambió de tipo entre versiones.
        let broken = br#"{"destinations":[{"id":1,"platform":"Desconocida"}]}"#;
        std::fs::write(&path, broken).unwrap();
        let config = Config::load();
        assert_eq!(config.scenes.len(), 1, "arranca con la configuración por defecto");
        config.save().unwrap();
        let backups: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("unreadable"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read(backups[0].path()).unwrap(), broken);
    }

    #[test]
    fn crop_is_clamped_to_the_image() {
        let crop = Crop { left: -5.0, top: 10.4, right: 5000.0, bottom: 1200.0 }.clamped(FULL_HD);
        assert_eq!(crop, Crop { left: 0.0, top: 10.0, right: 1912.0, bottom: 1062.0 });
        assert_eq!(crop.visible(FULL_HD), (MIN_VISIBLE, MIN_VISIBLE));
    }

    #[test]
    fn the_phone_keeps_its_framing_when_it_lowers_the_quality() {
        let crop = Crop { left: 400.0, top: 100.0, right: 0.0, bottom: 0.0 };
        let seen = |size| {
            let size = SourceKind::Phone.native_size(size);
            (crop.uv(size), size)
        };
        for size in [(1280.0, 720.0), (854.0, 480.0), (856.0, 480.0)] {
            assert_eq!(seen(size), seen(FULL_HD), "{size:?}");
        }
        assert_eq!(seen((480.0, 854.0)), seen((1080.0, 1920.0)));
        assert_eq!(SourceKind::Phone.native_size((1440.0, 1080.0)), (1920.0, 1440.0));
        assert_eq!(SourceKind::Color { rgb: 0 }.native_size((854.0, 480.0)), (854.0, 480.0), "sólo el celular");
    }

    #[test]
    fn crop_uv_covers_the_visible_region() {
        let crop = Crop { left: 480.0, top: 270.0, right: 480.0, bottom: 0.0 };
        assert_eq!(crop.uv(FULL_HD), [0.25, 0.25, 0.75, 1.0]);
        assert_eq!(Crop::default().uv(FULL_HD), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn recrop_keeps_scale_and_position() {
        // Pantalla 1920×1080 dibujada a la mitad en (100, 100).
        let rect = (100.0, 100.0, 960.0, 540.0);
        let crop = Crop { left: 200.0, top: 100.0, right: 0.0, bottom: 0.0 };
        assert_eq!(Crop::default().recrop_rect(crop, rect, FULL_HD), (200.0, 150.0, 860.0, 490.0));
        // Deshacer el recorte devuelve la caja original.
        assert_eq!(crop.recrop_rect(Crop::default(), (200.0, 150.0, 860.0, 490.0), FULL_HD), rect);
    }

    #[test]
    fn recrop_ignores_letterboxing_of_the_box() {
        // Caja más ancha que la imagen: el contenido (16:9) va centrado con barras.
        let rect = (0.0, 0.0, 1920.0, 540.0);
        let crop = Crop { right: 960.0, ..Crop::default() };
        assert_eq!(Crop::default().recrop_rect(crop, rect, FULL_HD), (480.0, 0.0, 480.0, 540.0));
    }

    #[test]
    fn set_crop_without_native_size_only_stores_it() {
        let mut source = Source::new("Cámara", SourceKind::Camera { device_id: String::new() }, (1920, 1080));
        let rect = source.rect();
        source.set_crop(Crop { left: 10.6, top: -3.0, ..Crop::default() }, None);
        assert_eq!(source.rect(), rect);
        assert_eq!(source.crop, Crop { left: 11.0, ..Crop::default() });
    }

    #[test]
    fn sources_move_onto_the_place_of_another() {
        let mut scene = Scene::new("Escena");
        scene.sources = (1..=4)
            .map(|id| {
                let mut s = Source::new("Color", SourceKind::Color { rgb: 0 }, (1920, 1080));
                s.id = id;
                s
            })
            .collect();
        let order = |scene: &Scene| scene.sources.iter().map(|s| s.id).collect::<Vec<_>>();
        // De detrás hacia delante: queda justo delante de la de destino.
        assert!(scene.move_source(1, 3));
        assert_eq!(order(&scene), [2, 3, 1, 4]);
        // De delante hacia detrás: queda justo detrás.
        assert!(scene.move_source(4, 2));
        assert_eq!(order(&scene), [4, 2, 3, 1]);
        assert!(!scene.move_source(3, 3));
        assert!(!scene.move_source(9, 3));
        assert_eq!(order(&scene), [4, 2, 3, 1]);
    }

    #[test]
    fn screen_sources_follow_their_display_uuid() {
        let screen = |display_id, uuid: Option<&str>| {
            let kind = SourceKind::Display { display_id, show_cursor: true, uuid: uuid.map(Into::into) };
            Source::new("Pantalla", kind, (1920, 1080))
        };
        let displays = [(1, "MAIN".to_string()), (9, "AAAA-MSI".to_string()), (3, "BBBB-MSI".to_string())];

        let mut moved = screen(2, Some("aaaa-msi"));
        assert!(moved.sync_display(&displays));
        assert_eq!(moved.kind, screen(9, Some("aaaa-msi")).kind, "toma el id nuevo y conserva el UUID");
        assert!(!moved.sync_display(&displays), "ya al día");

        let mut gone = screen(5, Some("CCCC"));
        assert!(!gone.sync_display(&displays), "desconectada: se queda como estaba");

        let mut legacy = screen(3, None);
        assert!(legacy.sync_display(&displays));
        assert_eq!(legacy.kind, screen(3, Some("BBBB-MSI")).kind, "las antiguas toman el UUID de su pantalla");
        let mut legacy_gone = screen(2, None);
        assert!(!legacy_gone.sync_display(&displays), "sin su pantalla no se adivina cuál era");

        // Las configuraciones de antes no tienen `uuid`.
        let mut json = serde_json::to_value(screen(2, None)).unwrap();
        assert!(json["kind"].to_string().contains("display_id") && !json["kind"].to_string().contains("uuid"));
        json["kind"].as_object_mut().unwrap().values_mut().for_each(|v| {
            v.as_object_mut().map(|o| o.remove("uuid"));
        });
        let loaded: Source = serde_json::from_value(json).unwrap();
        assert_eq!(loaded.kind, screen(2, None).kind);
    }

    #[test]
    fn old_configs_load_without_crop() {
        let mut source = Source::new("Pantalla", SourceKind::Display { display_id: 1, show_cursor: true, uuid: None }, (1920, 1080));
        source.crop = Crop { left: 4.0, ..Crop::default() };
        let mut json = serde_json::to_value(&source).unwrap();
        json.as_object_mut().unwrap().remove("crop");
        let loaded: Source = serde_json::from_value(json).unwrap();
        assert!(loaded.crop.is_empty());
    }
}

#[cfg(test)]
mod canvas_tests {
    use super::*;

    #[test]
    fn layouts_are_per_canvas() {
        let mut source = Source::new("Cámara", SourceKind::Camera { device_id: String::new() }, (1920, 1080));
        let main = source.layout(Canvas::Main);
        assert_eq!(source.layout(Canvas::Vertical), main, "sin posición vertical se usa la principal");

        let mut view = source.view(Canvas::Vertical);
        view.set_rect((10.0, 20.0, 300.0, 400.0));
        view.visible = false;
        view.name = "Cara".into();
        source.apply_view(Canvas::Vertical, view);
        assert_eq!(source.layout(Canvas::Main), main, "el principal no cambia");
        let vertical = source.layout(Canvas::Vertical);
        assert_eq!((vertical.x, vertical.y, vertical.w, vertical.h, vertical.visible), (10.0, 20.0, 300.0, 400.0, false));
        assert_eq!(source.name, "Cara", "el resto de cambios van a la fuente");
    }

    #[test]
    fn a_goal_by_platform_has_a_row_for_each_one() {
        assert_eq!([0.0, 10.0, 62.0, 119.0, 250.0].map(next_goal), [10.0, 25.0, 100.0, 250.0, 500.0]);
        let mut style = GoalStyle { counts: GoalKind::Total, look: GoalLook::Platforms, goal: 150.0, ..GoalStyle::default() };
        let empty = style.box_size().1;
        style.by = vec![(Platform::Twitch, 62.0), (Platform::Kick, 49.0)];
        style.each.insert("Kick".into(), 80.0);
        assert_eq!(style.rows(), [(Platform::Twitch, 62.0, 100.0), (Platform::Kick, 49.0, 80.0)]);
        assert!(style.box_size().1 > empty);
        style.from = Some(Platform::Kick);
        assert_eq!(style.rows(), [(Platform::Kick, 49.0, 150.0)], "de una sola, la meta es la suya");
        style.look = GoalLook::Each;
        assert_eq!(style.rows(), [(Platform::Twitch, 62.0, 100.0), (Platform::Kick, 49.0, 80.0)], "sin la general, cada una la suya");
        assert_eq!((style.part(), style.texts().0.as_str()), (0.0, "Seguidores"));
        style.by = vec![(Platform::Kick, 80.0)];
        assert_eq!(style.texts().0, style.done, "cumplidas todas");
        let titled = style.box_size().1;
        style.title = GoalTitle::Hidden;
        assert!(style.box_size().1 < titled, "sin título no deja su hueco");
        style.counts = GoalKind::Subs;
        assert!(style.rows().is_empty() && !style.only_each());
    }

    #[test]
    fn a_goal_leaves_out_the_platforms_taken_off() {
        let mut config = Config { kick_channel: "canal".into(), ..Config::default() };
        config.follower_totals.insert("Kick".into(), 35);
        let mut style = GoalStyle { counts: GoalKind::Total, look: GoalLook::Each, ..GoalStyle::default() };
        config.count_goal(&mut style);
        assert_eq!((style.now, style.rows().len()), (35.0, 1));
        show_platform(&mut style.hidden, Platform::Kick, false);
        config.count_goal(&mut style);
        assert_eq!((style.now, style.rows().len()), (0.0, 0));
        // Elegida como única del total, manda eso.
        (style.look, style.from) = (GoalLook::Card, Some(Platform::Kick));
        config.count_goal(&mut style);
        assert_eq!(style.now, 35.0);
        show_platform(&mut style.hidden, Platform::Kick, true);
        assert!(style.hidden.is_empty());
    }

    #[test]
    fn the_exact_youtube_count_stays_within_what_youtube_says() {
        assert_eq!([0, 999, 1230, 10_700, 1_230_000].map(youtube_range), [0..=0, 999..=999, 1230..=1239, 10_700..=10_799, 1_230_000..=1_239_999]);
        let mut config = Config::default();
        config.follower_totals.insert("YouTube".into(), 10_700);
        config.add_youtube_exact(1);
        assert_eq!(config.youtube_exact, None, "sin ponerla no se inventa");
        config.youtube_exact = Some(10_743);
        config.add_youtube_exact(2);
        assert_eq!(config.youtube_exact, Some(10_745));
        config.add_youtube_exact(500);
        assert_eq!(config.youtube_exact, Some(10_799));
        config.follower_totals.insert("YouTube".into(), 10_800);
        config.add_youtube_exact(0);
        assert_eq!(config.youtube_exact, Some(10_800));
        config.follower_totals.insert("YouTube".into(), 10_600);
        config.add_youtube_exact(0);
        assert_eq!(config.youtube_exact, Some(10_699));
    }

    #[test]
    fn hiding_a_source_hides_it_on_both_canvases() {
        let mut source = Source::new("Meta", SourceKind::Color { rgb: 0 }, (1920, 1080));
        let on = |s: &Source| Canvas::ALL.map(|c| s.layout(c).visible);
        source.toggle_visible(true);
        assert_eq!(on(&source), [false, false]);
        source.toggle_visible(true);
        assert_eq!(on(&source), [true, true]);
        // Una que sólo va en uno vuelve sólo a ése, también tras guardarse.
        for canvas in Canvas::ALL {
            Canvas::ALL.into_iter().for_each(|c| source.set_visible(c, c == canvas));
            let before = on(&source);
            source.toggle_visible(true);
            assert_eq!(on(&source), [false, false]);
            source = serde_json::from_str(&serde_json::to_string(&source).unwrap()).unwrap();
            source.toggle_visible(true);
            assert_eq!(on(&source), before);
        }
        // Sin lienzo vertical, el suyo se queda como estaba.
        let vertical = source.layout(Canvas::Vertical);
        source.toggle_visible(false);
        assert_eq!(source.layout(Canvas::Vertical), vertical);
    }

    #[test]
    fn vertical_layouts_fit_the_main_canvas() {
        let mut config = Config::default();
        let mut source = Source::new("Pantalla", SourceKind::Display { display_id: 1, show_cursor: true, uuid: None }, (1920, 1080));
        source.set_rect((960.0, 540.0, 960.0, 540.0));
        config.scenes[0].sources.push(source);
        config.ensure_vertical_layouts();
        assert!(config.scenes[0].sources[0].vertical.is_none(), "sólo con el vertical activado");
        config.vertical.enabled = true;
        config.ensure_vertical_layouts();
        let layout = config.scenes[0].sources[0].vertical.unwrap();
        assert_eq!((layout.x, layout.y, layout.w, layout.h), (540.0, 960.0, 540.0, 304.0));

        // Las fuentes nuevas llevan su posición por defecto en cada lienzo.
        let camera = config.new_source("Cámara", SourceKind::Camera { device_id: String::new() });
        assert_eq!(camera.rect(), Source::new("", camera.kind.clone(), (1920, 1080)).rect());
        let vertical = camera.layout(Canvas::Vertical);
        assert!(vertical.x + vertical.w <= 1080.0 && vertical.y + vertical.h <= 1920.0);
        let projected = config.scenes[0].for_canvas(Canvas::Vertical);
        assert_eq!(projected.sources[0].rect(), (540.0, 960.0, 540.0, 304.0));
    }

    #[test]
    fn destinations_use_the_vertical_canvas_only_when_enabled() {
        let mut config = Config::default();
        let tiktok = config.destinations.iter().find(|d| d.platform == Platform::TikTok).unwrap().clone();
        assert_eq!(tiktok.canvas, Canvas::Vertical);
        assert_eq!(config.dest_canvas(&tiktok), Canvas::Main);
        config.vertical.enabled = true;
        assert_eq!(config.dest_canvas(&tiktok), Canvas::Vertical);
        assert_eq!(config.canvas_bitrate(Canvas::Vertical), config.vertical.bitrate_kbps);
    }

    #[test]
    fn second_youtube_signal_goes_vertical() {
        let mut config = Config::default();
        let main_id = config.primary_destination(Platform::YouTube).unwrap().id;
        let vertical = config.add_vertical_destination(Platform::YouTube);
        assert_eq!((vertical.name.as_str(), vertical.canvas, vertical.enabled), ("YouTube vertical", Canvas::Vertical, false));
        assert!(vertical.needs_vertical());
        // Va justo detrás del YouTube principal, que sigue siendo el vinculado a la cuenta.
        let ix = config.destinations.iter().position(|d| d.id == vertical.id).unwrap();
        assert_eq!(config.destinations[ix - 1].id, main_id);
        assert_eq!(config.primary_destination(Platform::YouTube).unwrap().id, main_id);
        // Las plataformas verticales no dependen del interruptor.
        assert!(!Destination::new(Platform::TikTok).needs_vertical());
    }

    #[test]
    fn saved_profiles_get_new_platforms_before_custom_destinations() {
        let mut config = Config::default();
        config.destinations.retain(|d| d.platform != Platform::Facebook);
        let custom = Destination::new(Platform::Custom);
        config.destinations.push(custom.clone());
        config.normalize();
        let facebook = config.destinations.iter().position(|d| d.platform == Platform::Facebook).unwrap();
        assert!(!config.destinations[facebook].enabled);
        assert_eq!(config.destinations[facebook].server, "rtmps://live-api-s.facebook.com:443/rtmp");
        assert_eq!(config.destinations[facebook + 1].id, custom.id, "antes de los personalizados");
        let before = config.destinations.len();
        config.normalize();
        assert_eq!(config.destinations.len(), before, "no se duplica");
        assert_eq!(Config::default().destinations.len(), Platform::ALL.len() - 1, "sin personalizado de serie");
    }

    #[test]
    fn old_configs_load_without_new_fields() {
        let source = Source::new("Pantalla", SourceKind::Display { display_id: 1, show_cursor: true, uuid: None }, (1920, 1080));
        let json = serde_json::to_value(&source).unwrap();
        assert!(json.get("vertical").is_none() && json.get("effects").is_none(), "no se guardan si no se usan");
        let loaded: Source = serde_json::from_value(json).unwrap();
        assert_eq!(loaded.effects, Effects::default());
        let dest: Destination =
            serde_json::from_str(r#"{"id":1,"platform":"Twitch","name":"Twitch","enabled":true,"server":"s","key":"k"}"#).unwrap();
        assert_eq!(dest.canvas, Canvas::Main);
        let config: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.transition, TransitionSettings::default());
        assert!(!config.vertical.enabled && config.output.dynamic_bitrate);
        assert!(config.hide_notifications, "los avisos se ocultan por defecto, también en configuraciones de antes");
        assert!(config.check_updates, "se buscan versiones nuevas por defecto");
        assert_eq!(config.last_version, "0.4.0", "un perfil de antes viene de la 0.4.0 o de una anterior");
        assert_eq!(Config::default().last_version, env!("CARGO_PKG_VERSION"), "uno nuevo, de esta");
    }

    #[test]
    fn browser_urls_are_normalized() {
        let url = |u: &str| BrowserSource { url: u.into(), ..BrowserSource::default() }.resolved_url();
        assert_eq!(url(""), None);
        assert_eq!(url("streamlabs.com/alert"), Some("https://streamlabs.com/alert".into()));
        assert_eq!(url("http://localhost:3000"), Some("http://localhost:3000".into()));
        assert_eq!(url("/Users/yo/overlay.html"), Some("file:///Users/yo/overlay.html".into()));
        assert!(url("~/overlay.html").unwrap().starts_with("file:///"));
        assert!(!url("~/overlay.html").unwrap().contains('\\'), "las rutas de Windows llevan /");
        assert_eq!(url(r"C:\Users\yo\overlay.html"), Some("file:///C:/Users/yo/overlay.html".into()));
    }

    #[test]
    fn transition_durations() {
        let mut t = TransitionSettings::default();
        assert_eq!(t.duration(), std::time::Duration::from_millis(300));
        t.kind = TransitionKind::Cut;
        assert!(t.duration().is_zero());
    }
}

#[cfg(test)]
mod countdown_tests {
    use super::*;

    #[core::prelude::v1::test]
    fn formats_remaining_time() {
        assert_eq!(CountdownFormat::Auto.format(65), "01:05");
        assert_eq!(CountdownFormat::Auto.format(3723), "1:02:03");
        assert_eq!(CountdownFormat::HoursMinutesSeconds.format(65), "00:01:05");
        assert_eq!(CountdownFormat::MinutesSeconds.format(3723), "62:03");
        assert_eq!(CountdownFormat::Seconds.format(3723), "3723");
    }

    #[core::prelude::v1::test]
    fn start_pause_resume_and_finish() {
        let mut c = Countdown { duration_secs: 10, ..Countdown::default() };
        assert_eq!(c.display_text(0), "00:10");
        c.start(1_000);
        assert!(c.is_running(1_000));
        // Redondeo hacia arriba: a 9,5 s restantes se muestra 10.
        assert_eq!(c.remaining_secs(1_500), 10);
        assert_eq!(c.display_text(2_000), "00:09");
        c.pause(4_000);
        assert_eq!(c.state, CountdownState::Paused { remaining_ms: 7_000 });
        assert_eq!(c.display_text(60_000), "00:07", "en pausa no avanza");
        c.toggle(100_000);
        assert_eq!(c.state, CountdownState::Running { ends_at_ms: 107_000 });
        assert!(c.is_finished(107_000));
        assert!(!c.is_running(107_000));
        assert_eq!(c.display_text(200_000), "00:00");
        c.style.end_text = "¡Empezamos!".into();
        assert_eq!(c.display_text(200_000), "¡Empezamos!");
        // Terminada, «iniciar» vuelve a empezar desde la duración completa.
        c.toggle(300_000);
        assert_eq!(c.state, CountdownState::Running { ends_at_ms: 310_000 });
        c.reset();
        assert_eq!(c.display_text(400_000), "00:10");
    }

    #[core::prelude::v1::test]
    fn prefix_and_layout_texts() {
        let mut c = Countdown { duration_secs: 3600, ..Countdown::default() };
        c.style.prefix = "Empezamos en".into();
        assert_eq!(c.display_text(0), "Empezamos en 1:00:00", "el espacio se añade solo");
        c.style.prefix = "Empezamos en ".into();
        assert_eq!(c.display_text(0), "Empezamos en 1:00:00");
        assert_eq!(c.layout_texts(), vec!["Empezamos en 1:00:00".to_string()]);
        c.style.end_text = "¡Ya!".into();
        assert_eq!(c.layout_texts().len(), 2);
    }

    #[core::prelude::v1::test]
    fn old_countdowns_load_with_defaults() {
        let kind: SourceKind = serde_json::from_str(r#"{"Countdown":{"duration_secs":90}}"#).unwrap();
        let SourceKind::Countdown(c) = kind else { panic!("no es una cuenta atrás") };
        assert_eq!(c.duration_secs, 90);
        assert_eq!(c.state, CountdownState::Stopped);
        assert_eq!(c.style, CountdownStyle::default());
        assert!(c.auto_start && c.auto_reset, "activadas por defecto");
    }

    #[core::prelude::v1::test]
    fn on_shown_follows_auto_options() {
        let paused = CountdownState::Paused { remaining_ms: 4_000 };
        let shown = |auto_start, auto_reset| {
            let mut c = Countdown { duration_secs: 10, state: paused, auto_start, auto_reset, ..Countdown::default() };
            c.on_shown(1_000);
            c.state
        };
        assert_eq!(shown(true, true), CountdownState::Running { ends_at_ms: 11_000 }, "desde el principio");
        assert_eq!(shown(true, false), CountdownState::Running { ends_at_ms: 5_000 }, "reanuda");
        assert_eq!(shown(false, true), CountdownState::Stopped);
        assert_eq!(shown(false, false), paused);
    }

    #[core::prelude::v1::test]
    fn normalize_sanitizes_non_finite_values_and_duplicate_ids() {
        let mut cfg = Config::default();
        let dup_id = cfg.scenes[0].id;
        let mut s2 = Scene::new("Segunda");
        s2.id = dup_id;
        let mut src = Source::new("Texto", SourceKind::Text { text: "x".into(), size: f32::NAN, rgb: 0 }, (1920, 1080));
        src.id = dup_id;
        src.x = f32::INFINITY;
        src.w = f32::NEG_INFINITY;
        src.opacity = f32::NAN;
        s2.sources.push(src);
        cfg.scenes.push(s2);
        cfg.audio.mic_volume = f32::NAN;
        cfg.normalize();

        assert_ne!(cfg.scenes[0].id, cfg.scenes[1].id);
        assert_ne!(cfg.scenes[1].id, cfg.scenes[1].sources[0].id);
        assert!(cfg.scenes[1].sources[0].x.is_finite());
        assert!(cfg.scenes[1].sources[0].w >= 1.0 && cfg.scenes[1].sources[0].w.is_finite());
        assert_eq!(cfg.scenes[1].sources[0].opacity, 1.0);
        assert_eq!(cfg.audio.mic_volume, 1.0);
    }

    #[core::prelude::v1::test]
    fn the_old_border_is_now_a_solid_frame() {
        let mut fx: Effects = serde_json::from_str(r#"{"border_width": 6.0, "border_rgb": 255}"#).unwrap();
        assert_eq!((fx.frame, fx.border_width, fx.border_rgb), (FrameStyle::Solid, 6.0, 255));
        assert!(fx.has_frame());
        fx.set_frame(Some(FrameStyle::Neon));
        assert_eq!(fx.border_width, 6.0, "conserva el grosor");
        fx.set_frame(None);
        assert!(!fx.has_frame());
        fx.set_frame(Some(FrameStyle::Gradient));
        assert_eq!((fx.border_width, fx.border_rgb), (8.0, 255));

        let mut config = Config::default();
        let mut source = config.new_source("Cámara", SourceKind::Phone);
        source.effects.frame_scale = f32::NAN;
        source.effects.frame_x = 9.0;
        config.scenes[0].sources = vec![source];
        config.normalize();
        let fx = &config.scenes[0].sources[0].effects;
        assert_eq!((fx.frame_scale, fx.frame_x), (1.0, 0.5));
    }

    #[core::prelude::v1::test]
    fn save_seq_ignores_stale_background_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        use_test_dir(dir.path().to_path_buf());
        let mut old = Config::default();
        old.scenes[0].name = "Antigua".into();
        let old_seq = next_save_seq();

        let mut newer = old.clone();
        newer.scenes[0].name = "Nueva".into();
        newer.save().unwrap();

        // El hilo en segundo plano termina más tarde con `old_seq`: no debe pisar `newer`.
        old.save_seq(old_seq).unwrap();
        let loaded = Config::load();
        assert_eq!(loaded.scenes[0].name, "Nueva");
    }
}
