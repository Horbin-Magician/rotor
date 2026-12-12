//! Global AI provider settings shared by features, independent of the UI.
use crate::{settings::keys, AiProtocol, Config};

pub const PROVIDERS: &[&str] = &["deepseek", "openai", "anthropic", "custom"];

fn default_base_url(provider: &str) -> &'static str {
    match provider {
        "deepseek" => "https://api.deepseek.com",
        "openai" => "https://api.openai.com/v1",
        "anthropic" => "https://api.anthropic.com/v1",
        _ => "",
    }
}

pub(crate) fn add_defaults(config: &mut Config) {
    config.insert(keys::AI_PROVIDER.into(), "deepseek".into());
    config.insert(keys::AI_CUSTOM_PROTOCOL.into(), "openai".into());
    for &provider in PROVIDERS {
        let model = if provider == "deepseek" {
            "deepseek-v4-flash"
        } else {
            ""
        };
        for (suffix, value) in [
            ("base_url", default_base_url(provider)),
            ("api_key", ""),
            ("model", model),
            ("max_tokens", "4096"),
        ] {
            config.insert(format!("ai_{provider}_{suffix}"), value.into());
        }
    }
}

#[derive(Clone)]
pub struct AiProviderConfig {
    pub provider: String,
    /// `None` when a custom provider names a protocol this build cannot speak.
    pub protocol: Option<AiProtocol>,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub max_tokens: String,
}

impl AiProviderConfig {
    pub fn from_config(config: &Config) -> Self {
        let read = |key: &str| {
            config
                .get(key)
                .map(String::as_str)
                .or_else(|| crate::config::default_value(key))
                .unwrap_or_default()
        };
        let provider = read(keys::AI_PROVIDER);
        let value = |suffix| read(&format!("ai_{provider}_{suffix}")).to_owned();
        Self {
            protocol: if provider == "custom" {
                AiProtocol::from_value(read(keys::AI_CUSTOM_PROTOCOL))
            } else if provider == "anthropic" {
                Some(AiProtocol::Anthropic)
            } else {
                Some(AiProtocol::OpenAi)
            },
            base_url: value("base_url"),
            api_key: value("api_key"),
            model: value("model"),
            max_tokens: value("max_tokens"),
            provider: provider.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_translation_settings_do_not_supply_ai_credentials_or_models() {
        let config = Config::from([
            (
                "translator_deepseek_api_key".into(),
                "fixture-secret".into(),
            ),
            ("translator_deepseek_model".into(), "fixture-model".into()),
        ]);
        let ai = AiProviderConfig::from_config(&config);
        assert!(ai.api_key.is_empty());
        assert_eq!(ai.model, "deepseek-v4-flash");
    }
}
