//! Control externo: un servidor web mínimo, sólo para este equipo, con el que
//! un Stream Deck (acción «Sitio web»), AutoHotkey o un script manejan NEXARA
//! abriendo una dirección: `http://127.0.0.1:4545/CLAVE/escena/Juego`.
//!
//! Cualquier página abierta en el navegador puede pedir direcciones de este
//! equipo: por eso llevan una clave, y se rechazan las que vienen de una web.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant};

pub const PORT: u16 = 4545;
const MAX_REQUEST: usize = 8 * 1024;
/// Lo que puede tardar una petición en llegar entera y la app en contestar.
const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    /// Por su nombre, sin distinguir mayúsculas.
    Scene(String),
    NextScene,
    PreviousScene,
    OnAir,
    Mic,
    System,
    Countdowns,
    Replay,
    TwitchClip,
    Marker,
    Wheel,
    /// Repite la transición sin cambiar de escena.
    Transition,
    /// Un sonido del chat, por su nombre.
    Effect(String),
    /// Una expresión del vtuber, por su nombre (sin distinguir mayúsculas).
    Expression(String),
    Record(bool),
    Stream(bool),
    /// Empieza el directo sin preguntar nada (ver `crate::phone`).
    GoLive,
    /// Sólo contesta cómo está todo.
    Status,
    /// Desde el celular: la pone al aire, también en modo estudio.
    SceneOnAir(String),
    /// Silencia o activa el sonido del celular.
    PhoneMute,
    /// Pone o quita «Ya vuelvo» en la imagen del celular.
    BeRightBack(bool),
}

/// Una orden y por dónde contestar (JSON, o `None` si no se ha podido).
pub type Request = (Order, SyncSender<Option<String>>);

impl Order {
    /// Las que no dependen de las escenas, con su dirección.
    pub const PATHS: [(&str, Order); 19] = [
        ("escena-siguiente", Order::NextScene),
        ("escena-anterior", Order::PreviousScene),
        ("al-aire", Order::OnAir),
        ("micro", Order::Mic),
        ("sonido", Order::System),
        ("cuentas-atras", Order::Countdowns),
        ("repeticion", Order::Replay),
        ("clip", Order::TwitchClip),
        ("marcar", Order::Marker),
        ("ruleta", Order::Wheel),
        ("transicion", Order::Transition),
        ("grabar/iniciar", Order::Record(true)),
        ("grabar/detener", Order::Record(false)),
        ("directo/iniciar", Order::Stream(true)),
        ("directo/detener", Order::Stream(false)),
        ("estado", Order::Status),
        ("celular/silencio", Order::PhoneMute),
        ("ya-vuelvo/si", Order::BeRightBack(true)),
        ("ya-vuelvo/no", Order::BeRightBack(false)),
    ];

    pub fn parse(path: &str) -> Option<Self> {
        let path = path.trim_end_matches('/');
        if let Some(name) = path.strip_prefix("escena/") {
            return decode(name).filter(|n| !n.is_empty()).map(Order::Scene);
        }
        if let Some(name) = path.strip_prefix("efecto/") {
            return decode(name).filter(|n| !n.is_empty()).map(Order::Effect);
        }
        if let Some(name) = path.strip_prefix("expresion/") {
            return decode(name).filter(|n| !n.is_empty()).map(Order::Expression);
        }
        Self::PATHS.into_iter().find(|(p, _)| *p == path).map(|(_, order)| order)
    }
}

/// La dirección que hace `path` (ver [`Order::PATHS`]).
pub fn address(port: u16, key: &str, path: &str) -> String {
    format!("http://127.0.0.1:{port}/{key}/{path}")
}

pub fn scene_path(name: &str) -> String {
    let mut out = String::from("escena/");
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn decode(text: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        out.push(if byte == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
        } else {
            byte
        });
    }
    String::from_utf8(out).ok()
}

/// Una clave nueva, imposible de adivinar.
pub fn new_key() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Qué pide una petición, o el código con el que se rechaza.
fn read_order(request: &str, port: u16, key: &str) -> Result<Order, u16> {
    let mut lines = request.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
    let header = |name: &str| {
        lines.clone().filter_map(|l| l.split_once(':')).find(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
    };
    // Una página que apunta su propio nombre a este equipo se delata en «Host».
    let local = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if header("Origin").is_some() || !header("Host").is_some_and(|h| local.iter().any(|l| l == h)) {
        return Err(403);
    }
    let path = path.split('?').next().unwrap_or_default();
    let (given, path) = path.trim_start_matches('/').split_once('/').ok_or(403u16)?;
    // Sin cortar en la primera letra distinta: el tiempo no da pistas.
    let same = given.len() == key.len() && given.bytes().zip(key.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
    if key.is_empty() || !same {
        return Err(403);
    }
    if !matches!(method, "GET" | "POST") {
        return Err(405);
    }
    Order::parse(path).ok_or(404)
}

/// Escucha mientras exista.
pub struct Server {
    stop: Arc<AtomicBool>,
    address: SocketAddr,
}

impl Server {
    pub fn start(port: u16, key: String, orders: async_channel::Sender<Request>) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::Builder::new().name("nexara-control".into()).spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                match stream {
                    Ok(stream) => answer(stream, address.port(), &key, &orders),
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        })?;
        Ok(Self { stop, address })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Despierta a `incoming`, que suelta el puerto.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(200));
    }
}

