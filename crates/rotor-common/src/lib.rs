pub mod ai_provider;
pub mod config;
pub mod i18n;
pub mod persistence;
pub mod recording;
pub mod resources;
pub mod settings;
pub mod shortcuts;
pub mod startup_flags;

pub use config::{Config, ConfigService, DEFAULT_QUICK_ACTIONS};
pub use i18n::Locale;
pub use resources::ResourceLocator;
pub use settings::{AiProtocol, Language, Settings, Theme, TranslatorEngine};
pub mod native_app;
