use gpui_kit::component::{ActiveTheme, ThemeColor};
use gpui_kit::{assets::IconName, prelude::*, *};
use rotor_common::{
    Config, Locale,
    recording::{AudioPair, AudioSource, AudioSources},
};
use rotor_runtime::{
    AudioMix, ExportFormat, ExportProgress, FULL_VOLUME, GifPreset, ScreenRecordLimit,
    ScreenRecordStatus,
};
use std::{path::PathBuf, rc::Rc, sync::Arc};

pub const SCREEN_RECORD_PANEL_WIDTH: f32 = 364.;
pub const SCREEN_RECORD_PANEL_HEIGHT: f32 = 48.;
pub const SCREEN_RECORD_REVIEW_WIDTH: f32 = 320.;
pub const SCREEN_RECORD_REVIEW_HEIGHT: f32 = 184.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenRecordAction {
    Move,
    Pause,
    Resume,
    Stop,
    Audio {
        source: AudioSource,
        enabled: bool,
        revision: u64,
    },
    Export {
        format: ExportFormat,
        path: PathBuf,
        gif_preset: GifPreset,
        mix: AudioMix,
        remember_directory: bool,
    },
    CancelExport,
    OpenFile(PathBuf),
    RevealFile(PathBuf),
    Close,
}

pub type ScreenRecordCallback = Rc<dyn Fn(ScreenRecordAction, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Recording,
    Paused,
    Stopping,
    Ready,
    Exporting {
        format: ExportFormat,
        progress: ExportProgress,
    },
}

pub struct ScreenRecordView {
    locale: Locale,
    settings: Config,
    callback: ScreenRecordCallback,
    focus: FocusHandle,
    phase: Phase,
    scale_factor: f32,
    dimensions: (u32, u32),
    elapsed_ms: u64,
    unique_frames: usize,
    limit: Option<ScreenRecordLimit>,
    preview: Option<Arc<RenderImage>>,
    audio: AudioSources,
    pending_audio: AudioSources,
    audio_revision: AudioPair<u64>,
    audio_errors: AudioPair<Option<String>>,
    levels: AudioPair<u8>,
    recorded: AudioSources,
    mix: AudioMix,
    gif_preset: GifPreset,
    format: ExportFormat,
    confirm_discard: bool,
    cancelling_export: bool,
    pending_status: Option<ScreenRecordStatus>,
    dialog_open: bool,
    last_export: Option<(ExportFormat, PathBuf)>,
    error: Option<String>,
}

impl ScreenRecordView {
    pub fn new(
        locale: Locale,
        settings: Config,
        callback: ScreenRecordCallback,
        cx: &mut Context<Self>,
    ) -> Self {
        let audio = AudioSources::from_config(&settings);
        Self {
            audio,
            pending_audio: audio,
            audio_revision: AudioPair::default(),
            audio_errors: AudioPair::default(),
            levels: AudioPair::default(),
            recorded: AudioSources::default(),
            mix: FULL_VOLUME,
            locale,
            settings,
            callback,
            focus: cx.focus_handle(),
            phase: Phase::Recording,
            scale_factor: 1.,
            dimensions: (0, 0),
            elapsed_ms: 0,
            unique_frames: 0,
            limit: None,
            preview: None,
            gif_preset: GifPreset::Standard,
            format: ExportFormat::Mp4,
            confirm_discard: false,
            cancelling_export: false,
            pending_status: None,
            dialog_open: false,
            last_export: None,
            error: None,
        }
    }

    pub fn set_initial_audio(&mut self, sources: AudioSources) {
        self.audio = sources;
        self.pending_audio = sources;
    }

