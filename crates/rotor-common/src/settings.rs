//! Typed reads over the string-keyed configuration map.
//!
//! The profile stays a `HashMap<String, String>` so unknown keys written by
//! other builds survive round trips. Everything that interprets a value goes
//! through this module instead of comparing raw strings at the point of use.
use crate::Config;
use std::path::PathBuf;

/// Stored key names. Use these instead of literals when reading or writing.
pub mod keys {
    pub const LANGUAGE: &str = "language";
    pub const THEME: &str = "theme";
    pub const ZOOM_DELTA: &str = "zoom_delta";
    pub const RECORD_SYSTEM_AUDIO: &str = "record_system_audio";
    pub const RECORD_MICROPHONE: &str = "record_microphone";
    pub const SAVE_PATH: &str = "save_path";
    pub const ASK_SAVE_PATH: &str = "if_ask_save_path";
    pub const REMEMBER_SAVE_PATH: &str = "if_auto_change_save_path";
    pub const TRANSLATOR_ENGINE: &str = "translator_engine";
    pub const TRANSLATOR_TARGET_LANG: &str = "translator_target_lang";
    pub const AI_PROVIDER: &str = "ai_provider";
    pub const AI_CUSTOM_PROTOCOL: &str = "ai_custom_protocol";
    pub const QUICK_ACTIONS: &str = "quick_actions";
    pub const SEARCH_EXCLUDED_DIRS: &str = "search_excluded_dirs";
}

/// Stored as "0" (follow the system), "1" (Chinese) or "2" (English).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    System,
    Chinese,
    English,
}

impl Language {
    pub fn from_value(value: Option<&str>) -> Self {
        match value {
            Some("1") => Self::Chinese,
            Some("2") => Self::English,
            _ => Self::System,
        }
    }
}

/// Stored as "0" (follow the system), "1" (light) or "2" (dark).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn from_value(value: Option<&str>) -> Self {
        match value {
            Some("1") => Self::Light,
            Some("2") => Self::Dark,
            _ => Self::System,
        }
    }

    /// `Some(dark)` when the user pinned a mode; `None` follows the system.
    pub fn forced_dark(self) -> Option<bool> {
        match self {
            Self::System => None,
            Self::Light => Some(false),
            Self::Dark => Some(true),
        }
    }
}

/// Never send text to another service when the saved engine is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslatorEngine {
    Google,
    Ai,
    Unsupported,
}

/// Wire protocol spoken to an AI provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiProtocol {
    OpenAi,
    Anthropic,
}

impl AiProtocol {
    pub fn from_value(value: &str) -> Option<Self> {
        match value {
            "openai" => Some(Self::OpenAi),
            "anthropic" => Some(Self::Anthropic),
            _ => None,
        }
    }
}

/// A direct export path or the starting directory for the system save dialog.
#[derive(Debug, PartialEq, Eq)]
pub enum SaveDestination {
    File(PathBuf),
    Prompt(PathBuf),
}

/// Typed accessors for a configuration snapshot.
pub trait Settings {
    fn language(&self) -> Language;
    /// The interface language after resolving "follow the system".
    fn locale(&self) -> crate::i18n::Locale;
    fn theme(&self) -> Theme;
    fn translator_engine(&self) -> TranslatorEngine;
    fn save_destination(&self, name: &str) -> SaveDestination;
    fn remember_save_directory(&self) -> bool;
    /// The stored text for `key`, or an empty string when absent.
    fn text(&self, key: &str) -> &str;
}

impl Settings for Config {
    fn language(&self) -> Language {
        Language::from_value(self.get(keys::LANGUAGE).map(String::as_str))
    }

    fn locale(&self) -> crate::i18n::Locale {
        crate::i18n::Locale::from_config(self)
    }

    fn theme(&self) -> Theme {
        Theme::from_value(self.get(keys::THEME).map(String::as_str))
    }

    fn translator_engine(&self) -> TranslatorEngine {
        match self.get(keys::TRANSLATOR_ENGINE).map(String::as_str) {
            None | Some("google") => TranslatorEngine::Google,
            Some("ai") => TranslatorEngine::Ai,
            Some(_) => TranslatorEngine::Unsupported,
        }
    }

    fn save_destination(&self, name: &str) -> SaveDestination {
        let directory = self
            .get(keys::SAVE_PATH)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        if self.text(keys::ASK_SAVE_PATH) == "false" {
            if let Some(directory) = directory {
                return SaveDestination::File(directory.join(name));
            }
        }
        SaveDestination::Prompt(directory.or_else(std::env::home_dir).unwrap_or_default())
    }

    fn remember_save_directory(&self) -> bool {
        self.text(keys::REMEMBER_SAVE_PATH) != "false"
    }

    fn text(&self, key: &str) -> &str {
        self.get(key).map_or("", String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_exports_require_an_explicit_directory_and_no_prompt() {
        let mut config = Config::from([(keys::SAVE_PATH.into(), "fixture".into())]);
        assert!(config.remember_save_directory());
        assert_eq!(
            config.save_destination("a.png"),
            SaveDestination::Prompt("fixture".into())
        );
        config.insert(keys::ASK_SAVE_PATH.into(), "false".into());
        config.insert(keys::REMEMBER_SAVE_PATH.into(), "false".into());
        assert!(!config.remember_save_directory());
        assert_eq!(
            config.save_destination("b.mp4"),
            SaveDestination::File(PathBuf::from("fixture").join("b.mp4"))
        );
        config.insert(keys::SAVE_PATH.into(), String::new());
        assert!(matches!(
            config.save_destination("a.png"),
            SaveDestination::Prompt(_)
        ));
    }

    #[test]
    fn stored_values_map_to_typed_settings_with_documented_fallbacks() {
        let mut config = Config::new();
        assert_eq!(config.language(), Language::System);
        assert_eq!(config.theme(), Theme::System);
        assert_eq!(config.theme().forced_dark(), None);
        assert_eq!(config.translator_engine(), TranslatorEngine::Google);
        assert_eq!(config.text(keys::SAVE_PATH), "");

        config.insert(keys::LANGUAGE.into(), "1".into());
        config.insert(keys::THEME.into(), "2".into());
        config.insert(keys::TRANSLATOR_ENGINE.into(), "ai".into());
        assert_eq!(config.language(), Language::Chinese);
        assert_eq!(config.theme().forced_dark(), Some(true));
        assert_eq!(config.translator_engine(), TranslatorEngine::Ai);

        config.insert(keys::TRANSLATOR_ENGINE.into(), "typo".into());
        assert_eq!(config.translator_engine(), TranslatorEngine::Unsupported);
        assert_eq!(
            AiProtocol::from_value("anthropic"),
            Some(AiProtocol::Anthropic)
        );
        assert_eq!(AiProtocol::from_value("grpc"), None);
    }
}
