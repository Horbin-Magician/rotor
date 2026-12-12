//! Only reserve the first chord permanently. A second chord may be an
//! ordinary application shortcut (e.g. Ctrl+S) outside a sequence.
use super::*;
use global_hotkey::hotkey::Code;
use rotor_platform::modifier_taps;
use shortcuts::{Modifier, SEQUENCE_WINDOW, ShortcutMatch, ShortcutMatcher};

pub(super) fn prefix(key: Shortcut) -> Option<HotKey> {
    match key {
        Shortcut::Chord(first) | Shortcut::Sequence(first, _) => Some(first),
        Shortcut::Tap(_) | Shortcut::DoubleTap(_) => None,
    }
}

pub(super) fn permanent(bindings: &[ShortcutBinding]) -> Vec<HotKey> {
    let mut seen = std::collections::HashSet::new();
    bindings
        .iter()
        .filter_map(|binding| prefix(binding.key))
        .filter(|key| seen.insert(key.id()))
        .collect()
}

pub(super) fn needs_observer(bindings: &[ShortcutBinding]) -> bool {
    bindings.iter().any(|binding| prefix(binding.key).is_none())
}

pub(super) fn observe(
    active: Arc<Mutex<ActiveBindings>>,
    paused: Arc<AtomicBool>,
    recording: Arc<shortcuts::ShortcutRecording>,
    commands: CommandBus,
) -> Result<modifier_taps::Observer, String> {
    modifier_taps::Observer::start(move |key, consecutive| {
        use modifier_taps::Modifier as Native;
        if paused.load(Ordering::Acquire) || recording.active() || recording.quiet(Instant::now()) {
            return;
        }
        let modifier = match key {
            Native::Control => Modifier::Control,
            Native::Shift => Modifier::Shift,
            Native::Alt => Modifier::Alt,
            Native::Platform => Modifier::Platform,
        };
        let active = active.lock().unwrap_or_else(|error| error.into_inner());
        // An unbound modifier must also break a pair (Ctrl, Shift, Ctrl).
        commands.request(Command::Shortcut {
            press: Press::new(Shortcut::Tap(modifier), Instant::now(), consecutive),
            generation: active.generation,
        });
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    key: Shortcut,
    pub at: Instant,
    consecutive: bool,
    #[cfg(target_os = "macos")]
    key_count: u32,
}

impl Press {
    pub(super) fn new(key: Shortcut, at: Instant, consecutive: bool) -> Self {
        Self {
            key,
            at,
            consecutive,
            // Sample at the native callback, before the UI queue can delay delivery.
            #[cfg(target_os = "macos")]
            key_count: modifier_taps::key_down_count(),
        }
    }
}

#[derive(Default)]
pub(super) struct Gestures {
    matcher: ShortcutMatcher,
    temporary: Vec<HotKey>,
    pub(super) deadline: Option<Instant>,
    #[cfg(target_os = "macos")]
    key_count: u32,
}

impl Gestures {
    fn release(&mut self, backend: &mut impl HotkeyBackend) -> Result<(), String> {
        self.deadline = None;
        let mut failures = Vec::new();
        self.temporary.retain(|key| {
            // Retry a transient failure once. Keep any remaining registration
            // in the inventory for the next cleanup or shutdown.
            if backend.unregister(*key).is_err()
                && let Err(error) = backend.unregister(*key)
            {
                failures.push(error);
                return true;
            }
            false
        });
        if failures.is_empty() {
            Ok(())
        } else {
            self.matcher.reset();
            Err(failures.join("\n"))
        }
    }

    pub(super) fn cancel(&mut self, backend: &mut impl HotkeyBackend) -> Result<(), String> {
        self.matcher.reset();
        self.release(backend)
    }

    fn reserve(
        &mut self,
        key: HotKey,
        backend: &mut impl HotkeyBackend,
        registered: &[HotKey],
    ) -> Result<(), String> {
        if !registered.contains(&key) && !self.temporary.contains(&key) {
            backend.register(key)?;
            self.temporary.push(key);
        }
        Ok(())
    }

    pub(super) fn recording_changed(
        &mut self,
        global: bool,
        backend: &mut impl HotkeyBackend,
        registered: &[HotKey],
    ) -> Result<(), String> {
        self.cancel(backend)?;
        // VK_SNAPSHOT is not emitted by the Windows GPUI keyboard mapper.
        if cfg!(target_os = "windows") && global {
            self.reserve(HotKey::new(None, Code::PrintScreen), backend, registered)?;
        }
        Ok(())
    }

    pub(super) fn press(
        &mut self,
        press: Press,
        bindings: &[ShortcutBinding],
        backend: &mut impl HotkeyBackend,
        registered: &[HotKey],
    ) -> Result<Option<ShortcutAction>, String> {
        let input = press.key;
        if let Shortcut::Chord(key) = input
            && !registered.contains(&key)
            && !self.temporary.contains(&key)
        {
            return Ok(None);
        }
        if !press.consecutive {
            self.matcher.reset();
        }
        #[cfg(target_os = "macos")]
        if self.deadline.is_some() && press.key_count.wrapping_sub(self.key_count) > 1 {
            self.matcher.reset();
        }
        self.release(backend)?;
        let result = self
            .matcher
            .press(input, press.at, bindings.iter().map(|b| b.key));
        if let ShortcutMatch::Trigger(key) = result {
            return Ok(bindings
                .iter()
                .find(|b| b.key == key)
                .map(|b| b.action.clone()));
        }
        if result == ShortcutMatch::Pending
            && let Shortcut::Chord(first) = input
        {
            let deadline = press.at + SEQUENCE_WINDOW;
            if deadline <= Instant::now() {
                self.matcher.reset();
                return Ok(None);
            }
            #[cfg(target_os = "macos")]
            {
                self.key_count = press.key_count;
            }
            self.deadline = Some(deadline);
            let mut failures = Vec::new();
            let mut available = false;
            for binding in bindings {
                if let Shortcut::Sequence(start, end) = binding.key
                    && start == first
                {
                    match self.reserve(end, backend, registered) {
                        Ok(()) => available = true,
                        Err(error) => failures.push(error),
                    }
                }
            }
            if available {
                // Escape cancels even when focus belongs to another application.
                let _ = self.reserve(HotKey::new(None, Code::Escape), backend, registered);
            } else {
                self.cancel(backend)?;
            }
            if !failures.is_empty() {
                return Err(failures.join("\n"));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ShortcutAction::*;
    use std::collections::HashSet;

    #[derive(Default)]
    struct Registry {
        temporary: HashSet<HotKey>,
        occupied: Option<HotKey>,
        fail_release_once: bool,
    }

    impl HotkeyBackend for Registry {
        fn register(&mut self, key: HotKey) -> Result<(), String> {
            if self.occupied == Some(key) {
                return Err("occupied".into());
            }
            assert!(self.temporary.insert(key));
            Ok(())
        }
        fn unregister(&mut self, key: HotKey) -> Result<(), String> {
            if std::mem::take(&mut self.fail_release_once) {
                return Err("busy".into());
            }
            assert!(self.temporary.remove(&key));
            Ok(())
        }
    }

    fn binding(key: &str, action: ShortcutAction) -> ShortcutBinding {
        ShortcutBinding {
            key: key.parse().unwrap(),
            action,
        }
    }

    fn press(key: &str) -> Press {
        Press {
            key: key.parse().unwrap(),
            at: Instant::now(),
            consecutive: true,
            #[cfg(target_os = "macos")]
            key_count: 0,
        }
    }

    #[test]
    fn shared_prefix_reserves_only_suffixes_and_releases_them_after_use_or_cancel() {
        let mut state = Gestures::default();
        let mut backend = Registry::default();
        let bindings = [
            binding("Ctrl+K Ctrl+S", Search),
            binding("Ctrl+K Ctrl+T", Capture),
        ];
        let registered = permanent(&bindings);
        assert_eq!(registered, vec!["Ctrl+K".parse().unwrap()]);
        for (key, action) in [
            ("Ctrl+S", Some(Search)),
            ("Ctrl+S", Some(Search)),
            ("Escape", None),
            ("Ctrl+T", Some(Capture)),
        ] {
            assert_eq!(
                state
                    .press(press("Ctrl+K"), &bindings, &mut backend, &registered)
                    .unwrap(),
                None
            );
            assert_eq!(backend.temporary.len(), 3);
            assert!(state.deadline.is_some());
            backend.fail_release_once = true;
            assert_eq!(
                state
                    .press(press(key), &bindings, &mut backend, &registered)
                    .unwrap(),
                action
            );
            assert!(backend.temporary.is_empty());
            assert!(state.deadline.is_none());
        }
        state
            .press(press("Ctrl+K"), &bindings, &mut backend, &registered)
            .unwrap();
        state.cancel(&mut backend).unwrap();
        assert!(backend.temporary.is_empty());
        assert_eq!(
            state
                .press(press("Ctrl+T"), &bindings, &mut backend, &registered)
                .unwrap(),
            None
        );
    }

    #[test]
    fn permanent_suffix_keeps_its_independent_action_after_timeout() {
        let bindings = [binding("Ctrl+K Ctrl+S", Search), binding("Ctrl+S", Capture)];
        let registered = permanent(&bindings);
        let mut state = Gestures::default();
        let mut backend = Registry::default();
        for late in [true, false] {
            state
                .press(press("Ctrl+K"), &bindings, &mut backend, &registered)
                .unwrap();
            assert_eq!(backend.temporary.len(), 1);
            let mut suffix = press("Ctrl+S");
            if late {
                suffix.at += SEQUENCE_WINDOW + std::time::Duration::from_millis(1);
            }
            assert_eq!(
                state
                    .press(suffix, &bindings, &mut backend, &registered)
                    .unwrap(),
                Some(if late { Capture } else { Search })
            );
            assert!(backend.temporary.is_empty());
        }
    }

    #[test]
    fn failed_registration_does_not_reserve_escape_or_swallow_other_suffixes() {
        let mut backend = Registry {
            occupied: Some("Ctrl+S".parse().unwrap()),
            ..Default::default()
        };
        let bindings = [
            binding("Ctrl+K Ctrl+S", Search),
            binding("Ctrl+K Ctrl+T", Capture),
        ];
        let registered = permanent(&bindings);
        let mut state = Gestures::default();
        assert!(
            state
                .press(press("Ctrl+K"), &bindings[..1], &mut backend, &registered)
                .is_err()
        );
        assert!(state.deadline.is_none());
        assert!(backend.temporary.is_empty());
        assert!(
            state
                .press(press("Ctrl+K"), &bindings, &mut backend, &registered)
                .is_err()
        );
        assert_eq!(
            state
                .press(press("Ctrl+T"), &bindings, &mut backend, &registered)
                .unwrap(),
            Some(Capture)
        );
        assert!(backend.temporary.is_empty());
    }

    #[test]
    fn taps_do_not_reserve_keys_and_require_an_uninterrupted_pair() {
        let bindings = [binding("Ctrl Ctrl", Search), binding("Alt", Capture)];
        assert!(permanent(&bindings).is_empty());
        assert!(needs_observer(&bindings));
        let mut backend = Registry::default();
        let mut state = Gestures::default();
        for (key, consecutive, expected) in [
            ("Ctrl", false, None),
            ("Shift", true, None),
            ("Ctrl", true, None),
            ("Ctrl", false, None),
            ("Ctrl", true, Some(Search)),
            ("Alt", false, Some(Capture)),
        ] {
            let mut input = press(key);
            input.consecutive = consecutive;
            assert_eq!(
                state.press(input, &bindings, &mut backend, &[]).unwrap(),
                expected
            );
            assert!(backend.temporary.is_empty());
        }
    }
}
