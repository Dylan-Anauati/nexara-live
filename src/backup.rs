//! Copia de seguridad: un archivo con escenas, ajustes, alertas, transiciones,
//! puntos del bot e historial, y los archivos que usan. Sin claves ni cuentas.
//!
//! Cambiar el perfil con la app abierta lo pisaría el siguiente guardado: lo
//! nuevo se prepara en `restaurar`, junto a la configuración, y se pone en su
//! sitio al volver a abrir la app ([`apply_pending`]). Lo que había queda en
//! una carpeta `antes-de-restaurar-…`.

use crate::config::{Config, Scene, Source, SourceKind};
use crate::i18n::tr;
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

pub const EXTENSION: &str = "nexaralive";
/// Argumento con el que la app se vuelve a abrir a sí misma.
pub const REOPEN_FLAG: &str = "--reabrir";

const MAGIC: &[u8; 18] = b"NEXARALIVE-COPIA1\n";
const MAX_HEADER: u64 = 64 * 1024 * 1024;
const CONFIG: &str = "config.json";
const DATA: [&str; 2] = ["puntos.json", "directos.json"];
/// Carpetas del perfil que van enteras.
const FOLDERS: [&str; 3] = ["alertas", "escenas", "transiciones"];
/// Archivos de fuera del perfil que usan las escenas.
const OUTSIDE: &str = "copia";
const STAGE: &str = "restaurar";
const READY: &str = "listo";
/// Delante de una ruta que está dentro del perfil.
const HERE: &str = "{perfil}/";

#[derive(Debug, Serialize, Deserialize)]
struct Header {
    version: String,
    /// Segundos Unix.
    created: i64,
    files: Vec<Entry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    /// Con `/`, dentro del perfil.
    name: String,
    size: u64,
}

/// Lo que trae una copia, para enseñarlo antes de ponerla.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub created: i64,
    pub scenes: Vec<String>,
    pub files: usize,
}

fn profile() -> PathBuf {
    Config::path().parent().map(Path::to_path_buf).unwrap_or_default()
}

/// Sin claves ni cuentas.
fn without_accounts(config: &Config) -> Config {
    let mut config = config.clone();
    config.destinations.iter_mut().for_each(|d| d.key.clear());
    (config.twitch, config.youtube, config.kick) = (None, None, None);
    config.youtube_client = Default::default();
    config.kick_client = Default::default();
    config.streamelements_token.clear();
    config.donations.code.clear();
    config.donations.seen = None;
    config.control.key.clear();
    config.phone.key.clear();
    config.phone_camera.key.clear();
    config
}

/// Pone en `config` las claves y las cuentas de este equipo.
fn keep_accounts(config: &mut Config, here: &Config) {
    for d in config.destinations.iter_mut().filter(|d| d.key.is_empty()) {
        if let Some(own) = here.destinations.iter().find(|own| own.platform == d.platform && own.name == d.name) {
            d.key = own.key.clone();
        }
    }
    (config.twitch, config.youtube, config.kick) = (here.twitch.clone(), here.youtube.clone(), here.kick.clone());
    (config.youtube_client, config.kick_client) = (here.youtube_client.clone(), here.kick_client.clone());
    if !here.twitch_client.is_empty() {
        config.twitch_client = here.twitch_client.clone();
    }
    config.streamelements_token = here.streamelements_token.clone();
    (config.donations.code, config.donations.seen) = (here.donations.code.clone(), here.donations.seen);
    config.control.key = here.control.key.clone();
    config.control.enabled &= !config.control.key.is_empty();
    config.phone.key = here.phone.key.clone();
    config.phone_camera.key = here.phone_camera.key.clone();
    config.phone.enabled &= !config.phone.key.is_empty();
    config.last_version = here.last_version.clone();
    if !Path::new(&config.output.record_dir).is_dir() {
        config.output.record_dir = here.output.record_dir.clone();
    }
}

/// Cada texto de `value`, para leerlo o cambiarlo.
fn each_text(value: &mut Value, change: &mut impl FnMut(&mut String)) {
    match value {
        Value::String(text) => change(text),
        Value::Array(all) => all.iter_mut().for_each(|v| each_text(v, change)),
        Value::Object(all) => all.values_mut().for_each(|v| each_text(v, change)),
        _ => {}
    }
}

