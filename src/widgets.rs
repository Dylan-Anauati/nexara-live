//! Fuente «Animación»: ruleta, jefe, tabla de líderes, votación, créditos,
//! subtítulos y lo que enseñan los sonidos del chat. Aquí, su configuración y lo
//! que se sabe del directo; dibujarlas es cosa de `engine::windows::widget`.

use crate::config::{CountdownFont, Platform, Rect};
use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Lo que gira la ruleta y lo que se queda el resultado a la vista.
pub const SPIN: Duration = Duration::from_millis(5200);
pub const SPIN_RESULT: Duration = Duration::from_secs(7);
/// Un subtítulo se quita tras este silencio.
pub const CAPTION_STAYS: Duration = Duration::from_secs(4);
/// Opciones que caben en la ruleta.
pub const MAX_OPTIONS: usize = 24;
/// Nombres que salen en los créditos, por apartado.
const MAX_CREDITS: usize = 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WidgetKind {
    #[default]
    Wheel,
    Boss,
    Leaders,
    Vote,
    Credits,
    Captions,
    /// La imagen o el GIF de un sonido del chat.
    Reaction,
    /// Cuántos miran en cada plataforma, con su logo, y la suma.
    Viewers,
}

impl WidgetKind {
    pub const ALL: [Self; 8] =
        [Self::Viewers, Self::Wheel, Self::Boss, Self::Leaders, Self::Vote, Self::Credits, Self::Captions, Self::Reaction];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wheel => tr("Ruleta", "Wheel"),
            Self::Boss => tr("Jefe del directo", "Stream boss"),
            Self::Leaders => tr("Tabla de líderes", "Leaderboard"),
            Self::Vote => tr("Encuesta en pantalla", "On-screen poll"),
            Self::Credits => tr("Créditos finales", "End credits"),
            Self::Captions => tr("Subtítulos", "Captions"),
            Self::Reaction => tr("GIF de los sonidos", "Sound GIFs"),
            Self::Viewers => tr("Espectadores", "Viewers"),
        }
    }
}

/// Qué ordena la tabla de líderes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ranking {
    #[default]
    Chatters,
    Points,
    Donors,
}

impl Ranking {
    pub const ALL: [Self; 3] = [Self::Chatters, Self::Points, Self::Donors];

    pub fn label(self) -> &'static str {
        match self {
            Self::Chatters => tr("Quién más escribe", "Top chatters"),
            Self::Points => tr("Puntos del bot", "Bot points"),
            Self::Donors => tr("Donaciones", "Donations"),
        }
    }
}

/// Las medidas van en píxeles de lienzo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetStyle {
    pub kind: WidgetKind,
    /// Vacío, el de serie.
    pub title: String,
    /// Las opciones de la ruleta, una por línea, o la despedida de los créditos.
    pub text: String,
    pub rank: Ranking,
    /// Puestos de la tabla.
    pub rows: u32,
    /// Lo que tardan en pasar los créditos.
    pub secs: u32,
    /// Sólo se ve cuando hay algo que enseñar (ruleta y votación).
    pub hide: bool,
    /// Con la suma de todas (espectadores).
    pub total: bool,
    /// Las plataformas que ni salen ni suman (espectadores).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<Platform>,
    pub size: f32,
    pub font: CountdownFont,
    pub rgb: u32,
    pub accent: u32,
    pub bg_rgb: u32,
    pub bg_opacity: f32,
    pub radius: f32,
    /// Lo de ahora; lo pone la ventana al pasar la escena al motor.
    #[serde(skip)]
    pub live: Live,
}

impl Default for WidgetStyle {
    fn default() -> Self {
        Self::new(WidgetKind::Wheel)
    }
}

impl WidgetStyle {
    pub fn new(kind: WidgetKind) -> Self {
        let text = match kind {
            WidgetKind::Wheel => tr("Sí\nNo\nOtra vez", "Yes\nNo\nAgain"),
            WidgetKind::Credits => tr("¡Gracias por estar!", "Thanks for being here!"),
            _ => "",
        };
        Self {
            kind,
            title: String::new(),
            text: text.into(),
            rank: Ranking::Chatters,
            rows: 5,
            secs: 40,
            hide: true,
            total: true,
            hidden: Vec::new(),
            size: match kind {
                WidgetKind::Captions => 44.0,
                WidgetKind::Credits => 40.0,
                _ => 30.0,
            },
            font: CountdownFont::System,
            rgb: 0xFFFFFF,
            accent: 0x378ADD,
            bg_rgb: 0x14141C,
            bg_opacity: match kind {
                WidgetKind::Credits => 0.0,
                WidgetKind::Captions => 0.7,
                _ => 0.86,
            },
            radius: 18.0,
            live: Live::default(),
        }
    }