fn answer(mut stream: TcpStream, port: u16, key: &str, orders: &async_channel::Sender<Request>) {
    let deadline = Instant::now() + PATIENCE;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(PATIENCE));
    let (mut request, mut chunk) = (Vec::new(), [0; 1024]);
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 && request.len() < MAX_REQUEST && Instant::now() < deadline => request.extend(&chunk[..n]),
            _ => return,
        }
    }
    let (code, body) = match read_order(&String::from_utf8_lossy(&request), port, key) {
        Ok(order) => {
            let (reply, answered) = sync_channel(1);
            let sent = orders.try_send((order, reply)).is_ok();
            match answered.recv_timeout(if sent { PATIENCE } else { Duration::ZERO }) {
                Ok(Some(body)) => (200, body),
                Ok(None) => (404, r#"{"error":"no se ha podido"}"#.into()),
                Err(_) => (503, r#"{"error":"NEXARA no contesta"}"#.into()),
            }
        }
        Err(code) => (code, r#"{"error":"petición no válida"}"#.to_string()),
    };
    let reason = match code {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Service Unavailable",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(path: &str, extra: &str) -> Result<Order, u16> {
        read_order(&format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:4545\r\n{extra}\r\n"), 4545, "clave")
    }

    #[test]
    fn addresses_become_orders() {
        for (path, order) in Order::PATHS {
            assert_eq!(request(&format!("/clave/{path}"), ""), Ok(order));
        }
        let path = scene_path("Sólo cámara/2");
        assert_eq!(path, "escena/S%C3%B3lo%20c%C3%A1mara%2F2");
        assert_eq!(request(&format!("/clave/{path}"), ""), Ok(Order::Scene("Sólo cámara/2".into())));
        assert_eq!(request("/clave/expresion/Muy%20feliz", ""), Ok(Order::Expression("Muy feliz".into())));
        for bad in ["/clave/escena/", "/clave/escena/%", "/clave/escena/%zz", "/clave/nada", "/clave/", "/clave/expresion/"] {
            assert_eq!(request(bad, ""), Err(404), "{bad}");
        }
    }

    #[test]
    fn web_pages_and_wrong_keys_are_rejected() {
        for path in ["/micro", "/otra/micro", "/clav/micro", "//micro", "/"] {
            assert_eq!(request(path, ""), Err(403), "{path}");
        }
        assert_eq!(request("/clave/micro", "Origin: https://malo.com\r\n"), Err(403));
        let spoofed = "GET /clave/micro HTTP/1.1\r\nHost: malo.com:4545\r\n\r\n";
        assert_eq!(read_order(spoofed, 4545, "clave"), Err(403));
        assert_eq!(read_order("GET //micro HTTP/1.1\r\nHost: localhost:4545\r\n\r\n", 4545, ""), Err(403), "sin clave no hay acceso");
        assert_eq!(read_order("", 4545, "clave"), Err(403));
    }

    #[test]
    fn answers_over_the_network_and_frees_the_port() {
        let (tx, rx) = async_channel::bounded::<Request>(4);
        let server = Server::start(0, "clave".into(), tx).unwrap();
        let port = server.address.port();
        std::thread::spawn(move || {
            while let Ok((order, reply)) = rx.recv_blocking() {
                let _ = reply.send((order == Order::Mic).then(|| "{}".into()));
            }
        });
        let get = |path: &str| {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").unwrap();
            let mut out = String::new();
            stream.read_to_string(&mut out).unwrap();
            out
        };
        assert!(get("/clave/micro").starts_with("HTTP/1.1 200 OK"));
        assert!(get("/clave/escena/x").starts_with("HTTP/1.1 404"));
        assert!(get("/mala/micro").starts_with("HTTP/1.1 403"));
        drop(server);
        let deadline = Instant::now() + Duration::from_secs(2);
        while TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err() {
            assert!(Instant::now() < deadline, "el puerto sigue ocupado");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
