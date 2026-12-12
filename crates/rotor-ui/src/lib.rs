mod assets;
mod capture;
mod long_capture;
pub use long_capture::{
    LONG_CAPTURE_PANEL_HEIGHT, LONG_CAPTURE_PANEL_WIDTH, LongCaptureAction, LongCaptureView,
};
mod pin;
mod screen_record;
pub use screen_record::{
    SCREEN_RECORD_PANEL_HEIGHT, SCREEN_RECORD_PANEL_WIDTH, SCREEN_RECORD_REVIEW_HEIGHT,
    SCREEN_RECORD_REVIEW_WIDTH, ScreenRecordAction, ScreenRecordView,
};
mod search_results;
mod searcher;
mod settings;
mod shortcut;
mod translator;
mod visual;
pub use assets::UiAssets;
pub use capture::{
    CaptureMode, MaskAction, MaskCallback, MaskView, PreparedCapture, PreparedImage,
    prepare_capture, prepare_image, prepare_image_cancellable, prepare_preview,
};
pub use pin::{
    PinActivation, PinBounds, PinBoundsSetter, PinCursorReader, PinInit, PinMinimizedReader,
    PinMoveSnap, PinPointerCapture, PinPositionReader, PinView,
};
pub use searcher::SearchView;
pub use settings::{SettingsRecordingChanged, SettingsView, SettingsWindowDrag, settings_title};
pub use translator::TranslatorView;
pub use visual::{Palette, configure_theme, surface_palette};

#[cfg(test)]
fn test_services(
    settings: &[(&str, &str)],
) -> (
    tempfile::TempDir,
    std::sync::Arc<rotor_runtime::Services>,
    async_channel::Receiver<rotor_runtime::RuntimeEvent>,
) {
    use std::sync::{Arc, Mutex};
    let profile = tempfile::tempdir().unwrap();
    let mut config = rotor_common::ConfigService::load_from(profile.path()).unwrap();
    if !settings.is_empty() {
        config
            .set_many(
                settings
                    .iter()
                    .map(|&(key, value)| (key.into(), value.into())),
            )
            .unwrap();
    }
    let (services, events) = rotor_runtime::Services::new(
        Arc::new(Mutex::new(config)),
        None,
        rotor_runtime::ServiceOptions { index_files: false },
    )
    .unwrap();
    (profile, Arc::new(services), events)
}
