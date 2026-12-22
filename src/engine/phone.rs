//! El celular como cámara: espera al teléfono, descodifica lo que manda y lo
//! entrega como una captura más. Sólo hay uno. Vive mientras la fuente esté en
//! alguna escena: cambiar de escena no lo desconecta.

use super::audio::AudioInput;
use super::capture::FrameSlot;
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

/// Dónde se le espera y la clave del código QR.
#[derive(Clone, PartialEq)]
pub struct LinkSettings {
    pub port: u16,
    pub key: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Status {
    /// Aún no ha entrado ninguno.
    #[default]
    Waiting,
    Connected { since: Instant },
    /// Se perdió la señal.
    Lost { since: Instant },
    /// Se desconectó a propósito.
    Left { since: Instant },
    /// Otro programa usa el puerto.
    PortBusy,
}

/// Por dónde llega el celular.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Route {
    /// Por la red de casa.
    #[default]
    Local,
    /// Por internet, con camino directo (llega a través del puente, desde este mismo equipo).
    Direct,
}

impl Route {
    pub fn of(from: std::net::SocketAddr) -> Route {
        if from.ip().is_loopback() { Route::Direct } else { Route::Local }
    }
}

/// El servicio de encuentro. En pruebas, otro con `NEXARA_MEET_URL`.
pub const MEET_URL: &str = "https://encuentro.nexara.lat";

#[derive(Default)]
pub struct Phone {
    route: Mutex<Route>,
    link: Mutex<Option<LinkSettings>>,
    status: Mutex<Status>,
    last_image: Mutex<Option<Instant>>,
    /// A quién le toca contar cómo va: el anterior puede tardar en cerrarse.
    turn: AtomicU64,
    pub audio: Arc<AudioInput>,
    /// Silenciado por el usuario.
    muted: AtomicBool,
    /// La fuente se ve en la escena en emisión: sólo entonces suena.
    on_air: AtomicBool,
    /// Lo que manda se está viendo en un directo: se le dice al teléfono.
    seen_live: Arc<AtomicBool>,
    /// La fuente está en alguna escena.
    wanted: AtomicBool,
    /// «Ya vuelvo» pedido desde el teléfono.
    be_right_back: AtomicBool,
    /// Esperando en el servicio de encuentro.
    online: AtomicBool,
    /// Por dónde llegan otras apps desde internet, si el router abrió el puerto.
    public: Mutex<Option<std::net::SocketAddr>>,
}

impl Phone {
    pub fn status(&self) -> Status {
        *self.status.lock()
    }

    /// Por dónde llegó la última vez que se conectó.
    pub fn route(&self) -> Route {
        *self.route.lock()
    }

    /// Cuándo llegó la última imagen.
    pub fn last_image(&self) -> Option<Instant> {
        *self.last_image.lock()
    }

    /// Empieza de cero con otro; lo que diga el anterior ya no cuenta.
    fn take_turn(&self) -> u64 {
        let turn = self.turn.fetch_add(1, Ordering::Relaxed) + 1;
        *self.status.lock() = Status::Waiting;
        *self.last_image.lock() = None;
        turn
    }

    fn set_status(&self, turn: u64, status: Status) {
        let mut current = self.status.lock();
        if self.turn.load(Ordering::Relaxed) == turn {
            *current = status;
        }
    }

    fn set_image(&self, turn: u64, at: Instant) {
        let mut last = self.last_image.lock();
        if self.turn.load(Ordering::Relaxed) == turn {
            *last = Some(at);
        }
    }

    pub fn set_sound(&self, volume: f32, muted: bool) {
        self.audio.set_volume(volume);
        self.muted.store(muted, Ordering::Relaxed);
        self.apply_mute();
    }

    /// Reducción de ruido y compresor, como los del micrófono del PC.
    pub fn set_clean(&self, on: bool) {
        self.audio.set_noise_reduction(on);
        self.audio.set_voice_processing(on);
    }

    pub(super) fn set_on_air(&self, on: bool) {
        self.on_air.store(on, Ordering::Relaxed);
        self.apply_mute();
    }

    pub fn set_online(&self, on: bool) {
        self.online.store(on, Ordering::Relaxed);
    }