    pub fn set_source(&mut self, scale_factor: f32, rect: rotor_canvas::ImageRect) {
        self.scale_factor = scale_factor;
        self.dimensions = (rect.width, rect.height);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    /// Closing an active recording stops it first; unsaved clips require an
    /// explicit discard. Native close and keyboard close use the same path.
    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open {
            return;
        }
        match self.phase {
            Phase::Recording | Phase::Paused => {
                self.stop(window, cx);
            }
            Phase::Stopping => {}
            Phase::Exporting { .. } => self.cancel_export(window, cx),
            Phase::Ready if self.last_export.is_some() => {
                (self.callback)(ScreenRecordAction::Close, window, cx);
            }
            Phase::Ready => {
                self.confirm_discard = true;
                cx.notify();
            }
        }
    }

    /// Content height requested by the review; native resizing belongs to the shell.
    pub fn review_height(&self) -> Option<f32> {
        match self.phase {
            Phase::Recording | Phase::Paused | Phase::Stopping => None,
            Phase::Exporting { .. } => Some(150.),
            Phase::Ready if self.confirm_discard => Some(144.),
            Phase::Ready => Some(
                SCREEN_RECORD_REVIEW_HEIGHT
                    + if self.format == ExportFormat::Gif {
                        36.
                    } else {
                        AudioSource::ALL
                            .iter()
                            .filter(|&&s| self.recorded[s])
                            .count() as f32
                            * 36.
                    }
                    + if self.last_export.is_some() { 40. } else { 0. },
            ),
        }
    }

    pub fn set_settings(&mut self, settings: Config) {
        self.settings = settings;
    }

    pub fn preview(&mut self, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        self.preview = Some(image);
        cx.notify();
    }

    pub fn progress(
        &mut self,
        elapsed_ms: u64,
        unique_frames: usize,
        status: ScreenRecordStatus,
        levels: AudioPair<u8>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_active_recording() {
            return;
        }
        self.elapsed_ms = elapsed_ms;
        self.unique_frames = unique_frames;
        if self.pending_status.is_some_and(|pending| pending != status) {
            cx.notify();
            return;
        }
        self.pending_status = None;
        self.levels = levels;
        self.phase = match status {
            ScreenRecordStatus::Recording => Phase::Recording,
            ScreenRecordStatus::Paused => Phase::Paused,
        };
        cx.notify();
    }

    pub fn stopped(
        &mut self,
        duration_ms: u64,
        unique_frames: usize,
        limit: Option<ScreenRecordLimit>,
        recorded: AudioSources,
        cx: &mut Context<Self>,
    ) {
        self.elapsed_ms = duration_ms;
        self.unique_frames = unique_frames;
        self.limit = limit;
        self.recorded = recorded;
        self.pending_status = None;
        self.phase = Phase::Ready;
        self.error = None;
        cx.notify();
    }

