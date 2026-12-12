use super::Shortcut;
use std::time::{Duration, Instant};

pub const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(400);
pub const SEQUENCE_WINDOW: Duration = Duration::from_millis(1200);

#[derive(Debug, PartialEq, Eq)]
pub enum ShortcutMatch {
    None,
    Pending,
    Trigger(Shortcut),
}

/// Dispatch single strokes immediately. The settings validator disallows
/// binding a complete shortcut as a prefix in the same scope.
#[derive(Default)]
pub struct ShortcutMatcher {
    pending: Option<(Shortcut, Instant)>,
}

impl ShortcutMatcher {
    pub fn reset(&mut self) {
        self.pending = None;
    }

    pub fn press(
        &mut self,
        input: Shortcut,
        now: Instant,
        bindings: impl IntoIterator<Item = Shortcut>,
    ) -> ShortcutMatch {
        use Shortcut::*;
        let continuation = self.pending.take().and_then(|(first, started)| {
            let elapsed = now.checked_duration_since(started)?;
            match (first, input) {
                (Chord(a), Chord(b)) if elapsed <= SEQUENCE_WINDOW => Some(Sequence(a, b)),
                (Tap(a), Tap(b)) if a == b && elapsed <= DOUBLE_TAP_WINDOW => Some(DoubleTap(a)),
                _ => None,
            }
        });
        let mut result = ShortcutMatch::None;
        for binding in bindings {
            if Some(binding) == continuation {
                return ShortcutMatch::Trigger(binding);
            }
            if binding == input {
                result = ShortcutMatch::Trigger(binding);
            } else if matches!((binding, input), (Sequence(a, _), Chord(b)) if a == b)
                || matches!((binding, input), (DoubleTap(a), Tap(b)) if a == b)
            {
                result = ShortcutMatch::Pending;
            }
        }
        if result == ShortcutMatch::Pending {
            self.pending = Some((input, now));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::ShortcutMatch::*;
    use super::*;

    fn key(value: &str) -> Shortcut {
        value.parse().unwrap()
    }

    #[test]
    fn sequences_share_a_prefix_without_claiming_the_suffix() {
        let now = Instant::now();
        let mut state = ShortcutMatcher::default();
        let keys = [key("Ctrl+K Ctrl+S"), key("Ctrl+K Ctrl+T"), key("Ctrl+S")];
        let k = key("Ctrl+K");
        let s = key("Ctrl+S");
        assert_eq!(state.press(s, now, keys), Trigger(s));
        assert_eq!(state.press(k, now, keys), Pending);
        assert_eq!(state.press(s, now, keys), Trigger(keys[0]));
        assert_eq!(state.press(k, now, keys), Pending);
        assert_eq!(state.press(key("Ctrl+T"), now, keys), Trigger(keys[1]));
        assert_eq!(state.press(k, now, keys), Pending);
        assert_eq!(state.press(key("X"), now, keys), None);
        assert_eq!(state.press(s, now, keys), Trigger(s));
        assert_eq!(state.press(k, now, keys), Pending);
        assert_eq!(
            state.press(s, now + Duration::from_secs(2), keys),
            Trigger(s)
        );
    }

    #[test]
    fn taps_require_two_adjacent_releases_in_time() {
        let now = Instant::now();
        let mut state = ShortcutMatcher::default();
        let keys = [key("Ctrl Ctrl"), key("Shift")];
        let ctrl = key("Ctrl");
        assert_eq!(state.press(ctrl, now, keys), Pending);
        assert_eq!(state.press(keys[1], now, keys), Trigger(keys[1]));
        assert_eq!(state.press(ctrl, now, keys), Pending);
        state.reset();
        assert_eq!(state.press(ctrl, now, keys), Pending);
        let later = now + Duration::from_millis(600);
        assert_eq!(state.press(ctrl, later, keys), Pending);
        assert_eq!(state.press(ctrl, later, keys), Trigger(keys[0]));
    }
}