    pub fn online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }

    pub fn set_public(&self, at: Option<std::net::SocketAddr>) {
        *self.public.lock() = at;
    }

    pub fn public(&self) -> Option<std::net::SocketAddr> {
        *self.public.lock()
    }

    /// Como si se hubiera conectado por ese camino.
    #[cfg(test)]
    pub fn pretend_connected(&self, route: Route) {
        // Lo que diga el receptor que ya escucha deja de contar.
        self.turn.fetch_add(1, Ordering::Relaxed);
        *self.status.lock() = Status::Connected { since: Instant::now() };
        *self.route.lock() = route;
    }

    pub fn set_be_right_back(&self, on: bool) {
        self.be_right_back.store(on, Ordering::Relaxed);
    }

    pub fn be_right_back(&self) -> bool {
        self.be_right_back.load(Ordering::Relaxed)
    }

    pub fn set_seen_live(&self, on: bool) {
        self.seen_live.store(on, Ordering::Relaxed);
    }

    /// Si la fuente se ve en la escena en emisión.
    pub fn on_air(&self) -> bool {
        self.on_air.load(Ordering::Relaxed)
    }

    /// Si ahora mismo se le oye.
    pub fn audible(&self) -> bool {
        self.on_air() && !self.muted.load(Ordering::Relaxed)
    }

    fn apply_mute(&self) {
        self.audio.set_muted(!self.audible());
    }

    /// Como si hubiera llegado una imagen.
    #[cfg(test)]
    pub fn pretend_image(&self, at: Instant) {
        *self.last_image.lock() = Some(at);
    }

    #[cfg(test)]
    pub fn is_linked_with(&self, key: &str) -> bool {
        self.link.lock().as_ref().is_some_and(|link| link.key == key)
    }

    /// Devuelve si cambió.
    pub(super) fn set_link(&self, link: Option<LinkSettings>) -> bool {
        let mut current = self.link.lock();
        let changed = *current != link;
        *current = link;
        changed
    }

    pub(super) fn set_wanted(&self, wanted: bool) {
        self.wanted.store(wanted, Ordering::Relaxed);
    }

    pub(super) fn wanted(&self) -> bool {
        self.wanted.load(Ordering::Relaxed)
    }
}

/// Espera y recibe mientras exista.
pub struct PhoneCapture {
    stop: Arc<AtomicBool>,
}

impl PhoneCapture {
    pub fn start(phone: Arc<Phone>, slot: Arc<FrameSlot>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let turn = phone.take_turn();
        #[cfg(windows)]
        {
            let stopped = stop.clone();
            let spawned = std::thread::Builder::new()
                .name("nexara-celular".into())
                .spawn(move || live::run(&phone, slot, turn, &stopped));
            if let Err(e) = spawned {
                log::warn!("No se pudo esperar al celular: {e}");
            }
        }
        #[cfg(not(windows))]
        let _ = (phone, slot, turn);
        Self { stop }
    }
}

impl Drop for PhoneCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(windows)]
mod live {
    use super::*;
    use crate::engine::audio::SAMPLE_RATE;
    use crate::engine::sys::{BufferPool, ColorMatrix, PixelBuffer};
    use crate::i18n::tr;
    use crate::phone_cut::Signal;
    use phone_camera::candidates::STUN_SERVERS;
    use phone_camera::pairing::{CONTROL_PORT, FIND_PORT, Finder, derive, other_app_password};
    use phone_camera::street::{STREET_PORT, Street, StreetSettings};
    use std::net::ToSocketAddrs;
    use phone_camera::playout::Clock;
    use phone_camera::receiver::{Event, Passwords, Receiver};
    use phone_camera::ts::Unit;
    use platform::decode::{AudioDecoder, VideoDecoder};
    use std::collections::VecDeque;
    use std::net::Ipv4Addr;
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    use std::time::Duration;

    /// Lo que espera SRT para recuperar paquetes perdidos, en la red de casa.
    const LATENCY: Duration = Duration::from_millis(250);
    /// Lo que sobra entre que llega lo que más tarda y el momento de usarlo.
    const MARGIN: Duration = Duration::from_millis(60);
    /// El mezclador guarda un cuarto de segundo: el sonido se le da a su hora.
    const SOUND_AHEAD: Duration = Duration::from_millis(90);
    /// Unos segundos de vídeo y sonido sin atender.
    const QUEUED: usize = 400;