    pub fn export_progress(
        &mut self,
        format: ExportFormat,
        progress: ExportProgress,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.phase, Phase::Exporting { .. }) {
            self.phase = Phase::Exporting { format, progress };
            cx.notify();
        }
    }

    pub fn export_finished(
        &mut self,
        format: ExportFormat,
        path: PathBuf,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.phase = Phase::Ready;
        self.cancelling_export = false;
        match result {
            Ok(()) => {
                self.last_export = Some((format, path));
                self.error = None;
            }
            Err(error) if error == "Export cancelled" => {
                self.error = None;
            }
            Err(error) => {
                self.error = Some(error);
            }
        }
        cx.notify();
    }

    fn is_active_recording(&self) -> bool {
        matches!(self.phase, Phase::Recording | Phase::Paused)
    }

    /// Stop from the panel, Enter, or pressing the global capture shortcut again.
    pub fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_active_recording() {
            return false;
        }
        self.phase = Phase::Stopping;
        (self.callback)(ScreenRecordAction::Stop, window, cx);
        cx.notify();
        true
    }

    fn toggle_pause(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_status.is_some() {
            return;
        }
        match self.phase {
            Phase::Recording => {
                self.phase = Phase::Paused;
                self.pending_status = Some(ScreenRecordStatus::Paused);
                (self.callback)(ScreenRecordAction::Pause, window, cx);
                cx.notify();
            }
            Phase::Paused => {
                self.phase = Phase::Recording;
                self.pending_status = Some(ScreenRecordStatus::Recording);
                (self.callback)(ScreenRecordAction::Resume, window, cx);
                cx.notify();
            }
            _ => {}
        }
    }

    fn request_export(
        &mut self,
        format: ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.phase != Phase::Ready || self.dialog_open || self.confirm_discard {
            return;
        }
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S_%3f");
        let ext = format.extension();
        let default_name = format!("Rotor_Record_{stamp}.{ext}");
        let configured = self
            .settings
            .get("save_path")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let remember_directory = self
            .settings
            .get("if_auto_change_save_path")
            .is_none_or(|value| value != "false");

        if self
            .settings
            .get("if_ask_save_path")
            .is_some_and(|value| value == "false")
            && let Some(directory) = configured.as_ref()
        {
            self.start_export(format, directory.join(default_name), false, window, cx);
            return;
        }

        let directory = configured.or_else(std::env::home_dir).unwrap_or_default();
        let receiver = cx.prompt_for_new_path(&directory, Some(&default_name));
        self.dialog_open = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = receiver.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.dialog_open = false;
                match result {
                    Ok(Ok(Some(path))) => {
                        let path = ensure_extension(path, ext);
                        this.start_export(format, path, remember_directory, window, cx);
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_export(
        &mut self,
        format: ExportFormat,
        path: PathBuf,
        remember_directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.phase != Phase::Ready {
            return;
        }
        self.error = None;
        self.phase = Phase::Exporting {
            format,
            progress: ExportProgress {
                completed: 0,
                total: self.unique_frames.max(1),
            },
        };
        (self.callback)(
            ScreenRecordAction::Export {
                format,
                path,
                gif_preset: self.gif_preset,
                mix: self.mix,
                remember_directory,
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn cancel_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Exporting { .. }) || self.cancelling_export {
            return;
        }
        self.cancelling_export = true;
        (self.callback)(ScreenRecordAction::CancelExport, window, cx);
        cx.notify();
    }

    fn badge(&self, colors: &ThemeColor) -> (&'static str, Hsla) {
        let pick = |zh, en| self.locale.pick(zh, en);
        match self.phase {
            Phase::Recording => (pick("录制中", "Recording"), colors.danger),
            Phase::Paused => (pick("已暂停", "Paused"), colors.warning),
            Phase::Stopping => (pick("正在停止", "Stopping"), colors.primary),
            Phase::Ready if self.confirm_discard => (pick("未保存", "Unsaved"), colors.warning),
            Phase::Ready if self.error.is_some() => {
                (pick("保存失败", "Save failed"), colors.danger)
            }
            Phase::Ready if self.last_export.is_some() => (pick("已保存", "Saved"), colors.success),
            Phase::Ready => (pick("待保存", "Ready"), colors.primary),
            Phase::Exporting { .. } if self.cancelling_export => {
                (pick("取消中", "Cancelling"), colors.warning)
            }
            Phase::Exporting { .. } => (pick("保存中", "Saving"), colors.primary),
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.is_held || self.dialog_open || event.keystroke.modifiers != Default::default() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" | "enter" if self.confirm_discard => {
                self.confirm_discard = false;
                cx.notify();
            }
            "escape" => self.request_close(window, cx),
            "enter" if self.phase == Phase::Ready => self.request_export(self.format, window, cx),
            "enter" => {
                if !self.stop(window, cx) {
                    return;
                }
            }
            key if self.is_active_recording() && audio_shortcut(key).is_some() => {
                self.toggle_audio(audio_shortcut(key).unwrap(), window, cx);
            }
            "space" if self.is_active_recording() => self.toggle_pause(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn recording_bar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let locale = self.locale;
        let pick = move |zh, en| locale.pick(zh, en);
        let paused = self.phase == Phase::Paused;
        let stopping = self.phase == Phase::Stopping;
        let colors = cx.theme().colors;
        let (status, color) = self.badge(&colors);
        let pause_hint = if paused {
            pick("继续录制 · 空格", "Resume · Space")
        } else {
            pick("暂停录制 · 空格", "Pause · Space")
        };
        let stop_hint = pick("停止录制 · Enter / Esc", "Stop recording · Enter / Esc");
        let drag_hint = pick("拖动控制条", "Drag to move");
        // The native window owns the sole outer outline and corner mask.
        div()
            .id("screen-record-control")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .items_center()
            .gap(px(5.))
            .pl(px(8.))
            .pr(px(7.))
            // Native window blur supplies the frost; the flat translucent tint
            // keeps controls legible without highlights or simulated refraction.
            .bg(colors.background.opacity(0.92))
            .text_color(colors.foreground)
            .text_size(px(12.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
            )
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .id("screen-record-drag")
                    .debug_selector(|| "screen-record-drag".into())
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(6.))
                    .cursor(CursorStyle::OpenHand)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(drag_hint).build(window, cx)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            (this.callback)(ScreenRecordAction::Move, window, cx);
                        }),
                    )
                    .child(symbol(IconName::GripVertical, 14., colors.muted_foreground))
                    .child(
                        div()
                            .size(px(14.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(color.opacity(0.18))
                            .child(div().size(px(8.)).rounded_full().bg(color)),
                    )
                    .child(
                        div()
                            .id("screen-record-status")
                            .debug_selector(|| "screen-record-status".into())
                            .text_size(px(15.))
                            .whitespace_nowrap()
                            .when(paused, |t| t.text_color(colors.warning))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if stopping {
                                pick("整理中", "Ending…").to_owned()
                            } else if self.pending_audio.any() && self.unique_frames == 0 {
                                pick("准备中", "Starting…").to_owned()
                            } else {
                                format!(
                                    "{:02}:{:02}",
                                    self.elapsed_ms / 60_000,
                                    self.elapsed_ms / 1000 % 60
                                )
                            })
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(status).build(window, cx)
                            }),
                    ),
            )
            .child(div().w(px(1.)).h(px(18.)).flex_none().bg(colors.border))
            .child(self.audio_button(AudioSource::System, cx))
            .child(self.audio_button(AudioSource::Microphone, cx))
            .child(
                recording_button("pause-screen-record")
                    .hover(move |style| style.bg(colors.list_hover))
                    .when(stopping || self.pending_status.is_some(), |b| {
                        b.opacity(0.5).cursor_default()
                    })
                    .when(paused, |b| b.text_color(colors.warning))
                    .child(if paused {
                        symbol(IconName::Play, 13., colors.warning)
                    } else {
                        symbol(IconName::Pause, 13., colors.foreground)
                    })
                    .child(if paused {
                        pick("继续", "Resume")
                    } else {
                        pick("暂停", "Pause")
                    })
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(pause_hint).build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_pause(window, cx))),
            )
            .child(
                recording_button("stop-screen-record")
                    .w(px(66.))
                    .bg(colors.danger.opacity(0.12))
                    .hover(move |style| style.bg(colors.danger.opacity(0.22)))
                    .when(stopping, |b| b.opacity(0.5).cursor_default())
                    .child(div().size(px(9.)).rounded(px(2.)).bg(colors.danger))
                    .child(pick("停止", "Stop"))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(stop_hint).build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.stop(window, cx);
                    })),
            )
    }

    fn hint(&self) -> String {
        let pick = |zh, en| self.locale.pick(zh, en);
        if self.confirm_discard {
            return pick(
                "录屏尚未保存，确定丢弃？",
                "Discard this unsaved recording?",
            )
            .into();
        }
        if let Some(error) = &self.error {
            return error.clone();
        }
        match self.phase {
            Phase::Recording => pick("再按截图快捷键停止", "Capture shortcut stops.").into(),
            Phase::Paused => pick("暂停期间不计入录制时长", "Paused time is excluded").into(),
            Phase::Stopping => pick("正在整理录屏…", "Finishing recording…").into(),
            Phase::Ready => {
                if self.last_export.is_none()
                    && let Some(limit) = self.limit
                {
                    return match limit {
                        ScreenRecordLimit::LowDiskSpace => pick(
                            "磁盘空间不足，请保存到空间充足的磁盘。",
                            "Low disk space. Save to a drive with enough space.",
                        ),
                        ScreenRecordLimit::SpaceCheckFailed => pick(
                            "无法检查磁盘空间，录屏已停止，请保存。",
                            "Cannot check disk space. Recording stopped. Save your clip.",
                        ),
                    }
                    .into();
                }
                match self.format {
                    ExportFormat::Mp4 => self.audio_hint().into(),
                    ExportFormat::Gif => {
                        let (w, h) = self.gif_preset.target_dimensions(
                            self.dimensions.0,
                            self.dimensions.1,
                            self.scale_factor,
                        );
                        format!(
                            "{w} × {h} · {} fps · {}",
                            self.gif_preset.max_fps(),
                            pick("无声音", "No audio")
                        )
                    }
                }
            }
            Phase::Exporting { format, progress } => {
                if self.cancelling_export {
                    return pick("录屏将保留，可重新保存。", "Your recording will be kept.").into();
                }
                let pct = (progress.fraction() * 100.).round() as u32;
                format!("{}  ·  {pct}%", format.extension().to_ascii_uppercase())
            }
        }
    }
}

