//! En la calle: el PC espera en el servicio de encuentro y, cuando llega el celular,
//! le da sus direcciones, abre el camino directo y lo une al receptor y al mando.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::bridge::{Bridge, Local};
use crate::candidates::{gather, RouterPort};
use crate::meet::{now_ms, Card, Meet, Who};
use crate::path::follow;

/// El puerto UDP del PC para la calle: fijo, para que el router lo tenga abierto siempre igual.
pub const STREET_PORT: u16 = 4550;
/// Lo que se intenta abrir camino tras recibir la tarjeta del celular.
const PUNCH: Duration = Duration::from_secs(8);
/// Una tarjeta vale 1 minuto: durante ese tiempo, la misma otra vez no se contesta.
const CARD_LIFE: Duration = Duration::from_secs(60);
/// Cada cuánto se alarga el permiso del router, y cada cuánto se vuelve a pedir si no lo dio.
const RENEW: Duration = Duration::from_secs(50 * 60);
const RETRY_ROUTER: Duration = Duration::from_secs(5 * 60);

/// Los servidores STUN, buscados en cada tarjeta: si al arrancar no había red, luego sí.
pub type Stun = Arc<dyn Fn() -> Vec<SocketAddr> + Send + Sync>;

pub struct StreetSettings {
    pub meet_url: String,
    pub key: String,
    /// Dónde escuchar: todas en el programa; sólo 127.0.0.1 en pruebas.
    pub bind: IpAddr,
    pub port: u16,
    /// El receptor SRT y el mando de este equipo.
    pub video: SocketAddr,
    pub control: SocketAddr,
    pub stun: Stun,
    /// Pedir al router que abra el puerto (UPnP).
    pub router: bool,
    /// Y también éste, para que otras apps (Moblin, IRL Pro) lleguen por SRT.
    pub open_video: Option<u16>,
}

#[derive(Default)]
struct Inner {
    bridge: Option<Bridge>,
    router: Option<RouterPort>,
    video_router: Option<RouterPort>,
    /// Las sesiones de tarjetas ya contestadas, con cuándo.
    cards: VecDeque<([u8; 8], Instant)>,
}

/// Espera al celular por internet mientras exista.
pub struct Street {
    _meet: Meet,
    inner: Arc<Mutex<Inner>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Street {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Street {
    pub fn start(settings: StreetSettings) -> Street {
        let inner = Arc::new(Mutex::new(Inner::default()));
        let stop = Arc::new(AtomicBool::new(false));
        if settings.router && !settings.bind.is_loopback() {
            let (inner, port, video, stop) = (inner.clone(), settings.port, settings.open_video, stop.clone());
            let _ = std::thread::Builder::new().name("nexara-router".into()).spawn(move || keep_router(&inner, port, video, &stop));
        }
        let (key, url) = (settings.key.clone(), settings.meet_url.clone());
        let state = inner.clone();
        let answer = Box::new(move |phone: Card| connect(&settings, &state, phone));
        let meet = Meet::start(&url, &key, answer);
        Street { _meet: meet, inner, stop }
    }

    /// Hay camino directo con el celular y no se ha perdido.
    pub fn connected(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).bridge.as_ref().is_some_and(|b| !b.lost())
    }

    /// Por dónde llegan desde internet otras apps (Moblin, IRL Pro), si el router abrió su puerto.
    pub fn public(&self) -> Option<SocketAddr> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).video_router.as_ref().map(|r| r.public())
    }

    /// Esperando en el servicio de encuentro.
    pub fn online(&self) -> bool {
        self._meet.online()
    }
}

