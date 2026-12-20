//! Control desde el celular: una página servida en la red de casa, con botones
//! para cambiar de escena, marcar, sacar clips… Apagado de fábrica.
//!
//! A diferencia de `control`, aquí se entra desde otros equipos. Por eso:
//! sólo se atiende a direcciones de la red local; la clave viaja en una cabecera
//! propia (una web ajena no puede ponerla sin permiso) y, en el enlace, detrás
//! de «#», que el navegador no envía; y se rechaza lo que no venga dirigido a
//! una dirección numérica (una web no puede disfrazarse de este equipo).

use crate::control::{Order, Request, new_key};
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

pub const PORT: u16 = 4546;
/// En las pruebas, sólo este equipo: si no, el cortafuegos pregunta cada vez.
const LISTEN: Ipv4Addr = if cfg!(test) { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
const MAX_REQUEST: usize = 8 * 1024;
const PATIENCE: Duration = Duration::from_secs(3);
/// Conexiones a la vez: un celular abre unas pocas.
const MAX_OPEN: usize = 12;

const PAGE: &str = include_str!("../resources/celular.html");
const ICON: &[u8] = include_bytes!("../resources/celular.png");

/// Una red privada (RFC 1918), de enlace local o este mismo equipo.
fn is_local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_loopback() || ip.is_link_local()
}

