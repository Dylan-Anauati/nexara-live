//! Las direcciones por las que este equipo puede recibir: la de casa, las IPv6, la
//! pública que ve un servidor STUN y la que abra el router por UPnP.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const MAGIC: u32 = 0x2112_A442;

/// Los servidores STUN que se preguntan: el de Cloudflare y, si no, el de Google.
pub const STUN_SERVERS: [&str; 2] = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];

/// La dirección con la que `socket` sale a internet, según el servidor STUN (RFC 5389).
pub fn stun(socket: &UdpSocket, server: SocketAddr, wait: Duration) -> Option<SocketAddr> {
    let mut id = [0u8; 12];
    getrandom::fill(&mut id).ok()?;
    let mut question = vec![0x00, 0x01, 0, 0];
    question.extend_from_slice(&MAGIC.to_be_bytes());
    question.extend_from_slice(&id);
    let before = socket.read_timeout().ok().flatten();
    let end = Instant::now() + wait;
    let mut sent = Instant::now() - Duration::from_secs(1);
    let mut buf = [0u8; 1500];
    let found = loop {
        let now = Instant::now();
        if now >= end {
            break None;
        }
        // Se repite cada 250 ms: por UDP la pregunta o la respuesta se pueden perder.
        if now - sent >= Duration::from_millis(250) {
            let _ = socket.send_to(&question, server);
            sent = now;
        }
        let _ = socket.set_read_timeout(Some((end - now).min(Duration::from_millis(250)).max(Duration::from_millis(1))));
        if let Ok((n, from)) = socket.recv_from(&mut buf) {
            if from == server {
                if let Some(mapped) = parse(&buf[..n], &id) {
                    break Some(mapped);
                }
            }
        }
    };
    let _ = socket.set_read_timeout(before);
    found
}

fn parse(data: &[u8], id: &[u8; 12]) -> Option<SocketAddr> {
    if data.len() < 20 || data[0..2] != [0x01, 0x01] || data[4..8] != MAGIC.to_be_bytes() || &data[8..20] != id {
        return None;
    }
    let length = u16::from_be_bytes([data[2], data[3]]) as usize;
    let body = data.get(20..20 + length)?;
    let mut at = 0;
    let mut plain = None;
    while at + 4 <= body.len() {
        let kind = u16::from_be_bytes([body[at], body[at + 1]]);
        let size = u16::from_be_bytes([body[at + 2], body[at + 3]]) as usize;
        let value = body.get(at + 4..at + 4 + size)?;
        match kind {
            0x0020 => return address(value, true, id),
            0x0001 => plain = address(value, false, id),
            _ => {}
        }
        at += 4 + size.div_ceil(4) * 4;
    }
    plain
}