/// Abre el puerto del router, lo alarga antes de que venza y lo vuelve a pedir si no lo dio.
fn keep_router(inner: &Arc<Mutex<Inner>>, port: u16, video: Option<u16>, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        let has = inner.lock().unwrap_or_else(|e| e.into_inner()).router.is_some();
        let wait = if has {
            let renewed = {
                let inner = inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.router.as_ref().is_some_and(RouterPort::renew) && inner.video_router.as_ref().is_none_or(RouterPort::renew)
            };
            if !renewed {
                log::info!("El router no alargó el puerto del celular: se vuelve a pedir");
                let mut inner = inner.lock().unwrap_or_else(|e| e.into_inner());
                (inner.router, inner.video_router) = (None, None);
                RETRY_ROUTER
            } else {
                RENEW
            }
        } else {
            let opened = RouterPort::open(port);
            if opened.is_some() {
                log::info!("El router abrió el puerto {port} para el celular");
            }
            let video = video.filter(|_| opened.is_some()).and_then(RouterPort::open);
            let got = opened.is_some();
            let mut inner = inner.lock().unwrap_or_else(|e| e.into_inner());
            (inner.router, inner.video_router) = (opened, video);
            if got { RENEW } else { RETRY_ROUTER }
        };
        let until = Instant::now() + wait;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// Contesta a la tarjeta del celular con la del PC y se pone a abrir camino.
/// El camino de antes sigue hasta que el nuevo esté abierto.
fn connect(settings: &StreetSettings, state: &Arc<Mutex<Inner>>, phone: Card) -> Option<Card> {
    {
        // La misma tarjeta otra vez (copiada o repetida) no se contesta ni corta nada.
        let mut inner = state.lock().unwrap_or_else(|e| e.into_inner());
        inner.cards.retain(|(_, at)| at.elapsed() < CARD_LIFE);
        if inner.cards.iter().any(|(s, _)| *s == phone.session) {
            return None;
        }
        inner.cards.push_back((phone.session, Instant::now()));
    }
    // Si el camino de antes tiene el puerto fijo, éste va por otro cualquiera.
    let v4 = bind(SocketAddr::new(settings.bind, settings.port))?;
    let v6 = if settings.bind.is_unspecified() { bind(SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), settings.port)) } else { None };
    let mut addrs = gather(&v4, v6.as_deref(), &(settings.stun)());
    let port = v4.local_addr().ok()?.port();
    if settings.bind.is_loopback() {
        addrs.insert(0, SocketAddr::new(settings.bind, port));
    }
    if port == settings.port {
        if let Some(public) = state.lock().unwrap_or_else(|e| e.into_inner()).router.as_ref().map(|r| r.public()) {
            if !addrs.contains(&public) {
                addrs.push(public);
            }
        }
    }
    let mut session = [0u8; 8];
    getrandom::fill(&mut session).ok()?;
    let mine = Card { who: Who::Pc, at_ms: now_ms(), session, addrs };
    let sockets: Vec<_> = std::iter::once(v4).chain(v6).collect();
    let (key, theirs, state, video, control) = (settings.key.clone(), phone.addrs, state.clone(), settings.video, settings.control);
    let spawned = std::thread::Builder::new().name("nexara-camino".into()).spawn(move || {
        // El celular elige el camino; el PC lo sigue.
        let Some(chosen) = follow(&sockets, &key, &theirs, Instant::now() + PUNCH) else {
            log::info!("No se abrió camino directo con el celular");
            return;
        };
        log::info!("Camino directo con el celular ({} ms)", chosen.rtt.as_millis());
        match Bridge::start(chosen, &key, Local::To(video), Local::To(control)) {
            Ok(bridge) => {
                let old = state.lock().unwrap_or_else(|e| e.into_inner()).bridge.replace(bridge);
                // Fuera del candado: soltarlo espera a sus hilos.
                drop(old);
            }
            Err(e) => log::warn!("No se pudo unir el camino del celular: {e}"),
        }
    });
    spawned.ok()?;
    Some(mine)
}