fn ensure_extension(path: PathBuf, ext: &str) -> PathBuf {
    if path
        .extension()
        .is_some_and(|existing| existing.eq_ignore_ascii_case(ext))
    {
        path
    } else {
        let mut os = path.into_os_string();
        os.push(".");
        os.push(ext);
        PathBuf::from(os)
    }
}

fn format_duration(ms: u64) -> String {
    let total_tenths = ms / 100;
    let tenths = total_tenths % 10;
    let total_secs = total_tenths / 10;
    let secs = total_secs % 60;
    let mins = total_secs / 60;
    format!("{mins:02}:{secs:02}.{tenths}")
}

mod audio;
pub(crate) use audio::{audio_shortcut, selection_controls};
mod panel;
use panel::recording_button;

fn symbol(icon: IconName, size: f32, color: Hsla) -> impl IntoElement {
    svg()
        .path(icon.path())
        .size(px(size))
        .flex_none()
        .text_color(color)
}

#[cfg(test)]
mod tests {
    use super::{
        Config, ExportFormat, ExportProgress, GifPreset, Locale, PathBuf, Rc,
        SCREEN_RECORD_PANEL_HEIGHT, SCREEN_RECORD_PANEL_WIDTH, SCREEN_RECORD_REVIEW_HEIGHT,
        SCREEN_RECORD_REVIEW_WIDTH, ScreenRecordAction, ScreenRecordView, ensure_extension,
        format_duration,
    };
    use super::{Phase, ScreenRecordStatus};
    use gpui_kit::{
        MouseButton,
        component::{ActiveTheme, Theme, ThemeMode},
        px, size,
    };
    use std::cell::RefCell;

