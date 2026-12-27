use super::settings_worker::normalize_shortcut_changes;
use super::*;

fn setup() -> (
    tempfile::TempDir,
    Arc<Mutex<ConfigService>>,
    Services,
    Receiver<RuntimeEvent>,
) {
    let directory = tempfile::tempdir().unwrap();
    let config = Arc::new(Mutex::new(
        ConfigService::load_from(directory.path()).unwrap(),
    ));
    let (services, events) =
        Services::with_config_store(config.clone(), None, ServiceOptions { index_files: false })
            .unwrap();
    (directory, config, services, events)
}

fn assert_last_receipt(
    services: &Services,
    events: &Receiver<RuntimeEvent>,
    count: usize,
    last: OperationId,
) {
    for index in 1..=count {
        let RuntimeEvent::SettingsSaved { id, result: Ok(_) } = next_event(services, events) else {
            panic!("expected a successful settings receipt");
        };
        if index == count {
            assert_eq!(id, last);
        }
    }
}

fn patch(value: &str) -> Vec<(String, String)> {
    vec![("fixture_value".into(), value.into())]
}

#[test]
fn invalid_shortcut_feedback_uses_the_current_language_and_a_visible_field_name() {
    for (language, field) in [("1", "贴图保存"), ("2", "Save pinned image")] {
        let config = Config::from([("language".into(), language.into())]);
        let mut changes = vec![("shortcut_pinwin_save".into(), "Ctrl+".into())];
        let error = normalize_shortcut_changes(&mut changes, &config).unwrap_err();
        assert!(error.contains(field));
        assert!(!error.contains("shortcut_pinwin_save"));
        assert!(error.contains(if language == "1" {
            "重新录制"
        } else {
            "Record it again"
        }));
    }
}

#[test]
fn pin_shortcuts_validate_the_final_local_scope_only() {
    let mut config = Config::from([
        ("language".into(), "1".into()),
        ("shortcut_search".into(), "Ctrl".into()),
        ("shortcut_pinwin_copy".into(), "Ctrl".into()),
        ("shortcut_pinwin_save".into(), "S".into()),
    ]);
    let mut swap = [
        ("shortcut_pinwin_copy".into(), "S".into()),
        ("shortcut_pinwin_save".into(), "control".into()),
        ("shortcut_pinwin_hide".into(), "Ctrl + K  H".into()),
    ];
    normalize_shortcut_changes(&mut swap, &config).unwrap();
    assert_eq!(swap[1].1, "Ctrl");
    assert_eq!(swap[2].1, "control+KeyK KeyH");
    for conflict in ["Ctrl Ctrl", "Control", "s", "S C"] {
        let mut patch = [("shortcut_pinwin_close".into(), conflict.into())];
        let error = normalize_shortcut_changes(&mut patch, &config).unwrap_err();
        assert!(error.contains("贴图快捷键"));
    }
    config.insert("shortcut_pinwin_save".into(), "Ctrl".into());
    normalize_shortcut_changes(&mut patch("unrelated"), &config).unwrap();
}

#[test]
fn modifier_taps_cannot_run_a_global_and_pin_action_on_the_same_release() {
    let (_directory, _config, services, _events) = setup();
    let mut config = services.settings_snapshot().as_ref().clone();
    config.insert("shortcut_search".into(), "Ctrl Ctrl".into());
    let mut pin = [("shortcut_pinwin_save".into(), "Control".into())];
    assert!(normalize_shortcut_changes(&mut pin, &config).is_err());
    config.extend(pin);
    let mut global = [("shortcut_search".into(), "Ctrl".into())];
    assert!(normalize_shortcut_changes(&mut global, &config).is_err());
    config.insert("shortcut_pinwin_save_enabled".into(), "false".into());
    assert!(normalize_shortcut_changes(&mut global, &config).is_ok());
}

