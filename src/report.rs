//! Informe para pedir ayuda: versión, equipo, ajustes básicos y el final del
//! registro, en un archivo de texto que el usuario revisa y envía él mismo.
//! Nada sale del equipo desde aquí, y las claves se tapan antes de escribirlo.

use crate::config::{Config, SourceKind};
use crate::i18n::tr;
use std::path::{Path, PathBuf};

/// A quién se envía.
pub const EMAIL: &str = "soporte@nexara.lat";
/// Lo que se incluye del final del registro.
const MAX_LOG: u64 = 300 * 1024;
/// Más cortos que esto no se buscan: taparían palabras corrientes.
const MIN_SECRET: usize = 6;
const HIDDEN: &str = "[oculto]";

/// Escribe el informe en el escritorio y devuelve dónde.
pub fn create(config: &Config) -> std::io::Result<PathBuf> {
    crate::logging::flush();
    let log = crate::logging::path().map(tail).unwrap_or_default();
    let text = redact(&format!("{}\n\n{log}", summary(config)), &secrets(config), &personal());
    let dir = dirs::desktop_dir()
        .filter(|dir| dir.is_dir())
        .or_else(dirs::document_dir)
        .ok_or_else(|| std::io::Error::other(tr("No hay escritorio donde guardarlo", "No desktop to save it to")))?;
    let name = chrono::Local::now().format("NEXARA LIVE informe %Y-%m-%d %H-%M-%S.txt").to_string();
    let path = dir.join(name);
    std::fs::write(&path, text)?;
    Ok(path)
}

fn tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        let start = file.metadata()?.len().saturating_sub(MAX_LOG);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(MAX_LOG).read_to_end(&mut bytes)?;
        // La primera línea puede estar cortada, y con ella una clave.
        if start > 0 {
            let cut = bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| i + 1);
            bytes.drain(..cut);
        }
        Ok(bytes)
    };
    read().map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

fn summary(config: &Config) -> String {
    let kinds = |kind: &SourceKind| {
        let name = format!("{kind:?}");
        name.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default().to_string()
    };
    let mut sources = std::collections::BTreeMap::<String, usize>::new();
    for source in config.scenes.iter().flat_map(|scene| &scene.sources) {
        *sources.entry(kinds(&source.kind)).or_default() += 1;
    }
    let sources: Vec<String> = sources.into_iter().map(|(name, n)| format!("{name} {n}")).collect();
    let destinations: Vec<&str> = config.destinations.iter().filter(|d| d.enabled).map(|d| d.platform.label()).collect();
    let system = |name: &str| ::platform::process::sysctl_string(name).unwrap_or_else(|| "?".into());
    #[cfg(windows)]
    let (gpu, store) = (
        ::platform::d3d::shared().and_then(|gpu| gpu.adapter_info()).map(|gpu| {
            format!("{} · {} · {} MB", gpu.name, gpu.driver_version.as_deref().unwrap_or("?"), gpu.dedicated_memory / (1024 * 1024))
        }),
        ::platform::process::is_packaged(),
    );
    #[cfg(not(windows))]
    let (gpu, store) = (None::<String>, false);
    let memory = ::platform::process::sysctl_u64("hw.memsize").unwrap_or(0) / (1024 * 1024 * 1024);
    format!(
        "{}\n\nNEXARA LIVE {}{}\nSistema: {}\nProcesador: {} · {memory} GB\nGráfica: {}\nLienzo: {}x{} a {} fps · vertical {}\nCodificador: {:?} · {} kbps\nEscenas: {} · Fuentes: {}\nDestinos activados: {}\nModo simple: {} · Bot: {}",
        tr(
            "INFORME DE NEXARA LIVE. Las claves y tu nombre de usuario de Windows están tapados. Revísalo antes de enviarlo: puede incluir nombres de canales, dispositivos y archivos.",
            "NEXARA LIVE REPORT. Keys and your Windows user name are hidden. Look it over before sending it: it may include names of channels, devices and files.",
        ),
        env!("CARGO_PKG_VERSION"),
        if store { " (Microsoft Store)" } else { "" },
        system("kern.osproductversion"),
        system("machdep.cpu.brand_string"),
        gpu.unwrap_or_else(|| "?".into()),
        config.video.width,
        config.video.height,
        config.video.fps,
        if config.vertical.enabled { "sí" } else { "no" },
        config.output.encoder,
        config.output.video_bitrate_kbps,
        config.scenes.len(),
        sources.join(", "),
        destinations.join(", "),
        config.ui.simple,
        config.bot.enabled,
    )
}

