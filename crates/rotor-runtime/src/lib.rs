mod cancellation;
mod pins;
pub use cancellation::{Cancellation, CancellationFlag};
pub mod quick;
pub mod services;
pub mod shortcuts;
mod updates;
pub use pins::{PinEvent, PinExportTarget, RestoredPins};
pub use quick::QuickAction;
pub use rotor_screenshot::img_util::TextResult as OcrTextResult;
pub use rotor_screenshot::img_util::{
    ocr_cache_loaded, CapturePixels, PixelFormat, PixelView, OCR_MODEL_FILES,
};
pub use rotor_screenshot::monitor::BgraCapture;
pub use rotor_screenshot::monitor::{current_configs as current_monitor_configs, MonitorConfig};
pub use rotor_screenshot::pin_store::source_crop as pin_source_crop;
pub use rotor_screenshot::recorder::{
    AudioMix, ExportFormat, ExportProgress, GifPreset, DEFAULT_RECORD_FPS, FULL_VOLUME,
};
pub use rotor_screenshot::session::NativeSession;
pub use rotor_screenshot::{pin_store::StoredPin, shotter_record::ShotterConfig};
pub use rotor_searcher::file_data::SearchIndexStatus;
pub use rotor_searcher::{
    file_data::SearchResultItem, SearchBatch, SearchIconBatch, SearchOutcome,
};
pub use rotor_searcher::{IndexState, QueryId, SearchHighlights};
pub use rotor_translator::engine::{TranslateResult, TranslateStreamEvent};
pub use services::{
    CaptureBundle, CapturedMonitor, ChatMessage, LongCaptureControl, LongCaptureEvent,
    LongCaptureStatus, OperationId, Overview, RuntimeEvent, ScreenRecordControl, ScreenRecordEvent,
    ScreenRecordLimit, ScreenRecordStatus, ServiceOptions, Services, SettingsCoordination,
    ShutdownReport,
};
pub use updates::{UpdateError, UpdatePhase, UpdateSnapshot};