#[test]
fn global_shortcut_validation_precedes_coordination_and_disk_writes() {
    let (directory, _config, services, events) = setup();
    let actions = r#"[{"id":"test","name":"test","shortcut":"Ctrl+K Ctrl+S","command":"test","future":{"x":1}}]"#;
    let initial = services
        .save_settings(vec![
            ("shortcut_search".into(), "Ctrl".into()),
            ("shortcut_screenshot".into(), "Ctrl+K Ctrl+T".into()),
            ("quick_actions".into(), actions.into()),
        ])
        .unwrap();
    let RuntimeEvent::SettingsSaved {
        id,
        result: Ok(before),
    } = events.recv_blocking().unwrap()
    else {
        panic!("shared sequence prefixes must be accepted");
    };
    assert_eq!(id, initial);
    let saved: serde_json::Value = serde_json::from_str(&before["quick_actions"]).unwrap();
    assert_eq!(saved[0]["future"]["x"], 1);
    assert_eq!(saved[0]["shortcut"], "control+KeyK control+KeyS");
    for coordinated in [false, true] {
        if coordinated {
            services.coordinate_shortcuts();
        }
        for (key, value) in [
            ("shortcut_translate_input", "Control"),
            ("shortcut_search", "Ctrl+K"),
            ("shortcut_translate_input", "Ctrl+K Ctrl+S"),
            (
                "quick_actions",
                r#"[{"id":"test","name":"test","shortcut":"Ctrl Ctrl","command":"test"}]"#,
            ),
        ] {
            let submitted = services
                .save_settings_coalesced(vec![
                    (key.into(), value.into()),
                    ("fixture_value".into(), "must not commit".into()),
                ])
                .unwrap();
            let RuntimeEvent::SettingsSaved { id, result: Err(_) } =
                events.recv_blocking().unwrap()
            else {
                panic!("a conflict must fail before any coordination request");
            };
            assert_eq!(id, submitted);
            assert_eq!(services.settings_snapshot(), before);
        }
    }
    assert_eq!(
        ConfigService::load_from(directory.path())
            .unwrap()
            .snapshot(),
        before
    );
}

#[test]
fn unrelated_changes_ignore_invalid_global_shortcuts_and_preserve_unknown_keys() {
    let config = Config::from([
        ("shortcut_search".into(), "Ctrl".into()),
        ("shortcut_screenshot".into(), "Ctrl Ctrl".into()),
        ("quick_actions".into(), "invalid".into()),
    ]);
    for key in [
        "theme",
        "shortcut_future",
        "shortcut_pinwin_future",
        "shortcut_future_enabled",
        "shortcut_pinwin_future_enabled",
        "quick_actions_enabled",
        "shortcut_search_enabled_enabled",
    ] {
        let mut changes = [(key.to_owned(), "  future data  ".to_owned())];
        assert!(normalize_shortcut_changes(&mut changes, &config)
            .unwrap()
            .is_none());
        assert_eq!(changes[0].1, "  future data  ");
    }
    let mut pin = [("shortcut_pinwin_copy".into(), "Ctrl".into())];
    assert!(normalize_shortcut_changes(&mut pin, &config)
        .unwrap()
        .is_none());
}

#[test]
fn disabled_shortcuts_retain_invalid_or_conflicting_bindings_until_reenabled() {
    let (_directory, _config, services, events) = setup();
    let original = services.settings_snapshot();
    for (key, other, global) in [
        ("shortcut_search", "shortcut_screenshot", true),
        ("shortcut_pinwin_save", "shortcut_pinwin_copy", false),
    ] {
        let flag = format!("{key}_enabled");
        let mut malformed = original.as_ref().clone();
        malformed.insert(key.into(), "Ctrl+".into());
        let mut disable = [(flag.clone(), "false".into())];
        let candidate = normalize_shortcut_changes(&mut disable, &malformed).unwrap();
        assert_eq!(candidate.is_some(), global);
        malformed.extend(disable);
        let mut enable = [(flag.clone(), "true".into())];
        assert!(normalize_shortcut_changes(&mut enable, &malformed).is_err());

        let disabled = services
            .save_settings(vec![
                (flag.clone(), "false".into()),
                (other.into(), original[key].clone()),
            ])
            .unwrap();
        let RuntimeEvent::SettingsSaved {
            id,
            result: Ok(saved),
        } = events.recv_blocking().unwrap()
        else {
            panic!("a disabled shortcut must release its key");
        };
        assert_eq!(id, disabled);
        assert_eq!(saved[key], original[key]);
        assert_eq!(saved[other], original[key]);
        assert_eq!(saved[&flag], "false");

        let rejected = services.save_settings(enable.to_vec()).unwrap();
        let RuntimeEvent::SettingsSaved { id, result: Err(_) } = events.recv_blocking().unwrap()
        else {
            panic!("re-enabling must detect a conflict");
        };
        assert_eq!(id, rejected);
        assert_eq!(services.settings_snapshot(), saved);
        let enabled = services
            .save_settings(vec![
                (other.into(), original[other].clone()),
                (flag.clone(), "true".into()),
            ])
            .unwrap();
        let RuntimeEvent::SettingsSaved {
            id,
            result: Ok(saved),
        } = events.recv_blocking().unwrap()
        else {
            panic!("re-enabling after releasing the key must succeed");
        };
        assert_eq!(id, enabled);
        assert_eq!(saved[&flag], "true");
        assert_eq!(saved[key], original[key]);
    }
}

