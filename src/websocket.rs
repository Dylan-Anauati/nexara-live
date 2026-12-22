//! WebSocket mínimo (RFC 6455, cliente) sobre el mismo TLS que el resto: sólo
//! mensajes de texto, para el chat de Kick y las donaciones de StreamElements.

use crate::i18n::tr;
use crate::twitch::http;
use anyhow::{Result, anyhow, bail};
use std::io::{ErrorKind, Read, Write};
use std::ops::Range;
use std::time::{Duration, Instant};

/// Plazo de cada lectura: cada cuánto vuelve [`Socket::receive`] sin nada.
const POLL: Duration = Duration::from_millis(250);
const MAX_MESSAGE: usize = 1024 * 1024;

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("{e}"))?;
    Ok(bytes)
}

/// Lo que lleva los bytes: TLS hacia fuera, TCP sin cifrar dentro del equipo.
trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

pub struct Socket {
    stream: Box<dyn Conn>,
    pending: Vec<u8>,
    /// Mensaje que llega en varios trozos.
    partial: Vec<u8>,
    last_data: Instant,
}

fn closed() -> anyhow::Error {
    anyhow!(tr("El servidor de chat cerró la conexión", "The chat server closed the connection"))
}

impl Socket {
    pub fn open(host: &str, path: &str) -> Result<Self> {
        let mut stream = http::tls_connect(host, 443, Duration::from_secs(10))?;
        let pending = handshake(&mut stream, host, path)?;
        stream.sock.set_read_timeout(Some(POLL))?;
        Ok(Self { stream: Box::new(stream), pending, partial: Vec::new(), last_data: Instant::now() })
    }

    /// Sin cifrar, a un programa de este mismo equipo (VTube Studio).
    pub fn open_local(port: u16, path: &str) -> Result<Self> {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let pending = handshake(&mut stream, &format!("127.0.0.1:{port}"), path)?;
        stream.set_read_timeout(Some(POLL))?;
        Ok(Self { stream: Box::new(stream), pending, partial: Vec::new(), last_data: Instant::now() })
    }

    pub fn send(&mut self, text: &str) -> Result<()> {
        self.send_frame(0x1, text.as_bytes())
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<()> {
        self.stream.write_all(&encode_frame(opcode, payload, random()?))?;
        self.stream.flush()?;
        Ok(())
    }

    /// Tiempo sin recibir nada, ni siquiera un PING.
    pub fn silence(&self) -> Duration {
        self.last_data.elapsed()
    }

    /// Los mensajes que hayan llegado; ninguno si se agota el plazo.
    pub fn receive(&mut self) -> Result<Vec<String>> {
        // Lo que llegó pegado a las cabeceras no espera a otra lectura.
        if decode_frame(&self.pending)?.is_none() {
            let mut buf = [0u8; 16 * 1024];
            match self.stream.read(&mut buf) {
                Ok(0) => return Err(closed()),
                Ok(n) => {
                    self.last_data = Instant::now();
                    self.pending.extend_from_slice(&buf[..n]);
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                    return Ok(Vec::new());
                }
                Err(e) => return Err(anyhow!(e).context(tr("Conexión del chat perdida", "Chat connection lost"))),
            }
        }
        let mut out = Vec::new();
        let mut used = 0;
        while let Some(frame) = decode_frame(&self.pending[used..])? {
            let payload = self.pending[used + frame.payload.start..used + frame.payload.end].to_vec();
            used += frame.payload.end;
            match frame.opcode {
                0x0..=0x2 => {
                    self.partial.extend_from_slice(&payload);
                    if self.partial.len() > MAX_MESSAGE {
                        bail!("{}", tr("Respuesta demasiado grande", "Response too large"));
                    }
                    if frame.last {
                        out.push(String::from_utf8_lossy(&std::mem::take(&mut self.partial)).into_owned());
                    }
                }
                0x8 => return Err(closed()),
                0x9 => self.send_frame(0xA, &payload)?,
                _ => {}
            }
        }
        self.pending.drain(..used);
        Ok(out)
    }
}

/// Pide pasar a WebSocket; devuelve lo que llegó detrás de las cabeceras.
fn handshake(stream: &mut (impl Read + Write), host: &str, path: &str) -> Result<Vec<u8>> {
    let key = base64(&random::<16>()?);
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    let mut pending = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        if let Some(at) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if pending.len() > 16 * 1024 {
            bail!("{}", tr("Cabeceras HTTP demasiado grandes", "HTTP headers too large"));
        }
        match stream.read(&mut buf)? {
            0 => return Err(closed()),
            n => pending.extend_from_slice(&buf[..n]),
        }
    };
    let status = String::from_utf8_lossy(&pending[..head_end]).lines().next().unwrap_or_default().to_string();
    if status.split(' ').nth(1) != Some("101") {
        bail!("{}", trf!("El servidor de chat rechazó la conexión ({status})", "The chat server rejected the connection ({status})"));
    }
    pending.drain(..head_end);
    Ok(pending)
}

fn encode_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut frame = vec![0x80 | opcode];
    match payload.len() {
        n if n < 126 => frame.push(0x80 | n as u8),
        n if n <= u16::MAX as usize => {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    frame
}

struct Frame {
    last: bool,
    opcode: u8,
    payload: Range<usize>,
}

/// El primer trozo de `data`, si está entero. Los del servidor van sin máscara.
fn decode_frame(data: &[u8]) -> Result<Option<Frame>> {
    let [first, second, ..] = data else { return Ok(None) };
    if second & 0x80 != 0 {
        bail!("WebSocket: trozo con máscara");
    }
    let (start, len) = match second & 0x7F {
        126 => match data.get(2..4) {
            Some(b) => (4, u16::from_be_bytes([b[0], b[1]]) as u64),
            None => return Ok(None),
        },
        127 => match data.get(2..10) {
            Some(b) => (10, u64::from_be_bytes(b.try_into().expect("8 bytes"))),
            None => return Ok(None),
        },
        n => (2, n as u64),
    };
    if len > MAX_MESSAGE as u64 {
        bail!("{}", tr("Respuesta demasiado grande", "Response too large"));
    }
    let end = start + len as usize;
    Ok((data.len() >= end).then_some(Frame { last: first & 0x80 != 0, opcode: first & 0x0F, payload: start..end }))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | *b as u32) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_frames() {
        assert_eq!(base64(b"the sample nonce"), "dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(encode_frame(0x1, b"Hello", [0x37, 0xfa, 0x21, 0x3d]), [0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58]);
        let frame = decode_frame(b"\x81\x05Hello\x81").unwrap().unwrap();
        assert!(frame.last && frame.opcode == 1 && frame.payload == (2..7));
        assert!(decode_frame(b"\x81\x05Hel").unwrap().is_none());
        let mut long = vec![0x01, 126, 1, 0];
        long.extend([b'a'; 256]);
        let frame = decode_frame(&long).unwrap().unwrap();
        assert!(!frame.last && frame.payload == (4..260));
        assert!(decode_frame(&[0x81, 127, 0, 0, 0, 1, 0, 0, 0, 0]).is_err());
    }
}
