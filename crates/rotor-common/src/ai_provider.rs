//! Global AI provider settings shared by features, independent of the UI.
use crate::{settings::keys, AiProtocol, Config};

/// Stored keys are shared by defaults, the settings editor and requests.
pub struct ProviderSpec {
    pub id: &'static str,
    pub base_url: &'static str,
    pub api_key: &'static str,
    pub model: &'static str,
    pub max_tokens: &'static str,
    default_url: &'static str,
    default_model: &'static str,
}

macro_rules! provider {
    ($id:literal, $url:literal, $model:literal) => {
        ProviderSpec {
            id: $id,
            base_url: concat!("ai_", $id, "_base_url"),
            api_key: concat!("ai_", $id, "_api_key"),
            model: concat!("ai_", $id, "_model"),
            max_tokens: concat!("ai_", $id, "_max_tokens"),
            default_url: $url,
            default_model: $model,
        }
    };
}

pub const PROVIDERS: &[ProviderSpec] = &[
    provider!("deepseek", "https://api.deepseek.com", "deepseek-v4-flash"),
    provider!("openai", "https://api.openai.com/v1", ""),
    provider!("anthropic", "https://api.anthropic.com/v1", ""),
    provider!("custom", "", ""),
];

pub fn provider(id: &str) -> Option<&'static ProviderSpec> {
    PROVIDERS.iter().find(|provider| provider.id == id)
}

pub(crate) fn add_defaults(config: &mut Config) {
    config.insert(keys::AI_PROVIDER.into(), "deepseek".into());
    config.insert(keys::AI_CUSTOM_PROTOCOL.into(), "openai".into());
    for provider in PROVIDERS {
        for (key, value) in [
            (provider.base_url, provider.default_url),
            (provider.api_key, ""),
            (provider.model, provider.default_model),
            (provider.max_tokens, "4096"),
        ] {
            config.insert(key.into(), value.into());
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
        let id = read(keys::AI_PROVIDER);
        let spec = provider(id);
        let value = |field: fn(&ProviderSpec) -> &'static str| {
            spec.map(|p| read(field(p))).unwrap_or_default().to_owned()
        };
        Self {
            protocol: if id == "custom" {
                AiProtocol::from_value(read(keys::AI_CUSTOM_PROTOCOL))
            } else if id == "anthropic" {
                Some(AiProtocol::Anthropic)
            } else {
                Some(AiProtocol::OpenAi)
            },
            base_url: value(|p| p.base_url),
            api_key: value(|p| p.api_key),
            model: value(|p| p.model),
            max_tokens: value(|p| p.max_tokens),
            provider: id.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_provider_reads_only_its_own_credentials() {
        let mut config = Config::new();
        add_defaults(&mut config);
        for provider in PROVIDERS {
            config.insert(provider.api_key.into(), format!("fixture-{}", provider.id));
        }
        for provider in PROVIDERS {
            config.insert(keys::AI_PROVIDER.into(), provider.id.into());
            let active = AiProviderConfig::from_config(&config);
            assert_eq!(active.api_key, format!("fixture-{}", provider.id));
            assert_eq!(active.base_url, provider.default_url);
            assert_eq!(active.model, provider.default_model);
            assert_eq!(active.max_tokens, "4096");
        }
        config.insert(keys::AI_PROVIDER.into(), "other".into());
        config.insert("ai_other_api_key".into(), "future-secret".into());
        let unknown = AiProviderConfig::from_config(&config);
        assert_eq!(unknown.provider, "other");
        assert!(unknown.api_key.is_empty());
        assert_eq!(config["ai_other_api_key"], "future-secret");
    }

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