#[test]
fn global_shortcut_toggle_alone_coordinates_registration_and_keeps_the_saved_key() {
    use crate::shortcuts::{bindings, ShortcutAction};
    let (directory, _config, services, events) = setup();
    services.coordinate_shortcuts();
    let original = services.settings_snapshot()["shortcut_search"].clone();
    for enabled in [false, true] {
        let id = services
            .save_settings(vec![(
                "shortcut_search_enabled".into(),
                enabled.to_string(),
            )])
            .unwrap();
        let RuntimeEvent::SettingsCoordination(SettingsCoordination::Prepare {
            id: prepared,
            candidate,
            reply,
        }) = events.recv_blocking().unwrap()
        else {
            panic!("a global toggle must coordinate registration");
        };
        assert_eq!(prepared, id);
        assert_eq!(candidate["shortcut_search"], original);
        assert_eq!(
            bindings(&candidate, true)
                .unwrap()
                .iter()
                .any(|binding| binding.action == ShortcutAction::Search),
            enabled
        );
        reply.send(Ok(())).unwrap();
        let RuntimeEvent::SettingsCoordination(SettingsCoordination::Finish {
            id: finished,
            committed: true,
            reply,
        }) = events.recv_blocking().unwrap()
        else {
            panic!("the toggle must commit before its receipt");
        };
        assert_eq!(finished, id);
        reply.send(Ok(())).unwrap();
        assert!(matches!(events.recv_blocking().unwrap(),
            RuntimeEvent::SettingsSaved { id: saved, result: Ok(_) } if saved == id));
        let stored = ConfigService::load_from(directory.path())
            .unwrap()
            .snapshot();
        assert_eq!(stored["shortcut_search"], original);
        assert_eq!(stored["shortcut_search_enabled"], enabled.to_string());
    }
}

#[test]
fn rapid_fields_share_one_receipt_and_keep_latest_values() {
    let (_directory, config, services, events) = setup();
    let hold = lock(&config);
    let first = services
        .save_settings(vec![("fixture_gate".into(), "hold".into())])
        .unwrap();
    let batch = services.save_settings_coalesced(patch("0")).unwrap();
    for index in 1..1000 {
        assert_eq!(
            services
                .save_settings_coalesced(patch(&index.to_string()))
                .unwrap(),
            batch
        );
    }
    assert_eq!(
        services
            .save_settings_coalesced(vec![("fixture_other".into(), "second field".into())])
            .unwrap(),
        batch
    );
    drop(hold);
    let receipts = [
        events.recv_blocking().unwrap(),
        events.recv_blocking().unwrap(),
    ];
    for (event, expected) in receipts.into_iter().zip([first, batch]) {
        match event {
            RuntimeEvent::SettingsSaved { id, result } => {
                assert_eq!(id, expected);
                assert!(result.is_ok());
            }
            _ => panic!("expected a settings receipt"),
        }
    }
    assert_eq!(services.settings_snapshot()["fixture_value"], "999");
    assert_eq!(
        services.settings_snapshot()["fixture_other"],
        "second field"
    );
    assert!(events.try_recv().is_err());
}

#[test]
fn explicit_save_separates_automatic_batches_in_submission_order() {
    let (_directory, config, services, events) = setup();
    let hold = lock(&config);
    services
        .save_settings(vec![("fixture_gate".into(), "hold".into())])
        .unwrap();
    let before = services.save_settings_coalesced(patch("before")).unwrap();
    let manual = services.save_settings(patch("manual")).unwrap();
    let after = services.save_settings_coalesced(patch("after")).unwrap();
    assert_ne!(before, after);
    drop(hold);
    let _gate = events.recv_blocking().unwrap();
    for (expected, value) in [(before, "before"), (manual, "manual"), (after, "after")] {
        match events.recv_blocking().unwrap() {
            RuntimeEvent::SettingsSaved { id, result } => {
                assert_eq!(id, expected);
                assert_eq!(result.unwrap()["fixture_value"], value);
            }
            _ => panic!("expected an ordered settings receipt"),
        }
    }
}

