//! El mando del celular en el PC: escucha en UDP (en la red de casa y, por
//! internet, detrás del puente del camino directo) y pasa cada orden a la misma
//! cola que el control externo. La página web de control no cambia.

use crate::control::{Order, Request};
use phone_camera::remote::{Handled, Remote, Reply, State};
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::time::Duration;

/// Lo que puede tardar la app en contestar.
const PATIENCE: Duration = Duration::from_secs(3);

/// Lo que pide cada ruta del mando.
pub fn order(path: &str) -> Option<Order> {
    if let Some(Order::Scene(name)) = Order::parse(path) {
        return Some(Order::SceneOnAir(name));
    }
    match path {
        // Sin los diálogos del PC: nadie estaría delante para contestarlos.
        "directo/iniciar" => Some(Order::GoLive),
        path => Order::parse(path),
    }
}

/// Pasa el estado que contesta la app (el JSON de `run_order`) al del mando.
fn reply(body: Option<String>) -> Reply {
    let Some(v) = body.and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok()) else {
        return Reply { ok: false, why: None, state: State::default() };
    };
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let yes = |k: &str| v[k].as_bool().unwrap_or(false);
    let state = State {
        scenes: v["escenas"].as_array().map(|a| a.iter().filter_map(|s| Some(s.as_str()?.to_string())).collect()).unwrap_or_default(),
        scene: text("al_aire"),
        live: yes("directo"),
        pc_mic: yes("micro"),
        phone_muted: yes("celular_mudo"),
        brb: yes("ya_vuelvo"),
    };
    let why = v["por"].as_str().map(String::from);
    Reply { ok: why.is_none(), why, state }
}

