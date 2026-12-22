//! El puente: lleva por el camino directo el SRT del celular y el mando cifrado,
//! y lo entrega a quien escucha en este equipo (el receptor SRT, el mando).
//! También contesta los sondeos que lleguen tarde, dice «sigo aquí» cada 2 s,
//! da el camino por perdido tras 6 s sin nada, y cuenta el tráfico de «Probar conexión».

use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::path::{answer, sign, Chosen, Fresh, ALIVE, CONTROL, REPORT, SRT, TEST};

const ALIVE_EVERY: Duration = Duration::from_secs(2);
const LOST_AFTER: Duration = Duration::from_secs(6);
const TICK: Duration = Duration::from_millis(100);

/// A quién se entrega lo que llega: a una dirección fija, o al último que habló por este lado.
#[derive(Clone, Copy)]
pub enum Local {
    To(SocketAddr),
    Learn,
}

pub struct Bridge {
    stop: Arc<AtomicBool>,
    lost: Arc<AtomicBool>,
    video_port: u16,
    control_port: u16,
    threads: Vec<JoinHandle<()>>,
}

/// Lo contado de «Probar conexión».
#[derive(Default)]
struct Tally {
    received: u32,
    top: Option<u32>,
    bytes: u64,
    fresh: bool,
}

impl Bridge {
    pub fn start(chosen: Chosen, key: &str, video: Local, control: Local) -> io::Result<Self> {
        let outer = chosen.socket.clone();
        outer.set_read_timeout(Some(TICK))?;
        let inner_video = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
        let inner_control = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
        for s in [&inner_video, &inner_control] {
            s.set_read_timeout(Some(TICK))?;
        }
        let target = |l: Local| Arc::new(Mutex::new(match l { Local::To(a) => Some(a), Local::Learn => None }));
        let (video_to, control_to) = (target(video), target(control));
        let stop = Arc::new(AtomicBool::new(false));
        let lost = Arc::new(AtomicBool::new(false));
        let peer = chosen.peer;
        let mut threads = Vec::new();

        // Del camino hacia dentro.
        {
            let (outer, inner_video, inner_control) = (outer.clone(), inner_video.clone(), inner_control.clone());
            let (video_to, control_to, stop, lost, key) = (video_to.clone(), control_to.clone(), stop.clone(), lost.clone(), key.to_string());
            threads.push(std::thread::Builder::new().name("nexara-puente".into()).spawn(move || {
                let mut session = [0u8; 8];
                let _ = getrandom::fill(&mut session);
                let mut fresh = Fresh::default();
                let mut counter = 0u32;
                let mut seen = Instant::now();
                let mut said = Instant::now() - ALIVE_EVERY;
                let mut reported = Instant::now();
                let mut tally = Tally::default();
                let mut buf = vec![0u8; 2048];
                while !stop.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    if now.duration_since(said) >= ALIVE_EVERY {
                        counter += 1;
                        let _ = outer.send_to(&sign(&key, ALIVE, session, counter), peer);
                        said = now;
                    }
                    if tally.fresh && now.duration_since(reported) >= Duration::from_secs(1) {
                        let mut r = vec![REPORT];
                        r.extend_from_slice(&tally.received.to_be_bytes());
                        let expected = tally.top.map_or(0, |t| t.saturating_add(1));
                        r.extend_from_slice(&expected.saturating_sub(tally.received).to_be_bytes());
                        r.extend_from_slice(&tally.bytes.to_be_bytes());
                        let _ = outer.send_to(&r, peer);
                        reported = now;
                        tally.fresh = false;
                    }
                    lost.store(now.duration_since(seen) > LOST_AFTER, Ordering::Relaxed);
                    let Ok((n, from)) = outer.recv_from(&mut buf) else { continue };
                    let data = &buf[..n];
                    if answer(&key, &outer, data, from, &mut fresh, session) || from != peer || data.is_empty() {
                        if from == peer {
                            seen = Instant::now();
                        }
                        continue;
                    }
                    seen = Instant::now();
                    match data[0] {
                        SRT => {
                            if let Some(to) = *video_to.lock().unwrap_or_else(|e| e.into_inner()) {
                                let _ = inner_video.send_to(&data[1..], to);
                            }
                        }
                        CONTROL => {
                            if let Some(to) = *control_to.lock().unwrap_or_else(|e| e.into_inner()) {
                                let _ = inner_control.send_to(&data[1..], to);
                            }
                        }
                        TEST if n >= 5 => {
                            let seq = u32::from_be_bytes(data[1..5].try_into().expect("4 bytes"));
                            tally.received += 1;
                            tally.bytes += n as u64;
                            tally.top = Some(tally.top.map_or(seq, |t| t.max(seq)));
                            tally.fresh = true;
                        }
                        _ => {}
                    }
                }
            })?);
        }
        // De dentro hacia el camino.
        for (inner, to, kind, learn) in [
            (inner_video.clone(), video_to, SRT, matches!(video, Local::Learn)),
            (inner_control.clone(), control_to, CONTROL, matches!(control, Local::Learn)),
        ] {
            let (outer, stop) = (outer.clone(), stop.clone());
            threads.push(std::thread::Builder::new().name("nexara-puente".into()).spawn(move || {
                let mut buf = vec![0u8; 2048];
                buf[0] = kind;
                while !stop.load(Ordering::Relaxed) {
                    let Ok((n, from)) = inner.recv_from(&mut buf[1..]) else { continue };
                    // Lo que vuelve del otro lado va al último que habló por aquí.
                    if learn {
                        *to.lock().unwrap_or_else(|e| e.into_inner()) = Some(from);
                    }
                    let _ = outer.send_to(&buf[..n + 1], peer);
                }
            })?);
        }
        Ok(Self { stop, lost, video_port: inner_video.local_addr()?.port(), control_port: inner_control.local_addr()?.port(), threads })
    }

    /// Hace más de 6 s que no llega nada del otro lado.
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// Donde escucha el SRT de este lado (el celular apunta aquí su emisor).
    pub fn video_port(&self) -> u16 {
        self.video_port
    }

    pub fn control_port(&self) -> u16 {
        self.control_port
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::{Chosen, REPORT, TEST};
    use crate::receiver::tests::{frames, listen, Caller, KEY as SRT_KEY};
    use crate::ts::tests::Muxer;
    use std::net::UdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    /// Dos puentes unidos: el del PC entrega en `video` y `control`; el del celular aprende de quién le habla.
    fn pair(video: SocketAddr, control: SocketAddr) -> (Bridge, Bridge) {
        let (pc, phone) = (Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap()), Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap()));
        let (pc_at, phone_at) = (pc.local_addr().unwrap(), phone.local_addr().unwrap());
        let a = Bridge::start(Chosen { socket: pc, peer: phone_at, rtt: Duration::ZERO }, KEY, Local::To(video), Local::To(control)).unwrap();
        let b = Bridge::start(Chosen { socket: phone, peer: pc_at, rtt: Duration::ZERO }, KEY, Local::Learn, Local::Learn).unwrap();
        (a, b)
    }

    fn echo() -> SocketAddr {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = s.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0; 2048];
            while let Ok((n, from)) = s.recv_from(&mut buf) {
                let _ = s.send_to(&[b"eco:", &buf[..n]].concat(), from);
            }
        });
        at
    }

    #[test]
    fn srt_goes_through_the_bridge() {
        let (r, rx) = listen(120);
        let (_pc, phone) = pair((std::net::Ipv4Addr::LOCALHOST, r.port()).into(), echo());
        let mut c = Caller::call(phone.video_port(), SRT_KEY, 0).expect("conecta a través del puente");
        c.stream(&mut Muxer::default(), 40);
        c.pump(Duration::from_millis(300), None);
        assert_eq!(frames(&rx), (0..39).collect::<Vec<u8>>());
    }

    #[test]
    fn control_goes_through_and_back() {
        let (_r, _rx) = listen(50);
        let (_pc, phone) = pair("127.0.0.1:9".parse().unwrap(), echo());
        let app = UdpSocket::bind("127.0.0.1:0").unwrap();
        app.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        app.send_to(b"hola", ("127.0.0.1", phone.control_port())).unwrap();
        let mut buf = [0; 64];
        let (n, _) = app.recv_from(&mut buf).expect("vuelve la respuesta");
        assert_eq!(&buf[..n], b"eco:hola");
    }

    #[test]
    fn silence_is_lost() {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let nobody = UdpSocket::bind("127.0.0.1:0").unwrap();
        let start = Instant::now();
        let b = Bridge::start(Chosen { socket, peer: nobody.local_addr().unwrap(), rtt: Duration::ZERO }, KEY, Local::Learn, Local::Learn).unwrap();
        std::thread::sleep(Duration::from_secs(5));
        assert!(!b.lost(), "a los 5 s todavía no");
        while !b.lost() {
            assert!(start.elapsed() < Duration::from_millis(6800), "a los 6,5 s ya se da por perdido");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn test_traffic_is_counted() {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let at = socket.local_addr().unwrap();
        let phone = UdpSocket::bind("127.0.0.1:0").unwrap();
        let _b = Bridge::start(Chosen { socket, peer: phone.local_addr().unwrap(), rtt: Duration::ZERO }, KEY, Local::Learn, Local::Learn).unwrap();
        for seq in 0u32..100 {
            if seq % 10 == 3 {
                continue;
            }
            let mut p = vec![TEST];
            p.extend_from_slice(&seq.to_be_bytes());
            p.resize(1000, 0);
            phone.send_to(&p, at).unwrap();
        }
        phone.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let end = Instant::now() + Duration::from_secs(3);
        let mut buf = [0; 64];
        loop {
            assert!(Instant::now() < end, "llega el informe");
            if let Ok((n, _)) = phone.recv_from(&mut buf) {
                if buf[0] == REPORT && n == 17 {
                    let received = u32::from_be_bytes(buf[1..5].try_into().unwrap());
                    let lost = u32::from_be_bytes(buf[5..9].try_into().unwrap());
                    let bytes = u64::from_be_bytes(buf[9..17].try_into().unwrap());
                    if received == 90 {
                        assert_eq!((lost, bytes), (10, 90_000), "faltan el 3, 13, … 93");
                        break;
                    }
                }
            }
        }
    }
}
