use crate::settings::keys;
use std::error::Error;
use std::sync::{Arc, LazyLock};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub type Config = HashMap<String, String>;

#[cfg(target_os = "macos")]
pub const DEFAULT_QUICK_ACTIONS: &str = r#"[{"id":"terminal","name":"Terminal","shortcut":"Cmd+Shift+T","command":"open -a Terminal","enabled":true},{"id":"finder","name":"Finder","shortcut":"Cmd+Shift+E","command":"open -a Finder ~","enabled":true}]"#;
#[cfg(target_os = "windows")]
pub const DEFAULT_QUICK_ACTIONS: &str = r#"[{"id":"terminal","name":"Terminal","shortcut":"Ctrl+Shift+T","command":"start wt","enabled":true}]"#;
// Release tooling also builds rotor-common on Linux without launching the app.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const DEFAULT_QUICK_ACTIONS: &str = "[]";

static DEFAULT_CONFIG: LazyLock<Config> = LazyLock::new(|| {
    let library = if cfg!(target_os = "macos") {
        "~/Library\n"
    } else {
        ""
    };
    let excluded =
        format!("{library}node_modules\ntarget\ndist\nbuild\n.git\n.next\n.cache\ncoverage");
    let mut config = Config::from([
        (keys::LANGUAGE.into(), "0".into()),
        (keys::THEME.into(), "0".into()),
        (keys::RECORD_SYSTEM_AUDIO.into(), "false".into()),
        (keys::RECORD_MICROPHONE.into(), "false".into()),
        (keys::SAVE_PATH.into(), "".into()),
        (keys::REMEMBER_SAVE_PATH.into(), "true".into()),
        (keys::ASK_SAVE_PATH.into(), "true".into()),
        (keys::ZOOM_DELTA.into(), "2".into()),
        (keys::TRANSLATOR_ENGINE.into(), "google".into()),
        (keys::TRANSLATOR_TARGET_LANG.into(), "auto".into()),
        (keys::QUICK_ACTIONS.into(), DEFAULT_QUICK_ACTIONS.into()),
        (keys::SEARCH_EXCLUDED_DIRS.into(), excluded),
    ]);
    crate::shortcuts::add_defaults(&mut config);
    crate::ai_provider::add_defaults(&mut config);
    config
});

/// The built-in value before applying any user profile overrides.
pub fn default_value(key: &str) -> Option<&'static str> {
    DEFAULT_CONFIG.get(key).map(String::as_str)
}

/// Disabling a built-in shortcut keeps its assigned keys in the profile.
/// Existing profiles have no flag, so only an explicit false opts out.
pub fn shortcut_enabled(config: &Config, key: &str) -> bool {
    config
        .get(&format!("{key}_enabled"))
        .is_none_or(|enabled| enabled != "false")
}

pub struct ConfigService {
    /// The on-disk table. Unknown keys and non-string scalar types survive
    /// every save until that key itself is written.
    document: toml::Table,
    snapshot: Arc<Config>,
    directory: PathBuf,
}

/// Read scalars as their TOML text so a hand-edited `zoom_delta = 2` or
/// `if_ask_save_path = true` does not make the whole file unreadable.
/// Arrays and tables have no string form and remain load errors.
fn scalar_text(value: &toml::Value) -> Option<String> {
    match value {
        toml::Value::String(text) => Some(text.clone()),
        toml::Value::Integer(_)
        | toml::Value::Float(_)
        | toml::Value::Boolean(_)
        | toml::Value::Datetime(_) => Some(value.to_string()),
        toml::Value::Array(_) | toml::Value::Table(_) => None,
    }
}

impl ConfigService {
    /// Explicit-path service used by the native shell and isolated tests.
    /// Corrupt or unreadable files are never silently replaced with defaults.
    pub fn load_from(directory: &Path) -> Result<Self, Box<dyn Error>> {
        let path = directory.join("config.toml");
        let document = match fs::read_to_string(&path) {
            Ok(contents) => toml::from_str::<toml::Table>(&contents)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
            Err(error) => return Err(error.into()),
        };
        let mut merged = DEFAULT_CONFIG.clone();
        for (key, value) in &document {
            let text = scalar_text(value)
                .ok_or_else(|| format!("configuration key `{key}` is not a scalar value"))?;
            merged.insert(key.clone(), text);
        }
        Ok(Self {
            document,
            snapshot: Arc::new(merged),
            directory: directory.to_owned(),
        })
    }

    /// Readers keep the last committed values while another transaction is pending.
    pub fn snapshot(&self) -> Arc<Config> {
        self.snapshot.clone()
    }