#[test]
fn accepted_automatic_values_survive_service_shutdown_without_a_view() {
    let (directory, config, services, _events) = setup();
    let hold = lock(&config);
    services
        .save_settings(vec![("fixture_gate".into(), "hold".into())])
        .unwrap();
    services.save_settings_coalesced(patch("first")).unwrap();
    services.save_settings_coalesced(patch("last")).unwrap();
    services.shutdown();
    assert!(services.save_settings_coalesced(patch("too late")).is_err());
    drop(hold);
    drop(services);
    assert_eq!(
        ConfigService::load_from(directory.path())
            .unwrap()
            .snapshot()["fixture_value"],
        "last"
    );
}

#[test]
fn rejected_merge_cannot_change_already_accepted_values() {
    let (_directory, config, services, events) = setup();
    let hold = lock(&config);
    services
        .save_settings(vec![("fixture_gate".into(), "hold".into())])
        .unwrap();
    let changes = (0..64)
        .map(|id| (format!("fixture_{id}"), "accepted".into()))
        .collect();
    let batch = services.save_settings_coalesced(changes).unwrap();
    assert!(services
        .save_settings_coalesced(vec![
            ("fixture_0".into(), "must not replace".into()),
            ("overflow".into(), "extra".into())
        ])
        .is_err());
    assert_eq!(
        services
            .save_settings_coalesced(vec![("fixture_1".into(), "replacement".into())])
            .unwrap(),
        batch
    );
    drop(hold);
    assert_last_receipt(&services, &events, 2, batch);
    assert_eq!(services.settings_snapshot()["fixture_0"], "accepted");
    assert_eq!(services.settings_snapshot()["fixture_1"], "replacement");
    assert!(!services.settings_snapshot().contains_key("overflow"));
}

#[test]
fn a_full_queue_can_still_replace_its_automatic_tail() {
    let (_directory, config, services, events) = setup();
    let hold = lock(&config);
    services
        .save_settings(vec![("fixture_gate".into(), "hold".into())])
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !services.settings.is_empty() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    // The first write is now waiting for the held config lock.
    for _ in 0..SETTINGS_CAPACITY - 1 {
        services.save_settings(patch("manual")).unwrap();
    }
    let last = services
        .save_settings_coalesced(patch("first automatic"))
        .unwrap();
    assert!(services.save_settings(patch("rejected manual")).is_err());
    assert_eq!(
        services
            .save_settings_coalesced(patch("latest automatic"))
            .unwrap(),
        last
    );
    drop(hold);
    assert_last_receipt(&services, &events, SETTINGS_CAPACITY + 1, last);
    assert_eq!(
        services.settings_snapshot()["fixture_value"],
        "latest automatic"
    );
}

#[test]
fn automatic_shortcut_save_is_not_complete_until_the_ui_confirms_the_transaction() {
    let (_directory, _config, services, events) = setup();
    services.coordinate_shortcuts();
    let old = services.settings_snapshot()["shortcut_search"].clone();
    let id = services
        .save_settings_coalesced(vec![("shortcut_search".into(), "Ctrl+Shift+X".into())])
        .unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    match receive() {
        RuntimeEvent::SettingsCoordination(SettingsCoordination::Prepare {
            id: received,
            candidate,
            reply,
        }) => {
            assert_eq!(received, id);
            assert_eq!(candidate["shortcut_search"], "Ctrl+Shift+X");
            assert_eq!(services.settings_snapshot()["shortcut_search"], old);
            assert!(events.try_recv().is_err());
            reply.send(Ok(())).unwrap();
        }
        _ => panic!("expected UI shortcut preparation"),
    }
    match receive() {
        RuntimeEvent::SettingsCoordination(SettingsCoordination::Finish {
            id: received,
            committed,
            reply,
        }) => {
            assert_eq!(received, id);
            assert!(committed);
            assert!(events.try_recv().is_err());
            reply.send(Ok(())).unwrap();
        }
        _ => panic!("expected UI transaction completion"),
    }
    match receive() {
        RuntimeEvent::SettingsSaved {
            id: received,
            result,
        } => {
            assert_eq!(received, id);
            assert_eq!(result.unwrap()["shortcut_search"], "Ctrl+Shift+X");
        }
        _ => panic!("expected save receipt after both acknowledgements"),
    }
}