/// Todo lo que da acceso a algo, para taparlo si aparece en el registro.
fn secrets(config: &Config) -> Vec<String> {
    let mut all: Vec<String> = config.destinations.iter().map(|d| d.key.clone()).collect();
    all.extend([
        config.streamelements_token.clone(),
        config.donations.code.clone(),
        config.donations.code.split('#').nth(1).unwrap_or_default().to_string(),
        config.control.key.clone(),
        config.youtube_client.secret.clone(),
        config.kick_client.secret.clone(),
        config.show.vtube_studio.token.clone(),
    ]);
    if let Some(a) = &config.twitch {
        all.extend([a.access_token.clone(), a.refresh_token.clone()]);
    }
    if let Some(a) = &config.youtube {
        all.extend([a.access_token.clone(), a.refresh_token.clone()]);
    }
    if let Some(a) = &config.kick {
        all.extend([a.access_token.clone(), a.refresh_token.clone()]);
    }
    let mut all: Vec<String> = all.into_iter().map(|s| s.trim().to_string()).filter(|s| s.len() >= MIN_SECRET).collect();
    // Las largas primero: una puede contener a otra.
    all.sort_by_key(|s| std::cmp::Reverse(s.len()));
    all.dedup();
    all
}

/// El nombre de usuario de Windows, que va en las rutas.
fn personal() -> Vec<String> {
    let user = dirs::home_dir().and_then(|home| Some(home.file_name()?.to_string_lossy().into_owned()));
    user.into_iter().filter(|u| u.chars().count() >= 3).collect()
}

fn redact(text: &str, secrets: &[String], personal: &[String]) -> String {
    let mut text = text.to_string();
    for secret in secrets {
        text = text.replace(secret, HIDDEN);
    }
    for name in personal {
        text = text.replace(name, "[usuario]");
    }
    text.split_inclusive(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | ','))
        .map(|word| {
            let end = word.chars().next_back().filter(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | ','));
            let body = &word[..word.len() - end.map_or(0, char::len_utf8)];
            let end = end.map(String::from).unwrap_or_default();
            format!("{}{end}", hide(body))
        })
        .collect()
}

/// De una dirección deja sólo el servidor, y tapa lo que parezca un token.
fn hide(word: &str) -> String {
    if let Some((scheme, rest)) = word.split_once("://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = host.rsplit('@').next().unwrap_or_default();
        let more = if rest.len() > host.len() { "/…" } else { "" };
        return format!("{scheme}://{host}{more}");
    }
    let mut out = String::with_capacity(word.len());
    let mut run = String::new();
    let close = |run: &mut String, out: &mut String| {
        let token = run.len() >= 24 && run.contains(|c: char| c.is_ascii_digit()) && run.contains(|c: char| c.is_ascii_alphabetic());
        out.push_str(if token { HIDDEN } else { run });
        run.clear();
    };
    for c in word.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
            run.push(c);
        } else {
            close(&mut run, &mut out);
            out.push(c);
        }
    }
    close(&mut run, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TwitchAccount;

    #[test]
    fn no_key_gets_into_the_report() {
        let mut config = Config::default();
        config.destinations[0].key = "corta-9".into();
        config.streamelements_token = "un token con espacios".into();
        config.donations.code = "https://don.example#laclave".into();
        config.twitch = Some(TwitchAccount {
            user_id: "1".into(),
            login: "ana".into(),
            display_name: "Ana".into(),
            access_token: "acceso".into(),
            refresh_token: "renueva".into(),
        });
        let log = "a corta-9 b un token con espacios c laclave d acceso e renueva f";
        let text = redact(log, &secrets(&config), &[]);
        assert_eq!(text, "a [oculto] b [oculto] c [oculto] d [oculto] e [oculto] f");
        assert!(!summary(&config).contains("corta-9"));
    }

    #[test]
    fn addresses_tokens_and_the_user_are_hidden() {
        let text = redact(
            "GET https://u:p@se.com/overlay/SECRETO?x=1 en C:\\Users\\maria\\Videos\\clip.mp4 live_123456_AbCdEfGhIjKlMnOp (wss://a.tv/k) listo",
            &[],
            &["maria".into()],
        );
        assert_eq!(text, "GET https://se.com/… en C:\\Users\\[usuario]\\Videos\\clip.mp4 [oculto] (wss://a.tv/…) listo");
        let plain = "2026-12-18 11:46:08.842 [INFO] Virtual camera open: Format { width: 1920, fps: 30.00003 }\nnexara_live::engine::windows::compositor\n";
        assert_eq!(redact(plain, &[], &[]), plain);
    }
}