/// Los archivos de `dir`, también los de sus carpetas, con su nombre desde `root`.
fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let (path, Ok(kind)) = (entry.path(), entry.file_type()) else { continue };
        if kind.is_dir() {
            walk(root, &path, out);
        } else if kind.is_file()
            && let Some(name) = inside(root, &path)
        {
            out.push((name, path));
        }
    }
}

/// El nombre de `path` dentro de `root`, con `/`.
fn inside(root: &Path, path: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|c| match c {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    parts.filter(|p| !p.is_empty()).map(|p| p.join("/"))
}

/// Guarda la copia en `to`.
pub fn save(config: &Config, to: &Path) -> Result<()> {
    let root = profile();
    let mut files = Vec::new();
    for folder in FOLDERS {
        walk(&root, &root.join(folder), &mut files);
    }
    let mut data = serde_json::to_value(without_accounts(config))?;
    let mut outside: HashMap<PathBuf, String> = HashMap::new();
    each_text(&mut data, &mut |text| {
        let path = Path::new(text.as_str());
        // Una ruta, no un texto que se llame como un archivo.
        if !path.is_absolute() || !path.is_file() {
            return;
        }
        let name = match inside(&root, path) {
            Some(name) if files.iter().any(|(n, _)| *n == name) => name,
            _ => {
                let next = outside.len() + 1;
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                outside.entry(path.to_path_buf()).or_insert_with(|| format!("{OUTSIDE}/{next}-{name}")).clone()
            }
        };
        *text = format!("{HERE}{name}");
    });
    files.extend(outside.into_iter().map(|(path, name)| (name, path)));
    files.extend(DATA.iter().map(|name| (name.to_string(), root.join(name))).filter(|(_, path)| path.is_file()));

    let data = serde_json::to_vec(&data)?;
    let mut header = Header {
        version: env!("CARGO_PKG_VERSION").into(),
        created: chrono::Utc::now().timestamp(),
        files: vec![Entry { name: CONFIG.into(), size: data.len() as u64 }],
    };
    for (name, path) in &files {
        header.files.push(Entry { name: name.clone(), size: std::fs::metadata(path)?.len() });
    }
    // Entera o nada: no se pisa una copia buena con una a medias.
    let temp = to.with_extension("nexaralive-a-medias");
    let written = (|| -> Result<()> {
        let mut out = BufWriter::new(File::create(&temp)?);
        let head = serde_json::to_vec(&header)?;
        out.write_all(MAGIC)?;
        out.write_all(&(head.len() as u64).to_le_bytes())?;
        out.write_all(&head)?;
        out.write_all(&data)?;
        for ((name, path), entry) in files.iter().zip(&header.files[1..]) {
            let copied = std::io::copy(&mut File::open(path)?.take(entry.size), &mut out)?;
            ensure!(copied == entry.size, "{name}");
        }
        out.into_inner()?.sync_all()?;
        std::fs::rename(&temp, to)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Un nombre de la copia que se puede escribir: sólo dentro de lo conocido.
fn safe(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    let good = |p: &&str| {
        !p.is_empty()
            && !p.ends_with(['.', ' '])
            && !p.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            && !p.chars().any(char::is_control)
    };
    let known = match parts.as_slice() {
        [file] => *file == CONFIG || DATA.contains(file),
        [folder, ..] => FOLDERS.contains(folder) || *folder == OUTSIDE,
        [] => false,
    };
    known && parts.iter().all(good)
}

/// Prepara la copia `from`. No cambia nada hasta [`confirm`] y volver a abrir.
pub fn prepare(from: &Path, here: &Config) -> Result<Summary> {
    let not_ours = || tr("Este archivo no es una copia de NEXARA LIVE", "This file isn't a NEXARA LIVE backup");
    let mut input = BufReader::new(File::open(from)?);
    let mut magic = [0; MAGIC.len()];
    input.read_exact(&mut magic).context(not_ours())?;
    ensure!(&magic == MAGIC, "{}", not_ours());
    let mut size = [0; 8];
    input.read_exact(&mut size).context(not_ours())?;
    let size = u64::from_le_bytes(size);
    ensure!(size <= MAX_HEADER, "{}", not_ours());
    let mut head = Vec::new();
    (&mut input).take(size).read_to_end(&mut head)?;
    let header: Header = serde_json::from_slice(&head).context(not_ours())?;
    ensure!(
        header.files.iter().all(|f| safe(&f.name)) && header.files.iter().filter(|f| f.name == CONFIG).count() == 1,
        "{}",
        not_ours()
    );
    let stage = new_stage()?;
    let unpacked = (|| -> Result<Summary> {
        for file in &header.files {
            let path = stage.join(&file.name);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let copied = std::io::copy(&mut (&mut input).take(file.size), &mut File::create(&path)?)?;
            if copied != file.size {
                bail!("{}", tr("La copia está incompleta: vuelve a copiar el archivo", "The backup is incomplete: copy the file again"));
            }
        }
        let root = profile();
        let mut data: Value = serde_json::from_slice(&std::fs::read(stage.join(CONFIG))?).context(not_ours())?;
        each_text(&mut data, &mut |text| {
            if let Some(name) = text.strip_prefix(HERE).filter(|name| safe(name)) {
                *text = name.split('/').fold(root.clone(), |path, part| path.join(part)).to_string_lossy().into_owned();
            }
        });
        let mut config: Config = serde_json::from_value(data).context(not_ours())?;
        keep_accounts(&mut config, here);
        config.normalize();
        write_config(&stage, &config)?;
        Ok(Summary {
            created: header.created,
            scenes: config.scenes.iter().map(|s| s.name.clone()).collect(),
            files: header.files.len() - 1,
        })
    })();
    if unpacked.is_err() {
        cancel();
    }
    unpacked
}

/// Prepara una configuración entera (la importada de OBS).
pub fn prepare_config(config: &Config) -> Result<()> {
    write_config(&new_stage()?, config)
}

fn write_config(stage: &Path, config: &Config) -> Result<()> {
    Ok(std::fs::write(stage.join(CONFIG), serde_json::to_vec_pretty(config)?)?)
}

fn new_stage() -> Result<PathBuf> {
    cancel();
    let stage = profile().join(STAGE);
    std::fs::create_dir_all(&stage)?;
    Ok(stage)
}

/// Lo preparado se pondrá al volver a abrir la app.
pub fn confirm() -> Result<()> {
    Ok(std::fs::write(profile().join(STAGE).join(READY), "")?)
}

/// Olvida lo preparado.
pub fn cancel() {
    let _ = std::fs::remove_dir_all(profile().join(STAGE));
}

/// Al abrir, antes de leer la configuración: pone lo preparado en su sitio.
pub fn apply_pending() {
    let root = profile();
    let stage = root.join(STAGE);
    if !stage.is_dir() {
        return;
    }
    if !stage.join(READY).is_file() {
        // Se cerró sin confirmar.
        return cancel();
    }
    let old = root.join(chrono::Local::now().format("antes-de-restaurar-%Y%m%d-%H%M%S").to_string());
    match swap(&root, &stage, &old) {
        Ok(()) => log::info!("Perfil cambiado; lo de antes, en {}", old.display()),
        Err(e) => log::error!("No se pudo cambiar el perfil, se queda el de antes: {e}"),
    }
    cancel();
}

/// Cambia cada cosa de `stage` por la de `root`, que pasa a `old`. Si algo
/// falla, lo deja todo como estaba.
fn swap(root: &Path, stage: &Path, old: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(old)?;
    // Lo ya cambiado: dónde va, dónde quedó lo de antes y si lo nuevo ya está.
    let mut done: Vec<(PathBuf, Option<PathBuf>, bool)> = Vec::new();
    let mut all = || -> std::io::Result<()> {
        for entry in std::fs::read_dir(stage)? {
            let name = entry?.file_name();
            if name == READY {
                continue;
            }
            let here = root.join(&name);
            let mut kept = None;
            if here.exists() {
                std::fs::rename(&here, old.join(&name))?;
                kept = Some(old.join(&name));
            }
            done.push((here.clone(), kept, false));
            std::fs::rename(stage.join(&name), &here)?;
            if let Some(last) = done.last_mut() {
                last.2 = true;
            }
        }
        Ok(())
    };
    let result = all();
    if result.is_err() {
        for (here, kept, placed) in done.into_iter().rev() {
            if placed {
                let _ = if here.is_dir() { std::fs::remove_dir_all(&here) } else { std::fs::remove_file(&here) };
            }
            if let Some(kept) = kept {
                let _ = std::fs::rename(kept, here);
            }
        }
    }
    result
}

/// Abre otra vez la app en cuanto se cierre ésta, con el mismo perfil.
pub fn reopen_when_closed() -> Result<()> {
    let exe = std::env::current_exe()?;
    std::process::Command::new(&exe)
        .arg(REOPEN_FLAG)
        .arg(std::process::id().to_string())
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .spawn()?;
    Ok(())
}

/// Con [`REOPEN_FLAG`], espera a que se cierre la de antes.
pub fn wait_for_previous(args: &[String]) {
    let Some(at) = args.iter().position(|a| a == REOPEN_FLAG) else { return };
    let Some(pid) = args.get(at + 1).and_then(|p| p.parse::<u32>().ok()) else { return };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while ::platform::process::is_alive(pid) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Lo importado de OBS detrás de las escenas que ya hay: no cambia ni el lienzo
/// ni la calidad, y las posiciones se ajustan al lienzo de aquí.
pub fn add_scenes(here: &Config, imported: &Config) -> Config {
    let mut config = here.clone();
    let scale = |from: u32, to: u32| to as f32 / from.max(1) as f32;
    let (sx, sy) = (scale(imported.video.width, here.video.width), scale(imported.video.height, here.video.height));
    let fit = |source: &mut Source| {
        (source.x, source.w) = (source.x * sx, source.w * sx);
        (source.y, source.h) = (source.y * sy, source.h * sy);
        match &mut source.kind {
            SourceKind::Text { size, .. } => *size *= sx,
            SourceKind::Countdown(c) => c.style.size *= sx,
            _ => {}
        }
    };
    for scene in &imported.scenes {
        let mut scene: Scene = scene.clone();
        if here.scenes.iter().any(|s| s.name == scene.name) {
            scene.name += " (OBS)";
        }
        scene.sources.iter_mut().for_each(fit);
        config.scenes.push(scene);
    }
    for d in &imported.destinations {
        if !config.destinations.iter().any(|own| own.platform == d.platform && own.server == d.server) {
            config.destinations.push(d.clone());
        }
    }
    config.normalize();
    config.ensure_vertical_layouts();
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Platform, TwitchAccount, use_test_dir};

    fn account() -> TwitchAccount {
        TwitchAccount {
            user_id: "1".into(),
            login: "ana".into(),
            display_name: "Ana".into(),
            access_token: "SECRETO".into(),
            refresh_token: "SECRETO".into(),
        }
    }

    fn image(path: &Path) -> Source {
        Source::new("Imagen", SourceKind::Image { path: path.to_string_lossy().into_owned() }, (1920, 1080))
    }

    fn shown(config: &Config, at: usize) -> PathBuf {
        match &config.scenes[0].sources[at].kind {
            SourceKind::Image { path } => path.into(),
            kind => panic!("{kind:?}"),
        }
    }

    #[test]
    fn a_backup_moves_to_another_pc_without_keys() {
        let dir = tempfile::tempdir().unwrap();
        // Cada prueba tiene su carpeta dentro de la que se dice.
        let profile_in = |name: &str| {
            use_test_dir(dir.path().join(name));
            profile()
        };
        let (one, two, out) = (profile_in("uno"), profile_in("dos"), dir.path().join("fuera"));
        for d in [&one.join("escenas"), &one.join("transiciones/olas"), &two.join("escenas"), &out] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(one.join("escenas/inicio.png"), "dentro").unwrap();
        std::fs::write(one.join("transiciones/olas/1.png"), "ola").unwrap();
        std::fs::write(one.join("puntos.json"), "{}").unwrap();
        std::fs::write(out.join("cámara.png"), "de fuera").unwrap();
        assert_eq!(profile_in("uno"), one);
        let mut config = Config::default();
        config.scenes[0].sources = vec![image(&one.join("escenas/inicio.png")), image(&out.join("cámara.png"))];
        config.scenes[0].name = "Mía".into();
        config.twitch = Some(account());
        config.streamelements_token = "SECRETO".into();
        config.donations.code = "https://don.example#SECRETO".into();
        config.control.key = "SECRETO".into();
        config.destinations[0].key = "SECRETO".into();
        config.kick_client.secret = "SECRETO".into();
        config.youtube_client.secret = "SECRETO".into();
        let file = dir.path().join("copia.nexaralive");
        save(&config, &file).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("SECRETO") && !text.contains("dpapi:") && !text.contains("\"ana\""));

        // El otro equipo, con su cuenta y sus escenas.
        assert_eq!(profile_in("dos"), two);
        std::fs::write(two.join("escenas/vieja.png"), "vieja").unwrap();
        let mut here = Config::default();
        here.twitch = Some(account());
        here.destinations[0].key = "SUYA".into();
        here.save().unwrap();
        let summary = prepare(&file, &here).unwrap();
        assert_eq!((summary.scenes, summary.files), (vec!["Mía".to_string()], 4));
        apply_pending();
        assert_eq!(Config::load().scenes[0].name, here.scenes[0].name, "sin confirmar no cambia nada");
        assert!(!two.join(STAGE).exists());
        prepare(&file, &here).unwrap();
        confirm().unwrap();
        apply_pending();
        let now = Config::load();
        assert_eq!((now.scenes[0].name.as_str(), now.destinations[0].key.as_str()), ("Mía", "SUYA"));
        assert_eq!(now.twitch, Some(account()));
        assert_eq!(shown(&now, 0), two.join("escenas").join("inicio.png"));
        assert_eq!(std::fs::read_to_string(shown(&now, 0)).unwrap(), "dentro");
        assert!(shown(&now, 1).starts_with(two.join(OUTSIDE)));
        assert_eq!(std::fs::read_to_string(shown(&now, 1)).unwrap(), "de fuera");
        assert!(two.join("transiciones/olas/1.png").is_file() && two.join("puntos.json").is_file());
        let old = std::fs::read_dir(&two)
            .unwrap()
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().starts_with("antes-de-restaurar-"))
            .expect("lo de antes se conserva")
            .path();
        assert!(old.join("escenas/vieja.png").is_file() && old.join(CONFIG).is_file());
        assert!(!two.join(STAGE).exists());
    }

    #[test]
    fn backup_never_has_the_key() {
        let (mut config, mut here) = (Config::default(), Config::default());
        config.phone_camera.key = "SECRETO".into();
        config.phone_camera.end_after = 60;
        here.phone_camera.key = "SUYA".into();
        let mut copy = without_accounts(&config);
        assert!(copy.phone_camera.key.is_empty());
        assert!(!serde_json::to_string(&copy).unwrap().contains("SECRETO"));
        keep_accounts(&mut copy, &here);
        assert_eq!((copy.phone_camera.key.as_str(), copy.phone_camera.end_after), ("SUYA", 60));
    }

    #[test]
    fn broken_or_foreign_files_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        use_test_dir(dir.path().to_path_buf());
        let (config, file) = (Config::default(), dir.path().join("copia.nexaralive"));
        save(&config, &file).unwrap();
        let good = std::fs::read(&file).unwrap();
        let with = |name: &str| {
            let head = serde_json::to_vec(&Header {
                version: "1".into(),
                created: 0,
                files: vec![Entry { name: CONFIG.into(), size: 2 }, Entry { name: name.into(), size: 1 }],
            })
            .unwrap();
            [MAGIC.as_slice(), &(head.len() as u64).to_le_bytes(), &head, b"{}x"].concat()
        };
        for bad in [
            good[..good.len() - 5].to_vec(),
            b"PK\x03\x04".to_vec(),
            Vec::new(),
            with("../fuera.exe"),
            with("alertas/../../x"),
            with("C:/x"),
            with("otra/x"),
        ] {
            std::fs::write(&file, bad).unwrap();
            assert!(prepare(&file, &config).is_err());
            assert!(!profile().join(STAGE).exists());
        }
        std::fs::write(&file, with("alertas/x.png")).unwrap();
        prepare(&file, &config).unwrap();
    }

    #[test]
    fn obs_scenes_join_the_ones_there_are() {
        let here = Config::default();
        let mut imported = Config::default();
        (imported.video.width, imported.video.height) = (here.video.width / 2, here.video.height / 2);
        let mut source = image(Path::new("x.png"));
        source.set_rect((10.0, 20.0, 100.0, 50.0));
        imported.scenes[0].sources = vec![source];
        let mut own = crate::config::Destination::new(Platform::Custom);
        (own.server, own.key) = ("rtmp://x".into(), "k".into());
        imported.destinations.push(own);
        let all = add_scenes(&here, &imported);
        assert_eq!((all.scenes.len(), all.active_scene), (here.scenes.len() + 1, here.active_scene));
        let added = all.scenes.last().unwrap();
        assert!(added.name.ends_with(" (OBS)"));
        let s = &added.sources[0];
        assert_eq!((s.x, s.y, s.w, s.h), (20.0, 40.0, 200.0, 100.0));
        assert_eq!(all.video, here.video);
        assert_eq!(all.destinations.len(), here.destinations.len() + 1);
    }
}