#[test]
fn unanswered_shortcut_preparation_times_out_and_still_writes_in_order() {
    use super::settings_worker::COORDINATION_TIMEOUT;
    let (_directory, _config, services, events) = setup();
    services.coordinate_shortcuts();
    let id = services
        .save_settings_coalesced(vec![("shortcut_search".into(), "Ctrl+Shift+X".into())])
        .unwrap();
    let later = services.save_settings(patch("after")).unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(COORDINATION_TIMEOUT + Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    let RuntimeEvent::SettingsCoordination(SettingsCoordination::Prepare {
        id: received,
        reply: unanswered,
        ..
    }) = receive()
    else {
        panic!("expected shortcut preparation");
    };
    assert_eq!(received, id);
    // The shell keeps the preparation pending without answering.
    let started = std::time::Instant::now();
    let RuntimeEvent::SettingsCoordination(SettingsCoordination::Finish {
        id: received,
        committed,
        reply,
    }) = receive()
    else {
        panic!("expected completion after the preparation timeout");
    };
    assert!(started.elapsed() >= COORDINATION_TIMEOUT - Duration::from_millis(100));
    assert_eq!(received, id);
    assert!(committed);
    reply.send(Ok(())).unwrap();
    match receive() {
        RuntimeEvent::SettingsSaved {
            id: received,
            result,
        } => {
            assert_eq!(received, id);
            assert_eq!(result.unwrap()["shortcut_search"], "Ctrl+Shift+X");
        }
        _ => panic!("expected save receipt despite the silent shell"),
    }
    match receive() {
        RuntimeEvent::SettingsSaved {
            id: received,
            result,
        } => {
            assert_eq!(received, later);
            assert_eq!(result.unwrap()["fixture_value"], "after");
        }
        _ => panic!("expected the later write to follow"),
    }
    // A late answer is harmless.
    assert!(unanswered.send(Ok(())).is_err());
}

#[test]
fn local_shortcut_validation_is_atomic_and_allows_explicit_disabling() {
    let (_directory, _config, services, events) = setup();
    let before = services.settings_snapshot();
    services
        .save_settings_coalesced(vec![
            ("shortcut_pinwin_save".into(), "Ctrl+".into()),
            ("fixture_value".into(), "must not commit".into()),
        ])
        .unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    assert!(matches!(
        receive(),
        RuntimeEvent::SettingsSaved { result: Err(_), .. }
    ));
    assert_eq!(services.settings_snapshot(), before);
    services
        .save_settings_coalesced(vec![
            ("shortcut_pinwin_save".into(), "Enter S".into()),
            ("fixture_value".into(), "must not commit".into()),
        ])
        .unwrap();
    assert!(matches!(
        receive(),
        RuntimeEvent::SettingsSaved { result: Err(_), .. }
    ));
    assert_eq!(services.settings_snapshot(), before);
    for (value, expected) in [("  Ctrl+KeyS  ", "Ctrl+KeyS"), ("  ", "")] {
        services
            .save_settings_coalesced(vec![("shortcut_pinwin_save".into(), value.into())])
            .unwrap();
        match receive() {
            RuntimeEvent::SettingsSaved {
                result: Ok(snapshot),
                ..
            } => assert_eq!(snapshot["shortcut_pinwin_save"], expected),
            _ => panic!("expected normalized local shortcut save"),
        }
    }
}

#[cfg(windows)]
#[test]
fn locked_config_rolls_back_an_automatic_batch_and_allows_retry_after_unlock() {
    use std::{fs, os::windows::fs::OpenOptionsExt};

    let (directory, config, services, events) = setup();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    services
        .save_settings(vec![("fixture_unknown".into(), "保留旧值".into())])
        .unwrap();
    assert!(matches!(
        receive(),
        RuntimeEvent::SettingsSaved { result: Ok(_), .. }
    ));
    let path = directory.path().join("config.toml");
    let before_bytes = fs::read(&path).unwrap();
    let before = services.settings_snapshot();
    // Permit reads but deny write/delete sharing, so the real Windows rename
    // fails after the temporary candidate has been written and flushed.
    let mut occupied = Some(
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap(),
    );
    services.coordinate_shortcuts();
    let mut failed_id = None;
    for should_commit in [false, true] {
        if should_commit {
            drop(occupied.take());
        }
        let id = services
            .save_settings_coalesced(vec![
                ("shortcut_search".into(), "Ctrl+Shift+X".into()),
                ("fixture_text".into(), "自动保存 中文".into()),
            ])
            .unwrap();
        assert_ne!(Some(id), failed_id);
        let RuntimeEvent::SettingsCoordination(SettingsCoordination::Prepare {
            id: received,
            candidate,
            reply,
        }) = receive()
        else {
            panic!("expected automatic batch preparation");
        };
        assert_eq!(received, id);
        assert_eq!(candidate["fixture_text"], "自动保存 中文");
        assert_eq!(services.settings_snapshot(), before);
        reply.send(Ok(())).unwrap();
        let RuntimeEvent::SettingsCoordination(SettingsCoordination::Finish {
            id: received,
            committed,
            reply,
        }) = receive()
        else {
            panic!("expected commit or rollback request");
        };
        assert_eq!(received, id);
        assert_eq!(committed, should_commit);
        assert!(events.try_recv().is_err());
        reply.send(Ok(())).unwrap();
        let RuntimeEvent::SettingsSaved {
            id: received,
            result,
        } = receive()
        else {
            panic!("expected automatic save receipt after coordination");
        };
        assert_eq!(received, id);
        if should_commit {
            let saved = result.unwrap();
            assert_eq!(saved["shortcut_search"], "Ctrl+Shift+X");
            assert_eq!(saved["fixture_text"], "自动保存 中文");
            assert_eq!(saved["fixture_unknown"], "保留旧值");
            assert_eq!(services.settings_snapshot(), saved);
            assert_eq!(
                ConfigService::load_from(directory.path())
                    .unwrap()
                    .snapshot(),
                saved
            );
        } else {
            assert!(result.is_err());
            assert_eq!(fs::read(&path).unwrap(), before_bytes);
            assert_eq!(lock(&config).snapshot(), before);
            assert_eq!(services.settings_snapshot(), before);
            failed_id = Some(id);
        }
        assert!(fs::read_dir(directory.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".config.toml.")
        }));
    }
}

