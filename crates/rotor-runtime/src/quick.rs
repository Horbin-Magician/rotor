use std::{collections::HashSet, error::Error, fmt, process::Command, str::FromStr};

use global_hotkey::hotkey::HotKey as Shortcut;
use rotor_common::DEFAULT_QUICK_ACTIONS;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAction {
    #[serde(flatten)]
    pub extra: ActionExtensions,
    pub id: String,
    pub name: String,
    pub shortcut: String,
    pub command: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

pub type ActionExtensions = std::collections::BTreeMap<String, serde_json::Value>;

fn default_enabled() -> bool {
    true
}

pub fn normalize_actions(actions: Vec<QuickAction>) -> Result<Vec<QuickAction>, QuickActionError> {
    let mut ids = HashSet::new();
    let mut normalized = Vec::with_capacity(actions.len());

    for mut action in actions {
        action.id = action.id.trim().to_string();
        action.name = action.name.trim().to_string();
        action.shortcut = action.shortcut.trim().to_string();
        action.command = action.command.trim().to_string();

        if action.id.is_empty() {
            return Err(QuickActionError::InvalidAction(
                "Quick action id cannot be empty".to_string(),
            ));
        }
        if action.name.is_empty() {
            return Err(QuickActionError::InvalidAction(format!(
                "Quick action `{}` name cannot be empty",
                action.id
            )));
        }
        if action.enabled && action.command.is_empty() {
            return Err(QuickActionError::InvalidAction(format!(
                "Quick action `{}` command cannot be empty",
                action.name
            )));
        }
        if !ids.insert(action.id.clone()) {
            return Err(QuickActionError::InvalidAction(format!(
                "Duplicate quick action id `{}`",
                action.id
            )));
        }

        if action.enabled {
            action.shortcut = Shortcut::from_str(&action.shortcut)
                .map_err(|error| QuickActionError::InvalidShortcut {
                    id: action.id.clone(),
                    shortcut: action.shortcut.clone(),
                    message: error.to_string(),
                })?
                .to_string();
        }

        normalized.push(action);
    }

    parse_shortcuts(&normalized)?;
    Ok(normalized)
}

fn parse_shortcuts(actions: &[QuickAction]) -> Result<Vec<(String, Shortcut)>, QuickActionError> {
    let mut shortcut_ids = HashSet::new();
    let mut shortcuts = Vec::new();

    for action in actions.iter().filter(|action| action.enabled) {
        let shortcut = Shortcut::from_str(&action.shortcut).map_err(|error| {
            QuickActionError::InvalidShortcut {
                id: action.id.clone(),
                shortcut: action.shortcut.clone(),
                message: error.to_string(),
            }
        })?;

        if !shortcut_ids.insert(shortcut.id()) {
            return Err(QuickActionError::DuplicateShortcut {
                id: action.id.clone(),
                shortcut: shortcut.to_string(),
            });
        }

        shortcuts.push((action.id.clone(), shortcut));
    }

    Ok(shortcuts)
}

#[derive(Debug)]
pub enum QuickActionError {
    InvalidAction(String),
    InvalidShortcut {
        id: String,
        shortcut: String,
        message: String,
    },
    DuplicateShortcut {
        id: String,
        shortcut: String,
    },
}

impl fmt::Display for QuickActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QuickActionError::InvalidAction(message) => write!(f, "{message}"),
            QuickActionError::InvalidShortcut {
                id,
                shortcut,
                message,
            } => write!(
                f,
                "Invalid shortcut `{shortcut}` for quick action `{id}`: {message}"
            ),
            QuickActionError::DuplicateShortcut { id, shortcut } => {
                write!(f, "Duplicate quick action shortcut `{shortcut}` for `{id}`")
            }
        }
    }
}

impl Error for QuickActionError {}

pub fn actions_from_config(config: &rotor_common::Config) -> Result<Vec<QuickAction>, String> {
    let actions = config
        .get("quick_actions")
        .map(String::as_str)
        .unwrap_or(DEFAULT_QUICK_ACTIONS);
    normalize_actions(
        serde_json::from_str(actions).map_err(|error| format!("Invalid quick actions: {error}"))?,
    )
    .map_err(|error| error.to_string())
}

pub fn run_command(command: &str) -> Result<(), Box<dyn Error>> {
    let command = command.trim();
    if command.is_empty() {
        return Err("Quick action command is empty".into());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        Command::new("cmd")
            .args(["/C", command])
            .creation_flags(0x08000000)
            .spawn()?;
    }

    #[cfg(not(target_os = "windows"))]
    {
        let mut child = Command::new("sh").args(["-lc", command]).spawn()?;
        // Reap the shell off the caller's thread so a finished action does not
        // linger as a zombie process.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(id: &str, shortcut: &str, enabled: bool) -> QuickAction {
        QuickAction {
            id: id.into(),
            name: " Test ".into(),
            command: " echo test ".into(),
            shortcut: shortcut.into(),
            extra: Default::default(),
            enabled,
        }
    }

    #[test]
    fn normalization_preserves_unknown_action_fields() {
        let raw = r#"[{"id":"a","name":"test","shortcut":"","command":"test","enabled":false,"future":{"flag":true}}]"#;
        let mut config = rotor_common::Config::default();
        config.insert("quick_actions".into(), raw.into());
        let mut actions = actions_from_config(&config).unwrap();
        actions[0].name = "edited".into();
        let saved = serde_json::to_value(normalize_actions(actions).unwrap()).unwrap();
        assert_eq!(saved[0]["future"]["flag"], true);
    }

    #[test]
    fn equivalent_enabled_shortcuts_conflict_after_normalization() {
        let actions = vec![
            action("one", "Ctrl+Shift+T", true),
            action("two", "Shift+Ctrl+T", true),
        ];
        assert!(matches!(
            normalize_actions(actions),
            Err(QuickActionError::DuplicateShortcut { .. })
        ));
    }

    #[test]
    fn disabled_actions_keep_unregistered_shortcuts_and_normalize_text() {
        let actions = normalize_actions(vec![
            action(" one ", "Ctrl+Shift+T", true),
            action("two", "not-a-shortcut", false),
        ])
        .unwrap();
        assert_eq!(actions[0].id, "one");
        assert_eq!(actions[0].name, "Test");
        assert_eq!(actions[0].command, "echo test");
        assert_eq!(parse_shortcuts(&actions).unwrap().len(), 1);
        assert_eq!(actions[1].shortcut, "not-a-shortcut");
    }
}
