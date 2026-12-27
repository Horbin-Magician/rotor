//! UI-independent use cases. Publishers wake a bounded receiver; the shell owns
//! window lookup and generation checks, never a worker or an IPC string router.
use crate::pins::{PinCommand, PinService};
use async_channel::{Receiver, Sender};
use image::RgbaImage;
use rotor_common::{Config, ConfigService, ResourceLocator};
use rotor_screenshot::{
    monitor::{self, MonitorConfig},
    ocr::TextResult,
};
use rotor_searcher::{
    IndexState, QueryId, SearchBatch, SearchIconBatch, SearchIndexStatus, Searcher,
};
use rotor_translator::engine::{self, EngineConfig, TranslateResult, TranslateStreamEvent};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, Weak,
    },
    time::Duration,
};
use tokio::{
    runtime::{Builder, Runtime},
    sync::Semaphore,
    task::JoinHandle,
};

mod capture;
mod jobs;
mod ocr;
mod pin_actions;
mod search;
mod settings;
mod settings_worker;
mod system;
mod translation;
pub use search::SearchAction;
pub use settings_worker::SettingsCoordination;
use settings_worker::{
    merge_settings_changes, settings_loop, SettingsCommand, SettingsPatch, SettingsTail,
};

mod ai_test;
mod chat;
pub use rotor_translator::engine::ChatMessage;
mod capture_worker;
mod long_capture;
mod screen_record;
use capture_worker::{CaptureRequest, CaptureWorker};
pub use long_capture::{LongCaptureControl, LongCaptureEvent, LongCaptureStatus};
pub use screen_record::{
    ScreenRecordControl, ScreenRecordEvent, ScreenRecordLimit, ScreenRecordStatus,
};
mod flight;
use flight::{Latest, SingleFlight};

const EVENT_CAPACITY: usize = 64;
const SETTINGS_CAPACITY: usize = 16;
const BACKGROUND_LIMIT: usize = 4;
static NEXT_OPERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OperationId(pub u64);

fn next_operation() -> OperationId {
    OperationId(NEXT_OPERATION.fetch_add(1, Ordering::Relaxed))
}

pub struct CapturedMonitor {
    pub monitor: MonitorConfig,
    pub image: monitor::BgraCapture,
}

pub struct CaptureBundle {
    /// Captures are ordered by display ID across preparation and rendering.
    pub monitors: Vec<CapturedMonitor>,
    pub windows: Vec<rotor_platform::sys_util::WindowRect>,
}

pub enum RuntimeEvent {
    LongCapture {
        id: OperationId,
        event: LongCaptureEvent,
    },
    ScreenRecord {
        id: OperationId,
        event: ScreenRecordEvent,
    },
    Chat {
        id: OperationId,
        event: TranslateStreamEvent,
    },
    ChatFinished {
        id: OperationId,
        result: Result<String, String>,
    },
    Update(Arc<crate::UpdateSnapshot>),
    AiProviderTested {
        id: OperationId,
        result: Result<(), String>,
    },
    Overview {
        id: OperationId,
        result: Result<Overview, String>,
    },
    StartupChanged {
        id: OperationId,
        result: Result<bool, String>,
    },
    SettingsCoordination(SettingsCoordination),
    /// Persistence succeeded but the desktop did not confirm the registration.
    ShortcutSyncNeeded {
        id: OperationId,
        config: Arc<Config>,
        reason: String,
    },
    QuickFinished {
        id: OperationId,
        action_id: String,
        result: Result<(), String>,
    },
    Pin(crate::PinEvent),
    Search(SearchBatch),
    SearchIcons(SearchIconBatch),
    IndexState(IndexState),
    IndexStatus {
        id: OperationId,
        result: Result<SearchIndexStatus, String>,
    },
    SettingsSaved {
        id: OperationId,
        result: Result<Arc<Config>, String>,
    },
    SearchUsageCleared {
        id: OperationId,
        result: Result<(), String>,
    },
    FileOpened {
        id: OperationId,
        result: Result<(), String>,
    },
    SelectionFinished {
        id: OperationId,
        result: Result<rotor_platform::clipboard::SelectedText, String>,
    },
    Translation {
        id: OperationId,
        event: TranslateStreamEvent,
    },
    TranslationFinished {
        id: OperationId,
        result: Result<TranslateResult, String>,
    },
    /// The capture topology is known; the shell can prepare hidden windows while
    /// pixels are captured. This is not a ready frame or permission to show it.
    CapturePreparing {
        id: OperationId,
        monitors: Vec<MonitorConfig>,
    },
    CaptureFinished {
        id: OperationId,
        result: Result<CaptureBundle, String>,
    },
    OcrFinished {
        id: OperationId,
        pin_id: u32,
        revision: u64,
        result: Result<Vec<TextResult>, String>,
    },
}

