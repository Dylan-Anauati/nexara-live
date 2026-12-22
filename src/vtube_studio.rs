//! VTube Studio por su API pública: un WebSocket en este mismo equipo
//! (puerto 8001). La primera vez VTube Studio pregunta si deja entrar a
//! NEXARA LIVE; la llave que da se guarda para no volver a preguntar. Con ella,
//! NEXARA lee los atajos del modelo y los lanza (expresiones, animaciones…).
//!
//! Todo pasa en un hilo: si VTube Studio no está abierto, prueba otra vez cada
//! pocos segundos sin molestar.

use crate::websocket::Socket;
use anyhow::{Result, anyhow, bail};
use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// El que trae VTube Studio de serie.
pub const PORT: u16 = 8001;
const PLUGIN: &str = "NEXARA LIVE";
const DEVELOPER: &str = "NEXARA";
/// Lo que se espera a que la persona acepte el aviso de VTube Studio.
const ASK_WAIT: Duration = Duration::from_secs(300);
const ANSWER_WAIT: Duration = Duration::from_secs(5);
/// Cada cuánto se vuelve a leer la lista de atajos (puede cambiar de modelo).
const REFRESH: Duration = Duration::from_secs(10);
/// Sin VTube Studio, cada cuánto se prueba otra vez.
const RETRY: Duration = Duration::from_secs(5);
/// «El usuario no ha dejado entrar al plugin» en la API.
const DENIED: u64 = 50;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Apagado en NEXARA.
    #[default]
    Off,
    /// VTube Studio no está abierto o tiene la API apagada.
    Closed,
    /// Esperando a que se acepte el aviso en VTube Studio.
    Asking,
    /// Se dijo que no en VTube Studio: no se vuelve a preguntar solo.
    Denied,
    Ready,
}

/// Un atajo del modelo cargado en VTube Studio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub id: String,
    pub name: String,
    /// Pone o quita una expresión (pulsarlo otra vez la quita).
    pub toggle: bool,
}

#[derive(Default)]
struct Shared {
    status: Status,
    hotkeys: Vec<Hotkey>,
    /// Llave nueva que hay que guardar (vacía: la guardada ya no vale).
    token: Option<String>,
}

enum Command {
    Trigger(String),
    /// Volver a preguntar (tras un «no»).
    Retry,
}

/// La conexión con VTube Studio. Al soltarla se cierra.
pub struct VtubeStudio {
    tx: Sender<Command>,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
}

