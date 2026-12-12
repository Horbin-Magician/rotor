//! Optional, passive modifier taps. Only modifier states and aggregate input
//! activity are sampled. No ordinary key identities or text are read.

use std::{
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
#[path = "modifier_taps/macos.rs"]
mod native;
#[cfg(target_os = "windows")]
#[path = "modifier_taps/windows.rs"]
mod native;

#[cfg(target_os = "macos")]
pub use native::key_down_count;

const POLL: Duration = Duration::from_millis(12);
pub const MAX_HOLD: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    Control,
    Shift,
    Alt,
    Platform,
}

pub struct Observer {
    stop: Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl Observer {
    /// Called on the observer thread at release. The second argument is true
    /// only if no other input was observed since the previous standalone tap.
    pub fn start(on_tap: impl Fn(Modifier, bool) + Send + Sync + 'static) -> Result<Self, String> {
        let (stop, receiver) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("rotor-modifier-taps".into())
            .spawn(move || {
                let mut taps = Taps::new(native::sample());
                while let Err(RecvTimeoutError::Timeout) = receiver.recv_timeout(POLL) {
                    if let Some((modifier, consecutive)) =
                        taps.observe(native::sample(), Instant::now())
                    {
                        on_tap(modifier, consecutive);
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            if worker.thread().id() != thread::current().id() {
                let _ = worker.join();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Keys {
    Released,
    Single(Modifier),
    Blocked,
}

#[derive(Clone, Copy)]
struct Sample {
    keys: Keys,
    activity: u32,
}

struct Taps {
    last: Sample,
    pressed_at: Option<Instant>,
    consecutive: bool,
}

impl Taps {
    fn new(last: Sample) -> Self {
        Self {
            last,
            pressed_at: None,
            consecutive: false,
        }
    }

    fn observe(&mut self, sample: Sample, now: Instant) -> Option<(Modifier, bool)> {
        use Keys::*;
        let last = std::mem::replace(&mut self.last, sample);
        if !native::interrupted(last, sample) {
            match (last.keys, sample.keys) {
                (Released, Single(_)) => {
                    self.pressed_at = Some(now);
                    return None;
                }
                (Single(key), Released)
                    if self
                        .pressed_at
                        .take()
                        .is_some_and(|at| now.duration_since(at) <= MAX_HOLD) =>
                {
                    return Some((key, std::mem::replace(&mut self.consecutive, true)));
                }
                (a, b) if a == b => return None,
                _ => {}
            }
        }
        self.pressed_at = None;
        self.consecutive = false;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Keys::*, Modifier::*, *};

    fn sample(keys: Keys, activity: u32) -> Sample {
        Sample { keys, activity }
    }

    #[test]
    fn only_short_releases_count_and_intervening_input_breaks_a_pair() {
        let now = Instant::now();
        let mut taps = Taps::new(sample(Released, 0));
        for (start, consecutive) in [(1, false), (3, true), (6, false)] {
            assert_eq!(taps.observe(sample(Single(Control), start), now), None);
            assert_eq!(
                taps.observe(sample(Released, start + 1), now),
                Some((Control, consecutive))
            );
            if start == 3 {
                assert_eq!(taps.observe(sample(Released, 5), now), None);
            }
        }
        assert_eq!(taps.observe(sample(Single(Control), 8), now), None);
        assert_eq!(
            taps.observe(sample(Released, 9), now + MAX_HOLD + POLL),
            None
        );
    }

    #[test]
    fn ignores_startup_holds_chords_and_input_while_held() {
        let now = Instant::now();
        let mut taps = Taps::new(sample(Single(Alt), 0));
        let alt = Single(Alt);
        for (i, keys) in [
            Released,
            alt,
            Blocked,
            alt,
            Released,
            alt,
            alt,
            Released,
            alt,
            Single(Shift),
            Released,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(taps.observe(sample(keys, i as u32 + 1), now), None);
        }
        assert_eq!(taps.observe(sample(Single(Platform), 12), now), None);
        assert_eq!(
            taps.observe(sample(Released, 13), now),
            Some((Platform, false))
        );
    }
}
