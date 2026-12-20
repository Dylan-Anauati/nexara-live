//! Aviso de poca memoria en el PC. Sin memoria, Windows puede cerrar el juego o
//! esta app en pleno directo, y casi siempre la está gastando otro programa.

use crate::i18n::tr;

const GB: u64 = 1 << 30;
/// Menos que esto, de la RAM o de lo que Windows aún puede repartir, es poca.
const LOW: (u64, u64) = (3 * GB / 2, 3 * GB);
/// Para darlo por pasado hace falta más, o el aviso parpadearía.
const FINE: (u64, u64) = (3 * GB, 6 * GB);
/// Segundos seguidos antes de avisar: un pico no es un problema.
const WARN_AFTER: u32 = 5;
/// Un programa que use menos no tiene la culpa.
const BIG: u64 = 2 * GB;

#[derive(Debug, Default)]
pub struct Watch {
    secs: u32,
    low: bool,
}

impl Watch {
    /// Una lectura por segundo de lo libre, en bytes. `true` cuando empieza a faltar.
    pub fn read(&mut self, (ram, commit): (u64, u64)) -> bool {
        if self.low {
            self.low = ram < FINE.0 || commit < FINE.1;
            return false;
        }
        self.secs = if ram < LOW.0 || commit < LOW.1 { self.secs + 1 } else { 0 };
        if self.secs < WARN_AFTER {
            return false;
        }
        (self.secs, self.low) = (0, true);
        true
    }

    pub fn low(&self) -> bool {
        self.low
    }
}

/// «53 GB», «1,8 GB».
pub fn gigas(bytes: u64) -> String {
    let n = bytes as f64 / GB as f64;
    let text = if n >= 10. { format!("{n:.0} GB") } else { format!("{n:.1} GB") };
    if crate::i18n::is_english() { text } else { text.replace('.', ",") }
}

/// Quién la está gastando: «node (53 GB) y chrome (4,1 GB)». Vacío si nadie destaca.
pub fn culprits(programs: &[(String, u64)]) -> String {
    let big: Vec<String> =
        programs.iter().filter(|(_, bytes)| *bytes >= BIG).take(2).map(|(name, bytes)| format!("{name} ({})", gigas(*bytes))).collect();
    big.join(tr(" y ", " and "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_once_until_it_recovers() {
        let mut w = Watch::default();
        let mut run = |free: (u64, u64), secs: u32| (0..secs).filter(|_| w.read((free.0 * GB, free.1 * GB))).count();
        assert_eq!(run((20, 30), 60), 0);
        assert_eq!(run((1, 20), WARN_AFTER - 1), 0, "un pico no avisa");
        assert_eq!(run((20, 30), 1) + run((1, 20), WARN_AFTER - 1), 0);
        assert_eq!(run((1, 20), 600), 1, "sin RAM, una vez");
        assert_eq!(run((2, 20), 5) + run((1, 20), 60), 0, "a medias sigue siendo el mismo aviso");
        assert_eq!(run((20, 30), 1), 0);
        assert_eq!(run((20, 2), 600), 1, "y sin archivo de paginación, también");
        assert!(w.low());
    }

    #[test]
    fn blames_only_the_big_ones() {
        let list = [("node".to_string(), 53 * GB), ("chrome".to_string(), 41 * GB / 10), ("juego".to_string(), 3 * GB), ("x".to_string(), GB)];
        assert_eq!(culprits(&list), "node (53 GB) y chrome (4,1 GB)");
        assert_eq!(culprits(&list[3..]), "");
    }
}
