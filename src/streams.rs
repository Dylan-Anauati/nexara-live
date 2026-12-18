//! Historial de directos: un resumen de cada emisión, guardado sólo en este equipo
//! (`directos.json`, junto a la configuración). No se envía a ninguna parte.

use crate::config::Config;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Un directo más corto no se guarda: suele ser una prueba.
pub const MIN_SECS: u64 = 60;
/// De quién habló en un directo se guarda sólo a los que más.
const MAX_CHATTERS: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chatter {
    pub name: String,
    pub messages: u64,
}

/// Un directo, o la suma de varios (`total`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stream {
    /// Segundos Unix.
    pub started: i64,
    pub secs: u64,
    /// Más espectadores a la vez, entre todas las plataformas.
    pub peak: u64,
    /// Y en cada una; aparecen también las que no dicen cuántos hay.
    pub platforms: BTreeMap<String, u64>,
    /// Suma y número de las lecturas de espectadores, para la media.
    pub viewers_sum: u64,
    pub viewers_reads: u64,
    pub messages: u64,
    /// Personas distintas que escribieron.
    pub people: u64,
    /// Por «plataforma:autor».
    pub chatters: HashMap<String, Chatter>,
    pub followers: u64,
    pub subs: u64,
    pub gifts: u64,
    pub raids: u64,
    /// Por moneda: «ARS», «USD», «Bits», «Kicks»…
    pub money: BTreeMap<String, f64>,
    pub clips: u64,
}

impl Stream {
    /// Espectadores de media; `None` si ninguna plataforma los dijo.
    pub fn average(&self) -> Option<u64> {
        (self.viewers_reads > 0).then(|| (self.viewers_sum as f64 / self.viewers_reads as f64).round() as u64)
    }

    /// Una lectura de espectadores por plataforma.
    pub fn viewers(&mut self, counts: &[(&str, Option<u64>)]) {
        let mut known = counts.iter().filter_map(|(name, n)| Some((*name, (*n)?))).peekable();
        if known.peek().is_none() {
            return;
        }
        let mut all = 0;
        for (name, n) in known {
            all += n;
            let best = self.platforms.entry(name.to_string()).or_default();
            *best = n.max(*best);
        }
        self.peak = self.peak.max(all);
        self.viewers_sum += all;
        self.viewers_reads += 1;
    }

    pub fn message(&mut self, platform: &str, author: &str, name: &str) {
        self.messages += 1;
        let chatter = self.chatters.entry(format!("{platform}:{author}")).or_default();
        if chatter.messages == 0 {
            self.people += 1;
        }
        chatter.name = name.to_string();
        chatter.messages += 1;
    }

    pub fn paid(&mut self, amount: f64, currency: &str) {
        if amount.is_finite() && amount > 0. {
            *self.money.entry(currency.to_string()).or_default() += amount;
        }
    }

    /// Los que más escribieron, de más a menos.
    pub fn top(&self, count: usize) -> Vec<&Chatter> {
        let mut top: Vec<_> = self.chatters.values().collect();
        top.sort_by(|a, b| b.messages.cmp(&a.messages).then_with(|| a.name.cmp(&b.name)));
        top.truncate(count);
        top
    }

    /// Como se guarda: sin la lista entera de quien escribió.
    pub fn trimmed(&self) -> Self {
        let mut stream = self.clone();
        if stream.chatters.len() > MAX_CHATTERS {
            let mut counts: Vec<u64> = stream.chatters.values().map(|c| c.messages).collect();
            counts.sort_unstable_by(|a, b| b.cmp(a));
            let least = counts[MAX_CHATTERS - 1];
            stream.chatters.retain(|_, c| c.messages > least);
            let room = MAX_CHATTERS - stream.chatters.len();
            let mut tied: Vec<_> = self.chatters.iter().filter(|(_, c)| c.messages == least).collect();
            tied.sort_by(|a, b| a.0.cmp(b.0));
            stream.chatters.extend(tied.into_iter().take(room).map(|(k, c)| (k.clone(), c.clone())));
        }
        stream
    }
}

