//! Only retry confirmed crashes. A manual start begins a fresh series, as does a
//! server that ran for five minutes before crashing. Deadlines die with the launcher.
use std::time::{Duration, Instant};

const RETRY_SECONDS: [u64; 3] = [5, 15, 30];
const STABLE_RUN: Duration = Duration::from_secs(300);
/// The official wrapper applies staged files before restarting on this code.
/// Pandora currently launches the jar directly and cannot safely do that yet.
const UPDATE_EXIT: i32 = 8;

#[derive(Default)]
pub(super) struct Recovery {
    attempts: usize,
    pub(super) retry_at: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Stopped,
    Update,
    Failed,
    Retry(u64),
    Exhausted,
}

impl Recovery {
    pub(super) fn after_exit(
        &mut self,
        code: Option<i32>,
        requested: bool,
        enabled: bool,
        started: Instant,
        now: Instant,
    ) -> Outcome {
        if code == Some(UPDATE_EXIT) {
            return Outcome::Update;
        }
        if requested || code == Some(0) {
            return Outcome::Stopped;
        }
        if !enabled {
            return Outcome::Failed;
        }
        if now.saturating_duration_since(started) >= STABLE_RUN {
            self.attempts = 0;
        }
        let Some(&delay) = RETRY_SECONDS.get(self.attempts) else {
            return Outcome::Exhausted;
        };
        self.attempts += 1;
        self.retry_at = Some(now + Duration::from_secs(delay));
        Outcome::Retry(delay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_stops_clean_exits_and_updates_stay_down() {
        let now = Instant::now();
        for (code, requested, enabled, expected) in [
            (Some(0), false, true, Outcome::Stopped),
            (Some(1), true, true, Outcome::Stopped),
            (None, true, true, Outcome::Stopped),
            (Some(8), false, true, Outcome::Update),
            (Some(3), false, false, Outcome::Failed),
        ] {
            let mut state = Recovery::default();
            assert_eq!(state.after_exit(code, requested, enabled, now, now), expected);
            assert!(state.retry_at.is_none());
        }
    }

    #[test]
    fn crashes_back_off_then_stop_until_a_stable_run() {
        let mut state = Recovery::default();
        let mut now = Instant::now();
        for delay in [5, 15, 30] {
            assert_eq!(state.after_exit(None, false, true, now, now), Outcome::Retry(delay));
            now += Duration::from_secs(delay);
            assert_eq!(state.retry_at.take(), Some(now));
        }
        assert_eq!(state.after_exit(Some(1), false, true, now, now), Outcome::Exhausted);
        assert!(state.retry_at.is_none());
        assert_eq!(state.after_exit(Some(1), false, true, now, now + STABLE_RUN), Outcome::Retry(5));
    }
}