fn address(value: &[u8], xor: bool, id: &[u8; 12]) -> Option<SocketAddr> {
    let mask: Vec<u8> = [&MAGIC.to_be_bytes()[..], id].concat();
    let port = u16::from_be_bytes([*value.get(2)?, *value.get(3)?]) ^ if xor { (MAGIC >> 16) as u16 } else { 0 };
    let ip = match value.get(1)? {
        0x01 if value.len() == 8 => {
            let mut b = [0; 4];
            for i in 0..4 {
                b[i] = value[4 + i] ^ if xor { mask[i] } else { 0 };
            }
            IpAddr::V4(Ipv4Addr::from(b))
        }
        0x02 if value.len() == 20 => {
            let mut b = [0; 16];
            for i in 0..16 {
                b[i] = value[4 + i] ^ if xor { mask[i] } else { 0 };
            }
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// Un puerto que el router abrió por UPnP. Se cierra al soltarlo; si nadie lo
/// cierra (el PC se apaga de golpe), el router lo cierra solo a las 2 h.
pub struct RouterPort {
    gateway: igd_next::Gateway,
    port: u16,
    public: SocketAddr,
}

impl RouterPort {
    const LEASE: u32 = 2 * 60 * 60;

    /// Pide al router que pase `port` (UDP) a este equipo. Sin router que conteste, `None` en unos 2 s.
    pub fn open(port: u16) -> Option<Self> {
        let IpAddr::V4(local) = route((Ipv4Addr::new(192, 0, 2, 1), 9).into())? else { return None };
        let options = igd_next::SearchOptions { timeout: Some(Duration::from_secs(2)), ..Default::default() };
        let gateway = igd_next::search_gateway(options).ok()?;
        let ip = gateway.get_external_ip().ok()?;
        if !usable(ip) {
            return None;
        }
        gateway
            .add_port(igd_next::PortMappingProtocol::UDP, port, SocketAddr::new(local.into(), port), Self::LEASE, "NEXARA LIVE")
            .ok()?;
        Some(Self { gateway, port, public: SocketAddr::new(ip, port) })
    }

    /// Por dónde se llega desde internet.
    pub fn public(&self) -> SocketAddr {
        self.public
    }

    /// Alarga el permiso del router (vence a las 2 h). Sin soltar el puerto.
    pub fn renew(&self) -> bool {
        let Some(IpAddr::V4(local)) = route((Ipv4Addr::new(192, 0, 2, 1), 9).into()) else { return false };
        self.gateway
            .add_port(igd_next::PortMappingProtocol::UDP, self.port, SocketAddr::new(local.into(), self.port), Self::LEASE, "NEXARA LIVE")
            .is_ok()
    }
}

impl Drop for RouterPort {
    fn drop(&mut self) {
        let _ = self.gateway.remove_port(igd_next::PortMappingProtocol::UDP, self.port);
    }
}

/// Por dónde saldría hacia `probe` (conectar un UDP no envía nada).
fn route(probe: SocketAddr) -> Option<IpAddr> {
    let any: SocketAddr = if probe.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
    let socket = UdpSocket::bind(any).ok()?;
    socket.connect(probe).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

fn usable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_unspecified() && !v4.is_link_local() && !v4.is_broadcast(),
        // Sólo IPv6 de internet: las de enlace local no sirven fuera de casa.
        IpAddr::V6(v6) => !v6.is_loopback() && !v6.is_unspecified() && (v6.segments()[0] & 0xE000) == 0x2000,
    }
}

/// Las direcciones por las que se puede llegar a `v4` y a `v6`, sin repetir.
pub fn gather(v4: &UdpSocket, v6: Option<&UdpSocket>, stun_servers: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    let mut add = |a: SocketAddr| {
        if usable(a.ip()) && !out.contains(&a) {
            out.push(a);
        }
    };
    if let Ok(port) = v4.local_addr().map(|a| a.port()) {
        if let Some(ip) = route((Ipv4Addr::new(192, 0, 2, 1), 9).into()) {
            add(SocketAddr::new(ip, port));
        }
    }
    if let Some(v6) = v6 {
        if let (Ok(port), Some(ip)) = (v6.local_addr().map(|a| a.port()), route("[2001:db8::1]:9".parse().expect("dirección fija"))) {
            add(SocketAddr::new(ip, port));
        }
    }
    for server in stun_servers.iter().filter(|s| s.is_ipv4()) {
        if let Some(public) = stun(v4, *server, Duration::from_millis(1500)) {
            add(public);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::time::{Duration, Instant};

    /// Un STUN falso: contesta `mapped` (o lo que devuelva `answer`) a cada pregunta.
    fn fake_stun(answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static) -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = socket.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0; 1500];
            while let Ok((n, from)) = socket.recv_from(&mut buf) {
                if let Some(reply) = answer(&buf[..n]) {
                    let _ = socket.send_to(&reply, from);
                }
            }
        });
        at
    }

    /// Respuesta de enlace bien hecha para `question`, que dice `mapped`.
    fn reply(question: &[u8], mapped: SocketAddr) -> Vec<u8> {
        let SocketAddr::V4(v4) = mapped else { unreachable!() };
        let mut out = vec![0x01, 0x01, 0, 12, 0x21, 0x12, 0xA4, 0x42];
        out.extend_from_slice(&question[8..20]);
        out.extend_from_slice(&[0x00, 0x20, 0, 8, 0, 0x01]);
        out.extend_from_slice(&(v4.port() ^ 0x2112).to_be_bytes());
        let ip = u32::from(*v4.ip()) ^ 0x2112_A442;
        out.extend_from_slice(&ip.to_be_bytes());
        out
    }

    const PUBLIC: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 5), 40_000));

    #[test]
    fn reads_the_mapped_address() {
        let server = fake_stun(|q| Some(reply(q, PUBLIC)));
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_eq!(stun(&socket, server, Duration::from_secs(1)), Some(PUBLIC));
    }

    #[test]
    fn ignores_an_answer_to_another_question() {
        let server = fake_stun(|q| {
            let mut other = q.to_vec();
            other[10] ^= 0xFF;
            Some(reply(&other, PUBLIC))
        });
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_eq!(stun(&socket, server, Duration::from_millis(400)), None);
    }

    #[test]
    fn garbage_is_none() {
        let server = fake_stun(|q| {
            let mut bad = reply(q, PUBLIC);
            bad.truncate(25);
            Some(bad)
        });
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_eq!(stun(&socket, server, Duration::from_millis(400)), None);
        let junk = fake_stun(|_| Some(vec![0xFF; 300]));
        assert_eq!(stun(&socket, junk, Duration::from_millis(400)), None);
    }

    #[test]
    fn no_answer_in_time_is_none() {
        let server = fake_stun(|_| None);
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let start = Instant::now();
        assert_eq!(stun(&socket, server, Duration::from_millis(300)), None);
        assert!(start.elapsed() < Duration::from_millis(900));
    }

    #[test]
    fn gather_has_no_loopback_and_no_repeats() {
        let a = fake_stun(|q| Some(reply(q, PUBLIC)));
        let b = fake_stun(|q| Some(reply(q, PUBLIC)));
        let v4 = UdpSocket::bind("0.0.0.0:0").unwrap();
        let found = gather(&v4, None, &[a, b]);
        assert_eq!(found.iter().filter(|x| **x == PUBLIC).count(), 1, "{found:?}");
        assert!(found.iter().all(|x| !x.ip().is_loopback() && !x.ip().is_unspecified()), "{found:?}");
        let mut unique = found.clone();
        unique.dedup();
        assert_eq!(unique.len(), found.len());
    }
}
