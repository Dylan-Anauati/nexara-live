//! Claves y sesiones dentro de `config.json`: en Windows se guardan cifradas
//! para el usuario (`#[serde(with = "crate::sealed")]`). Los archivos de antes,
//! sin cifrar, se siguen leyendo y quedan cifrados al guardar.

use serde::{Deserialize, Deserializer, Serializer};
use std::cell::Cell;

#[cfg_attr(not(windows), allow(dead_code))]
const PREFIX: &str = "dpapi:";

thread_local! {
    static FAILED: Cell<bool> = const { Cell::new(false) };
}

/// Si algo leído en este hilo desde la última llamada no se pudo descifrar
/// (el archivo viene de otro PC o de otro usuario).
pub fn take_failed() -> bool {
    FAILED.replace(false)
}

pub fn serialize<S: Serializer>(text: &str, out: S) -> Result<S::Ok, S::Error> {
    #[cfg(windows)]
    if !text.is_empty() {
        match platform_windows::secret::protect(text.as_bytes()) {
            Some(data) => {
                let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
                return out.serialize_str(&format!("{PREFIX}{hex}"));
            }
            // Mejor sin cifrar, como antes, que perder la clave.
            None => log::error!("Windows no pudo cifrar una clave: se guarda sin cifrar"),
        }
    }
    out.serialize_str(text)
}

pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let text = String::deserialize(input)?;
    #[cfg(windows)]
    if let Some(hex) = text.strip_prefix(PREFIX) {
        return Ok(open(hex).unwrap_or_else(|| {
            FAILED.set(true);
            String::new()
        }));
    }
    Ok(text)
}

/// Para la clave del celular: si Windows no puede cifrarla no se guarda, y se
/// empareja otra vez.
pub mod strict {
    use super::*;

    pub use super::deserialize;

    pub fn serialize<S: Serializer>(text: &str, out: S) -> Result<S::Ok, S::Error> {
        #[cfg(windows)]
        let sealed = seal_or_nothing(text, platform_windows::secret::protect);
        #[cfg(not(windows))]
        let sealed = text;
        out.serialize_str(&sealed)
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn seal_or_nothing(text: &str, protect: impl Fn(&[u8]) -> Option<Vec<u8>>) -> String {
    if text.is_empty() {
        return String::new();
    }
    let Some(data) = protect(text.as_bytes()) else {
        log::error!("Windows no pudo cifrar la clave del celular: no se guarda");
        return String::new();
    };
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
    format!("{PREFIX}{hex}")
}

#[cfg(windows)]
fn open(hex: &str) -> Option<String> {
    let digits = hex.as_bytes();
    if digits.len() % 2 != 0 {
        return None;
    }
    let data: Option<Vec<u8>> =
        digits.chunks(2).map(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 16).ok()).collect();
    String::from_utf8(platform_windows::secret::unprotect(&data?)?).ok()
}

#[cfg(all(test, windows))]
mod tests {
    use crate::config::{Config, KickAccount, TwitchAccount, YouTubeAccount};

    /// Una configuración con un valor reconocible en cada campo secreto.
    fn full() -> Config {
        let mut c = Config::default();
        c.destinations[0].key = "SECRETO-destino".into();
        c.streamelements_token = "SECRETO-se".into();
        c.donations.code = "https://don.example#SECRETO-don".into();
        c.control.key = "SECRETO-control".into();
        c.phone_camera.key = "SECRETO-celular".into();
        c.youtube_client.secret = "SECRETO-yt".into();
        c.kick_client.secret = "SECRETO-kick".into();
        let (access_token, refresh_token) = ("SECRETO-a".to_string(), "SECRETO-ñ".to_string());
        c.kick = Some(KickAccount {
            slug: "ana".into(),
            access_token: access_token.clone(),
            refresh_token: refresh_token.clone(),
            can_chat: true,
        });
        c.youtube = Some(YouTubeAccount {
            channel_id: "UC1".into(),
            title: "Ana".into(),
            access_token: access_token.clone(),
            refresh_token: refresh_token.clone(),
        });
        c.twitch = Some(TwitchAccount {
            user_id: "1".into(),
            login: "ana".into(),
            display_name: "Ana".into(),
            access_token,
            refresh_token,
        });
        c
    }

    #[test]
    fn no_secret_is_written_in_the_clear_and_all_come_back() {
        let config = full();
        let saved = serde_json::to_string(&config).unwrap();
        assert!(!saved.contains("SECRETO"));
        assert_eq!(saved.matches(super::PREFIX).count(), 13);
        let back: Config = serde_json::from_str(&saved).unwrap();
        assert_eq!(back, config);
        assert!(!super::take_failed());
    }

    #[test]
    fn without_windows_encryption_nothing_is_saved() {
        assert_eq!(super::seal_or_nothing("SECRETO", |_| None), "");
        assert_eq!(super::seal_or_nothing("SECRETO", |_| Some(vec![1, 255])), "dpapi:01ff");
    }

    #[test]
    fn old_files_in_the_clear_are_read() {
        let old: Config = serde_json::from_str(r#"{"streamelements_token":"abc","control":{"key":"k"}}"#).unwrap();
        assert_eq!((old.streamelements_token.as_str(), old.control.key.as_str()), ("abc", "k"));
        assert!(!super::take_failed());
    }

    #[test]
    fn a_secret_from_another_pc_is_left_empty_and_noticed() {
        for bad in ["dpapi:00ff", "dpapi:0", "dpapi:ñ", "dpapi:"] {
            let json = serde_json::json!({ "streamelements_token": bad }).to_string();
            let config: Config = serde_json::from_str(&json).unwrap();
            assert_eq!(config.streamelements_token, "");
            assert!(super::take_failed(), "{bad}");
        }
    }
}