    pub fn run(phone: &Phone, slot: Arc<FrameSlot>, turn: u64, stop: &AtomicBool) {
        let Some(link) = phone.link.lock().clone() else { return };
        let (tx, rx) = sync_channel(QUEUED);
        let home = if cfg!(test) { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        let passwords = Passwords { ours: derive(&link.key, "video"), others: other_app_password(&link.key) };
        let _receiver = loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let tx = tx.clone();
            let sink = Box::new(move |event| drop(tx.try_send(event)));
            match Receiver::start((home, link.port).into(), passwords.clone(), LATENCY, sink) {
                Ok(receiver) => break receiver,
                Err(e) => {
                    // Al volver a abrir, la anterior puede tardar un momento en cerrarse.
                    if *phone.status.lock() != Status::PortBusy {
                        log::info!("El puerto {} para el celular no está libre: {e}", link.port);
                    }
                    std::thread::sleep(Duration::from_millis(300));
                    phone.set_status(turn, Status::PortBusy);
                }
            }
        };
        phone.set_status(turn, Status::Waiting);
        // Sin él, el teléfono sólo prueba con la dirección del código.
        let _finder = Finder::start((home, FIND_PORT).into(), &link.key, link.port, phone.seen_live.clone())
            .inspect_err(|e| log::warn!("El celular no podrá buscar este equipo: {e}"));
        // Por internet: en pruebas sólo con un servicio de encuentro de mentira.
        let meet_url = std::env::var("NEXARA_MEET_URL").ok().or_else(|| (!cfg!(test)).then(|| MEET_URL.to_string()));
        let _street = meet_url.map(|meet_url| {
            let stun: phone_camera::street::Stun =
                Arc::new(|| STUN_SERVERS.iter().filter_map(|s| s.to_socket_addrs().ok()?.find(|a| a.is_ipv4())).collect());
            Street::start(StreetSettings {
                meet_url,
                key: link.key.clone(),
                bind: home.into(),
                port: if home.is_loopback() { 0 } else { STREET_PORT },
                video: (Ipv4Addr::LOCALHOST, link.port).into(),
                control: (Ipv4Addr::LOCALHOST, CONTROL_PORT).into(),
                stun,
                router: !home.is_loopback(),
                open_video: Some(link.port),
            })
        });
        let mut player = match Player::new(phone, slot, turn) {
            Ok(player) => player,
            Err(e) => {
                log::error!("No se puede ver el celular: {e}");
                return;
            }
        };
        while !stop.load(Ordering::Relaxed) {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(event) => player.event(event, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            player.cover(Instant::now());
            player.sound(Instant::now());
            if let Some(street) = &_street {
                phone.set_online(street.online());
                phone.set_public(street.public());
            }
        }
        phone.audio.clear();
        phone.set_online(false);
        phone.set_public(None);
    }

    /// «Ya vuelvo», en un recuadro de ese tamaño.
    pub fn be_right_back((width, height): (u32, u32)) -> Option<PixelBuffer> {
        const BACK: [u8; 4] = [0x20, 0x18, 0x14, 0xFF];
        let font = platform::text::Font { family: "Segoe UI".into(), weight: 700, size: width.min(height) as f32 * 0.12 };
        let text = platform::text::render(tr("Ya vuelvo", "Be right back"), &font, 0xFFFFFF, None)
            .inspect_err(|e| log::warn!("No se pudo dibujar «Ya vuelvo»: {e}"))
            .ok()?;
        let pool = BufferPool::new(width, height, platform::cv::formats::kCVPixelFormatType_32BGRA, ColorMatrix::Bt709)?;
        let mut image = pool.next_mut()?;
        {
            let mut lock = image.lock()?;
            let plane = lock.plane_mut(0)?;
            let (tw, th) = (text.width as usize, text.height as usize);
            let (left, top) = ((width as usize).saturating_sub(tw) / 2, (height as usize).saturating_sub(th) / 2);
            for (y, row) in plane.data.chunks_exact_mut(plane.stride).take(height as usize).enumerate() {
                for (x, pixel) in row[..width as usize * 4].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    *pixel = BACK;
                    if (left..left + tw).contains(&x) && (top..top + th).contains(&y) {
                        let at = ((y - top) * tw + x - left) * 4;
                        let ink = &text.data[at..at + 4];
                        let rest = 255 - u32::from(ink[3]);
                        for i in 0..3 {
                            pixel[i] = (u32::from(ink[i]) + u32::from(BACK[i]) * rest / 255).min(255) as u8;
                        }
                    }
                }
            }
        }
        Some(image.into_shared())
    }