/// Suma de varios directos. `people` queda a 0: quien vino a dos contaría doble.
pub fn total<'a>(streams: impl IntoIterator<Item = &'a Stream>) -> Stream {
    let mut sum = Stream::default();
    for s in streams {
        sum.secs += s.secs;
        sum.peak = sum.peak.max(s.peak);
        sum.viewers_sum += s.viewers_sum;
        sum.viewers_reads += s.viewers_reads;
        sum.messages += s.messages;
        sum.followers += s.followers;
        sum.subs += s.subs;
        sum.gifts += s.gifts;
        sum.raids += s.raids;
        sum.clips += s.clips;
        for (name, n) in &s.platforms {
            let best = sum.platforms.entry(name.clone()).or_default();
            *best = (*best).max(*n);
        }
        for (currency, amount) in &s.money {
            *sum.money.entry(currency.clone()).or_default() += amount;
        }
        for (key, c) in &s.chatters {
            let chatter = sum.chatters.entry(key.clone()).or_default();
            chatter.name.clone_from(&c.name);
            chatter.messages += c.messages;
        }
    }
    sum
}

pub fn path() -> PathBuf {
    Config::path().with_file_name("directos.json")
}

/// Falla sólo si el archivo existe y no se deja abrir: entonces no hay que pisarlo.
pub fn load(path: &Path) -> std::io::Result<Vec<Stream>> {
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(serde_json::from_slice(&data).unwrap_or_else(|e| {
        // No se pisa: puede tener arreglo a mano.
        log::warn!("No se pudo leer el historial de directos: {e}");
        let _ = std::fs::rename(path, path.with_extension("json.roto"));
        Vec::new()
    }))
}

pub fn save(path: &Path, streams: &[Stream]) -> std::io::Result<()> {
    let data = serde_json::to_vec(streams).map_err(std::io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, data)?;
    std::fs::rename(temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_up_a_stream_and_a_year() {
        let mut a = Stream { started: 1, secs: 3600, ..Stream::default() };
        assert_eq!(a.average(), None);
        a.viewers(&[("Twitch", None), ("Kick", None)]);
        assert_eq!(a.average(), None, "sin datos no es cero");
        a.viewers(&[("Twitch", Some(10)), ("Kick", Some(5))]);
        a.viewers(&[("Twitch", Some(4)), ("Kick", Some(8))]);
        assert_eq!((a.peak, a.average()), (15, Some(14)));
        assert_eq!(a.platforms, BTreeMap::from([("Twitch".into(), 10), ("Kick".into(), 8)]));
        for (who, name) in [("ana", "Ana"), ("luis", "Luis"), ("ana", "Ana")] {
            a.message("Twitch", who, name);
        }
        a.message("Kick", "ana", "Ana");
        assert_eq!((a.messages, a.people), (4, 3));
        assert_eq!(a.top(1)[0].messages, 2);
        a.paid(1500., "ARS");
        a.paid(500., "ARS");
        a.paid(f64::NAN, "ARS");
        a.paid(3.5, "USD");

        let mut b = Stream { started: 2, secs: 60, peak: 40, followers: 2, ..Stream::default() };
        b.message("Twitch", "ana", "Ana");
        let year = total([&a, &b]);
        assert_eq!((year.secs, year.peak, year.messages, year.followers), (3660, 40, 5, 2));
        assert_eq!(year.top(1)[0], &Chatter { name: "Ana".into(), messages: 3 });
        assert_eq!(year.money, BTreeMap::from([("ARS".into(), 2000.), ("USD".into(), 3.5)]));
    }

    #[test]
    fn keeps_only_the_most_talkative() {
        let mut s = Stream::default();
        for n in 0..150 {
            s.message("Kick", &n.to_string(), "x");
        }
        s.message("Kick", "149", "149");
        let kept = s.trimmed();
        assert_eq!((kept.chatters.len(), kept.people, kept.messages), (MAX_CHATTERS, 150, 151));
        assert_eq!(kept.top(1)[0].name, "149");
    }

    #[test]
    fn survives_a_restart_and_a_broken_file() {
        let path = std::env::temp_dir().join(format!("nexara-directos-{}.json", std::process::id()));
        let mut s = Stream { started: 5, secs: 90, ..Stream::default() };
        s.message("Kick", "1", "ana");
        s.paid(2., "USD");
        save(&path, std::slice::from_ref(&s)).unwrap();
        assert_eq!(load(&path).unwrap(), [s]);
        std::fs::write(&path, "[{\"started\": 7, \"nuevo\": 1}]").unwrap();
        assert_eq!(load(&path).unwrap()[0].started, 7, "admite campos de otras versiones");
        std::fs::write(&path, "{").unwrap();
        assert!(load(&path).unwrap().is_empty());
        let broken = path.with_extension("json.roto");
        assert!(broken.exists(), "se aparta, no se borra");
        std::fs::remove_file(broken).unwrap();
        assert!(load(&path).unwrap().is_empty());
    }
}