pub struct Overview {
    pub version: &'static str,
    pub platform: &'static str,
    pub architecture: &'static str,
    pub data_directory: String,
    pub resident_bytes: Result<u64, String>,
    pub permissions: [(crate::Permission, bool); 3],
    pub autostart: Result<bool, String>,
    pub ocr_loaded: Option<bool>,
}

#[derive(Clone, Copy)]
pub struct ServiceOptions {
    pub index_files: bool,
}
impl Default for ServiceOptions {
    fn default() -> Self {
        Self { index_files: true }
    }
}

/// Completion of the worker queues, independent of individual operation results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShutdownReport {
    pub settings_drained: bool,
    pub pins_drained: bool,
    pub index_checkpointed: bool,
}

pub struct Services {
    shutdown_report: std::sync::OnceLock<ShutdownReport>,
    updates: crate::updates::UpdateService,
    runtime: Option<Runtime>,
    published_config: Arc<Mutex<Arc<Config>>>,
    resources: Option<ResourceLocator>,
    events: Sender<RuntimeEvent>,
    settings: Sender<SettingsCommand>,
    settings_tail: SettingsTail,
    settings_worker: Mutex<Option<JoinHandle<()>>>,
    pins: PinService,
    searcher: Option<Searcher>,
    search_usage: Arc<rotor_searcher::UsageStore>,
    chat: SingleFlight,
    ai_test: SingleFlight,
    translation: SingleFlight,
    /// Selection capture blocks inside the OS; it is cancelled cooperatively
    /// through a flag the blocking call polls, not by aborting a task.
    selection: Mutex<Option<Arc<AtomicBool>>>,
    capture_id: Latest,
    capture_worker: CaptureWorker,
    background: Mutex<Vec<JoinHandle<()>>>,
    slots: Arc<Semaphore>,
    ocr_slots: Arc<Semaphore>,
    ocr_serial: Arc<Semaphore>,
    canvas_fonts: Arc<Mutex<Option<Arc<rotor_canvas::Renderer>>>>,
    coordinate_shortcuts: Arc<AtomicBool>,
    shortcut_recording: Arc<crate::shortcuts::ShortcutRecording>,
    startup_warning: Option<String>,
    data_directory: std::path::PathBuf,
    startup_flags: Mutex<Vec<String>>,
    stopped: Arc<AtomicBool>,
}

impl Services {
    /// Transfer the only writable profile handle to the ordered settings worker.
    pub fn new(
        config: ConfigService,
        resources: Option<ResourceLocator>,
        options: ServiceOptions,
    ) -> Result<(Self, Receiver<RuntimeEvent>), String> {
        Self::with_config_store(Arc::new(Mutex::new(config)), resources, options)
    }