impl VtubeStudio {
    pub fn start(port: u16, token: String) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let shared = Arc::new(Mutex::new(Shared { status: Status::Closed, ..Shared::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_shared, thread_stop) = (shared.clone(), stop.clone());
        let spawned = std::thread::Builder::new()
            .name("midulive-vtube-studio".into())
            .spawn(move || run(port, token, &rx, &thread_shared, &thread_stop));
        if let Err(e) = spawned {
            log::warn!("No se pudo arrancar la conexión con VTube Studio: {e}");
        }
        Self { tx, shared, stop }
    }

    /// Lanza el atajo `id` del modelo (si está conectado).
    pub fn trigger(&self, id: &str) {
        if !id.is_empty() {
            let _ = self.tx.send(Command::Trigger(id.to_owned()));
        }
    }

    /// Pide permiso otra vez.
    pub fn retry(&self) {
        let _ = self.tx.send(Command::Retry);
    }

    pub fn status(&self) -> Status {
        self.shared.lock().status
    }

    pub fn hotkeys(&self) -> Vec<Hotkey> {
        self.shared.lock().hotkeys.clone()
    }

    /// La llave que haya que guardar (vacía: borrar la guardada).
    pub fn take_token(&self) -> Option<String> {
        self.shared.lock().token.take()
    }
}

impl Drop for VtubeStudio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn set(shared: &Mutex<Shared>, status: Status) {
    let mut s = shared.lock();
    s.status = status;
    if status != Status::Ready {
        s.hotkeys.clear();
    }
}

/// Espera `wait` o hasta que llegue «otra vez»; dice si llegó.
fn rest(rx: &Receiver<Command>, stop: &AtomicBool, wait: Duration) -> bool {
    // `Duration::MAX`: hasta que se pida, sin plazo.
    let until = Instant::now().checked_add(wait);
    while !stop.load(Ordering::Relaxed) && until.is_none_or(|until| Instant::now() < until) {
        // Lo que se pida lanzar sin conexión se pierde: más tarde ya no toca.
        if let Ok(Command::Retry) = rx.recv_timeout(Duration::from_millis(200)) {
            return true;
        }
    }
    false
}

fn run(port: u16, mut token: String, rx: &Receiver<Command>, shared: &Mutex<Shared>, stop: &AtomicBool) {
    let mut ask = true;
    while !stop.load(Ordering::Relaxed) {
        let mut socket = match Socket::open_local(port, "/") {
            Ok(socket) => socket,
            Err(_) => {
                set(shared, Status::Closed);
                ask |= rest(rx, stop, RETRY);
                continue;
            }
        };
        let mut session = Session { socket: &mut socket, next_id: 0, rx, stop };
        match session.run(&mut token, &mut ask, shared) {
            Ok(()) => {}
            Err(e) => log::info!("VTube Studio: {e}"),
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if shared.lock().status == Status::Denied {
            ask = rest(rx, stop, Duration::MAX);
        } else {
            set(shared, Status::Closed);
            ask |= rest(rx, stop, RETRY);
        }
    }
}

struct Session<'a> {
    socket: &'a mut Socket,
    next_id: u64,
    rx: &'a Receiver<Command>,
    stop: &'a AtomicBool,
}

impl Session<'_> {
    /// Pide algo y espera su respuesta (`data`). Un error de la API sale como
    /// `Err` con su número delante: «50: …».
    fn call(&mut self, kind: &str, data: Value, wait: Duration) -> Result<Value> {
        self.next_id += 1;
        let id = format!("nexara-{}", self.next_id);
        let request = json!({
            "apiName": "VTubeStudioPublicAPI",
            "apiVersion": "1.0",
            "requestID": id,
            "messageType": kind,
            "data": data,
        });
        self.socket.send(&request.to_string())?;
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if self.stop.load(Ordering::Relaxed) {
                bail!("parada");
            }
            for text in self.socket.receive()? {
                let Ok(answer) = serde_json::from_str::<Value>(&text) else { continue };
                if answer["requestID"].as_str() != Some(id.as_str()) {
                    continue;
                }
                if answer["messageType"] == "APIError" {
                    let code = answer["data"]["errorID"].as_u64().unwrap_or(0);
                    bail!("{code}: {}", answer["data"]["message"].as_str().unwrap_or_default());
                }
                return Ok(answer["data"].clone());
            }
        }
        Err(anyhow!("sin respuesta a {kind}"))
    }

    fn run(&mut self, token: &mut String, ask: &mut bool, shared: &Mutex<Shared>) -> Result<()> {
        let plugin = json!({ "pluginName": PLUGIN, "pluginDeveloper": DEVELOPER });
        if token.is_empty() {
            if !*ask {
                set(shared, Status::Denied);
                return Ok(());
            }
            set(shared, Status::Asking);
            match self.call("AuthenticationTokenRequest", plugin.clone(), ASK_WAIT) {
                Ok(data) => {
                    *token = data["authenticationToken"].as_str().unwrap_or_default().to_string();
                    shared.lock().token = Some(token.clone());
                }
                Err(e) if e.to_string().starts_with(&format!("{DENIED}:")) => {
                    *ask = false;
                    set(shared, Status::Denied);
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
        let mut auth = plugin;
        auth["authenticationToken"] = json!(token);
        let data = self.call("AuthenticationRequest", auth, ANSWER_WAIT)?;
        if data["authenticated"] != true {
            // La quitaron en VTube Studio: se pide otra la próxima vez.
            token.clear();
            shared.lock().token = Some(String::new());
            bail!("la llave guardada ya no vale");
        }
        *ask = true;
        set(shared, Status::Ready);
        let mut listed = Instant::now() - REFRESH;
        while !self.stop.load(Ordering::Relaxed) {
            if listed.elapsed() >= REFRESH {
                let data = self.call("HotkeysInCurrentModelRequest", json!({}), ANSWER_WAIT)?;
                shared.lock().hotkeys = hotkeys_in(&data);
                listed = Instant::now();
            }
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Command::Trigger(id)) => {
                    if let Err(e) = self.call("HotkeyTriggerRequest", json!({ "hotkeyID": id }), ANSWER_WAIT) {
                        log::info!("VTube Studio no lanzó el atajo: {e}");
                    }
                }
                Ok(Command::Retry) | Err(_) => {}
            }
            // Lo que llegue sin pedirlo se descarta; así se nota si se cierra.
            self.socket.receive()?;
        }
        Ok(())
    }
}