/// La dirección de este equipo en la red de casa.
pub fn address() -> Option<Ipv4Addr> {
    // Conectar un UDP no envía nada: sólo elige por dónde saldría.
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if is_local(ip) && !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

/// Lo que va en el código QR.
pub fn link(ip: Ipv4Addr, port: u16, key: &str) -> String {
    format!("http://{ip}:{port}/#{key}")
}

pub fn key() -> Option<String> {
    new_key()
}

#[derive(Debug, PartialEq)]
enum Ask {
    Page,
    Icon,
    Do(Order),
}

/// Las órdenes que sólo tiene el celular, además de las de `control`.
fn order(path: &str) -> Option<Order> {
    match path {
        // Sin los diálogos del PC: nadie estaría delante para contestarlos.
        "directo/ya" => Some(Order::GoLive),
        // Dejarían un diálogo abierto en el PC.
        "directo/iniciar" => None,
        path => Order::parse(path),
    }
}

fn read(request: &str, port: u16, key: &str) -> Result<Ask, u16> {
    let mut lines = request.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
    let header = |name: &str| {
        lines.clone().filter_map(|l| l.split_once(':')).find(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
    };
    let host = header("Host").ok_or(403u16)?;
    let to: SocketAddrV4 = host.parse().map_err(|_| 403u16)?;
    if !is_local(*to.ip()) || to.port() != port {
        return Err(403);
    }
    if header("Origin").is_some_and(|origin| origin != format!("http://{host}")) {
        return Err(403);
    }
    let path = path.split('?').next().unwrap_or_default();
    match (method, path) {
        ("GET", "/") => return Ok(Ask::Page),
        ("GET", "/icono.png") => return Ok(Ask::Icon),
        ("POST", _) => {}
        _ => return Err(404),
    }
    let given = header("X-Clave").unwrap_or_default();
    // Sin cortar en la primera letra distinta: el tiempo no da pistas.
    let same = given.len() == key.len() && given.bytes().zip(key.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
    if key.is_empty() || !same {
        return Err(401);
    }
    path.strip_prefix("/api/").and_then(order).map(Ask::Do).ok_or(404)
}

/// Escucha mientras exista.
pub struct Server {
    stop: Arc<AtomicBool>,
    port: u16,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    pub fn start(port: u16, key: String, orders: async_channel::Sender<Request>) -> std::io::Result<Self> {
        let listener = TcpListener::bind((LISTEN, port))?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new().name("nexara-celular".into()).spawn(move || {
            let open = Arc::new(AtomicUsize::new(0));
            let key: Arc<str> = key.into();
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let local = matches!(stream.peer_addr(), Ok(SocketAddr::V4(peer)) if is_local(*peer.ip()));
                if !local || open.load(Ordering::Relaxed) >= MAX_OPEN {
                    continue;
                }
                open.fetch_add(1, Ordering::Relaxed);
                let (opened, key, orders) = (open.clone(), key.clone(), orders.clone());
                let spawned = std::thread::Builder::new().name("nexara-celular-1".into()).spawn(move || {
                    answer(stream, port, &key, &orders);
                    opened.fetch_sub(1, Ordering::Relaxed);
                });
                if spawned.is_err() {
                    open.fetch_sub(1, Ordering::Relaxed);
                }
            }
        })?;
        Ok(Self { stop, port, thread: Some(thread) })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Despierta a `incoming` y espera a que suelte el puerto: puede hacer
        // falta enseguida, para cambiar la clave.
        let woken = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_millis(200)).is_ok();
        if let Some(thread) = self.thread.take().filter(|_| woken) {
            let _ = thread.join();
        }
    }
}

fn answer(mut stream: TcpStream, port: u16, key: &str, orders: &async_channel::Sender<Request>) {
    let deadline = Instant::now() + PATIENCE;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
    let _ = stream.set_write_timeout(Some(PATIENCE));
    let (mut request, mut chunk) = (Vec::new(), [0; 1024]);
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 && request.len() < MAX_REQUEST && Instant::now() < deadline => request.extend(&chunk[..n]),
            _ => return,
        }
    }
    const JSON: &str = "application/json; charset=utf-8";
    let (code, kind, body): (u16, &str, Vec<u8>) = match read(&String::from_utf8_lossy(&request), port, key) {
        Ok(Ask::Page) => (200, "text/html; charset=utf-8", PAGE.into()),
        Ok(Ask::Icon) => (200, "image/png", ICON.into()),
        Ok(Ask::Do(order)) => {
            let (reply, answered) = sync_channel(1);
            let sent = orders.try_send((order, reply)).is_ok();
            match answered.recv_timeout(if sent { PATIENCE } else { Duration::ZERO }) {
                Ok(Some(body)) => (200, JSON, body.into()),
                Ok(None) => (404, JSON, "{}".into()),
                Err(_) => (503, JSON, "{}".into()),
            }
        }
        Err(code) => (code, JSON, "{}".into()),
    };
    let reason = match code {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Service Unavailable",
    };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; connect-src 'self'; img-src 'self'; style-src 'unsafe-inline'; \
         script-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(method: &str, path: &str, headers: &str) -> Result<Ask, u16> {
        read(&format!("{method} {path} HTTP/1.1\r\nHost: 192.168.1.20:4546\r\n{headers}\r\n"), 4546, "clave")
    }

    #[test]
    fn only_the_phone_with_the_key_gives_orders() {
        let key = "X-Clave: clave\r\n";
        assert_eq!(ask("GET", "/", ""), Ok(Ask::Page), "la página no dice nada: la clave hace falta para lo demás");
        assert_eq!(ask("POST", "/api/micro", key), Ok(Ask::Do(Order::Mic)));
        assert_eq!(ask("POST", "/api/directo/ya", key), Ok(Ask::Do(Order::GoLive)));
        assert_eq!(ask("POST", "/api/directo/iniciar", key), Err(404), "dejaría un diálogo abierto en el PC");
        assert_eq!(ask("POST", "/api/efecto/susto", key), Ok(Ask::Do(Order::Effect("susto".into()))));
        assert_eq!(ask("POST", "/api/micro", ""), Err(401));
        assert_eq!(ask("POST", "/api/micro", "X-Clave: clavo\r\n"), Err(401));
        assert_eq!(ask("GET", "/api/micro", key), Err(404), "una imagen en una web no puede dar órdenes");
        assert_eq!(ask("POST", "/api/micro", "X-Clave: clave\r\nOrigin: https://malo.com\r\n"), Err(403));
        assert!(ask("POST", "/api/micro", "X-Clave: clave\r\nOrigin: http://192.168.1.20:4546\r\n").is_ok());
        for host in ["malo.com:4546", "8.8.8.8:4546", "192.168.1.20:80", "192.168.1.20"] {
            let request = format!("POST /api/micro HTTP/1.1\r\nHost: {host}\r\n{key}\r\n");
            assert_eq!(read(&request, 4546, "clave"), Err(403), "{host}");
        }
        assert_eq!(read("POST /api/micro HTTP/1.1\r\nHost: 127.0.0.1:4546\r\nX-Clave: \r\n\r\n", 4546, ""), Err(401), "sin clave no se entra");
    }

    #[test]
    fn serves_the_page_and_passes_orders_on() {
        let (tx, rx) = async_channel::bounded::<Request>(4);
        let server = Server::start(0, "clave".into(), tx).unwrap();
        let port = server.port;
        std::thread::spawn(move || {
            while let Ok((order, reply)) = rx.recv_blocking() {
                let _ = reply.send((order == Order::Marker).then(|| r#"{"directo":true}"#.into()));
            }
        });
        let send = |line: &str| {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(stream, "{line} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Clave: clave\r\n\r\n").unwrap();
            let mut out = Vec::new();
            stream.read_to_end(&mut out).unwrap();
            String::from_utf8_lossy(&out).into_owned()
        };
        assert!(send("GET /").contains("NEXARA"));
        assert!(send("GET /icono.png").starts_with("HTTP/1.1 200"));
        assert!(send("POST /api/marcar").ends_with(r#"{"directo":true}"#));
        assert!(send("POST /api/clip").starts_with("HTTP/1.1 404"));
        drop(server);
        let deadline = Instant::now() + Duration::from_secs(2);
        while TcpListener::bind((LISTEN, port)).is_err() {
            assert!(Instant::now() < deadline, "el puerto sigue ocupado");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn the_link_hides_the_key_after_the_hash() {
        assert_eq!(link(Ipv4Addr::new(192, 168, 0, 7), 4546, "abc"), "http://192.168.0.7:4546/#abc");
        assert!(is_local(Ipv4Addr::new(10, 0, 0, 1)) && !is_local(Ipv4Addr::new(100, 64, 0, 1)));
    }
}
