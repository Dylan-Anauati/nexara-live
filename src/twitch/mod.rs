//! Integración con Twitch: inicio de sesión, clave de emisión, información del
//! canal (Helix) y chat (IRC).

pub mod api;
pub mod chat;
pub mod commands;
pub mod events;
pub mod http;
pub mod live;

/// Client ID de la aplicación registrada en <https://dev.twitch.tv/console/apps>
/// (tipo de cliente «Público», categoría «Broadcasting Suite»). No es secreto,
/// pero no va en el código: así una copia compilada por otros no se presenta en
/// Twitch como esta app. Se fija al compilar (`MIDULIVE_TWITCH_CLIENT_ID` en el
/// entorno o en `.env.local`, ver `build.rs`) o al ejecutar con esa variable.
pub fn built_in() -> Option<String> {
    // Los tests nunca hablan con Twitch.
    if cfg!(test) {
        return None;
    }
    std::env::var("MIDULIVE_TWITCH_CLIENT_ID")
        .ok()
        .or_else(|| option_env!("MIDULIVE_TWITCH_CLIENT_ID").map(str::to_string))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

/// El Client ID pegado en Ajustes o, si no hay, el integrado. En ese orden: la
/// sesión de quien ya usaba el suyo sólo vale con él.
pub fn client_id(saved: &str) -> Option<String> {
    Some(saved.trim().to_string()).filter(|id| !id.is_empty()).or_else(built_in)
}

#[cfg(test)]
mod tests {
    #[test]
    fn saved_client_id_is_trimmed_and_needed() {
        assert_eq!(super::client_id(""), None);
        assert_eq!(super::client_id("   "), None);
        assert_eq!(super::client_id(" abc "), Some("abc".into()));
    }
}
