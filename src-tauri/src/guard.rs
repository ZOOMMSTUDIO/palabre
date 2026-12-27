//! Les garde-fous du serveur : qui peut se connecter, combien d'essais, et à quelle vitesse.
use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

const MINUTE: Duration = Duration::from_secs(60);

/// L'entrée. Les connexions de ce PC passent toujours : une attaque ne peut pas
/// empêcher la personne qui héberge d'utiliser son propre serveur.
#[derive(Default)]
pub struct Gate {
    visits: HashMap<IpAddr, Visits>,
    /// Ceux qui n'ont pas encore montré la clé de l'invitation.
    strangers: usize,
}
struct Visits {
    open: usize,
    recent: u32,
    since: Instant,
}
impl Gate {
    pub const PER_ADDRESS: usize = 8;
    pub const PER_MINUTE: u32 = 40;
    pub const STRANGERS: usize = 48;

    pub fn enter(&mut self, ip: IpAddr, now: Instant) -> bool {
        if ip.is_loopback() {
            return true;
        }
        self.visits.retain(|_, v| v.open > 0 || now - v.since < MINUTE);
        let visits = self.visits.entry(ip).or_insert(Visits { open: 0, recent: 0, since: now });
        if now - visits.since >= MINUTE {
            (visits.recent, visits.since) = (0, now);
        }
        visits.recent = visits.recent.saturating_add(1);
        if visits.recent > Self::PER_MINUTE
            || visits.open >= Self::PER_ADDRESS
            || self.strangers >= Self::STRANGERS
        {
            return false;
        }
        visits.open += 1;
        self.strangers += 1;
        true
    }
    /// La clé est bonne : la place des inconnus se libère.
    pub fn invited(&mut self, ip: IpAddr) {
        if !ip.is_loopback() {
            self.strangers -= 1;
        }
    }
    pub fn leave(&mut self, ip: IpAddr, invited: bool) {
        if ip.is_loopback() {
            return;
        }
        if !invited {
            self.strangers -= 1;
        }
        if let Some(visits) = self.visits.get_mut(&ip) {
            visits.open -= 1;
        }
    }
}

/// Les mots de passe ratés, comptés par adresse et par compte visé. Réussir à entrer dans
/// son propre compte n'efface rien : sinon il suffirait d'alterner pour deviner sans fin.
#[derive(Default)]
pub struct Tries(HashMap<String, (u32, Instant)>);
impl Tries {
    /// Combien de temps attendre encore, si c'est bloqué.
    pub fn wait(&mut self, who: &str, now: Instant) -> Option<Duration> {
        self.0.retain(|_, (_, last)| now - *last < 15 * MINUTE);
        let (count, last) = self.0.get(who)?;
        let lock = match count {
            0..5 => return None,
            5..10 => MINUTE,
            _ => 10 * MINUTE,
        };
        lock.checked_sub(now - *last).filter(|left| !left.is_zero())
    }
    pub fn failed(&mut self, who: &str, now: Instant) {
        let entry = self.0.entry(who.into()).or_insert((0, now));
        *entry = (entry.0.saturating_add(1), now);
    }
}

/// Le rythme d'une connexion : une bonne réserve pour un usage normal, puis on ralentit.
pub struct Pace {
    left: f64,
    last: Instant,
}
impl Pace {
    const FULL: f64 = 60.0;
    const PER_SECOND: f64 = 10.0;

    pub fn new(now: Instant) -> Self {
        Self { left: Self::FULL, last: now }
    }
    /// Rend le temps à attendre avant de traiter cette demande.
    pub fn take(&mut self, cost: f64, now: Instant) -> Duration {
        self.left = (self.left + (now - self.last).as_secs_f64() * Self::PER_SECOND).min(Self::FULL) - cost;
        self.last = now;
        Duration::from_secs_f64((-self.left).max(0.0) / Self::PER_SECOND)
    }
}

/// Lettres latines, accents compris. Les autres alphabets ont des lettres identiques à l'œil,
/// qui permettraient de se faire passer pour quelqu'un.
pub fn good_name(name: &str) -> bool {
    (2..=20).contains(&name.chars().count())
        && name.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, ' ' | '-' | '_' | '.')
                || (matches!(c, 'À'..='ÿ' | 'Œ' | 'œ' | 'Ÿ') && c.is_alphabetic())
        })
        && !name.contains("  ")
        && name.trim() == name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crowd_at_the_door() {
        let (mut gate, now) = (Gate::default(), Instant::now());
        let ip = |n: u8| IpAddr::from([203, 0, 113, n]);
        let home = IpAddr::from([127, 0, 0, 1]);
        assert_eq!((0..20).filter(|_| gate.enter(ip(1), now)).count(), Gate::PER_ADDRESS);
        for n in 2..=20 {
            (0..8).for_each(|_| _ = gate.enter(ip(n), now));
        }
        assert_eq!(gate.strangers, Gate::STRANGERS);
        assert!(!gate.enter(ip(99), now));
        assert!(gate.enter(home, now), "la personne qui héberge passe toujours");
        // Ceux qui ont l'invitation ne comptent plus parmi les inconnus.
        gate.invited(ip(1));
        assert!(gate.enter(ip(99), now));
        gate.leave(ip(1), true);
        for n in 2..=20 {
            while gate.visits.get(&ip(n)).is_some_and(|v| v.open > 0) {
                gate.leave(ip(n), false);
            }
        }
        // Se reconnecter en boucle ne marche pas non plus, puis tout s'oublie.
        let tries = (0..100).filter(|_| gate.enter(ip(50), now) && { gate.leave(ip(50), false); true }).count();
        assert_eq!(tries as u32, Gate::PER_MINUTE);
        assert!(gate.enter(ip(50), now + MINUTE));
    }

    #[test]
    fn locks_last_longer_and_longer() {
        let (mut tries, now) = (Tries::default(), Instant::now());
        (0..5).for_each(|_| tries.failed("a", now));
        assert_eq!(tries.wait("a", now), Some(MINUTE));
        assert_eq!(tries.wait("b", now), None);
        assert_eq!(tries.wait("a", now + MINUTE), None);
        (0..5).for_each(|_| tries.failed("a", now));
        assert_eq!(tries.wait("a", now), Some(10 * MINUTE));
        assert_eq!(tries.wait("a", now + 15 * MINUTE), None);
    }

    #[test]
    fn names() {
        for good in ["Zoé", "Paco Bon", "x_X.42", "Œdipe", "ÿÀ"] {
            assert!(good_name(good), "{good}");
        }
        for bad in ["a", " ab", "a  b", "Расо", "a\u{200b}b", "a\u{202e}b", "e\u{301}e", "a×b", "a\nb", "Ｐaco"] {
            assert!(!good_name(bad), "{bad:?}");
        }
    }
}
