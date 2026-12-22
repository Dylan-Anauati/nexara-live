//! Cifra y firma mensajes cortos (tarjetas del encuentro, órdenes del mando).
//! AES-256-GCM con una clave derivada para cada uso. Lo mismo en la app Android (`Seal.kt`).
//! Sale `nonce(12) ‖ cifrado ‖ etiqueta(16)`.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};

use crate::pairing::derive;

/// Lo más largo que se intenta abrir: lo que llega de la red puede ser cualquier cosa.
pub const MAX: usize = 4096;
const NONCE: usize = 12;
const TAG: usize = 16;

fn cipher(key: &str, purpose: &str) -> Aes256Gcm {
    let hex = derive(key, purpose);
    let bytes: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0)).collect();
    Aes256Gcm::new_from_slice(&bytes).expect("32 bytes")
}

/// Cifra y firma `plain`; `aad` se firma pero no viaja.
pub fn seal(key: &str, purpose: &str, aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let mut nonce = [0; NONCE];
    // Sin azar no se puede cifrar con seguridad: mejor no enviar nada que repetir un nonce.
    getrandom::fill(&mut nonce).expect("el sistema da números al azar");
    seal_with(key, purpose, aad, plain, nonce)
}

fn seal_with(key: &str, purpose: &str, aad: &[u8], plain: &[u8], nonce: [u8; NONCE]) -> Vec<u8> {
    let sealed = cipher(key, purpose)
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad })
        .expect("AES-GCM cifra cualquier mensaje corto");
    [&nonce[..], &sealed].concat()
}

/// Lo que se selló con la misma clave, uso y `aad`; si no, `None`.
pub fn open(key: &str, purpose: &str, aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < NONCE + TAG || sealed.len() > MAX {
        return None;
    }
    let (nonce, rest) = sealed.split_at(NONCE);
    cipher(key, purpose).decrypt(Nonce::from_slice(nonce), Payload { msg: rest, aad }).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    #[test]
    fn opens_what_it_seals() {
        let sealed = seal(KEY, "meet", b"sala", b"hola celular");
        assert_eq!(open(KEY, "meet", b"sala", &sealed).as_deref(), Some(&b"hola celular"[..]));
        assert_ne!(seal(KEY, "meet", b"sala", b"hola celular"), sealed, "cada vez con otro nonce");
    }

    #[test]
    fn another_purpose_or_aad_does_not_open() {
        let sealed = seal(KEY, "meet", b"sala", b"hola");
        assert_eq!(open(KEY, "control", b"sala", &sealed), None);
        assert_eq!(open(KEY, "meet", b"otra", &sealed), None);
        assert_eq!(open(&"1".repeat(64), "meet", b"sala", &sealed), None);
    }

    #[test]
    fn a_changed_byte_does_not_open() {
        let sealed = seal(KEY, "meet", b"sala", b"hola");
        for i in 0..sealed.len() {
            let mut bad = sealed.clone();
            bad[i] ^= 1;
            assert_eq!(open(KEY, "meet", b"sala", &bad), None, "byte {i}");
        }
        assert_eq!(open(KEY, "meet", b"sala", &sealed[..20]), None);
        assert_eq!(open(KEY, "meet", b"sala", &[]), None);
    }

    #[test]
    fn too_big_is_refused() {
        assert_eq!(open(KEY, "meet", b"sala", &vec![0; MAX + 1]), None);
    }

    #[test]
    fn same_vector_as_the_phone() {
        let nonce: [u8; 12] = std::array::from_fn(|i| i as u8);
        let hex: String = seal_with(KEY, "meet", b"sala", b"hola celular", nonce).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "000102030405060708090a0beb617ed52ee229dc3de5052c6bd4d750a3780a309444469743cd146c");
    }
}
