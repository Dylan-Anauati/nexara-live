//! En la calle: el PC espera en el servicio de encuentro y, cuando llega el celular,
//! le da sus direcciones, abre el camino directo y lo une al receptor y al mando.

use std::net::{IpAddr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::bridge::{Bridge, Local};
use crate::candidates::{gather, RouterPort};
use crate::meet::{now_ms, Card, Meet, Who};
use crate::path::punch;

/// El puerto UDP del PC para la calle: fijo, para que el router lo tenga abierto siempre igual.
pub const STREET_PORT: u16 = 4550;
/// Lo que se intenta abrir camino tras recibir la tarjeta del celular.
const PUNCH: Duration = Duration::from_secs(8);

pub struct StreetSettings {
    pub meet_url: String,
    pub key: String,
    /// Dónde escuchar: todas en el programa; sólo 127.0.0.1 en pruebas.
    pub bind: IpAddr,
    pub port: u16,
    /// El receptor SRT y el mando de este equipo.
    pub video: SocketAddr,
    pub control: SocketAddr,
    pub stun: Vec<SocketAddr>,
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
}

/// Espera al celular por internet mientras exista.
pub struct Street {
    _meet: Meet,
    inner: Arc<Mutex<Inner>>,
}

impl Street {
    pub fn start(settings: StreetSettings) -> Street {
        let inner = Arc::new(Mutex::new(Inner::default()));
        if settings.router && !settings.bind.is_loopback() {
            let (inner, port, video) = (inner.clone(), settings.port, settings.open_video);
            let _ = std::thread::Builder::new().name("nexara-router".into()).spawn(move || {
                let opened = RouterPort::open(port);
                if opened.is_some() {
                    log::info!("El router abrió el puerto {port} para el celular");
                }
                let video = video.filter(|_| opened.is_some()).and_then(RouterPort::open);
                let mut inner = inner.lock().unwrap_or_else(|e| e.into_inner());
                (inner.router, inner.video_router) = (opened, video);
            });
        }
        let (key, url) = (settings.key.clone(), settings.meet_url.clone());
        let state = inner.clone();
        let answer = Box::new(move |phone: Card| connect(&settings, &state, phone));
        let meet = Meet::start(&url, &key, answer);
        Street { _meet: meet, inner }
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

/// Contesta a la tarjeta del celular con la del PC y se pone a abrir camino.
fn connect(settings: &StreetSettings, state: &Arc<Mutex<Inner>>, phone: Card) -> Option<Card> {
    // El camino anterior suelta el puerto.
    state.lock().unwrap_or_else(|e| e.into_inner()).bridge = None;
    let v4 = bind(SocketAddr::new(settings.bind, settings.port))?;
    let v6 = if settings.bind.is_unspecified() { bind(SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), settings.port)) } else { None };
    let mut addrs = gather(&v4, v6.as_deref(), &settings.stun);
    let port = v4.local_addr().ok()?.port();
    if settings.bind.is_loopback() {
        addrs.insert(0, SocketAddr::new(settings.bind, port));
    }
    if let Some(public) = state.lock().unwrap_or_else(|e| e.into_inner()).router.as_ref().map(|r| r.public()) {
        if !addrs.contains(&public) {
            addrs.push(public);
        }
    }
    let mut session = [0u8; 8];
    getrandom::fill(&mut session).ok()?;
    let mine = Card { who: Who::Pc, at_ms: now_ms(), session, addrs };
    let sockets: Vec<_> = std::iter::once(v4).chain(v6).collect();
    let (key, theirs, state, video, control) = (settings.key.clone(), phone.addrs, state.clone(), settings.video, settings.control);
    let spawned = std::thread::Builder::new().name("nexara-camino".into()).spawn(move || {
        let Some(chosen) = punch(&sockets, &key, &theirs, Instant::now() + PUNCH) else {
            log::info!("No se abrió camino directo con el celular");
            return;
        };
        log::info!("Camino directo con el celular ({} ms)", chosen.rtt.as_millis());
        match Bridge::start(chosen, &key, Local::To(video), Local::To(control)) {
            Ok(bridge) => state.lock().unwrap_or_else(|e| e.into_inner()).bridge = Some(bridge),
            Err(e) => log::warn!("No se pudo unir el camino del celular: {e}"),
        }
    });
    spawned.ok()?;
    Some(mine)
}

/// Abre el puerto; si el camino anterior aún lo tiene, espera un poco.
fn bind(at: SocketAddr) -> Option<Arc<UdpSocket>> {
    for _ in 0..10 {
        if let Ok(s) = UdpSocket::bind(at) {
            return Some(Arc::new(s));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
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
            stun: vec![],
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
}
