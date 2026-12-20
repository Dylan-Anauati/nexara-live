//! Cuándo enseñar y hacer sonar lo que llega. El teléfono pone la hora de su
//! reloj; aquí se pasa a la de este equipo, la misma para la imagen y el sonido.

use std::time::{Duration, Instant};

/// Saltos mayores que esto son un reloj nuevo, no un retraso.
const RESTART: i64 = 2_000_000_000;
/// Cada cuánto se mide lo justo que llega lo que más tarda.
const WINDOW: Duration = Duration::from_secs(1);
/// Lo más deprisa que se corrige: 0,5 ms por segundo no se oye ni se ve.
const SLEW: f64 = 0.0005;
/// Si sobra más que esto, tras un atasco, se recupera de una vez.
const SURPLUS: i64 = 150_000_000;

/// Deja `margin` a lo que llega más justo, sea imagen o sonido. Si algo llega
/// tarde, se retrasa todo de una vez; lo que sobra se recupera poco a poco,
/// salvo que sea mucho: entonces, de un salto.
pub struct Clock {
    margin: i64,
    /// Una hora del teléfono y la de aquí que le toca.
    origin: Option<(u64, Instant)>,
    /// Desde cuándo se mide y lo menos que ha sobrado.
    window: (Instant, i64),
    /// Lo que sobra (o falta) según la última medida.
    error: i64,
    last: Instant,
}

impl Clock {
    pub fn new(margin: Duration) -> Self {
        let now = Instant::now();
        Self { margin: margin.as_nanos() as i64, origin: None, window: (now, i64::MAX), error: 0, last: now }
    }

    /// Cuándo toca lo que el teléfono marcó con `pts` (90 kHz) y acaba de llegar.
    pub fn at(&mut self, pts: u64, now: Instant) -> Instant {
        let Some((from, here)) = self.origin else { return self.restart(pts, now) };
        let ticks = i128::from(pts) - i128::from(from);
        let Ok(apart) = i64::try_from(ticks * 100_000 / 9) else { return self.restart(pts, now) };
        let at = shift(here, apart);
        let spare = signed(at, now);
        if (spare - self.margin).abs() > RESTART {
            return self.restart(pts, now);
        }
        if spare < 0 {
            // Llegó tarde: esto y lo siguiente se retrasan lo que haga falta.
            let late = self.margin - spare;
            self.origin = Some((from, shift(here, late)));
            (self.window, self.error) = ((now, i64::MAX), 0);
            return shift(at, late);
        }
        self.window.1 = self.window.1.min(spare);
        if now.saturating_duration_since(self.window.0) >= WINDOW {
            self.error = self.window.1 - self.margin;
            self.window = (now, i64::MAX);
            if self.error > SURPLUS {
                let surplus = std::mem::take(&mut self.error);
                (self.origin, self.last) = (Some((from, shift(here, -surplus))), now);
                return shift(at, -surplus).max(now);
            }
        }
        let most = (now.saturating_duration_since(self.last).as_nanos() as f64 * SLEW) as i64;
        self.last = now;
        let step = self.error.clamp(-most, most);
        self.error -= step;
        self.origin = Some((from, shift(here, -step)));
        shift(at, -step)
    }

    fn restart(&mut self, pts: u64, now: Instant) -> Instant {
        let at = shift(now, self.margin);
        self.origin = Some((pts, at));
        (self.window, self.error, self.last) = ((now, i64::MAX), 0, now);
        at
    }
}

fn signed(a: Instant, b: Instant) -> i64 {
    let ns = |d: Duration| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX);
    if a >= b { ns(a - b) } else { -ns(b - a) }
}

fn shift(at: Instant, ns: i64) -> Instant {
    let by = Duration::from_nanos(ns.unsigned_abs());
    if ns >= 0 { at + by } else { at.checked_sub(by).unwrap_or(at) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARGIN: Duration = Duration::from_millis(60);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn image_and_sound_share_the_clock() {
        let (mut c, t) = (Clock::new(MARGIN), Instant::now());
        let image = c.at(90_000, t);
        assert_eq!(image, t + MARGIN);
        // El sonido de ese instante llega 20 ms después, y toca a la vez.
        let sound = c.at(90_000, t + ms(20));
        assert!(signed(sound, image).abs() < 100_000, "{:?}", signed(sound, image));
        assert!(signed(c.at(93_000, t + ms(33)), image) / 1_000_000 == 33);
    }

    #[test]
    fn what_arrives_late_delays_everything_once() {
        let (mut c, t) = (Clock::new(MARGIN), Instant::now());
        let mut jumps = 0;
        let mut before = None;
        // La imagen llega al momento y el sonido, siempre 170 ms después.
        for i in 0..300u64 {
            let now = t + ms(i * 33);
            let image = c.at(i * 2970, now);
            if i > 5 {
                let sound = c.at((i - 5) * 2970, now);
                assert!(sound >= now, "el sonido siempre llega a tiempo");
                assert!(i < 10 || signed(image, sound) / 1_000_000 >= 160);
            }
            jumps += usize::from(before.is_some_and(|b| signed(image, b) > 40_000_000));
            before = Some(image);
        }
        assert!(jumps <= 1, "{jumps}");
    }

    #[test]
    fn a_stall_does_not_leave_everything_late() {
        for stall in [300u64, 800, 1000, 1500, 1900] {
            let (mut c, t) = (Clock::new(MARGIN), Instant::now());
            let mut spare = 0;
            for i in 0..300u64 {
                // Lo de ese rato llega de golpe al final.
                let sent = i * 33;
                let now = t + ms(if (3000..3000 + stall).contains(&sent) { 3000 + stall } else { sent });
                let at = c.at(i * 2970, now);
                assert!(at >= now);
                spare = signed(at, now) / 1_000_000;
                assert!(sent < 3000 + stall + 2500 || spare <= 260, "{spare} ms de más tras {stall} ms");
            }
            assert!(spare <= 260, "{spare}");
        }
    }

    #[test]
    fn a_restarted_phone_clock_starts_over() {
        let (mut c, t) = (Clock::new(MARGIN), Instant::now());
        c.at(900_000_000, t);
        let now = t + ms(500);
        assert_eq!(c.at(0, now), now + MARGIN);
        assert_eq!(c.at(90_000 * 60, now), now + MARGIN);
        assert!(c.at(u64::MAX, now) >= now);
    }

    #[test]
    fn drift_is_corrected_without_jumps() {
        for ppm in [200i64, -200] {
            let (mut c, t) = (Clock::new(MARGIN), Instant::now());
            let mut before: Option<Instant> = None;
            for i in 0..54_000u64 {
                // 30 min a 30 fps; el reloj del teléfono va algo deprisa o despacio.
                let now = t + Duration::from_nanos(i * 33_333_333);
                let pts = (i as i64 * 3000 * (1_000_000 + ppm) / 1_000_000) as u64;
                let at = c.at(pts, now);
                let off = (signed(at, now) - MARGIN.as_nanos() as i64) / 1_000_000;
                assert!(off.abs() < 40, "{off} ms a los {} s", i / 30);
                if let Some(b) = before {
                    assert!((signed(at, b) - 33_333_333).abs() < 5_000_000);
                }
                before = Some(at);
            }
        }
    }
}
