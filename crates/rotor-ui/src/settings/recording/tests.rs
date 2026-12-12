use super::{Recording, Section, SettingsView};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use gpui_kit::component::Root;
use rotor_common::{Config, ConfigService};
use rotor_runtime::{
    ServiceOptions, Services,
    shortcuts::{DOUBLE_TAP_WINDOW, SEQUENCE_WINDOW, Shortcut},
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

struct RecorderWindow<'a> {
    view: Entity<SettingsView>,
    cx: &'a mut VisualTestContext,
}

impl RecorderWindow<'_> {
    fn start(&mut self, key: &'static str) {
        self.cx.update(|window, cx| {
            self.view.update(cx, |view, cx| {
                view.section = if key.starts_with("shortcut_pinwin_") {
                    Section::Pin
                } else {
                    Section::General
                };
                view.start_recording(Recording::Setting(key), window, cx);
            });
        });
        self.cx.run_until_parked();
        self.assert_recording(Some(key));
    }

    fn assert_recording(&self, key: Option<&'static str>) {
        self.view.read_with(self.cx, |view, _| {
            assert!(view.recording == key.map(Recording::Setting));
            assert_eq!(view.services.is_shortcut_recording(), key.is_some());
        });
    }

    fn advance(&mut self, duration: Duration) {
        self.cx.executor().advance_clock(duration);
        self.cx.run_until_parked();
    }
}

fn record(run: impl FnOnce(&mut RecorderWindow<'_>)) -> Config {
    let profile = tempfile::tempdir().unwrap();
    let config = ConfigService::load_from(profile.path()).unwrap();
    let (services, _events) = Services::new(
        Arc::new(Mutex::new(config)),
        None,
        ServiceOptions { index_files: false },
    )
    .unwrap();
    let services = Arc::new(services);
    let mut app = TestAppContext::single();
    app.update(gpui_kit::component::init);
    let mut settings = None;
    let (_, cx) = app.add_window_view(|window, cx| {
        let view =
            cx.new(|cx| SettingsView::new(services.settings(), services.clone(), window, cx));
        settings = Some(view.clone());
        Root::new(view, window, cx)
    });
    let mut recorder = RecorderWindow {
        view: settings.unwrap(),
        cx,
    };
    run(&mut recorder);
    // Let any superseded timers run before checking the actual persisted values.
    recorder.advance(SEQUENCE_WINDOW + DOUBLE_TAP_WINDOW);
    recorder.assert_recording(None);
    assert!(services.finish_shutdown().settings_drained);
    ConfigService::load_from(profile.path()).unwrap().get_all()
}

#[test]
fn escape_cancels_pin_recording_even_after_the_first_key() {
    let saved = record(|window| {
        for keys in ["escape", "g escape"] {
            window.start("shortcut_pinwin_save");
            window.cx.simulate_keystrokes(keys);
            window.assert_recording(None);
            window.advance(SEQUENCE_WINDOW);
            window
                .view
                .read_with(window.cx, |view, _| assert!(!view.autosave.has_pending()));
        }
    });
    assert_eq!(saved["shortcut_pinwin_save"], "S");
}

#[test]
fn switching_targets_drops_the_previous_timer_and_starts_a_fresh_sequence() {
    let saved = record(|window| {
        window.start("shortcut_pinwin_save");
        window.cx.simulate_keystrokes("g");
        window.advance(SEQUENCE_WINDOW / 2);
        window.start("shortcut_pinwin_copy");
        window.cx.simulate_keystrokes("x");
        window.advance(SEQUENCE_WINDOW / 2 + Duration::from_millis(1));
        window.assert_recording(Some("shortcut_pinwin_copy"));
        window.cx.simulate_keystrokes("y");
        window.assert_recording(None);
    });
    assert_eq!(saved["shortcut_pinwin_save"], "S");
    assert_eq!(
        saved["shortcut_pinwin_copy"].parse::<Shortcut>().unwrap(),
        "X Y".parse().unwrap()
    );
}

#[test]
fn a_single_chord_waits_for_the_timeout_but_two_chords_finish_immediately() {
    let saved = record(|window| {
        window.start("shortcut_search");
        // Releasing a modifier used by a chord must not count as a second tap.
        window.cx.simulate_modifiers_change(Modifiers::control());
        window.cx.simulate_keystrokes("ctrl-j");
        window.cx.simulate_modifiers_change(Modifiers::none());
        window.advance(SEQUENCE_WINDOW - Duration::from_millis(1));
        window.assert_recording(Some("shortcut_search"));
        window
            .view
            .read_with(window.cx, |view, _| assert!(!view.autosave.has_pending()));
        window.advance(Duration::from_millis(2));
        window.assert_recording(None);

        window.start("shortcut_screenshot");
        window.cx.simulate_keystrokes("ctrl-k ctrl-u");
        window.assert_recording(None);
    });
    assert_eq!(
        saved["shortcut_search"].parse::<Shortcut>().unwrap(),
        "Ctrl+J".parse().unwrap()
    );
    assert_eq!(
        saved["shortcut_screenshot"].parse::<Shortcut>().unwrap(),
        "Ctrl+K Ctrl+U".parse().unwrap()
    );
}

#[test]
fn modifier_releases_record_a_single_tap_or_double_tap() {
    let saved = record(|window| {
        window.start("shortcut_search");
        window.cx.simulate_modifiers_change(Modifiers::control());
        window.cx.simulate_modifiers_change(Modifiers::none());
        window.assert_recording(Some("shortcut_search"));
        window.advance(DOUBLE_TAP_WINDOW + Duration::from_millis(1));
        window.assert_recording(None);

        window.start("shortcut_screenshot");
        for _ in 0..2 {
            window.cx.simulate_modifiers_change(Modifiers::shift());
            window.cx.simulate_modifiers_change(Modifiers::none());
        }
        window.assert_recording(None);
    });
    assert_eq!(saved["shortcut_search"], "Ctrl");
    assert_eq!(saved["shortcut_screenshot"], "Shift Shift");
}