    pub fn options(&self) -> Vec<String> {
        self.text.lines().map(str::trim).filter(|l| !l.is_empty()).take(MAX_OPTIONS).map(String::from).collect()
    }

    pub fn heading(&self) -> String {
        match self.title.trim() {
            "" => match self.kind {
                WidgetKind::Boss => tr("JEFE DEL DIRECTO", "STREAM BOSS").into(),
                WidgetKind::Leaders => self.rank.label().into(),
                WidgetKind::Viewers => tr("Total", "Total").into(),
                _ => String::new(),
            },
            own => own.into(),
        }
    }

    /// La caja que se le da al crearla en un lienzo de `cw`×`ch`.
    pub fn rect(&self, cw: f32, ch: f32) -> Rect {
        let tall = ch > cw;
        let s = self.size;
        let (w, h) = match self.kind {
            WidgetKind::Wheel => (cw.min(ch) * 0.5, cw.min(ch) * 0.5 + s * 2.4),
            WidgetKind::Boss => (s * 18.0, s * 4.0),
            WidgetKind::Leaders => (s * 14.0, s * (2.4 + 1.6 * self.rows as f32)),
            WidgetKind::Vote => (s * 18.0, s * 11.0),
            WidgetKind::Credits => (cw * if tall { 0.9 } else { 0.5 }, ch),
            WidgetKind::Captions => (cw * if tall { 0.86 } else { 0.62 }, s * 3.4),
            WidgetKind::Reaction => (cw.min(ch) * 0.35, cw.min(ch) * 0.35),
            WidgetKind::Viewers => (s * 22.0, s * 2.0),
        };
        let w = w.min(cw * 0.94).round();
        let h = h.min(ch).round();
        let (x, y) = match self.kind {
            WidgetKind::Credits => ((cw - w) / 2.0, 0.0),
            WidgetKind::Captions => ((cw - w) / 2.0, ch * if tall { 0.66 } else { 0.94 } - h),
            WidgetKind::Boss | WidgetKind::Viewers => ((cw - w) / 2.0, ch * if tall { 0.12 } else { 0.04 }),
            WidgetKind::Leaders | WidgetKind::Vote if !tall => (cw * 0.03, ch * 0.2),
            _ => ((cw - w) / 2.0, (ch - h) / 2.0),
        };
        (x.round(), y.round(), w, h)
    }

    pub fn normalize(&mut self) {
        let default = Self::new(self.kind);
        let clamp = |v: f32, default: f32, min: f32, max: f32| if v.is_finite() { v.clamp(min, max) } else { default };
        self.size = clamp(self.size, default.size, 8.0, 200.0);
        self.bg_opacity = clamp(self.bg_opacity, default.bg_opacity, 0.0, 1.0);
        self.radius = clamp(self.radius, default.radius, 0.0, 400.0);
        self.rows = self.rows.clamp(1, 10);
        self.secs = self.secs.clamp(5, 600);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub name: String,
    pub value: String,
    /// De 0 a 1.
    pub part: f32,
    /// Un título de los créditos, o la opción que va ganando.
    pub strong: bool,
    /// De qué plataforma es, para su logo.
    pub platform: Option<Platform>,
}

/// Lo que enseña una animación ahora mismo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    /// Hay algo que enseñar.
    pub on: bool,
    pub title: String,
    pub rows: Vec<Row>,
    /// La opción que sale en la ruleta.
    pub pick: usize,
    pub since: Option<Instant>,
    pub image: Option<Picture>,
}

/// Una imagen, o los fotogramas de un GIF con lo que dura cada uno.
#[derive(Clone, Debug)]
pub struct Picture(pub Arc<Vec<Frame>>);

#[derive(Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// BGRA con alfa premultiplicado.
    pub data: Vec<u8>,
    pub stays: Duration,
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// El jefe del directo: quien lo derrota ocupa su puesto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Boss {
    /// Vacío, el propio canal.
    pub name: String,
    pub life: u32,
    /// La vida con la que empieza cada jefe.
    pub full: u32,
}

