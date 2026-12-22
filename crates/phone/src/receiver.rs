//! Espera al teléfono y recibe por SRT lo que manda. Uno a la vez: si entra otro
//! (o el mismo, que volvió por otra red), sustituye al anterior. Sin la clave
//! nadie pasa del saludo.

use crate::pairing::STREAM;
use crate::ts::{Demuxer, Unit};
use srt_protocol::connection::{Action, DuplexConnection, Input};
use srt_protocol::options::{Passphrase, SocketOptions};
use srt_protocol::packet::{ControlTypes, Packet, ShakeType, SocketId};
use srt_protocol::protocol::pending_connection::{AccessControlResponse, ConnectionResult, listen::Listen};
use srt_protocol::settings::{ConnInitSettings, KeySettings};
use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Sin noticias tanto tiempo, el teléfono se da por perdido. La conexión se
/// guarda un poco más, por si vuelve sola.
const SILENCE: Duration = Duration::from_millis(1500);
/// Los que están saludando a la vez, y cuánto se les espera.
const MAX_GREETING: usize = 8;
const GREETING: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
pub enum Event {
    Connected(SocketAddr),
    Unit(Unit),
    /// Dejó de llegar.
    Lost,
    /// El teléfono se despidió: se desconectó a propósito.
    Left,
}

/// Las contraseñas: la de la app de NEXARA y la de las demás.
#[derive(Clone)]
pub struct Passwords {
    pub ours: String,
    pub others: String,
}

pub type Sink = Box<dyn FnMut(Event) + Send>;

