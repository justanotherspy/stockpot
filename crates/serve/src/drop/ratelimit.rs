//! Rate limits: per address, and a global hourly ceiling.
//!
//! An address gets 3 a minute and 5 an hour, counted before the body is read.
//! The ceiling is the backstop against a distributed flood: only drops about
//! to be queued count towards it, or anyone could use it up with rubbish. All
//! in memory: a restart forgets.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Mutex, PoisonError},
};

/// Requests one address may make in a minute.
pub const PER_IP_MINUTE_LIMIT: u64 = 3;
/// Requests one address may make in a clock hour. Well below the global
/// ceiling, or one sender could use that up alone.
pub const PER_IP_HOURLY_LIMIT: u64 = 5;
/// The default global hourly ceiling (`GLOBAL_HOURLY_CEILING`).
pub const DEFAULT_GLOBAL_CEILING: u64 = 20;

const MINUTE: u64 = 60;
const HOUR: u64 = 3600;
/// Addresses remembered at once; past it, unknown ones are refused, so a
/// flood of addresses cannot fill the memory.
const MAX_TRACKED: usize = 100_000;

/// A counting window: when it started (Unix seconds) and its hits so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// Start of the window, Unix seconds.
    pub start: u64,
    /// Requests counted in it.
    pub count: u64,
}

/// Where a window begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// At multiples of the period: the top of the hour.
    Clock,
    /// At the first request.
    FirstHit,
}

/// One limit: `limit` requests per `period` seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    /// Requests allowed in a window.
    pub limit: u64,
    /// Length of the window in seconds.
    pub period: u64,
    /// Where windows begin.
    pub anchor: Anchor,
}

/// The answer of [`evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Allowed; store this window.
    Allowed(Window),
    /// Refused, with the seconds until the window ends. Nothing changes.
    Refused(u64),
}

/// Judge one request at `now` against `stored`. Pure: the caller stores the
/// next window.
#[must_use]
pub fn evaluate(stored: Option<Window>, limit: Limit, now: u64) -> Decision {
    let period = limit.period.max(1);
    let aligned = now.saturating_sub(now.checked_rem(period).unwrap_or(0));
    let live = stored.filter(|w| match limit.anchor {
        Anchor::Clock => w.start == aligned,
        // A window from the future means the clock moved back: start over.
        Anchor::FirstHit => now.checked_sub(w.start).is_some_and(|age| age < period),
    });
    let window = live.unwrap_or(Window {
        start: match limit.anchor {
            Anchor::Clock => aligned,
            Anchor::FirstHit => now,
        },
        count: 0,
    });
    if window.count >= limit.limit {
        return Decision::Refused(window.start.saturating_add(period).saturating_sub(now));
    }
    Decision::Allowed(Window { count: window.count.saturating_add(1), ..window })
}

/// What requests from `ip` are counted under: an IPv4 address itself, an IPv6
/// address's /64. One IPv6 customer gets at least a /64, so counting single
/// addresses would limit nobody.
#[must_use]
pub fn key(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("{}/64", Ipv6Addr::from_bits(ip.to_bits() & (!0 << 64))),
    }
}

/// The limiter's memory.
#[derive(Debug, Default)]
struct Counters {
    minute: HashMap<String, Window>,
    hour: HashMap<String, Window>,
    global: Option<Window>,
    pruned: u64,
}

/// The limits together.
#[derive(Debug)]
pub struct RateLimiter {
    ceiling: u64,
    counters: Mutex<Counters>,
}

impl RateLimiter {
    /// A limiter with a global hourly `ceiling`; 0 turns the ceiling off.
    #[must_use]
    pub fn new(ceiling: u64) -> Self {
        Self { ceiling, counters: Mutex::new(Counters::default()) }
    }

    /// Count a request from `ip` at `now` (Unix seconds) against its own limits.
    ///
    /// # Errors
    /// The seconds to wait, for `Retry-After`, when a limit is exceeded.
    pub fn check(&self, ip: &str, now: u64) -> Result<(), u64> {
        let mut counters = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        counters.prune(now);
        let minute = Limit { limit: PER_IP_MINUTE_LIMIT, period: MINUTE, anchor: Anchor::FirstHit };
        // The original's per-minute limit always says 60, not the time left.
        count(&mut counters.minute, ip, minute, now).map_err(|_| MINUTE)?;
        let hour = Limit { limit: PER_IP_HOURLY_LIMIT, period: HOUR, anchor: Anchor::Clock };
        count(&mut counters.hour, ip, hour, now)
    }

    /// Count a drop that is about to be queued at `now` against the ceiling.
    ///
    /// # Errors
    /// The seconds to wait, for `Retry-After`, when the hour is full.
    // The lock is held from the read of the window to the write of the next one.
    #[allow(clippy::significant_drop_tightening)]
    pub fn check_global(&self, now: u64) -> Result<(), u64> {
        if self.ceiling == 0 {
            return Ok(());
        }
        let mut counters = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        let global = Limit { limit: self.ceiling, period: HOUR, anchor: Anchor::Clock };
        match evaluate(counters.global, global, now) {
            Decision::Allowed(window) => {
                counters.global = Some(window);
                Ok(())
            }
            Decision::Refused(wait) => Err(wait),
        }
    }
}

