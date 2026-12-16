//! Qué se lee en voz alta de una alerta: sin enlaces, sin repeticiones
//! pensadas para molestar y sin las palabras vetadas.

use crate::config::{AlertRead, TwitchAlert};

/// Lo que se lee de un mensaje como mucho, en letras.
const MAX_CHARS: usize = 200;

/// Lo que escribe quien manda bits para mandarlos («Cheer100»).
const CHEERS: [&str; 32] = [
    "cheer", "biblethump", "cheerwhal", "corgo", "uni", "showlove", "party", "seemsgood", "pride", "kappa", "frankerz",
    "heyguys", "dansgame", "elegiggle", "trihard", "kreygasm", "4head", "swiftrage", "notlikethis", "failfish", "vohiyo",
    "pjsalt", "mrdestructoid", "bday", "ripcheer", "shamrock", "bitboss", "streamlabs", "muxy", "holidaycheer", "anon", "charity",
];

/// Un mensaje de bits sin sus «Cheer100».
pub fn without_cheers(text: &str) -> String {
    let is_cheer = |word: &str| {
        let name = word.trim_end_matches(|c: char| c.is_ascii_digit());
        name.len() < word.len() && CHEERS.contains(&name.to_lowercase().as_str())
    };
    text.split_whitespace().filter(|word| !is_cheer(word)).collect::<Vec<_>>().join(" ")
}

/// Vacío: no hay nada que leer. `muted`: palabras separadas por comas.
pub fn spoken(alert: &TwitchAlert, read: AlertRead, muted: &str) -> String {
    let parts: &[&str] = match read {
        AlertRead::Nothing => &[],
        AlertRead::Message => &[&alert.text],
        AlertRead::Title => &[&alert.name, &alert.text],
        AlertRead::All => &[&alert.name, &alert.title, &alert.text],
    };
    let muted: Vec<String> = muted.split(',').map(plain).filter(|w| !w.is_empty()).collect();
    let parts: Vec<String> = parts.iter().map(|part| clean(part, &muted)).filter(|part| !part.is_empty()).collect();
    parts.join(". ")
}

/// En minúsculas y sólo letras y cifras, para comparar.
fn plain(word: &str) -> String {
    let unaccented = |c: char| match c {
        'á' => 'a',
        'é' => 'e',
        'í' => 'i',
        'ó' => 'o',
        'ú' | 'ü' => 'u',
        c => c,
    };
    word.to_lowercase().chars().filter(|c| c.is_alphanumeric()).map(unaccented).collect()
}

fn clean(text: &str, muted: &[String]) -> String {
    let text = text.replace('·', ",").replace('_', " ");
    let mut out = String::new();
    for word in text.split_whitespace() {
        let lower = word.to_lowercase();
        let link = lower.contains("://") || lower.starts_with("www.");
        let bare = plain(word);
        if link || (!bare.is_empty() && muted.contains(&bare)) {
            continue;
        }
        // «jajajaaaaaaaa»: la misma letra, tres veces como mucho.
        let mut kept = String::new();
        let (mut last, mut times) = (None, 0);
        for c in word.chars() {
            times = if last == Some(c) { times + 1 } else { 1 };
            last = Some(c);
            if times <= 3 || c.is_ascii_digit() {
                kept.push(c);
            }
        }
        // Se corta entre palabras.
        if !out.is_empty() && out.chars().count() + kept.chars().count() >= MAX_CHARS {
            break;
        }
        // Una coma suelta se pega a la palabra anterior.
        if !out.is_empty() && kept != "," {
            out.push(' ');
        }
        out.push_str(&kept);
    }
    out.trim_start_matches([',', ' ']).chars().take(MAX_CHARS).collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(text: &str) -> TwitchAlert {
        TwitchAlert { name: "Ana_99".into(), title: "Munición · 100 bits".into(), text: text.into(), ..Default::default() }
    }

    #[test]
    fn reads_what_was_chosen() {
        let a = alert("¡Buen clutch!");
        assert_eq!(spoken(&a, AlertRead::Nothing, ""), "");
        assert_eq!(spoken(&a, AlertRead::Message, ""), "¡Buen clutch!");
        assert_eq!(spoken(&a, AlertRead::Title, ""), "Ana 99. ¡Buen clutch!");
        assert_eq!(spoken(&a, AlertRead::All, ""), "Ana 99. Munición, 100 bits. ¡Buen clutch!");
        assert_eq!(spoken(&alert(""), AlertRead::Message, ""), "");
    }

    #[test]
    fn leaves_out_links_spam_and_muted_words() {
        let read = |text: &str| spoken(&alert(text), AlertRead::Message, "maldición, feo");
        assert_eq!(read("mira https://x.com/a y www.b.com ya"), "mira y ya");
        assert_eq!(read("hola MALDICION, FEO! chau feos"), "hola chau feos");
        assert_eq!(read("aaaaaaaah 10000"), "aaah 10000");
        assert_eq!(read(&"ñandú ".repeat(200)).split(' ').count(), 33, "200 letras, sin partir palabras");
        assert_eq!(read(&"ab".repeat(300)).len(), MAX_CHARS);
    }

    #[test]
    fn cheers_are_not_part_of_the_message() {
        assert_eq!(without_cheers("Cheer100 vamos r6 uni50 top1"), "vamos r6 top1");
        assert_eq!(without_cheers("cheer"), "cheer");
    }
}