    #[test]
    fn duration_and_extension_helpers_format_cleanly() {
        assert_eq!(format_duration(0), "00:00.0");
        assert_eq!(format_duration(12_450), "00:12.4");
        assert_eq!(format_duration(65_900), "01:05.9");
        assert_eq!(
            ensure_extension(PathBuf::from("demo"), "mp4"),
            PathBuf::from("demo.mp4")
        );
        assert_eq!(
            ensure_extension(PathBuf::from("demo.MP4"), "mp4"),
            PathBuf::from("demo.MP4")
        );
        assert_eq!(
            ensure_extension(PathBuf::from("demo.mp4"), "gif"),
            PathBuf::from("demo.mp4.gif")
        );
    }

    #[gpui::test]
    fn recording_panel_transitions_from_recording_to_export_and_open(
        cx: &mut gpui::TestAppContext,
    ) {
        let actions = Rc::new(RefCell::new(Vec::new()));
        let recorded = actions.clone();
        let mut settings = Config::new();
        settings.insert("save_path".into(), "/tmp".into());
        settings.insert("if_ask_save_path".into(), "false".into());

        cx.update(|cx| {
            gpui_kit::component::init(cx);
            crate::configure_theme(cx);
            Theme::change(ThemeMode::Light, None, cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = ScreenRecordView::new(
                Locale::English,
                settings,
                Rc::new(move |action, _, _| recorded.borrow_mut().push(action)),
                cx,
            );
            view.set_source(
                2.,
                rotor_canvas::ImageRect {
                    x: 100,
                    y: 100,
                    width: 800,
                    height: 600,
                },
            );
            view.focus.focus(window, cx);
            view
        });
        cx.simulate_resize(size(
            px(SCREEN_RECORD_PANEL_WIDTH),
            px(SCREEN_RECORD_PANEL_HEIGHT),
        ));
        cx.update(|window, cx| {
            Theme::change(ThemeMode::Dark, Some(window), cx);
            window.draw(cx).clear(cx);
        });

        for selector in [
            "pause-screen-record",
            "stop-screen-record",
            "screen-record-status",
        ] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.origin.y >= px(0.));
            assert!(bounds.bottom() <= px(SCREEN_RECORD_PANEL_HEIGHT));
            assert!(bounds.right() <= px(SCREEN_RECORD_PANEL_WIDTH));
            assert!(bounds.size.height >= px(17.));
        }