    pub struct Player<'a> {
        phone: &'a Phone,
        turn: u64,
        slot: Arc<FrameSlot>,
        clock: Clock,
        video: VideoDecoder,
        audio: AudioDecoder,
        /// Sonido que aún no toca.
        waiting: VecDeque<(Instant, u32, Vec<f32>)>,
        /// Ya se avisó de un error, hasta que vuelva a ir bien.
        failing: bool,
        signal: Signal,
        /// En la fuente está puesto «Ya vuelvo».
        covered: bool,
        /// El tamaño de su imagen, para que «Ya vuelvo» ocupe lo mismo.
        size: (u32, u32),
    }

    impl<'a> Player<'a> {
        pub fn new(phone: &'a Phone, slot: Arc<FrameSlot>, turn: u64) -> Result<Self, platform::mf::Error> {
            Ok(Self {
                phone,
                turn,
                slot,
                clock: Clock::new(MARGIN),
                video: VideoDecoder::new(true)?,
                audio: AudioDecoder::new()?,
                waiting: VecDeque::new(),
                failing: false,
                signal: Signal::default(),
                covered: false,
                size: (1280, 720),
            })
        }

        pub fn event(&mut self, event: Event, now: Instant) {
            match event {
                Event::Connected(from) => {
                    let route = Route::of(from);
                    log::info!("Celular conectado ({route:?})");
                    *self.phone.route.lock() = route;
                    self.clock = Clock::new(MARGIN);
                    self.waiting.clear();
                    self.phone.set_status(self.turn, Status::Connected { since: now });
                }
                Event::Lost => {
                    log::info!("Se perdió la señal del celular");
                    self.phone.set_status(self.turn, Status::Lost { since: now });
                }
                Event::Left => {
                    log::info!("El celular se desconectó");
                    self.phone.set_status(self.turn, Status::Left { since: now });
                }
                Event::Unit(Unit::Video { pts, data }) => {
                    let decoded = self.video.decode(&data, pts);
                    self.note(&decoded);
                    for (pts, frame) in decoded.unwrap_or_default() {
                        self.size = (frame.width() as u32, frame.height() as u32);
                        if !self.covered {
                            self.slot.schedule(self.clock.at(pts, now), frame);
                        }
                        self.phone.set_image(self.turn, now);
                    }
                }
                Event::Unit(Unit::Audio { pts, data }) => {
                    let decoded = self.audio.decode(&data, pts);
                    self.note(&decoded);
                    for (pts, rate, samples) in decoded.unwrap_or_default() {
                        let at = self.clock.at(pts, now);
                        // Tras recuperar un retraso, lo nuevo toca antes que lo que esperaba.
                        while self.waiting.back().is_some_and(|(later, ..)| *later >= at) {
                            self.waiting.pop_back();
                        }
                        self.waiting.push_back((at, rate, samples));
                    }
                }
            }
        }

        /// Sin señal, tapa la última imagen con «Ya vuelvo»; con ella otra vez
        /// seguida, la quita.
        pub fn cover(&mut self, now: Instant) {
            let gone = self.signal.step(now, self.phone.last_image()) || self.phone.be_right_back();
            if gone && !self.covered {
                // Programada: quita de la cola lo que aún no se había visto.
                if let Some(image) = be_right_back(self.size) {
                    self.slot.schedule(now, image);
                }
            }
            self.covered = gone;
        }

        /// Da al mezclador el sonido que ya toca.
        pub fn sound(&mut self, now: Instant) {
            while self.waiting.front().is_some_and(|(at, ..)| *at <= now + SOUND_AHEAD) {
                let Some((at, rate, samples)) = self.waiting.pop_front() else { return };
                if self.covered {
                    continue;
                }
                if rate == SAMPLE_RATE {
                    self.phone.audio.push_interleaved(&samples, 2, Some(at));
                } else {
                    let pairs = samples.as_chunks::<2>().0;
                    self.phone.audio.push_resampled(pairs.len(), rate, Some(at), |i| pairs[i]);
                }
            }
        }

        fn note<T>(&mut self, result: &Result<T, platform::mf::Error>) {
            if let Err(e) = result
                && !self.failing
            {
                log::warn!("No se entiende lo que manda el celular: {e}");
            }
            self.failing = result.is_err();
        }
    }

}