    fn with_config_store(
        config: Arc<Mutex<ConfigService>>,
        resources: Option<ResourceLocator>,
        options: ServiceOptions,
    ) -> Result<(Self, Receiver<RuntimeEvent>), String> {
        let (initial, data_directory) = {
            let config = lock(&config);
            (config.snapshot(), config.data_directory().to_owned())
        };
        let startup_warning = crate::quick::actions_from_config(&initial).err();
        // Blocking budget: BACKGROUND_LIMIT general slots plus the long-lived
        // occupants that never take a slot: the serial OCR inference, the
        // settings write, the pin persistence step and an update installation.
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(BACKGROUND_LIMIT + 4)
            .thread_name("rotor-worker")
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        let (events, receiver) = async_channel::bounded(EVENT_CAPACITY);
        let capture_id = Latest::default();
        let capture_worker = CaptureWorker::new(events.clone(), capture_id.clone())?;
        let (settings, settings_receiver) = async_channel::bounded(SETTINGS_CAPACITY);
        let pins = PinService::new(&runtime, data_directory.clone(), events.clone());
        let published_config = Arc::new(Mutex::new(initial));
        let coordinate_shortcuts = Arc::new(AtomicBool::new(false));
        let settings_worker = runtime.spawn(settings_loop(
            config,
            published_config.clone(),
            settings_receiver,
            events.clone(),
            coordinate_shortcuts.clone(),
        ));
        let search_usage = Arc::new(rotor_searcher::UsageStore::new(data_directory.clone()));
        let searcher = options.index_files.then(|| {
            let results = events.clone();
            let icons = events.clone();
            let state_events = events.clone();
            Searcher::new(
                data_directory.clone(),
                lock(&published_config)
                    .get(rotor_common::settings::keys::SEARCH_EXCLUDED_DIRS)
                    .map(String::as_str)
                    .unwrap_or_default(),
                search_usage.clone(),
                move |batch| {
                    let _ = results.send_blocking(RuntimeEvent::Search(batch));
                },
                move |batch| {
                    let _ = icons.send_blocking(RuntimeEvent::SearchIcons(batch));
                },
                Some(Box::new(move |state| {
                    let _ = state_events.send_blocking(RuntimeEvent::IndexState(state));
                })),
            )
        });
        Ok((
            Self {
                shutdown_report: std::sync::OnceLock::new(),
                updates: crate::updates::UpdateService::new(
                    runtime.handle().clone(),
                    events.clone(),
                    data_directory.join("updates"),
                ),
                runtime: Some(runtime),
                published_config,
                resources,
                events,
                settings,
                settings_tail: Mutex::new(None),
                settings_worker: Mutex::new(Some(settings_worker)),
                pins,
                searcher,
                search_usage,
                chat: SingleFlight::default(),
                ai_test: SingleFlight::default(),
                translation: SingleFlight::default(),
                selection: Mutex::new(None),
                capture_id,
                capture_worker,
                background: Mutex::new(Vec::new()),
                slots: Arc::new(Semaphore::new(BACKGROUND_LIMIT)),
                ocr_slots: Arc::new(Semaphore::new(BACKGROUND_LIMIT)),
                ocr_serial: Arc::new(Semaphore::new(1)),
                canvas_fonts: Arc::new(Mutex::new(None)),
                coordinate_shortcuts,
                shortcut_recording: Arc::new(crate::shortcuts::ShortcutRecording::default()),
                startup_warning,
                data_directory,
                startup_flags: Mutex::new(Vec::new()),
                stopped: Arc::new(AtomicBool::new(false)),
            },
            receiver,
        ))
    }

    fn ensure_running(&self) -> Result<(), String> {
        if self.stopped.load(Ordering::Acquire) {
            Err("application services are stopped".into())
        } else {
            Ok(())
        }
    }

    fn runtime(&self) -> &Runtime {
        self.runtime
            .as_ref()
            .expect("runtime exists until service drop")
    }
}

mod shutdown;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

mod progress;
use progress::ProgressRelay;

#[cfg(test)]
mod settings_queue_tests;
#[cfg(test)]
mod translation_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
fn test_services(config: ConfigService) -> (Services, Receiver<RuntimeEvent>) {
    Services::new(config, None, ServiceOptions { index_files: false }).unwrap()
}

#[cfg(test)]
fn next_event(services: &Services, events: &Receiver<RuntimeEvent>) -> RuntimeEvent {
    services.runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
    })
}