        let timer = cx.debug_bounds("screen-record-status").unwrap();
        let pause = cx.debug_bounds("pause-screen-record").unwrap();
        let stop = cx.debug_bounds("stop-screen-record").unwrap();
        assert!(timer.right() < pause.left() && pause.right() < stop.left());
        assert_eq!(pause.center().y, stop.center().y);
        assert_eq!(pause.size.height, px(32.));
        // Dragging the timer moves the window; the separate control hit areas
        // must never initiate a native drag.
        let drag = cx.debug_bounds("screen-record-drag").unwrap().center();
        cx.simulate_mouse_down(drag, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(drag, MouseButton::Left, Default::default());
        assert_eq!(actions.borrow().as_slice(), [ScreenRecordAction::Move]);
        actions.borrow_mut().clear();

        // Queued recording progress cannot undo a requested pause. Repeated
        // keys wait for acknowledgement, then Space can resume normally.
        cx.simulate_keystrokes("space");
        view.update(cx, |view, cx| {
            view.progress(50, 1, ScreenRecordStatus::Recording, Default::default(), cx);
            assert_eq!(view.phase, Phase::Paused);
        });
        cx.simulate_keystrokes("space");
        assert_eq!(actions.borrow().as_slice(), [ScreenRecordAction::Pause]);
        view.update(cx, |view, cx| {
            view.progress(50, 1, ScreenRecordStatus::Paused, Default::default(), cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let resume = cx.debug_bounds("pause-screen-record").unwrap();
        assert_eq!(resume, pause);
        cx.simulate_mouse_down(resume.center(), MouseButton::Left, Default::default());
        cx.simulate_mouse_up(resume.center(), MouseButton::Left, Default::default());
        assert_eq!(
            actions.borrow().as_slice(),
            [ScreenRecordAction::Pause, ScreenRecordAction::Resume]
        );

        // Enter stops recording.
        cx.simulate_keystrokes("enter");
        assert_eq!(actions.borrow().last(), Some(&ScreenRecordAction::Stop));
        view.update(cx, |view, cx| {
            view.progress(50, 1, ScreenRecordStatus::Paused, Default::default(), cx);
            assert_eq!(view.phase, Phase::Stopping);
        });

        // Worker delivers Stopped -> panel shows Export MP4 / GIF controls.
        view.update(cx, |view, cx| {
            view.stopped(2500, 40, None, Default::default(), cx);
        });
        cx.simulate_resize(size(
            px(SCREEN_RECORD_REVIEW_WIDTH),
            px(SCREEN_RECORD_REVIEW_HEIGHT),
        ));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("gif-preset-standard").is_none());
        assert_eq!(
            cx.debug_bounds("save-screen-record").unwrap().center().y,
            cx.debug_bounds("close-screen-record").unwrap().center().y
        );
        assert!(cx.debug_bounds("screen-record-status").unwrap().size.height >= px(34.));

        for selector in [
            "format-mp4",
            "format-gif",
            "save-screen-record",
            "close-screen-record",
        ] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.origin.x >= px(0.) && bounds.origin.y >= px(0.));
            assert!(bounds.right() <= px(SCREEN_RECORD_REVIEW_WIDTH));
            assert!(bounds.bottom() <= px(SCREEN_RECORD_REVIEW_HEIGHT));
        }

        // Click Export GIF -> dispatches Export with Standard preset (auto-save path).
        let gif_btn = cx.debug_bounds("format-gif").unwrap().center();
        cx.simulate_mouse_down(gif_btn, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(gif_btn, MouseButton::Left, Default::default());
        let gif_height = view.read_with(cx, |view, _| view.review_height().unwrap());
        cx.simulate_resize(size(px(SCREEN_RECORD_REVIEW_WIDTH), px(gif_height)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        for selector in [
            "gif-preset-standard",
            "gif-preset-high",
            "save-screen-record",
            "screen-record-status",
        ] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.bottom() <= px(gif_height));
            assert!(bounds.size.height >= px(17.));
        }
        cx.simulate_keystrokes("enter");
        assert!(matches!(
            actions.borrow().last(),
            Some(ScreenRecordAction::Export {
                format: ExportFormat::Gif,
                gif_preset: GifPreset::Standard,
                ..
            })
        ));

        // Progress and completion enable Open and Reveal buttons while keeping export available.
        let out_path = PathBuf::from("/tmp/Rotor_Record_1.gif");
        view.update(cx, |view, cx| {
            view.export_progress(
                ExportFormat::Gif,
                ExportProgress {
                    completed: 20,
                    total: 40,
                },
                cx,
            );
            assert_eq!(view.hint(), "GIF  ·  50%");
        });
        let exporting_height = view.read_with(cx, |view, _| view.review_height().unwrap());
        cx.simulate_resize(size(px(SCREEN_RECORD_REVIEW_WIDTH), px(exporting_height)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let track = cx.debug_bounds("export-progress").unwrap();
        let fill = cx.debug_bounds("export-progress-fill").unwrap();
        assert_eq!(fill.size.width * 2., track.size.width);
        assert!(cx.debug_bounds("cancel-export-record").unwrap().bottom() <= px(exporting_height));
        view.update(cx, |view, cx| {
            view.export_finished(ExportFormat::Gif, out_path.clone(), Ok(()), cx);
        });
        let saved_height = view.read_with(cx, |view, _| view.review_height().unwrap());
        cx.simulate_resize(size(px(SCREEN_RECORD_REVIEW_WIDTH), px(saved_height)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        for selector in [
            "save-screen-record",
            "close-screen-record",
            "open-exported-record",
            "reveal-exported-record",
            "screen-record-status",
        ] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.bottom() <= px(saved_height));
            assert!(bounds.right() <= px(SCREEN_RECORD_REVIEW_WIDTH));
            assert!(bounds.size.height >= px(17.));
        }
        let name = cx.debug_bounds("saved-record-name").unwrap();
        let open = cx.debug_bounds("open-exported-record").unwrap();
        assert!(name.right() < open.left());
        assert!(open.bottom() < cx.debug_bounds("format-gif").unwrap().top());
        let open_btn = open.center();
        cx.simulate_mouse_down(open_btn, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(open_btn, MouseButton::Left, Default::default());
        assert_eq!(
            actions.borrow().last(),
            Some(&ScreenRecordAction::OpenFile(out_path))
        );
        cx.simulate_keystrokes("enter");
        view.update(cx, |view, cx| {
            view.export_finished(
                ExportFormat::Gif,
                PathBuf::from("/tmp/retry.gif"),
                Err("Disk full".into()),
                cx,
            );
            assert_eq!(
                view.badge(&cx.theme().colors),
                ("Save failed", cx.theme().danger)
            );
            assert_eq!(view.hint(), "Disk full");
            assert!(view.last_export.is_some());
        });
    }
    #[gpui::test]
    fn closing_and_cancelling_keep_unsaved_recordings(cx: &mut gpui::TestAppContext) {
        let actions = Rc::new(RefCell::new(Vec::new()));
        let recorded = actions.clone();
        let mut settings = Config::new();
        settings.insert("save_path".into(), "/tmp".into());
        settings.insert("if_ask_save_path".into(), "false".into());
        cx.update(gpui_kit::component::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let view = ScreenRecordView::new(
                Locale::Chinese,
                settings,
                Rc::new(move |action, _, _| recorded.borrow_mut().push(action)),
                cx,
            );
            view.focus(window, cx);
            view
        });
        cx.simulate_resize(size(
            px(SCREEN_RECORD_REVIEW_WIDTH),
            px(SCREEN_RECORD_REVIEW_HEIGHT),
        ));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_keystrokes("escape");
        cx.simulate_keystrokes("escape");
        assert_eq!(actions.borrow().as_slice(), [ScreenRecordAction::Stop]);
        view.update(cx, |view, cx| {
            view.stopped(500, 8, None, Default::default(), cx)
        });
        cx.simulate_keystrokes("escape");
        view.update(cx, |view, _| assert!(view.confirm_discard));
        // Enter chooses the safe action instead of discarding or exporting.
        cx.simulate_keystrokes("enter");
        assert_eq!(actions.borrow().as_slice(), [ScreenRecordAction::Stop]);
        view.update(cx, |view, _| assert!(!view.confirm_discard));
        cx.simulate_keystrokes("enter");
        assert!(matches!(
            actions.borrow().last(),
            Some(ScreenRecordAction::Export {
                format: ExportFormat::Mp4,
                ..
            })
        ));
        cx.simulate_keystrokes("escape");
        cx.simulate_keystrokes("escape");
        assert_eq!(
            actions
                .borrow()
                .iter()
                .filter(|a| **a == ScreenRecordAction::CancelExport)
                .count(),
            1
        );
        view.update(cx, |view, cx| {
            view.export_finished(
                ExportFormat::Mp4,
                PathBuf::from("/tmp/cancelled.mp4"),
                Err("Export cancelled".into()),
                cx,
            );
            assert_eq!(view.phase, Phase::Ready);
            assert!(view.last_export.is_none());
            assert!(view.error.is_none());
        });
        cx.simulate_keystrokes("escape");
        let confirm_height = view.read_with(cx, |view, _| view.review_height().unwrap());
        cx.simulate_resize(size(px(SCREEN_RECORD_REVIEW_WIDTH), px(confirm_height)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        for selector in [
            "keep-screen-record",
            "discard-screen-record",
            "screen-record-status",
        ] {
            assert!(cx.debug_bounds(selector).unwrap().bottom() <= px(confirm_height));
        }
        let discard = cx.debug_bounds("discard-screen-record").unwrap().center();
        cx.simulate_mouse_down(discard, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(discard, MouseButton::Left, Default::default());
        assert_eq!(actions.borrow().last(), Some(&ScreenRecordAction::Close));
    }
}
