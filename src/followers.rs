//! Seguidores nuevos a partir de una lista que se vuelve a leer cada poco
//! (Twitch y YouTube no avisan de ellos por el chat).

use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub struct Follower {
    pub id: String,
    pub name: String,
    /// Fecha RFC 3339 en UTC: se comparan como texto.
    pub at: String,
}

/// Separa los nuevos de los que ya estaban. La primera lista sólo sirve de referencia.
#[derive(Default)]
pub struct Tracker {
    latest: Option<String>,
    seen: HashSet<String>,
}

impl Tracker {
    /// Los nuevos, del más antiguo al más reciente. Por fecha además de por id:
    /// si alguien deja de seguir, al final de la página asoma uno antiguo.
    pub fn fresh(&mut self, mut list: Vec<Follower>) -> Vec<Follower> {
        list.sort_by(|a, b| a.at.cmp(&b.at));
        let newest = list.last().map(|f| f.at.clone()).unwrap_or_default();
        let Some(latest) = self.latest.clone() else {
            self.latest = Some(newest);
            self.seen.extend(list.into_iter().map(|f| f.id));
            return Vec::new();
        };
        list.retain(|f| f.at >= latest && self.seen.insert(f.id.clone()));
        self.latest = Some(latest.max(newest));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn follower(id: &str, at: &str) -> Follower {
        Follower { id: id.into(), name: id.into(), at: at.into() }
    }

    #[test]
    fn only_followers_after_the_first_list_are_new() {
        let mut tracker = Tracker::default();
        assert!(tracker.fresh(vec![follower("b", "2026-12-16T02:00:00Z"), follower("a", "2026-12-16T01:00:00Z")]).is_empty());
        let names = |list: Vec<Follower>| list.into_iter().map(|f| f.name).collect::<Vec<_>>();
        // Dos nuevos (uno en el mismo segundo que el último) y uno antiguo que asoma.
        let list = vec![
            follower("d", "2026-12-16T03:00:00Z"),
            follower("c", "2026-12-16T02:00:00Z"),
            follower("b", "2026-12-16T02:00:00Z"),
            follower("viejo", "2026-12-15T00:00:00Z"),
        ];
        assert_eq!(names(tracker.fresh(list.clone())), ["c", "d"]);
        assert!(tracker.fresh(list).is_empty());
    }

    #[test]
    fn the_first_follower_ever_is_new() {
        let mut tracker = Tracker::default();
        assert!(tracker.fresh(Vec::new()).is_empty());
        assert_eq!(tracker.fresh(vec![follower("a", "2026-12-16T01:00:00Z")]).len(), 1);
    }
}
