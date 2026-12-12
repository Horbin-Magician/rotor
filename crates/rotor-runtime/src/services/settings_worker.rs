//! Ordered settings persistence and shortcut coordination.
use super::{lock, OperationId, RuntimeEvent};
use async_channel::{Receiver, Sender};
use rotor_common::{Config, ConfigService, Settings};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    time::Duration,
};
use tokio::sync::oneshot;

pub(super) const COORDINATION_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) enum SettingsCommand {
    Save {
        id: OperationId,
        changes: Vec<(String, String)>,
    },
    Coalesced(Arc<Mutex<Option<SettingsPatch>>>),
    Flush(oneshot::Sender<()>),
}

pub(super) struct SettingsPatch {
    pub id: OperationId,
    pub changes: Vec<(String, String)>,
}

pub(super) type SettingsTail = Mutex<Option<Weak<Mutex<Option<SettingsPatch>>>>>;

pub enum SettingsCoordination {
    Prepare {
        id: OperationId,
        candidate: Config,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Finish {
        id: OperationId,
        committed: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

pub(super) async fn settings_loop(
    config: Arc<Mutex<ConfigService>>,
    published: Arc<Mutex<Arc<Config>>>,
    receiver: Receiver<SettingsCommand>,
    events: Sender<RuntimeEvent>,
    coordinate_shortcuts: Arc<AtomicBool>,
) {
    while let Ok(command) = receiver.recv().await {
        let command = match command {
            SettingsCommand::Coalesced(batch) => {
                let Some(patch) = lock(&batch).take() else {
                    continue;
                };
                SettingsCommand::Save {
                    id: patch.id,
                    changes: patch.changes,
                }
            }
            other => other,
        };
        match command {
            SettingsCommand::Save { id, mut changes } => {
                let snapshot = lock(&published).clone();
                let candidate = match normalize_shortcut_changes(&mut changes, &snapshot) {
                    Ok(candidate) => {
                        candidate.filter(|_| coordinate_shortcuts.load(Ordering::Acquire))
                    }
                    Err(error) => {
                        let _ = events
                            .send(RuntimeEvent::SettingsSaved {
                                id,
                                result: Err(error),
                            })
                            .await;
                        continue;
                    }
                };
                let coordinated = candidate.is_some();
                if let Some(candidate) = candidate {
                    let (reply, response) = oneshot::channel();
                    let result = if events
                        .send(RuntimeEvent::SettingsCoordination(
                            SettingsCoordination::Prepare {
                                id,
                                candidate,
                                reply,
                            },
                        ))
                        .await
                        .is_ok()
                    {
                        await_coordination(response, "preparation", &events).await
                    } else if !coordinate_shortcuts.load(Ordering::Acquire) {
                        Ok(false)
                    } else {
                        Err("Shortcut coordinator is unavailable".into())
                    };
                    if let Err(error) = result {
                        let _ = events
                            .send(RuntimeEvent::SettingsSaved {
                                id,
                                result: Err(error),
                            })
                            .await;
                        continue;
                    }
                }
                let config = config.clone();
                let mut result = tokio::task::spawn_blocking(move || {
                    let mut config = lock(&config);
                    config
                        .set_many(changes)
                        .map_err(|error| error.to_string())?;
                    Ok(Arc::new(config.get_all()))
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
                if let Ok(snapshot) = &result {
                    *lock(&published) = snapshot.clone();
                }
                let mut reconcile = None;
                if coordinated && coordinate_shortcuts.load(Ordering::Acquire) {
                    let (reply, response) = oneshot::channel();
                    let finished = if events
                        .send(RuntimeEvent::SettingsCoordination(
                            SettingsCoordination::Finish {
                                id,
                                committed: result.is_ok(),
                                reply,
                            },
                        ))
                        .await
                        .is_ok()
                    {
                        await_coordination(response, "completion", &events).await
                    } else if !coordinate_shortcuts.load(Ordering::Acquire) {
                        Ok(false)
                    } else {
                        Err("Shortcut coordinator is unavailable".into())
                    };
                    match (finished, &result) {
                        (Ok(true), _) => {}
                        (outcome, Ok(config)) => {
                            let reason = outcome
                                .err()
                                .unwrap_or_else(|| "Shortcut registration not confirmed".into());
                            reconcile = Some(RuntimeEvent::ShortcutSyncNeeded {
                                id,
                                config: config.clone(),
                                reason,
                            });
                        }
                        (Err(error), Err(original)) => result = Err(format!("{original}; {error}")),
                        _ => {}
                    }
                }
                let _ = events
                    .send(RuntimeEvent::SettingsSaved { id, result })
                    .await;
                if let Some(event) = reconcile {
                    let _ = events.send(event).await;
                }
            }
            SettingsCommand::Flush(sender) => {
                let _ = sender.send(());
            }
            SettingsCommand::Coalesced(_) => unreachable!("coalesced write was resolved above"),
        }
    }
}

/// An unresponsive shell must not stall every later accepted write, so after
/// the timeout the write proceeds as if the shell had not coordinated it.
async fn await_coordination(
    response: oneshot::Receiver<Result<(), String>>,
    stage: &str,
    events: &Sender<RuntimeEvent>,
) -> Result<bool, String> {
    tokio::select! {
        biased;
        reply = response => match reply {
            Ok(result) => result.map(|_|true),
            Err(_) if events.is_closed() => Ok(false),
            Err(_) => Err("Shortcut coordinator stopped".into()),
        },
        _ = events.closed() => Ok(false),
        _ = tokio::time::sleep(COORDINATION_TIMEOUT) => {
            log::warn!("Shortcut coordinator did not answer {stage} within {COORDINATION_TIMEOUT:?}");
            Ok(false)
        }
    }
}

/// Return the validated candidate only if the shell needs to update global
/// bindings. Unknown settings and unrelated edits must remain independent.
pub(super) fn normalize_shortcut_changes(
    changes: &mut [(String, String)],
    config: &Config,
) -> Result<Option<Config>, String> {
    use crate::shortcuts::{bindings, validate_modifier_scopes, validate_pin_shortcuts, Shortcut};
    let chinese = config.locale().is_chinese();
    let mut pin_changed = false;
    let mut global_changed = false;
    for (key, value) in changes.iter_mut() {
        if key == "quick_actions" {
            let actions = serde_json::from_str(value).map_err(|error| error.to_string())?;
            let actions =
                crate::quick::normalize_actions(actions).map_err(|error| error.to_string())?;
            *value = serde_json::to_string(&actions).map_err(|error| error.to_string())?;
            global_changed = true;
            continue;
        }
        let flag = key.strip_suffix("_enabled");
        let setting = flag.unwrap_or(key);
        let (zh, en) = match setting {
            "shortcut_search" => ("搜索快捷键", "Search shortcut"),
            "shortcut_screenshot" => ("截图快捷键", "Screenshot shortcut"),
            "shortcut_translate_select" => ("划词翻译快捷键", "Selection translation shortcut"),
            "shortcut_translate_input" => ("输入翻译快捷键", "Input translation shortcut"),
            "shortcut_pinwin_save" => ("贴图保存", "Save pinned image"),
            "shortcut_pinwin_close" => ("贴图关闭", "Close pinned image"),
            "shortcut_pinwin_copy" => ("贴图复制", "Copy pinned image"),
            "shortcut_pinwin_hide" => ("贴图最小化", "Minimize pinned image"),
            _ => continue,
        };
        if setting.starts_with("shortcut_pinwin_") {
            pin_changed = true;
        } else {
            global_changed = true;
        }
        if flag.is_some() {
            // Validate the retained binding only if the final candidate uses it.
            continue;
        }
        let normalized = value.trim();
        if normalized.is_empty() {
            value.clear();
            continue;
        }
        let shortcut = normalized.parse::<Shortcut>().map_err(|_| {
            if chinese {
                format!("“{zh}”格式不正确，请重新录制或输入完整按键组合。")
            } else {
                format!("Invalid shortcut for “{en}”. Record it again or enter a complete key combination.")
            }
        })?;
        *value = match shortcut {
            Shortcut::Chord(_) => normalized.into(),
            _ => shortcut.to_string(),
        };
    }
    if !pin_changed && !global_changed {
        return Ok(None);
    }
    // Check the final values together so that swapping two shortcuts is legal.
    let mut candidate = config.clone();
    candidate.extend(changes.iter().cloned());
    if pin_changed {
        validate_pin_shortcuts(&candidate)?;
    }
    if global_changed {
        // Even with no coordinator or a late reply, never write an ambiguous
        // binding. The shell also checks development-specific Alt collisions.
        validate_modifier_scopes(&candidate, &bindings(&candidate, false)?)?;
        return Ok(Some(candidate));
    }
    // An unrelated invalid global configuration must not lock pin settings.
    if let Ok(global) = bindings(&candidate, false) {
        validate_modifier_scopes(&candidate, &global)?;
    }
    Ok(None)
}

pub(super) fn merge_settings_changes(
    current: &mut Vec<(String, String)>,
    incoming: Vec<(String, String)>,
) -> Result<(), String> {
    // Bound the number of fields in one automatic batch without rejecting a
    // replacement of an existing field. Validate before changing accepted data.
    let keys = current
        .iter()
        .chain(&incoming)
        .map(|(key, _)| key)
        .collect::<std::collections::HashSet<_>>();
    if keys.len() > 64 {
        return Err("too many fields in automatic settings batch".into());
    }
    for (key, value) in incoming {
        if let Some((_, previous)) = current.iter_mut().find(|(existing, _)| existing == &key) {
            *previous = value;
        } else {
            current.push((key, value));
        }
    }
    Ok(())
}