impl Default for Boss {
    fn default() -> Self {
        Self { name: String::new(), life: 500, full: 500 }
    }
}

impl Boss {
    pub const CHAT: u32 = 1;
    pub const FOLLOW: u32 = 25;
    pub const SUB: u32 = 150;
    pub const MONEY: u32 = 150;
    /// Con este nombre se ataca; el jefe, en cambio, se cura. `true`: cayó y
    /// `who` es el nuevo.
    pub fn hit(&mut self, who: &str, damage: u32) -> bool {
        self.full = self.full.clamp(10, 1_000_000);
        if !who.is_empty() && who.eq_ignore_ascii_case(&self.name) {
            self.life = self.life.saturating_add(damage).min(self.full);
            return false;
        }
        self.life = self.life.min(self.full).saturating_sub(damage);
        let falls = self.life == 0;
        if falls {
            (self.name, self.life) = (who.to_string(), self.full);
        }
        falls
    }
}

/// Quién hizo qué en este directo, en el orden en que pasó.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Credits {
    pub followers: Vec<String>,
    pub subs: Vec<String>,
    pub donors: Vec<String>,
    pub raids: Vec<String>,
}

impl Credits {
    pub fn add(list: &mut Vec<String>, who: &str) {
        if !who.is_empty() && !list.iter().any(|n| n.eq_ignore_ascii_case(who)) {
            list.push(who.to_string());
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spin {
    pub since: Instant,
    /// Un número cualquiera: cada ruleta saca de él su opción.
    pub roll: u64,
}

impl Spin {
    pub fn pick(&self, options: usize) -> usize {
        (self.roll % options.max(1) as u64) as usize
    }
}

/// Todo lo que las animaciones necesitan saber del directo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    pub chatters: Vec<(String, u64)>,
    pub points: Vec<(String, u64)>,
    /// Por importe y moneda.
    pub donors: Vec<(String, f64, String)>,
    pub credits: Credits,
    /// Título, opciones con sus votos y si ya terminó.
    pub vote: Option<(String, Vec<(String, u64)>, bool)>,
    pub spin: Option<Spin>,
    pub caption: Option<(String, Instant)>,
    pub reaction: Option<(Picture, Instant)>,
    /// Los de las plataformas que ya lo dijeron.
    pub viewers: Vec<(Platform, u64)>,
}

/// Una fila por plataforma y, si se pide y hay de dónde, la suma.
fn viewer_rows(style: &WidgetStyle, viewers: &[(Platform, u64)]) -> Vec<Row> {
    let shown: Vec<_> = viewers.iter().filter(|(platform, _)| !style.hidden.contains(platform)).collect();
    let count = crate::ui::format_count;
    let mut rows: Vec<Row> = shown.iter().map(|(platform, n)| Row { value: count(*n), platform: Some(*platform), ..Row::default() }).collect();
    if style.total && !rows.is_empty() {
        rows.push(Row { name: style.heading(), value: count(shown.iter().map(|(_, n)| n).sum()), strong: true, ..Row::default() });
    }
    rows
}

impl Stage {
    pub fn donated(&mut self, who: &str, amount: f64, currency: &str) {
        if who.is_empty() || !amount.is_finite() || amount <= 0.0 {
            return;
        }
        match self.donors.iter_mut().find(|(n, _, c)| n.eq_ignore_ascii_case(who) && c == currency) {
            Some((_, sum, _)) => *sum += amount,
            None => self.donors.push((who.into(), amount, currency.into())),
        }
    }

    /// Lo que enseña `style` ahora.
    pub fn live(&self, style: &WidgetStyle, boss: &Boss) -> Live {
        let mut live = Live { title: style.heading(), ..Live::default() };
        match style.kind {
            WidgetKind::Wheel => {
                let options = style.options();
                if let Some(spin) = &self.spin {
                    live.pick = spin.pick(options.len());
                    (live.on, live.since) = (true, Some(spin.since));
                }
                live.rows = options.into_iter().map(|name| Row { name, ..Row::default() }).collect();
            }
            WidgetKind::Boss => {
                let name = if boss.name.is_empty() { tr("Nadie todavía", "Nobody yet").into() } else { boss.name.clone() };
                let part = boss.life as f32 / boss.full.max(1) as f32;
                let value = format!("{} / {}", boss.life, boss.full);
                live.rows.push(Row { name, value, part: part.clamp(0.0, 1.0), strong: true, platform: None });
                live.on = true;
            }
            WidgetKind::Leaders => {
                let count = style.rows as usize;
                let places = |all: &[(String, u64)]| -> Vec<(String, String, f64)> {
                    let mut all: Vec<_> = all.iter().filter(|(_, n)| *n > 0).collect();
                    all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    all.into_iter().take(count).map(|(who, n)| (who.clone(), n.to_string(), *n as f64)).collect()
                };
                let places = match style.rank {
                    Ranking::Chatters => places(&self.chatters),
                    Ranking::Points => places(&self.points),
                    Ranking::Donors => {
                        // Monedas distintas no se comparan: manda la que más gente usó.
                        let uses = |c: &str| self.donors.iter().filter(|(_, _, own)| own == c).count();
                        let main = self.donors.iter().map(|(_, _, c)| c.as_str()).max_by_key(|c| (uses(c), std::cmp::Reverse(*c)));
                        let mut all: Vec<_> = self.donors.iter().filter(|(_, _, c)| Some(c.as_str()) == main).collect();
                        all.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                        let amount = |n: f64| if n.fract().abs() < 0.005 { format!("{n:.0}") } else { format!("{n:.2}") };
                        all.into_iter().take(count).map(|(who, n, c)| (who.clone(), format!("{} {c}", amount(*n)), *n)).collect()
                    }
                };
                let best = places.first().map_or(1.0, |p| p.2);
                live.rows = (1..)
                    .zip(places)
                    .map(|(i, (who, value, n))| Row { name: format!("{i}. {who}"), value, part: (n / best) as f32, strong: i == 1, platform: None })
                    .collect();
                live.on = !live.rows.is_empty();
            }
            WidgetKind::Vote => {
                if let Some((title, choices, done)) = &self.vote {
                    live.on = true;
                    if live.title.is_empty() {
                        live.title.clone_from(title);
                    }
                    let total = choices.iter().map(|c| c.1).sum::<u64>().max(1) as f32;
                    let best = choices.iter().map(|c| c.1).max().unwrap_or(0);
                    live.rows = choices
                        .iter()
                        .map(|(name, votes)| {
                            let part = *votes as f32 / total;
                            let strong = *done && *votes == best && best > 0;
                            Row { name: name.clone(), value: format!("{:.0} %", part * 100.0), part, strong, platform: None }
                        })
                        .collect();
                }
            }
            WidgetKind::Credits => {
                let mut section = |title: &str, names: Vec<String>| {
                    if names.is_empty() {
                        return;
                    }
                    live.rows.push(Row { name: title.into(), strong: true, ..Row::default() });
                    let more = names.len().saturating_sub(MAX_CREDITS);
                    live.rows.extend(names.into_iter().take(MAX_CREDITS).map(|name| Row { name, ..Row::default() }));
                    if more > 0 {
                        live.rows.push(Row { name: trf!("y {more} más", "and {more} more"), ..Row::default() });
                    }
                };
                section(tr("Donaciones", "Donations"), self.credits.donors.clone());
                section(tr("Suscripciones", "Subscribers"), self.credits.subs.clone());
                section(tr("Raids", "Raids"), self.credits.raids.clone());
                section(tr("Nuevos seguidores", "New followers"), self.credits.followers.clone());
                let mut chatters: Vec<_> = self.chatters.iter().collect();
                chatters.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                section(tr("En el chat", "In the chat"), chatters.into_iter().map(|c| c.0.clone()).collect());
                live.on = true;
            }
            WidgetKind::Captions => {
                if let Some((text, since)) = &self.caption {
                    (live.on, live.since) = (true, Some(*since));
                    live.title.clone_from(text);
                }
            }
            WidgetKind::Reaction => {
                if let Some((picture, since)) = &self.reaction {
                    (live.on, live.since, live.image) = (true, Some(*since), Some(picture.clone()));
                }
            }
            WidgetKind::Viewers => {
                live.rows = viewer_rows(style, &self.viewers);
                live.on = !live.rows.is_empty();
            }
        }
        live
    }
}

/// Lo que se ve sin estar en directo, para poder colocarla.
pub fn sample(style: &WidgetStyle) -> Live {
    let row = |name: &str, value: &str, part: f32, strong: bool| Row { name: name.into(), value: value.into(), part, strong, platform: None };
    let mut live = Live { on: true, title: style.heading(), ..Live::default() };
    match style.kind {
        WidgetKind::Leaders => {
            let names = ["Valentina", "Mateo", "Lucía", "Bruno", "Sofía", "Diego", "Elena", "Julián", "Camila", "Tomás"];
            live.rows = (0..style.rows as usize)
                .zip(names)
                .map(|(i, name)| {
                    let n = 100 - i as u32 * 9;
                    row(&format!("{}. {name}", i + 1), &n.to_string(), n as f32 / 100.0, i == 0)
                })
                .collect();
        }
        WidgetKind::Vote => {
            if live.title.is_empty() {
                live.title = tr("¿Qué mapa jugamos?", "Which map do we play?").into();
            }
            live.rows = vec![row("Oregón", "55 %", 0.55, false), row("Banco", "30 %", 0.3, false), row("Club", "15 %", 0.15, false)];
        }
        WidgetKind::Credits => {
            live.rows = vec![
                row(tr("Suscripciones", "Subscribers"), "", 0.0, true),
                row("Mateo", "", 0.0, false),
                row("Lucía", "", 0.0, false),
                row(tr("Nuevos seguidores", "New followers"), "", 0.0, true),
                row("Valentina", "", 0.0, false),
                row("Bruno", "", 0.0, false),
                row("Sofía", "", 0.0, false),
            ];
        }
        WidgetKind::Captions => live.title = tr("Aquí sale lo que vas diciendo", "What you say shows up here").into(),
        WidgetKind::Viewers => live.rows = viewer_rows(style, &[(Platform::Twitch, 128), (Platform::YouTube, 54), (Platform::Kick, 23)]),
        _ => {}
    }
    live
}

/// Abre una imagen o un GIF, reducido a lo que hace falta para el directo.
pub fn open_picture(path: &str) -> anyhow::Result<Picture> {
    const MAX_FILE: u64 = 30 * 1024 * 1024;
    anyhow::ensure!(
        std::fs::metadata(path)?.len() <= MAX_FILE,
        tr("La imagen pesa demasiado: hasta 30 MB", "The image is too big: 30 MB at most")
    );
    read_picture(&std::fs::read(path)?)
}

/// Lo mismo, de una imagen que ya está en memoria.
pub fn read_picture(bytes: &[u8]) -> anyhow::Result<Picture> {
    use image::AnimationDecoder as _;
    const SIDE: u32 = 480;
    const MAX_FRAMES: usize = 150;
    const MAX_BYTES: usize = 64 * 1024 * 1024;
    if !bytes.starts_with(b"GIF8") {
        let image = platform::wic::decode(bytes).map_err(anyhow::Error::msg)?;
        return Ok(Picture(Arc::new(vec![Frame { width: image.width, height: image.height, data: image.data, stays: Duration::ZERO }])));
    }
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(4096), Some(4096));
    let mut decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes))?;
    image::ImageDecoder::set_limits(&mut decoder, limits)?;
    let (mut frames, mut total) = (Vec::new(), 0);
    for frame in decoder.into_frames().take(MAX_FRAMES) {
        let frame = frame?;
        let stays = Duration::from(frame.delay());
        let buffer = frame.into_buffer();
        let (w, h) = buffer.dimensions();
        let fit = (SIDE as f32 / w.max(h).max(1) as f32).min(1.0);
        let size = (((w as f32 * fit) as u32).max(1), ((h as f32 * fit) as u32).max(1));
        let buffer = if fit < 1.0 {
            image::imageops::resize(&buffer, size.0, size.1, image::imageops::FilterType::Triangle)
        } else {
            buffer
        };
        let mut data = buffer.into_raw();
        for p in data.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            let dim = |c: u8| (u32::from(c) * a / 255) as u8;
            (p[0], p[1], p[2]) = (dim(p[2]), dim(p[1]), dim(p[0]));
        }
        total += data.len();
        // Los navegadores también frenan los que no dicen cuánto dura cada imagen.
        let stays = if stays < Duration::from_millis(20) { Duration::from_millis(100) } else { stays };
        frames.push(Frame { width: size.0, height: size.1, data, stays });
        if total > MAX_BYTES {
            break;
        }
    }
    anyhow::ensure!(!frames.is_empty(), tr("El GIF está vacío", "The GIF is empty"));
    Ok(Picture(Arc::new(frames)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_beats_the_boss_takes_its_place() {
        let mut boss = Boss { name: "Ana".into(), life: 30, full: 100 };
        assert!(!boss.hit("ana", 50), "el jefe se cura, no se ataca");
        assert_eq!(boss.life, 80);
        assert!(!boss.hit("Luis", 79));
        assert!(boss.hit("Luis", 5));
        assert_eq!(boss, Boss { name: "Luis".into(), life: 100, full: 100 });
    }

    #[test]
    fn each_widget_says_what_happened() {
        let mut stage = Stage {
            chatters: vec![("Ana".into(), 3), ("Luis".into(), 9), ("Eva".into(), 0)],
            vote: Some(("¿Mapa?".into(), vec![("Banco".into(), 3), ("Club".into(), 1)], true)),
            ..Stage::default()
        };
        let show = |stage: &Stage, kind| stage.live(&WidgetStyle::new(kind), &Boss::default());
        let names = |live: &Live| live.rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&show(&stage, WidgetKind::Leaders)), ["1. Luis", "2. Ana"]);
        let vote = show(&stage, WidgetKind::Vote);
        assert_eq!((vote.title.as_str(), vote.rows[0].value.as_str(), vote.rows[0].strong), ("¿Mapa?", "75 %", true));
        assert!(!vote.rows[1].strong);
        assert!(!show(&stage, WidgetKind::Wheel).on);
        stage.spin = Some(Spin { since: Instant::now(), roll: 4 });
        let wheel = show(&stage, WidgetKind::Wheel);
        assert_eq!((wheel.on, wheel.pick, wheel.rows.len()), (true, 1, 3));
        Credits::add(&mut stage.credits.followers, "Mia");
        Credits::add(&mut stage.credits.followers, "mia");
        assert_eq!(names(&show(&stage, WidgetKind::Credits))[..2], ["Nuevos seguidores", "Mia"]);
        for (who, n, c) in [("Ana", 5.0, "USD"), ("Luis", 900.0, "ARS"), ("Ana", 2000.0, "ARS"), ("Ana", 100.0, "ARS")] {
            stage.donated(who, n, c);
        }
        let donors = WidgetStyle { rank: Ranking::Donors, ..WidgetStyle::new(WidgetKind::Leaders) };
        let donors = stage.live(&donors, &Boss::default());
        assert_eq!(donors.rows.iter().map(|r| r.value.as_str()).collect::<Vec<_>>(), ["2100 ARS", "900 ARS"]);
    }

    #[test]
    fn viewers_are_added_up_without_the_platforms_taken_off() {
        let mut stage = Stage::default();
        let mut style = WidgetStyle::new(WidgetKind::Viewers);
        let values = |stage: &Stage, style: &WidgetStyle| stage.live(style, &Boss::default()).rows.into_iter().map(|r| r.value).collect::<Vec<_>>();
        assert!(!stage.live(&style, &Boss::default()).on, "sin datos no sale");
        stage.viewers = vec![(Platform::Twitch, 12), (Platform::YouTube, 40), (Platform::Kick, 0)];
        assert_eq!(values(&stage, &style), ["12", "40", "0", "52"]);
        style.hidden.push(Platform::YouTube);
        assert_eq!(values(&stage, &style), ["12", "0", "12"]);
        style.total = false;
        assert_eq!(values(&stage, &style), ["12", "0"]);
    }

    #[test]
    fn a_gif_keeps_its_frames_and_their_time() {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame as Gif, Rgba, RgbaImage};
        let path = std::env::temp_dir().join(format!("nexara-gif-{}.gif", std::process::id()));
        {
            let mut out = GifEncoder::new(std::fs::File::create(&path).unwrap());
            for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                let picture = RgbaImage::from_pixel(960, 480, Rgba(color));
                out.encode_frame(Gif::from_parts(picture, 0, 0, Delay::from_numer_denom_ms(80, 1))).unwrap();
            }
        }
        let picture = open_picture(path.to_str().unwrap()).unwrap();
        let _ = std::fs::remove_file(&path);
        let frames = &picture.0;
        assert_eq!((frames.len(), frames[0].width, frames[0].height), (2, 480, 240));
        assert_eq!(frames[0].stays, Duration::from_millis(80));
        assert!(frames[0].data[2] > 250 && frames[0].data[0] < 5, "BGRA");
        assert!(frames[1].data[0] > 250 && frames[1].data[2] < 5);
        assert!(open_picture("no-existe.gif").is_err());
    }
}