    pub fn set_many(
        &mut self,
        entries: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Arc<Config>, Box<dyn Error>> {
        let mut document = self.document.clone();
        let mut next = self.snapshot.as_ref().clone();
        for (key, value) in entries {
            document.insert(key.clone(), toml::Value::String(value.clone()));
            next.insert(key, value);
        }
        crate::persistence::atomic_write_private(
            &self.directory.join("config.toml"),
            toml::to_string_pretty(&document)?.as_bytes(),
        )?;
        self.document = document;
        self.snapshot = Arc::new(next);
        Ok(self.snapshot())
    }

    pub fn data_directory(&self) -> &Path {
        &self.directory
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_enabled_defaults_to_true_without_changing_the_binding() {
        let mut config = Config::from([("shortcut_search".into(), "Ctrl+F".into())]);
        assert!(shortcut_enabled(&config, "shortcut_search"));
        for (flag, enabled) in [
            ("false", false),
            ("true", true),
            ("", true),
            ("future", true),
        ] {
            config.insert("shortcut_search_enabled".into(), flag.into());
            assert_eq!(shortcut_enabled(&config, "shortcut_search"), enabled);
            assert_eq!(config["shortcut_search"], "Ctrl+F");
        }
    }

    #[test]
    fn successful_transaction_preserves_unknown_keys_and_reloads() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("config.toml"),
            "future_key = \"preserve\"\nlanguage = \"0\"\n",
        )
        .unwrap();
        let mut config = ConfigService::load_from(directory.path()).unwrap();
        config
            .set_many([
                ("language".into(), "1".into()),
                ("theme".into(), "2".into()),
            ])
            .unwrap();
        let restored = ConfigService::load_from(directory.path())
            .unwrap()
            .snapshot();
        assert_eq!(restored["future_key"], "preserve");
        assert_eq!(restored["language"], "1");
        assert_eq!(restored["theme"], "2");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn failed_replace_keeps_memory_and_cleans_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = ConfigService::load_from(directory.path()).unwrap();
        let before = config.snapshot();
        // A directory at the final file name reliably fails on both platforms.
        fs::create_dir(directory.path().join("config.toml")).unwrap();
        assert!(config
            .set_many([
                ("language".into(), "1".into()),
                ("theme".into(), "2".into())
            ])
            .is_err());
        assert!(Arc::ptr_eq(&before, &config.snapshot()));
        assert!(config.document.is_empty());
        assert!(directory.path().join("config.toml").is_dir());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn scalar_types_are_readable_and_only_written_keys_change_type() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        fs::write(
            &path,
            "zoom_delta = 2\nif_ask_save_path = true\nratio = 1.5\ntheme = '1'\n",
        )
        .unwrap();
        let mut config = ConfigService::load_from(directory.path()).unwrap();
        let original = config.snapshot();
        assert_eq!(original["zoom_delta"], "2");
        assert_eq!(original["if_ask_save_path"], "true");
        assert_eq!(original["ratio"], "1.5");
        let saved = config.set_many([("theme".into(), "2".into())]).unwrap();
        assert_eq!(original["theme"], "1");
        assert_eq!(saved["theme"], "2");
        assert!(Arc::ptr_eq(&saved, &config.snapshot()));
        let written: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["zoom_delta"].as_integer(), Some(2));
        assert_eq!(written["if_ask_save_path"].as_bool(), Some(true));
        assert_eq!(written["ratio"].as_float(), Some(1.5));
        assert_eq!(written["theme"].as_str(), Some("2"));
        config
            .set_many([("zoom_delta".into(), "3".into())])
            .unwrap();
        let written: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["zoom_delta"].as_str(), Some("3"));
        assert_eq!(written["if_ask_save_path"].as_bool(), Some(true));
        let restored = ConfigService::load_from(directory.path()).unwrap();
        assert_eq!(restored.snapshot(), config.snapshot());
        // Structured values still fail loudly instead of being dropped.
        fs::write(&path, "[section]\nvalue = 1\n").unwrap();
        assert!(ConfigService::load_from(directory.path()).is_err());
        fs::write(&path, "list = [1]\n").unwrap();
        assert!(ConfigService::load_from(directory.path()).is_err());
    }

    #[test]
    fn corrupt_configuration_is_not_overwritten_on_load() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        fs::write(&path, "broken = [").unwrap();
        assert!(ConfigService::load_from(directory.path()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "broken = [");
    }

    #[test]
    fn profile_overrides_defaults_and_retired_keys_roundtrip_without_becoming_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = ConfigService::load_from(directory.path()).unwrap();
        let defaults = config.snapshot();
        assert_eq!(defaults["zoom_delta"], "2");
        assert_eq!(defaults["ai_deepseek_model"], "deepseek-v4-flash");
        assert!(!defaults.contains_key("translator_custom_url"));
        assert!(!defaults.contains_key("translator_deepseek_api_key"));
        config
            .set_many([
                ("translator_custom_url".into(), "fixture".into()),
                ("language".into(), "2".into()),
                ("language".into(), "1".into()),
                ("ai_deepseek_model".into(), String::new()),
            ])
            .unwrap();
        config.set_many([("theme".into(), "1".into())]).unwrap();
        let saved = ConfigService::load_from(directory.path())
            .unwrap()
            .snapshot();
        assert_eq!(saved, config.snapshot());
        assert_eq!(saved["language"], "1");
        assert_eq!(saved["ai_deepseek_model"], "");
        assert_eq!(saved["translator_custom_url"], "fixture");
    }
}