#[test]
fn failed_apply_keeps_persisted_receipt_and_requests_reconciliation() {
    let (_directory, _config, services, events) = setup();
    services.coordinate_shortcuts();
    let id = services
        .save_settings(vec![("shortcut_search".into(), "Ctrl+Shift+X".into())])
        .unwrap();
    let RuntimeEvent::SettingsCoordination(SettingsCoordination::Prepare { reply, .. }) =
        events.recv_blocking().unwrap()
    else {
        panic!()
    };
    reply.send(Ok(())).unwrap();
    let RuntimeEvent::SettingsCoordination(SettingsCoordination::Finish {
        reply,
        committed: true,
        ..
    }) = events.recv_blocking().unwrap()
    else {
        panic!()
    };
    reply.send(Err("not registered".into())).unwrap();
    let RuntimeEvent::SettingsSaved {
        id: receipt,
        result: Ok(saved),
    } = events.recv_blocking().unwrap()
    else {
        panic!()
    };
    let RuntimeEvent::ShortcutSyncNeeded {
        id: retry, config, ..
    } = events.recv_blocking().unwrap()
    else {
        panic!()
    };
    assert_eq!((receipt, retry), (id, id));
    assert!(Arc::ptr_eq(&config, &saved));
    assert!(Arc::ptr_eq(&saved, &services.settings_snapshot()));
}

#[test]
fn shutdown_drains_writes_behind_an_unanswered_shortcut() {
    let (dir, _config, services, events) = setup();
    services.coordinate_shortcuts();
    services
        .save_settings(vec![("shortcut_search".into(), "Ctrl+Shift+X".into())])
        .unwrap();
    let pending = events.recv_blocking().unwrap();
    assert!(matches!(pending, RuntimeEvent::SettingsCoordination(_)));
    services.save_settings(patch("later")).unwrap();
    let report = services.finish_shutdown();
    assert!(report.settings_drained && report.pins_drained);
    assert_eq!(services.finish_shutdown(), report);
    let saved = ConfigService::load_from(dir.path()).unwrap().snapshot();
    assert_eq!(saved["shortcut_search"], "Ctrl+Shift+X");
    assert_eq!(saved["fixture_value"], "later");
}