/// Escucha mientras exista.
pub struct Receiver {
    stop: Arc<AtomicBool>,
    address: SocketAddr,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Receiver {
    pub fn start(at: SocketAddr, passwords: Passwords, latency: Duration, sink: Sink) -> io::Result<Self> {
        let socket = UdpSocket::bind(at)?;
        let address = socket.local_addr()?;
        let key = |text: String| Passphrase::try_from(text).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput));
        let keys = [key(passwords.ours)?, key(passwords.others)?];
        let mut options = SocketOptions::default();
        options.encryption.passphrase = Some(keys[0].clone());
        options.receiver.latency = latency;
        let stop = Arc::new(AtomicBool::new(false));
        let mut server = Server {
            socket, settings: options.into(), keys, stop: stop.clone(), sink, greeting: HashMap::new(), phone: None,
        };
        let thread = std::thread::Builder::new().name("nexara-celular-srt".into()).spawn(move || server.run())?;
        Ok(Self { stop, address, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Phone {
    link: DuplexConnection,
    from: SocketAddr,
    demuxer: Demuxer,
    heard: Instant,
    lost: bool,
    left: bool,
}

struct Server {
    socket: UdpSocket,
    settings: ConnInitSettings,
    keys: [Passphrase; 2],
    stop: Arc<AtomicBool>,
    sink: Sink,
    greeting: HashMap<SocketAddr, (Listen, Instant)>,
    phone: Option<Phone>,
}

impl Server {
    fn run(&mut self) {
        let mut data = [0u8; 2048];
        while !self.stop.load(Ordering::Relaxed) {
            // Con el teléfono dentro hay que atender sus plazos: cada 5 ms basta.
            let wait = if self.phone.is_some() { 5 } else { 100 };
            let _ = self.socket.set_read_timeout(Some(Duration::from_millis(wait)));
            // Windows cuenta como error que el otro extremo ya no esté: da igual.
            if let Ok((n, from)) = self.socket.recv_from(&mut data) {
                if let Ok(packet) = Packet::parse(&mut &data[..n], from.is_ipv6()) {
                    self.packet(packet, from);
                }
            }
            self.tend(None);
            let now = Instant::now();
            self.greeting.retain(|_, (_, since)| now.duration_since(*since) < GREETING);
        }
        self.tend_goodbye();
    }

    fn packet(&mut self, packet: Packet, from: SocketAddr) {
        let shake = match &packet {
            Packet::Control(c) if c.dest_sockid == SocketId(0) => match &c.control_type {
                ControlTypes::Handshake(h) => Some(h.shake_type == ShakeType::Induction),
                _ => None,
            },
            _ => None,
        };
        let known = self.phone.as_ref().is_some_and(|p| p.from == from);
        match shake {
            // Un saludo nuevo, o la segunda parte de uno que sigue abierto.
            Some(first) if first || self.greeting.contains_key(&from) || !known => self.greet(packet, from, first),
            _ if known => self.tend(Some((packet, from))),
            _ => {}
        }
    }

    fn greet(&mut self, packet: Packet, from: SocketAddr, first: bool) {
        let now = Instant::now();
        if !self.greeting.contains_key(&from) {
            if !first {
                return;
            }
            if self.greeting.len() >= MAX_GREETING {
                let oldest = self.greeting.iter().min_by_key(|(_, (_, since))| *since).map(|(a, _)| *a);
                oldest.and_then(|a| self.greeting.remove(&a));
            }
            self.greeting.insert(from, (Listen::new(self.settings.copy_randomize(), true), now));
        }
        let Some((listen, _)) = self.greeting.get_mut(&from) else { return };
        let mut result = listen.handle_packet(now, Ok((packet, from)));
        if let ConnectionResult::RequestAccess(asked) = result {
            let ours = asked.stream_id.as_ref().is_some_and(|id| id.as_str() == STREAM);
            let passphrase = self.keys[usize::from(!ours)].clone();
            let key = KeySettings { key_size: asked.key_size, passphrase };
            result = listen.handle_access_control_response(now, AccessControlResponse::Accepted(Some(key)));
        }
        match result {
            ConnectionResult::SendPacket((reply, to)) => self.send(&reply, to),
            ConnectionResult::Reject(reply, why) => {
                log::warn!("Un celular no pudo entrar: {why}");
                self.greeting.remove(&from);
                if let Some((reply, to)) = reply {
                    self.send(&reply, to);
                }
            }
            ConnectionResult::Connected(reply, link) => {
                self.greeting.clear();
                if let Some((reply, to)) = reply {
                    self.send(&reply, to);
                }
                self.phone =
                    Some(Phone { link: DuplexConnection::new(link), from, demuxer: Demuxer::new(), heard: now, lost: false, left: false });
                (self.sink)(Event::Connected(from));
            }
            _ => {}
        }
    }

    /// Entrega el paquete y hace todo lo que la conexión pida.
    fn tend(&mut self, packet: Option<(Packet, SocketAddr)>) {
        let Some(phone) = &mut self.phone else { return };
        let now = Instant::now();
        if matches!(&packet, Some((Packet::Control(c), _)) if matches!(c.control_type, ControlTypes::Shutdown))
            && !phone.left
            && !phone.lost
        {
            (phone.left, phone.lost) = (true, true);
            (self.sink)(Event::Left);
        }
        if packet.is_some() && !phone.left {
            phone.heard = now;
            if std::mem::take(&mut phone.lost) {
                (self.sink)(Event::Connected(phone.from));
            }
        }
        let mut input = packet.map_or(Input::Timer, |p| Input::Packet(Ok(p)));
        let closed = loop {
            input = match phone.link.handle_input(now, input) {
                Action::SendPacket((reply, to)) => {
                    send(&self.socket, &reply, to);
                    Input::PacketSent
                }
                Action::ReleaseData((_, data)) => {
                    for unit in phone.demuxer.push(&data) {
                        (self.sink)(Event::Unit(unit));
                    }
                    Input::DataReleased
                }
                Action::UpdateStatistics(_) => Input::StatisticsUpdated,
                Action::WaitForData(_) => break false,
                Action::Close => break true,
            };
        };
        if !phone.lost && (closed || now.duration_since(phone.heard) > SILENCE) {
            phone.lost = true;
            (self.sink)(Event::Lost);
        }
        if closed {
            self.phone = None;
        }
    }

    /// Al cerrar, se avisa al teléfono para que no siga mandando.
    fn tend_goodbye(&mut self) {
        if let Some(phone) = &mut self.phone {
            let now = Instant::now();
            phone.link.on_peer_idle_timeout(now);
            while let Some((packet, to)) = phone.link.next_packet(now) {
                send(&self.socket, &packet, to);
            }
        }
    }

    fn send(&self, packet: &Packet, to: SocketAddr) {
        send(&self.socket, packet, to);
    }
}

fn send(socket: &UdpSocket, packet: &Packet, to: SocketAddr) {
    let mut out = Vec::with_capacity(1500);
    packet.serialize(&mut out);
    let _ = socket.send_to(&out, to);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ts::tests::{Muxer, VIDEO};
    use bytes::Bytes;
    use srt_protocol::options::KeySize;
    use srt_protocol::packet::SeqNumber;
    use srt_protocol::protocol::pending_connection::connect::Connect;
    use std::net::Ipv4Addr;
    use std::sync::mpsc;

    pub(crate) const KEY: &str = "una clave de prueba bien larga";
    const OTHER: &str = "la de otra app";

    pub(crate) fn listen(latency: u64) -> (Receiver, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let sink = Box::new(move |e| { let _ = tx.send(e); });
        let r = Receiver::start((Ipv4Addr::LOCALHOST, 0).into(), Passwords { ours: KEY.into(), others: OTHER.into() }, Duration::from_millis(latency), sink).unwrap();
        (r, rx)
    }

    /// Un teléfono de mentira. «noise»: uno de cada tantos paquetes se pierde y
    /// otro tanto llega tarde.
    pub(crate) struct Caller { socket: UdpSocket, link: DuplexConnection, noise: u32, sent: u32, late: Vec<(Instant, Vec<u8>)>, to: SocketAddr }

    impl Caller {
        pub(crate) fn call(port: u16, key: &str, noise: u32) -> Option<Self> {
            Self::call_as(port, Some(STREAM), key, noise)
        }

        fn call_as(port: u16, id: Option<&str>, key: &str, noise: u32) -> Option<Self> {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            socket.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
            let to: SocketAddr = (Ipv4Addr::LOCALHOST, port).into();
            let mut options = SocketOptions::default();
            options.encryption.passphrase = Some(Passphrase::try_from(key.to_string()).unwrap());
            options.encryption.key_size = KeySize::AES256;
            let mut c = Connect::new(to, Ipv4Addr::LOCALHOST.into(), options.into(), id.map(|id| id.to_string().try_into().unwrap()), SeqNumber::new_truncate(77));
            let end = Instant::now() + Duration::from_secs(2);
            let mut next = Instant::now();
            while Instant::now() < end {
                let mut data = [0; 2048];
                let mut results = Vec::new();
                if Instant::now() >= next {
                    next += Duration::from_millis(100);
                    results.push(c.handle_tick(Instant::now()));
                }
                if let Ok((n, from)) = socket.recv_from(&mut data) {
                    results.push(c.handle_packet(Ok((Packet::parse(&mut &data[..n], false).unwrap(), from)), Instant::now()));
                }
                for r in results {
                    match r {
                        ConnectionResult::SendPacket((p, to)) => send(&socket, &p, to),
                        ConnectionResult::Connected(reply, link) => {
                            if let Some((p, to)) = reply { send(&socket, &p, to); }
                            socket.set_nonblocking(true).unwrap();
                            return Some(Self { socket, link: DuplexConnection::new(link), noise, sent: 0, late: Vec::new(), to });
                        }
                        ConnectionResult::Reject(..) => return None,
                        _ => {}
                    }
                }
            }
            None
        }

        pub(crate) fn pump(&mut self, time: Duration, mut media: Option<Bytes>) {
            let end = Instant::now() + time;
            loop {
                let now = Instant::now();
                let mut data = [0; 2048];
                let mut inputs = vec![Input::Timer];
                inputs.extend(media.take().map(|m| Input::Data(Some((now, m)))));
                while let Ok((n, from)) = self.socket.recv_from(&mut data) {
                    inputs.push(Input::Packet(Ok((Packet::parse(&mut &data[..n], false).unwrap(), from))));
                }
                for mut input in inputs {
                    loop {
                        input = match self.link.handle_input(now, input) {
                            Action::SendPacket((p, to)) => {
                                self.sent += 1;
                                if self.noise == 0 || self.sent % self.noise > 1 {
                                    send(&self.socket, &p, to);
                                } else if self.sent % self.noise == 1 {
                                    let mut out = Vec::new();
                                    p.serialize(&mut out);
                                    self.late.push((now + Duration::from_millis(30), out));
                                }
                                Input::PacketSent
                            }
                            Action::ReleaseData(_) => Input::DataReleased,
                            Action::UpdateStatistics(_) => Input::StatisticsUpdated,
                            Action::WaitForData(_) | Action::Close => break,
                        };
                    }
                }
                let (socket, to) = (&self.socket, self.to);
                self.late.retain(|(at, p)| *at > now || socket.send_to(p, to).is_err());
                if now >= end { break; }
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        pub(crate) fn stream(&mut self, m: &mut Muxer, frames: u64) {
            let mut stream = m.tables();
            for i in 0..frames {
                stream.extend(m.pes(VIDEO, i * 3000, &[i as u8; 3000]).concat());
                for part in stream.chunks(1316) {
                    self.pump(Duration::from_millis(2), Some(Bytes::copy_from_slice(part)));
                }
                stream.clear();
            }
        }
    }

    pub(crate) fn frames(rx: &mpsc::Receiver<Event>) -> Vec<u8> {
        let mut out = Vec::new();
        while let Ok(e) = rx.recv_timeout(Duration::from_millis(300)) {
            if let Event::Unit(Unit::Video { data, .. }) = e {
                assert!(data.len() == 3000 && data.iter().all(|b| *b == data[0]));
                out.push(data[0]);
            }
        }
        out
    }

    #[test]
    fn receives_what_was_sent() {
        let (r, rx) = listen(50);
        let mut c = Caller::call(r.port(), KEY, 0).unwrap();
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Event::Connected(_))));
        c.stream(&mut Muxer::default(), 40);
        c.pump(Duration::from_millis(150), None);
        // El último fotograma espera a que empiece otro.
        assert_eq!(frames(&rx), (0..39).collect::<Vec<u8>>());
    }

    #[test]
    fn recovers_losses() {
        let (r, rx) = listen(400);
        // Uno de cada 20 perdido y otro desordenado.
        let mut c = Caller::call(r.port(), KEY, 20).unwrap();
        c.stream(&mut Muxer::default(), 120);
        c.pump(Duration::from_millis(700), None);
        assert_eq!(frames(&rx), (0..119).collect::<Vec<u8>>());
    }

    #[test]
    fn rejects_a_wrong_passphrase() {
        let (r, rx) = listen(50);
        assert!(Caller::call(r.port(), "otra clave que no es la buena", 0).is_none());
        assert!(rx.try_recv().is_err());
        assert!(Caller::call(r.port(), KEY, 0).is_some(), "el bueno sigue pudiendo entrar");
    }

    #[test]
    fn other_apps_have_their_own_password() {
        let (r, _rx) = listen(50);
        for id in [None, Some("cualquiera")] {
            assert!(Caller::call_as(r.port(), id, OTHER, 0).is_some());
            assert!(Caller::call_as(r.port(), id, KEY, 0).is_none());
        }
        assert!(Caller::call(r.port(), OTHER, 0).is_none());
    }

    #[test]
    fn a_new_connection_replaces_the_old() {
        let (r, rx) = listen(50);
        let mut old = Caller::call(r.port(), KEY, 0).unwrap();
        old.stream(&mut Muxer::default(), 5);
        let mut new = Caller::call(r.port(), KEY, 0).unwrap();
        old.pump(Duration::from_millis(50), None);
        let mut m = Muxer::default();
        new.stream(&mut m, 10);
        new.pump(Duration::from_millis(150), None);
        let events: Vec<Event> = rx.try_iter().collect();
        assert_eq!(events.iter().filter(|e| matches!(e, Event::Connected(_))).count(), 2);
        assert!(!events.contains(&Event::Lost), "cambiar de red no es perderse");
    }

    #[test]
    fn reports_lost_after_silence_and_comes_back() {
        let (r, rx) = listen(50);
        let mut c = Caller::call(r.port(), KEY, 0).unwrap();
        rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let silent = Instant::now();
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(Event::Lost));
        assert!(silent.elapsed() < Duration::from_secs(2), "{:?}", silent.elapsed());
        c.pump(Duration::from_millis(100), Some(Bytes::from_static(&[0; 188])));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Event::Connected(_))));
        drop(r);
    }

    #[test]
    fn leaving_on_purpose_is_not_a_loss() {
        let (r, rx) = listen(50);
        let mut c = Caller::call(r.port(), KEY, 0).unwrap();
        c.stream(&mut Muxer::default(), 5);
        c.link.on_peer_idle_timeout(Instant::now());
        c.pump(Duration::from_millis(100), None);
        std::thread::sleep(SILENCE + Duration::from_millis(300));
        let events: Vec<Event> = rx.try_iter().filter(|e| !matches!(e, Event::Unit(_))).collect();
        assert!(matches!(events[..], [Event::Connected(_), Event::Left]), "{events:?}");
        Caller::call(r.port(), KEY, 0).expect("puede volver a entrar");
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Event::Connected(_))));
    }

    #[test]
    fn ignores_strangers() {
        let (r, rx) = listen(50);
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        for i in 0..3000usize {
            let mut junk = vec![0u8; i % 1400];
            getrandom::fill(&mut junk).unwrap();
            if i % 3 == 0 && junk.len() > 8 {
                junk[..8].copy_from_slice(&[0x80, 0, 0, 0, 0, 0, 0, 5]);
            }
            let _ = socket.send_to(&junk, (Ipv4Addr::LOCALHOST, r.port()));
        }
        let c = Caller::call(r.port(), KEY, 0);
        assert!(c.is_some(), "sigue atendiendo");
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Event::Connected(_))));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn frees_the_port() {
        let (r, _rx) = listen(50);
        let port = r.port();
        drop(r);
        UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    }
}