fn hotkeys_in(data: &Value) -> Vec<Hotkey> {
    let list = data["availableHotkeys"].as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .filter_map(|h| {
            let id = h["hotkeyID"].as_str()?.to_string();
            let name = h["name"].as_str().filter(|n| !n.is_empty()).or(h["file"].as_str()).unwrap_or(&id).to_string();
            let toggle = h["type"] == "ToggleExpression";
            Some(Hotkey { id, name, toggle })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    /// Un trozo de texto de un cliente (con máscara).
    fn read_message(stream: &mut TcpStream) -> Option<String> {
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).ok()?;
        let len = match head[1] & 0x7F {
            126 => {
                let mut b = [0u8; 2];
                stream.read_exact(&mut b).ok()?;
                u16::from_be_bytes(b) as usize
            }
            127 => {
                let mut b = [0u8; 8];
                stream.read_exact(&mut b).ok()?;
                u64::from_be_bytes(b) as usize
            }
            n => n as usize,
        };
        let mut mask = [0u8; 4];
        stream.read_exact(&mut mask).ok()?;
        let mut data = vec![0u8; len];
        stream.read_exact(&mut data).ok()?;
        data.iter_mut().zip(mask.iter().cycle()).for_each(|(b, m)| *b ^= m);
        String::from_utf8(data).ok()
    }

    fn write_message(stream: &mut TcpStream, text: &str) {
        let mut frame = vec![0x81];
        if text.len() < 126 {
            frame.push(text.len() as u8);
        } else {
            frame.push(126);
            frame.extend((text.len() as u16).to_be_bytes());
        }
        frame.extend(text.as_bytes());
        stream.write_all(&frame).unwrap();
    }

    /// Un VTube Studio de mentira, sólo en 127.0.0.1. `answer` contesta cada
    /// petición (tipo y datos) con el tipo y los datos de la respuesta.
    fn fake(answer: impl Fn(&str, &Value) -> (String, Value) + Send + 'static) -> (u16, crossbeam_channel::Receiver<(String, Value)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = crossbeam_channel::unbounded();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                    head.push(byte[0]);
                }
                stream.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n").unwrap();
                while let Some(text) = read_message(&mut stream) {
                    let request: Value = serde_json::from_str(&text).unwrap();
                    let kind = request["messageType"].as_str().unwrap().to_string();
                    let (reply, data) = answer(&kind, &request["data"]);
                    tx.send((kind, request["data"].clone())).unwrap();
                    let response = json!({ "apiName": "VTubeStudioPublicAPI", "requestID": request["requestID"], "messageType": reply, "data": data });
                    write_message(&mut stream, &response.to_string());
                }
            }
        });
        (port, rx)
    }

    fn wait_for(vts: &VtubeStudio, status: Status) {
        let until = Instant::now() + Duration::from_secs(5);
        while vts.status() != status {
            assert!(Instant::now() < until, "sigue en {:?}", vts.status());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn asks_once_then_lists_and_triggers_the_model_hotkeys() {
        let (port, seen) = fake(|kind, data| match kind {
            "AuthenticationTokenRequest" => ("AuthenticationTokenResponse".into(), json!({ "authenticationToken": "llave123" })),
            "AuthenticationRequest" => {
                let ok = data["authenticationToken"] == "llave123" && data["pluginName"] == PLUGIN;
                ("AuthenticationResponse".into(), json!({ "authenticated": ok }))
            }
            "HotkeysInCurrentModelRequest" => (
                "HotkeysInCurrentModelResponse".into(),
                json!({ "availableHotkeys": [
                    { "name": "Feliz", "type": "ToggleExpression", "file": "feliz.exp3.json", "hotkeyID": "h1" },
                    { "name": "", "type": "TriggerAnimation", "file": "saludo.motion3.json", "hotkeyID": "h2" }
                ] }),
            ),
            _ => ("HotkeyTriggerResponse".into(), json!({ "hotkeyID": data["hotkeyID"] })),
        });
        let vts = VtubeStudio::start(port, String::new());
        wait_for(&vts, Status::Ready);
        assert_eq!(vts.take_token().as_deref(), Some("llave123"), "se guarda para no volver a preguntar");
        assert_eq!(vts.take_token(), None);
        let until = Instant::now() + Duration::from_secs(5);
        while vts.hotkeys().is_empty() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(20));
        }
        let names: Vec<(String, bool)> = vts.hotkeys().into_iter().map(|h| (h.name, h.toggle)).collect();
        assert_eq!(names, [("Feliz".into(), true), ("saludo.motion3.json".into(), false)], "sin nombre, el de su archivo");
        vts.trigger("h1");
        let trigger = seen.iter().find(|(kind, _)| kind == "HotkeyTriggerRequest").unwrap();
        assert_eq!(trigger.1["hotkeyID"], "h1");
    }

    #[test]
    fn a_no_in_vtube_studio_is_not_asked_again_until_retry() {
        let (port, seen) = fake(|kind, _| match kind {
            "AuthenticationTokenRequest" => ("APIError".into(), json!({ "errorID": DENIED, "message": "User has denied API access for your plugin." })),
            _ => ("AuthenticationResponse".into(), json!({ "authenticated": false })),
        });
        let vts = VtubeStudio::start(port, String::new());
        wait_for(&vts, Status::Denied);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(seen.try_iter().filter(|(k, _)| k == "AuthenticationTokenRequest").count(), 1, "no insiste");
        vts.retry();
        let again = seen.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(again.0, "AuthenticationTokenRequest", "al pedirlo, pregunta otra vez");
    }

    #[test]
    fn a_saved_token_that_no_longer_works_is_forgotten() {
        let (port, _seen) = fake(|kind, _| match kind {
            "AuthenticationRequest" => ("AuthenticationResponse".into(), json!({ "authenticated": false })),
            _ => ("APIError".into(), json!({ "errorID": DENIED, "message": "no" })),
        });
        let vts = VtubeStudio::start(port, "vieja".into());
        let until = Instant::now() + Duration::from_secs(5);
        let token = loop {
            if let Some(token) = vts.take_token() {
                break token;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(token, "", "hay que borrarla");
    }

    #[test]
    fn without_vtube_studio_it_just_waits() {
        // Un puerto en el que nadie escucha.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let vts = VtubeStudio::start(port, String::new());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(vts.status(), Status::Closed);
        assert!(vts.hotkeys().is_empty());
        vts.trigger("h1");
    }
}