/// Escucha mientras exista.
pub struct Server {
    stop: Arc<AtomicBool>,
    address: SocketAddr,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    pub fn start(at: SocketAddr, key: &str, orders: async_channel::Sender<Request>) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(at)?;
        let address = socket.local_addr()?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, mut remote) = (stop.clone(), Remote::new(key));
        let thread = std::thread::Builder::new().name("nexara-mando".into()).spawn(move || {
            let mut buf = [0u8; 4096];
            while !stopped.load(Ordering::Relaxed) {
                let Ok((len, from)) = socket.recv_from(&mut buf) else { continue };
                let (path, seal) = match remote.handle(&buf[..len]) {
                    Some(Handled::New(path, seal)) => (path, seal),
                    // Se perdió la respuesta: se contesta lo mismo sin repetir la orden.
                    Some(Handled::Again(sealed)) => {
                        let _ = socket.send_to(&sealed, from);
                        continue;
                    }
                    None => continue,
                };
                let body = match order(&path) {
                    Some(order) => {
                        let (tx, rx) = sync_channel(1);
                        let sent = orders.try_send((order, tx)).is_ok();
                        rx.recv_timeout(if sent { PATIENCE } else { Duration::ZERO }).ok().flatten()
                    }
                    None => None,
                };
                let sealed = seal(reply(body));
                remote.kept(&sealed);
                let _ = socket.send_to(&sealed, from);
            }
        })?;
        Ok(Self { stop, address, thread: Some(thread) })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Suelta el puerto antes de volver: al cambiar el código se pide otra vez.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Order;
    use phone_camera::remote::{ask, read_reply};
    use std::net::UdpSocket;

    const KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn each_order_reaches_the_pc() {
        let (tx, rx) = async_channel::bounded::<crate::control::Request>(4);
        let server = Server::start("127.0.0.1:0".parse().unwrap(), KEY, tx).unwrap();
        let (got_tx, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while let Ok((order, reply)) = rx.recv_blocking() {
                let _ = got_tx.send(order.clone());
                let body = match order {
                    Order::Scene(_) => None,
                    Order::GoLive => Some(r#"{"al_aire":"Calle","escenas":["Calle"],"directo":false,"micro":true,"celular_mudo":false,"ya_vuelvo":false,"por":"No hay destinos"}"#.to_string()),
                    _ => Some(r#"{"al_aire":"Calle","escenas":["Calle","Charla"],"directo":true,"micro":false,"celular_mudo":true,"ya_vuelvo":true}"#.to_string()),
                };
                let _ = reply.send(body);
            }
        });
        let phone = UdpSocket::bind("127.0.0.1:0").unwrap();
        phone.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
        let mut n = 0;
        let mut send = |path: &str| {
            n += 1;
            phone.send_to(&ask(KEY, [7; 8], n, path), server.address()).unwrap();
            let mut buf = [0u8; 4096];
            let (len, _) = phone.recv_from(&mut buf).expect("contesta");
            let (back, reply) = read_reply(KEY, &buf[..len]).expect("sellada");
            assert_eq!(back, n);
            reply
        };
        let mut paths: Vec<(String, Order)> = Order::PATHS.iter().map(|(p, o)| (p.to_string(), o.clone())).collect();
        paths.retain(|(p, _)| p != "directo/iniciar");
        paths.push(("escena/Charla".into(), Order::SceneOnAir("Charla".into())));
        paths.push(("efecto/susto".into(), Order::Effect("susto".into())));
        paths.push(("expresion/feliz".into(), Order::Expression("feliz".into())));
        for (path, order) in &paths {
            let reply = send(path);
            assert!(reply.ok, "{path}");
            assert_eq!(reply.why, None);
            assert_eq!(reply.state.scenes, ["Calle", "Charla"]);
            assert!(reply.state.live && !reply.state.pc_mic && reply.state.phone_muted && reply.state.brb, "{path}");
            assert_eq!(&got.try_recv().unwrap(), order, "{path}");
        }
        // Empezar desde el celular: sin los diálogos del PC, y si no puede, dice por qué.
        let reply = send("directo/iniciar");
        assert_eq!((reply.ok, reply.why.as_deref()), (false, Some("No hay destinos")));
        assert_eq!(got.try_recv().unwrap(), Order::GoLive);
        assert!(!send("no/existe").ok);
        assert!(got.try_recv().is_err(), "lo que no existe no llega al PC");
    }

    #[test]
    fn the_phone_paths_become_these_orders() {
        assert_eq!(order("escena/Charla"), Some(Order::SceneOnAir("Charla".into())), "al aire, también en modo estudio");
        assert_eq!(order("directo/iniciar"), Some(Order::GoLive), "sin diálogos en el PC");
        assert_eq!(order("celular/silencio"), Some(Order::PhoneMute));
        assert_eq!(order("ya-vuelvo/si"), Some(Order::BeRightBack(true)));
        assert_eq!(order("ya-vuelvo/no"), Some(Order::BeRightBack(false)));
        assert_eq!(order("micro"), Some(Order::Mic));
        assert_eq!(order("nada"), None);
    }

    #[test]
    fn dropping_it_frees_the_port() {
        let (tx, _rx) = async_channel::bounded::<crate::control::Request>(4);
        let server = Server::start("127.0.0.1:0".parse().unwrap(), KEY, tx.clone()).unwrap();
        let at = server.address();
        drop(server);
        assert!(Server::start(at, KEY, tx).is_ok(), "con otro código, el mismo puerto");
    }

    #[test]
    fn another_key_gets_no_answer() {
        let (tx, _rx) = async_channel::bounded::<crate::control::Request>(4);
        let server = Server::start("127.0.0.1:0".parse().unwrap(), KEY, tx).unwrap();
        let phone = UdpSocket::bind("127.0.0.1:0").unwrap();
        phone.set_read_timeout(Some(std::time::Duration::from_millis(600))).unwrap();
        phone.send_to(&ask(&"2".repeat(64), [7; 8], 1, "micro"), server.address()).unwrap();
        assert!(phone.recv_from(&mut [0u8; 64]).is_err(), "ni una palabra");
    }
}