#[cfg(all(test, windows))]
mod tests {
    use super::live::Player;
    use super::*;
    use crate::config::{Config, Scene, Source, SourceKind};
    use crate::engine::Engine;
    use phone_camera::receiver::Event;
    use phone_camera::ts::Unit;
    use platform::mf::{AacTransform, VideoEncoder, VideoSettings};
    use std::time::Duration;

    fn scenes() -> Config {
        let mut cfg = Config::default();
        (cfg.audio.mic_enabled, cfg.audio.system_enabled) = (false, false);
        let mut with = Scene::new("Con");
        with.sources = vec![Source::new("Celular", SourceKind::Phone, (1920, 1080))];
        let mut without = Scene::new("Sin");
        without.sources = vec![Source::new("Fondo", SourceKind::Color { rgb: 0 }, (1920, 1080))];
        (cfg.active_scene, cfg.scenes) = (with.id, vec![with, without]);
        cfg
    }

    #[test]
    fn the_phone_source_is_saved_and_read() {
        let text = serde_json::to_string(&SourceKind::Phone).unwrap();
        assert_eq!(serde_json::from_str::<SourceKind>(&text).unwrap(), SourceKind::Phone);
    }

    #[test]
    fn sound_only_on_air() {
        let mut cfg = scenes();
        let (engine, _preview) = Engine::new(&cfg);
        let phone = engine.phone().clone();
        assert!(phone.audible());
        engine.set_scene(&cfg.scenes[1]);
        assert!(!phone.audible(), "en la otra escena no suena");
        assert!(phone.wanted(), "pero sigue esperándolo");
        engine.set_scene(&cfg.scenes[0]);
        assert!(phone.audible());
        phone.set_sound(1.0, true);
        assert!(!phone.audible());
        phone.set_sound(1.0, false);
        cfg.scenes[0].sources[0].visible = false;
        engine.set_scene(&cfg.scenes[0]);
        assert!(!phone.audible(), "oculto no suena");
        engine.shutdown();
    }

    #[test]
    fn a_phone_through_the_bridge_is_direct() {
        assert_eq!(Route::of("127.0.0.1:5000".parse().unwrap()), Route::Direct);
        assert_eq!(Route::of("192.168.1.20:5000".parse().unwrap()), Route::Local);
        assert_eq!(Phone::default().route(), Route::Local);
    }