fn count(
    windows: &mut HashMap<String, Window>,
    ip: &str,
    limit: Limit,
    now: u64,
) -> Result<(), u64> {
    let stored = windows.get(ip).copied();
    if stored.is_none() && windows.len() >= MAX_TRACKED {
        return Err(limit.period);
    }
    match evaluate(stored, limit, now) {
        Decision::Allowed(window) => {
            windows.insert(ip.to_owned(), window);
            Ok(())
        }
        Decision::Refused(wait) => Err(wait),
    }
}

impl Counters {
    /// Forget finished windows, once a minute.
    fn prune(&mut self, now: u64) {
        if now.abs_diff(self.pruned) < MINUTE {
            return;
        }
        self.pruned = now;
        self.minute.retain(|_, w| now.abs_diff(w.start) < MINUTE);
        self.hour.retain(|_, w| now.abs_diff(w.start) < HOUR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 100_000; // some point inside an hour
    const START: u64 = NOW - NOW % HOUR;
    const TWO: Limit = Limit { limit: 2, period: HOUR, anchor: Anchor::Clock };

    #[test]
    fn starts_from_zero_with_no_window() {
        assert_eq!(evaluate(None, TWO, NOW), Decision::Allowed(Window { start: START, count: 1 }));
    }

    #[test]
    fn increments_within_the_window() {
        let stored = Some(Window { start: START, count: 1 });
        assert_eq!(
            evaluate(stored, TWO, NOW),
            Decision::Allowed(Window { start: START, count: 2 })
        );
    }

    #[test]
    fn blocks_at_the_ceiling() {
        let stored = Some(Window { start: START, count: 2 });
        assert_eq!(evaluate(stored, TWO, NOW), Decision::Refused(START + HOUR - NOW));
    }

    #[test]
    fn resets_when_the_hour_rolls_over() {
        let stored = Some(Window { start: START - HOUR, count: 999 });
        assert_eq!(
            evaluate(stored, TWO, NOW),
            Decision::Allowed(Window { start: START, count: 1 })
        );
    }

    #[test]
    fn waits_a_whole_hour_at_the_top_of_one() {
        let stored = Some(Window { start: START, count: 5 });
        assert_eq!(evaluate(stored, TWO, START), Decision::Refused(HOUR));
    }

    #[test]
    fn a_first_hit_window_lasts_its_period_across_the_clock_minute() {
        let limit = Limit { limit: 1, period: MINUTE, anchor: Anchor::FirstHit };
        let Decision::Allowed(window) = evaluate(None, limit, NOW) else { panic!("refused") };
        assert_eq!(evaluate(Some(window), limit, NOW + 59), Decision::Refused(1));
        assert_eq!(
            evaluate(Some(window), limit, NOW + 60),
            Decision::Allowed(Window { start: NOW + 60, count: 1 })
        );
        // The clock moved back.
        assert_eq!(
            evaluate(Some(window), limit, NOW - 5),
            Decision::Allowed(Window { start: NOW - 5, count: 1 })
        );
    }

    #[test]
    fn the_fourth_in_a_minute_waits_sixty_seconds() {
        let limiter = RateLimiter::new(400);
        for i in 0..3 {
            assert_eq!(limiter.check("1.2.3.4", NOW + i), Ok(()));
        }
        assert_eq!(limiter.check("1.2.3.4", NOW + 3), Err(60));
        assert_eq!(limiter.check("5.6.7.8", NOW + 3), Ok(()));
        assert_eq!(limiter.check("1.2.3.4", NOW + 60), Ok(()));
    }

    #[test]
    fn the_sixth_in_an_hour_waits_for_the_next() {
        let limiter = RateLimiter::new(400);
        for i in 0..5 {
            assert_eq!(limiter.check("1.2.3.4", START + i * 60), Ok(()));
        }
        assert_eq!(limiter.check("1.2.3.4", START + 1200), Err(HOUR - 1200));
        assert_eq!(limiter.check("1.2.3.4", START + HOUR), Ok(()));
    }

    #[test]
    fn the_global_ceiling_counts_only_drops() {
        let limiter = RateLimiter::new(2);
        // Requests alone do not count towards it.
        for i in 0..9 {
            assert_eq!(limiter.check(&format!("ip{i}"), NOW), Ok(()));
        }
        assert_eq!(limiter.check_global(NOW), Ok(()));
        assert_eq!(limiter.check_global(NOW), Ok(()));
        assert_eq!(limiter.check_global(NOW), Err(START + HOUR - NOW));
        assert_eq!(limiter.check_global(START + HOUR), Ok(()));
    }

    #[test]
    fn a_ceiling_of_zero_is_off() {
        let limiter = RateLimiter::new(0);
        for _ in 0..100 {
            assert_eq!(limiter.check_global(NOW), Ok(()));
        }
    }

    #[test]
    fn finished_windows_are_forgotten() {
        let limiter = RateLimiter::new(0);
        for i in 0..50 {
            let _ = limiter.check(&format!("ip{i}"), START);
        }
        let _ = limiter.check("last", START + HOUR);
        let counters = limiter.counters.lock().unwrap();
        assert_eq!((counters.minute.len(), counters.hour.len()), (1, 1));
    }
}