/// Abre el puerto; si lo tiene el camino de antes, otro cualquiera.
fn bind(at: SocketAddr) -> Option<Arc<UdpSocket>> {
    UdpSocket::bind(at).or_else(|_| UdpSocket::bind(SocketAddr::new(at.ip(), 0))).ok().map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meet::tests::fake_service;
    use crate::meet::{now_ms, Card, Who};
    use crate::path::punch;
    use crate::bridge::{Bridge, Local};
    use crate::receiver::tests::{frames, listen, Caller, KEY as SRT_KEY};
    use crate::ts::tests::Muxer;
    use base64::Engine as _;
    use std::net::{Ipv4Addr, UdpSocket};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    const KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn a_phone_card_opens_a_path_to_the_receiver() {
        let (r, rx) = listen(120);
        let phone = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let card = Card { who: Who::Phone, at_ms: now_ms(), session: [3; 8], addrs: vec![phone.local_addr().unwrap()] };
        let (tx, back) = mpsc::channel();
        let url = fake_service(vec![card.seal(KEY)], tx, 9);
        let street = Street::start(StreetSettings {
            meet_url: url,
            key: KEY.into(),
            bind: Ipv4Addr::LOCALHOST.into(),
            port: 0,
            video: (Ipv4Addr::LOCALHOST, r.port()).into(),
            control: "127.0.0.1:9".parse().unwrap(),
            stun: Arc::new(Vec::new),
            router: false,
            open_video: None,
        });
        assert!(!street.connected());
        let _ = back.recv_timeout(Duration::from_secs(5)).unwrap();
        let reply: serde_json::Value = serde_json::from_str(&back.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
        let sealed = base64::engine::general_purpose::STANDARD.decode(reply["pc"].as_str().unwrap()).unwrap();
        let pc = Card::open(KEY, &sealed, Who::Pc, now_ms()).expect("la tarjeta del PC");
        let chosen = punch(&[phone], KEY, &pc.addrs, Instant::now() + Duration::from_secs(4)).expect("camino abierto");
        let bridge = Bridge::start(chosen, KEY, Local::Learn, Local::Learn).unwrap();
        let mut c = Caller::call(bridge.video_port(), SRT_KEY, 0).expect("SRT por el camino");
        c.stream(&mut Muxer::default(), 30);
        c.pump(Duration::from_millis(300), None);
        assert_eq!(frames(&rx), (0..29).collect::<Vec<u8>>());
        assert!(street.connected());
    }

    fn settings(url: String, video: u16, stun: Stun) -> StreetSettings {
        StreetSettings {
            meet_url: url,
            key: KEY.into(),
            bind: Ipv4Addr::LOCALHOST.into(),
            port: 0,
            video: (Ipv4Addr::LOCALHOST, video).into(),
            control: "127.0.0.1:9".parse().unwrap(),
            stun,
            router: false,
            open_video: None,
        }
    }

    #[test]
    fn a_repeated_card_keeps_the_live_path() {
        let (r, rx) = listen(120);
        let phone = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let card = Card { who: Who::Phone, at_ms: now_ms(), session: [4; 8], addrs: vec![phone.local_addr().unwrap()] };
        let (tx, back) = mpsc::channel();
        // La misma tarjeta dos veces: copiada, o repetida por la red.
        let url = fake_service(vec![card.seal(KEY), card.seal(KEY)], tx, 9);
        let street = Street::start(settings(url, r.port(), Arc::new(Vec::new)));
        let _ = back.recv_timeout(Duration::from_secs(5)).unwrap();
        let reply: serde_json::Value = serde_json::from_str(&back.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
        let sealed = base64::engine::general_purpose::STANDARD.decode(reply["pc"].as_str().unwrap()).unwrap();
        let pc = Card::open(KEY, &sealed, Who::Pc, now_ms()).unwrap();
        let chosen = punch(&[phone], KEY, &pc.addrs, Instant::now() + Duration::from_secs(4)).expect("camino abierto");
        let bridge = Bridge::start(chosen, KEY, Local::Learn, Local::Learn).unwrap();
        assert!(back.recv_timeout(Duration::from_millis(1500)).is_err(), "a la tarjeta repetida no se contesta");
        let mut c = Caller::call(bridge.video_port(), SRT_KEY, 0).expect("SRT por el camino");
        c.stream(&mut Muxer::default(), 30);
        c.pump(Duration::from_millis(300), None);
        assert_eq!(frames(&rx), (0..29).collect::<Vec<u8>>(), "el camino de antes sigue");
        assert!(street.connected());
    }

    #[test]
    fn stun_is_asked_on_each_card() {
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let stun: Stun = Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Vec::new()
        });
        let now = now_ms();
        let cards = (1..=2).map(|s| Card { who: Who::Phone, at_ms: now, session: [s; 8], addrs: vec!["127.0.0.1:9".parse().unwrap()] }.seal(KEY)).collect();
        let (tx, back) = mpsc::channel();
        let url = fake_service(cards, tx, 9);
        let _street = Street::start(settings(url, 9, stun));
        let answers = (0..3).filter_map(|_| back.recv_timeout(Duration::from_secs(5)).ok()).filter(|m| !m.starts_with("conectado")).count();
        assert_eq!(answers, 2);
        // Si al arrancar no había red, en la siguiente tarjeta se vuelve a preguntar.
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    /// De punta a punta con el servicio de verdad: `NEXARA_E2E_MEET=http://127.0.0.1:8799`.
    /// Espera al celular (la prueba `EndToEndTest` de Android) hasta 90 s.
    #[test]
    #[ignore]
    fn e2e_the_pc_waits() {
        let url = std::env::var("NEXARA_E2E_MEET").expect("NEXARA_E2E_MEET");
        let street = Street::start(settings(url, 9, Arc::new(Vec::new)));
        let start = Instant::now();
        while !street.online() {
            assert!(start.elapsed() < Duration::from_secs(20), "no llega al servicio");
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("E2E: esperando al celular");
        while !street.connected() {
            assert!(start.elapsed() < Duration::from_secs(90), "el celular no llegó");
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("E2E: camino directo con el celular");
        std::thread::sleep(Duration::from_secs(8));
    }
}