    #[test]
    fn the_phone_keeps_waiting_while_it_is_in_some_scene() {
        let mut cfg = scenes();
        let (engine, _preview) = Engine::new(&cfg);
        let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        engine.set_phone_link(Some(LinkSettings { port, key: "una clave de prueba".into() }));
        let busy = || std::net::UdpSocket::bind(("127.0.0.1", port)).is_err();
        let wait = |want: bool, what: &str| {
            let end = Instant::now() + Duration::from_secs(5);
            while busy() != want {
                assert!(Instant::now() < end, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait(true, "lo espera");
        engine.set_scene(&cfg.scenes[1]);
        std::thread::sleep(Duration::from_millis(400));
        assert!(busy(), "cambiar de escena no lo desconecta");
        cfg.scenes.remove(0);
        engine.set_scenes(&cfg.scenes);
        engine.set_scene(&cfg.scenes[0]);
        wait(false, "sin la fuente, deja el puerto libre");
        engine.shutdown();
    }

    #[test]
    fn image_and_sound_come_out_on_time() {
        let (phone, slot) = (Phone::default(), Arc::new(FrameSlot::default()));
        phone.set_on_air(true);
        let mut player = Player::new(&phone, slot.clone(), phone.take_turn()).unwrap();
        let settings = VideoSettings {
            hevc: false, hardware: false, width: 640, height: 360, fps: 30, bitrate_bps: 1_000_000, gop: 30,
            profile: 100, cbr: true, quality: None, low_latency: true,
        };
        let mut encoder = VideoEncoder::new(&settings).unwrap();
        let pool = crate::engine::sys::BufferPool::new(
            640, 360, platform::cv::formats::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, crate::engine::sys::ColorMatrix::Bt709,
        ).unwrap();
        let data = encoder.encode(&pool.next().unwrap(), 0, 333_333, true).unwrap().remove(0).data;
        let mut aac = AacTransform::new(48_000, 2, 128_000).unwrap();
        let sound: Vec<u8> = (0..6)
            .flat_map(|_| aac.encode(&[3000; 2048]).unwrap())
            .flat_map(|unit| {
                let len = unit.data.len() + 7;
                let head = [0xFF, 0xF1, 0x4C, 0x80 | (len >> 11) as u8, (len >> 3) as u8, (len << 5) as u8 | 0x1F, 0xFC];
                [&head[..], &unit.data].concat()
            })
            .collect();
        let now = Instant::now();
        player.event(Event::Connected(([127, 0, 0, 1], 1).into()), now);
        assert_eq!(phone.status(), Status::Connected { since: now });
        player.event(Event::Unit(Unit::Video { pts: 9000, data }), now);
        player.event(Event::Unit(Unit::Audio { pts: 9000, data: sound }), now);
        assert_eq!(phone.last_image(), Some(now));
        slot.present_through(now + Duration::from_millis(50));
        assert!(slot.get().is_none(), "aún no toca");
        slot.present_through(now + Duration::from_millis(61));
        assert_eq!(slot.get().unwrap().width(), 640);
        assert!(!phone.audio.is_live());
        player.sound(now);
        assert!(phone.audio.is_live());
        player.event(Event::Lost, now);
        assert_eq!(phone.status(), Status::Lost { since: now });
        assert!(slot.get().is_some(), "se queda la última imagen");
        let later = |ms| now + Duration::from_millis(ms);
        player.cover(later(2900));
        slot.present_through(later(2900));
        assert!(slot.get().unwrap().is_planar());
        player.cover(later(3000));
        slot.present_through(later(3000));
        let cover = slot.get().unwrap();
        assert!(!cover.is_planar(), "«Ya vuelvo»");
        assert_eq!((cover.width(), cover.height()), (640, 360));
        let lock = cover.lock_read().unwrap();
        let plane = lock.plane(0).unwrap();
        assert_eq!(plane.row(0, 4), [0x20, 0x18, 0x14, 0xFF]);
        let white = (100..260).flat_map(|y| plane.row(y, 640 * 4).to_vec()).filter(|b| *b > 240).count();
        assert!(white > 3000, "se lee el texto: {white}");
    }

    #[test]
    fn be_right_back_from_the_phone_covers_at_once() {
        let (phone, slot) = (Phone::default(), Arc::new(FrameSlot::default()));
        let mut player = Player::new(&phone, slot.clone(), phone.take_turn()).unwrap();
        let settings = VideoSettings {
            hevc: false, hardware: false, width: 640, height: 360, fps: 30, bitrate_bps: 1_000_000, gop: 30,
            profile: 100, cbr: true, quality: None, low_latency: true,
        };
        let mut encoder = VideoEncoder::new(&settings).unwrap();
        let pool = crate::engine::sys::BufferPool::new(
            640, 360, platform::cv::formats::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, crate::engine::sys::ColorMatrix::Bt709,
        ).unwrap();
        let data = encoder.encode(&pool.next().unwrap(), 0, 333_333, true).unwrap().remove(0).data;
        let now = Instant::now();
        let later = |ms| now + Duration::from_millis(ms);
        player.event(Event::Connected(([127, 0, 0, 1], 1).into()), now);
        player.event(Event::Unit(Unit::Video { pts: 9000, data }), now);
        player.cover(later(100));
        slot.present_through(later(100));
        assert!(slot.get().unwrap().is_planar(), "la imagen del celular");
        phone.set_be_right_back(true);
        assert!(phone.be_right_back());
        player.event(Event::Unit(Unit::Video { pts: 12000, data: Vec::new() }), later(150));
        player.cover(later(200));
        slot.present_through(later(200));
        assert!(!slot.get().unwrap().is_planar(), "«Ya vuelvo» enseguida, aunque llegue imagen");
        phone.set_be_right_back(false);
        player.cover(later(300));
        assert!(!phone.be_right_back());
    }

    #[test]
    fn turning_the_phone_turns_the_image() {
        use crate::engine::sys::{BufferPool, ColorMatrix};
        let (phone, slot) = (Phone::default(), Arc::new(FrameSlot::default()));
        let mut player = Player::new(&phone, slot.clone(), phone.take_turn()).unwrap();
        let now = Instant::now();
        for (turn, (width, height)) in [(1920, 1080), (1080, 1920), (1280, 720), (720, 1280), (1920, 1080)].into_iter().enumerate() {
            let settings = VideoSettings {
                hevc: false, hardware: false, width, height, fps: 30, bitrate_bps: 2_000_000, gop: 30,
                profile: 100, cbr: true, quality: None, low_latency: true,
            };
            let mut encoder = VideoEncoder::new(&settings).unwrap();
            let nv12 = platform::cv::formats::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
            let pool = BufferPool::new(width, height, nv12, ColorMatrix::Bt709).unwrap();
            let at = now + Duration::from_secs(10 * turn as u64);
            player.event(Event::Connected(([127, 0, 0, 1], 1).into()), at);
            for i in 0..10u32 {
                let time = at + Duration::from_millis(33) * i;
                for unit in encoder.encode(&pool.next().unwrap(), i64::from(i) * 333_333, 333_333, i == 0).unwrap() {
                    player.event(Event::Unit(Unit::Video { pts: 9000 + u64::from(i) * 3000, data: unit.data }), time);
                }
            }
            slot.present_through(at + Duration::from_secs(1));
            let image = slot.get().unwrap();
            assert_eq!((image.width() as u32, image.height() as u32), (width, height), "vuelta {turn}");
            player.event(Event::Left, at + Duration::from_secs(1));
        }
    }

    #[test]
    fn the_one_being_closed_no_longer_writes() {
        let (phone, slot) = (Phone::default(), Arc::new(FrameSlot::default()));
        let old = phone.take_turn();
        let mut player = Player::new(&phone, slot, old).unwrap();
        phone.set_image(old, Instant::now());
        assert!(phone.last_image().is_some());
        // Se desvincula: entra otro y el viejo aún tiene algo a medias.
        let new = phone.take_turn();
        assert!(phone.last_image().is_none());
        phone.set_image(old, Instant::now());
        player.event(Event::Lost, Instant::now());
        assert!(phone.last_image().is_none());
        assert_eq!(phone.status(), Status::Waiting);
        phone.set_image(new, Instant::now());
        assert!(phone.last_image().is_some());
    }

    #[test]
    fn the_phone_sound_can_be_cleaned() {
        let phone = Phone::default();
        phone.set_clean(true);
        assert!(phone.audio.cleaned());
        phone.set_clean(false);
        assert!(!phone.audio.cleaned());
    }

    #[test]
    fn a_short_goodbye_covers_nothing() {
        let (phone, slot) = (Phone::default(), Arc::new(FrameSlot::default()));
        let mut player = Player::new(&phone, slot.clone(), phone.take_turn()).unwrap();
        let now = Instant::now();
        let later = |ms| now + Duration::from_millis(ms);
        player.cover(later(9000));
        slot.present_through(later(9000));
        assert!(slot.get().is_none(), "sin haber dado imagen, no tapa nada");
        // Cambiar de tamaño es irse y volver.
        phone.pretend_image(now);
        player.event(Event::Left, now);
        assert_eq!(phone.status(), Status::Left { since: now });
        player.cover(later(2500));
        slot.present_through(later(2500));
        assert!(slot.get().is_none());
        player.cover(later(3000));
        slot.present_through(later(3000));
        assert!(slot.get().is_some());
    }
}
