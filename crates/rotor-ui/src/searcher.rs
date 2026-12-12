mod chat;
use super::search_results::{MAX_RESULTS, SearchResults};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        scroll::Scrollbar,
    },
    prelude::*,
    *,
};
use rotor_common::Settings;
use rotor_runtime::{IndexState, OperationId, RuntimeEvent, Services};
use std::{
    cell::Cell,
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

actions!(rotor_search, [ToggleAi]);
struct SearchKeybindings;
impl Global for SearchKeybindings {}

const SEARCH_HEADER_HEIGHT: f32 = 50.;
const SEARCH_INPUT_LINE_HEIGHT: f32 = 28.;
const SEARCH_ROW_HEIGHT: f32 = 60.;

pub struct SearchView {
    // Only allocated with performance logging enabled. Never contains query text.
    timing: Option<(rotor_runtime::QueryId, Instant, Rc<Cell<bool>>)>,
    ai_mode: bool,
    conversation: Vec<rotor_runtime::ChatMessage>,
    chat_request: Option<OperationId>,
    chat_buffer: String,
    chat_error: String,
    chat_draft: Option<String>,
    pending_enter: bool,
    chat_scroll: ScrollHandle,
    services: Arc<Services>,
    input: Entity<InputState>,
    results: SearchResults,
    icons: HashMap<String, Arc<RenderImage>>,
    scroll: UniformListScrollHandle,
    opening: Option<OperationId>,
    index_request: Option<OperationId>,
    index_state: IndexState,
    index_state_changed: bool,
    message: String,
    suppress_enter: bool,
    hovered: Option<usize>,
    hover_generation: usize,
    pointer: Option<Point<Pixels>>,
    blur_task: Option<Task<()>>,
    resize_pending: bool,
    /// Snapshot of the interface language. Render paths must not lock and
    /// clone the shared configuration on every frame.
    chinese: bool,
    _input_events: Subscription,
    _activation: Subscription,
}
impl SearchView {
    pub fn new(services: Arc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<SearchKeybindings>() {
            cx.bind_keys([KeyBinding::new("tab", ToggleAi, Some("RotorSearch"))]);
            cx.set_global(SearchKeybindings);
        }
        let settings = services.settings_snapshot();
        window.set_window_title(search_title(&settings));
        let chinese = is_chinese(&settings);
        services.update_search();
        let initial = services.search(String::new());
        let index_state = if initial.is_ok() {
            IndexState::Loading
        } else {
            IndexState::Unavailable
        };
        let message = initial.err().unwrap_or_default();
        let index_request = services.request_index_status().ok();
        let input = cx.new(|cx| InputState::new(window, cx));
        let input_events =
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.search(false, window, cx),
                InputEvent::PressEnter { .. } => {
                    if !this.suppress_enter {
                        this.submit(window, cx);
                    }
                    this.suppress_enter = false;
                }
                _ => {}
            });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            this.blur_task = None;
            if window.is_window_active() {
                this.input.update(cx, |input, cx| input.focus(window, cx));
            } else {
                // Brief native focus transfers should not dismiss the launcher.
                this.blur_task = Some(cx.spawn_in(window, async move |view, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let _ = view.update_in(cx, |_, window, _| {
                        if !window.is_window_active() {
                            window.remove_window();
                        }
                    });
                }));
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        Self {
            timing: None,
            ai_mode: false,
            conversation: Vec::new(),
            chat_request: None,
            chat_buffer: String::new(),
            chat_error: String::new(),
            chat_draft: None,
            pending_enter: false,
            chat_scroll: ScrollHandle::new(),
            services,
            input,
            results: SearchResults::default(),
            icons: HashMap::new(),
            scroll: UniformListScrollHandle::new(),
            opening: None,
            index_request,
            index_state,
            index_state_changed: false,
            message,
            suppress_enter: false,
            hovered: None,
            hover_generation: 0,
            pointer: None,
            blur_task: None,
            resize_pending: false,
            chinese,
            _input_events: input_events,
            _activation: activation,
        }
    }
    fn search(&mut self, append: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_mode {
            return;
        }
        if !append {
            self.pending_enter = false;
        }
        if append
            && (self.results.loading
                || self.results.exhausted
                || self.results.items.len() >= MAX_RESULTS)
        {
            return;
        }
        let query = self.input.read(cx).value().to_string();
        if !append {
            self.hovered = None;
            self.results.selected = 0;
            if query.trim().is_empty() {
                self.results.reset();
                self.icons.clear();
                self.resize(window, cx);
            }
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        let started = Instant::now();
        if !append {
            self.timing = None;
        }
        match self.services.search_page(query.clone(), append) {
            Ok(id) if !query.trim().is_empty() => {
                if !append && log::log_enabled!(target: "rotor_search_latency", log::Level::Debug) {
                    log::debug!(target: "rotor_search_latency", "search_latency id={} stage=query_submitted elapsed_us=0", id.0);
                    self.timing = Some((id, started, Rc::new(Cell::new(false))));
                }
                self.results.begin(id, query, append);
                self.message.clear();
            }
            Ok(_) => self.message.clear(),
            Err(error) => {
                self.results.reset();
                self.icons.clear();
                self.resize(window, cx);
                self.message = error;
            }
        }
        cx.notify();
    }
    fn open(&mut self, folder: bool, admin: bool, cx: &mut Context<Self>) {
        if self.opening.is_some() || self.results.replacing {
            return;
        }
        let Some(item) = self.results.items.get(self.results.selected) else {
            return;
        };
        let path = if folder {
            item.path.clone()
        } else {
            item.file_path.clone()
        };
        // Keep the window until FileOpened arrives: a failure must stay
        // visible here, and success closes the window in handle_event.
        let opened = if folder {
            self.services.open_file(path, admin)
        } else {
            self.services.open_search_result(path, admin)
        };
        match opened {
            Ok(id) => self.opening = Some(id),
            Err(error) => self.message = error,
        }
        cx.notify();
    }
    pub fn handle_event(
        &mut self,
        event: &RuntimeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.handle_chat_event(event, cx) {
            self.resize(window, cx);
            return;
        }
        match event {
            RuntimeEvent::IndexState(state) => {
                self.index_state = *state;
                self.index_state_changed = true;
            }
            RuntimeEvent::IndexStatus { id, result } if self.index_request == Some(*id) => {
                self.index_request = None;
                match result {
                    Ok(status) if !self.index_state_changed => self.index_state = status.state,
                    Err(error) => self.message = error.clone(),
                    _ => {}
                }
            }
            RuntimeEvent::Search(batch) => {
                if !self.results.accept(batch) {
                    return;
                }
                if let Some((id, started, _)) = &self.timing
                    && *id == batch.id
                {
                    log::debug!(target: "rotor_search_latency", "search_latency id={} stage=results_received elapsed_us={}", id.0, started.elapsed().as_micros());
                }
                use rotor_runtime::SearchOutcome;
                if batch.items.is_empty() && batch.outcome != SearchOutcome::Complete {
                    self.message = match (batch.outcome, self.chinese) {
                        (SearchOutcome::Cancelled, true) => "索引已变化，请重新搜索",
                        (SearchOutcome::Cancelled, false) => "Index changed. Search again.",
                        (_, true) => "索引不可用或不完整，请稍后重试",
                        (_, false) => "Index unavailable or incomplete. Try again later.",
                    }
                    .into();
                }
                if !batch.append {
                    self.hovered = None;
                }
                self.icons.retain(|path, _| {
                    self.results
                        .items
                        .iter()
                        .any(|item| &item.file_path == path)
                });
                self.resize(window, cx);
                if self.pending_enter {
                    self.pending_enter = false;
                    self.submit(window, cx);
                }
            }
            RuntimeEvent::SearchIcons(batch) => {
                if !self.results.accepts_icons(batch.id) {
                    return;
                }
                for (path, pixels) in &batch.icons {
                    if !self.icons.contains_key(path)
                        && self
                            .results
                            .items
                            .iter()
                            .any(|item| &item.file_path == path)
                        && let Ok(prepared) = crate::capture::prepare_image(pixels.clone())
                    {
                        self.icons.insert(path.clone(), prepared.render);
                    }
                }
            }
            RuntimeEvent::FileOpened { id, result } if self.opening == Some(*id) => {
                self.opening = None;
                match result {
                    Ok(()) => window.remove_window(),
                    Err(error) => self.message = error.clone(),
                }
            }
            RuntimeEvent::SettingsSaved {
                result: Ok(config), ..
            } => {
                self.chinese = is_chinese(config);
                window.set_window_title(if self.ai_mode {
                    "Rotor · AI"
                } else {
                    search_title(config)
                });
            }
            _ => return,
        }
        cx.notify();
    }
    fn resize(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.resize_pending = true;
        cx.notify();
    }

    fn schedule_resize_after_render(&mut self, window: &Window, cx: &Context<Self>) {
        if !std::mem::take(&mut self.resize_pending) {
            return;
        }
        // Paint the new mode before resizing the native surface; otherwise the
        // compositor can stretch the previous chat frame during the transition.
        // Register during render: GPUI runs next-frame callbacks BEFORE drawing
        // that next frame. Registering in the input handler would be too early.
        let view = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let _ = view.update(cx, |view, cx| {
                // A newer mode/search change must be painted first as well.
                if !view.resize_pending {
                    view.apply_resize(window, cx);
                }
            });
        });
    }

    fn apply_resize(&self, window: &mut Window, cx: &App) {
        let desired = px(if self.ai_mode {
            if self.conversation.is_empty()
                && self.chat_draft.is_none()
                && self.chat_error.is_empty()
            {
                SEARCH_HEADER_HEIGHT
            } else {
                search_height(7)
            }
        } else {
            search_height(self.results.items.len())
        });
        let available = window
            .display(cx)
            .map(|display| {
                (display.visible_bounds().bottom() - window.bounds().top())
                    .max(px(SEARCH_HEADER_HEIGHT))
            })
            .unwrap_or(desired);
        let current = window.viewport_size();
        let target = size(current.width, desired.min(available));
        if target != current {
            window.resize(target);
        }
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // Request the next page only when the viewport reaches the loaded tail.
        // Defer mutations until the virtual list has finished laying out its rows.
        let count = self.results.items.len();
        if range.end >= count
            && count > 0
            && count < MAX_RESULTS
            && !self.results.loading
            && !self.results.exhausted
            && self.message.is_empty()
        {
            let query = self.input.read(cx).value();
            cx.defer_in(window, move |this, window, cx| {
                if this.results.items.len() == count
                    && this.input.read(cx).value() == query
                    && this.message.is_empty()
                {
                    this.search(true, window, cx);
                }
            });
        }
        let chinese = self.chinese;
        let dark = cx.theme().is_dark();
        let selected_color = rgb(if dark { 0x14212a } else { 0xe9f4fe });
        let foreground = rgb(if dark { 0xf6f6f6 } else { 0x121212 });
        let secondary = rgb(if dark { 0xcccccc } else { 0x666666 });
        let highlight = HighlightStyle {
            color: Some(rgb(if dark { 0x60a5fa } else { 0x1d4ed8 }).into()),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let action_button_width = 38.;
        let action_count = if cfg!(target_os = "windows") { 2. } else { 1. };
        let action_bar_width = action_button_width * action_count;
        range
            .map(|index| {
                let item = &self.results.items[index];
                let (display_name, is_app) = result_label(&item.file_name, item.alias.as_deref());
                let icon = self.icons.get(&item.file_path).cloned();
                let title = item
                    .alias
                    .as_deref()
                    .filter(|alias| !alias.is_empty())
                    .unwrap_or(&item.file_name);
                let name = StyledText::new(display_name.to_owned()).with_highlights(
                    self.results
                        .highlights
                        .name_ranges(title)
                        .into_iter()
                        .filter_map(|range| {
                            let end = range.end.min(display_name.len());
                            (range.start < end).then_some((range.start..end, highlight))
                        }),
                );
                div()
                    .id(("result", index))
                    .relative()
                    .overflow_hidden()
                    .h(px(SEARCH_ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .when(index == self.results.selected, |row| row.bg(selected_color))
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if this.pointer != Some(event.position) {
                            this.pointer = Some(event.position);
                            this.results.selected = index;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.hovered != Some(index) {
                            this.hovered = Some(index);
                            this.hover_generation = this.hover_generation.wrapping_add(1);
                        } else if !*hovered && this.hovered == Some(index) {
                            this.hovered = None;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            // Reserve the icon slot while its image is loading.
                            .w(px(54.))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(icon.map(|icon| img(icon).size(px(34.)))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .pr(px(if self.hovered == Some(index) {
                                action_bar_width + 4.
                            } else {
                                10.
                            }))
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(foreground)
                                            .truncate()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .px(px(6.))
                                            .text_size(px(10.))
                                            .line_height(px(16.))
                                            .bg(rgb(if is_app { 0x3b82f6 } else { 0x10b981 }))
                                            .text_color(rgb(0xffffff))
                                            .opacity(0.8)
                                            .child(match (is_app, chinese) {
                                                (true, true) => "应用",
                                                (true, false) => "App",
                                                (false, true) => "文件",
                                                (false, false) => "File",
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(secondary)
                                    .truncate()
                                    .child(
                                        StyledText::new(item.path.clone()).with_highlights(
                                            self.results
                                                .highlights
                                                .path_ranges(&item.path)
                                                .into_iter()
                                                .map(|range| (range, highlight)),
                                        ),
                                    ),
                            ),
                    )
                    .when(self.hovered == Some(index), |row| {
                        row.child(
                            div()
                                .absolute()
                                .top_0()
                                .h_full()
                                .w(px(action_bar_width))
                                .flex()
                                .items_center()
                                .justify_end()
                                .when(cfg!(target_os = "windows"), |bar| {
                                    bar.child(
                                        Button::new(("open-admin", index))
                                            .text()
                                            .w(px(action_button_width))
                                            .h_full()
                                            .p_0()
                                            .rounded_none()
                                            .child(
                                                Icon::default()
                                                    .path("search/admin.svg")
                                                    .size(px(20.)),
                                            )
                                            .tooltip(if chinese {
                                                "管理员打开"
                                            } else {
                                                "Open as administrator"
                                            })
                                            .disabled(
                                                self.opening.is_some() || self.results.replacing,
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.results.selected = index;
                                                this.open(false, true, cx);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(("open-folder", index))
                                        .text()
                                        .w(px(action_button_width))
                                        .h_full()
                                        .p_0()
                                        .rounded_none()
                                        .child(
                                            Icon::default().path("search/folder.svg").size(px(20.)),
                                        )
                                        .tooltip(if chinese {
                                            "打开目录"
                                        } else {
                                            "Open folder"
                                        })
                                        .disabled(self.opening.is_some() || self.results.replacing)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.results.selected = index;
                                            this.open(true, false, cx);
                                        })),
                                )
                                .with_animation(
                                    ("reveal-actions", self.hover_generation),
                                    Animation::new(Duration::from_millis(300)),
                                    move |bar, progress| {
                                        let eased = 1. - (1. - progress).powi(3);
                                        bar.right(px(-action_bar_width * (1. - eased)))
                                    },
                                ),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.results.selected = index;
                        this.open(false, false, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }
}
impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.schedule_resize_after_render(window, cx);
        let chinese = self.chinese;
        let weak = cx.weak_entity();
        let count = self.results.items.len();
        let dark = cx.theme().is_dark();
        let action_error = if self.ai_mode {
            !self.chat_error.is_empty()
        } else {
            !self.message.is_empty()
        };
        let indexing = !self.ai_mode
            && matches!(
                self.index_state,
                IndexState::Unbuild
                    | IndexState::Building
                    | IndexState::Loading
                    | IndexState::Released
            )
            && !action_error;
        div()
            .id("searcher")
            .key_context("RotorSearch")
            .on_action(cx.listener(Self::on_toggle_ai))
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .text_sm()
            .bg(rgb(if dark { 0x121212 } else { 0xffffff }))
            .text_color(rgb(if dark { 0xf6f6f6 } else { 0x121212 }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.pointer = Some(window.mouse_position());
                let composing = this.input.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                });
                if event.keystroke.key == "enter" {
                    this.suppress_enter = composing;
                }
                if composing {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => {
                        window.remove_window();
                        cx.stop_propagation();
                    }
                    "up" if !this.ai_mode => {
                        this.results.selected = this.results.selected.saturating_sub(1);
                        cx.stop_propagation();
                    }
                    "down" if !this.ai_mode => {
                        this.results.selected = (this.results.selected + 1)
                            .min(this.results.items.len().saturating_sub(1));
                        cx.stop_propagation();
                    }
                    _ => return,
                }
                this.scroll
                    .scroll_to_item(this.results.selected, ScrollStrategy::Nearest);
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .mx(px(12.))
                    .h(px(SEARCH_HEADER_HEIGHT))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(24.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::default()
                                    .path(if self.ai_mode {
                                        "search/ai.svg"
                                    } else {
                                        "search/search.svg"
                                    })
                                    .size(px(if self.ai_mode { 20. } else { 24. }))
                                    .text_color(rgb(if dark { 0xcccccc } else { 0x666666 })),
                            ),
                    )
                    .child(
                        Input::new(&self.input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .h_full()
                            .flex_1()
                            .min_w_0()
                            .p_0()
                            .text_size(px(16.))
                            // The editor clips glyphs to its line box and sizes the
                            // centered caret from it; avoid the smaller rem default.
                            .line_height(px(SEARCH_INPUT_LINE_HEIGHT))
                            .aria_label(match (self.ai_mode, chinese) {
                                (true, true) => "向 AI 提问",
                                (true, false) => "Ask AI",
                                (false, true) => "搜索文件",
                                (false, false) => "Search files",
                            }),
                    )
                    .when(self.input.read(cx).value().is_empty(), |header| {
                        header.child(
                            div()
                                .absolute()
                                .left(px(32.))
                                .top_0()
                                .h_full()
                                .flex()
                                .items_center()
                                .text_size(px(16.))
                                .line_height(px(SEARCH_INPUT_LINE_HEIGHT))
                                .text_color(rgb(if dark { 0x666666 } else { 0x999999 }))
                                .child(match (self.ai_mode, chinese) {
                                    (true, true) => "输入问题，回车发送…",
                                    (true, false) => "Ask anything, press Enter…",
                                    (false, true) => "搜索文件，Tab 切换 AI…",
                                    (false, false) => "Search files · Tab for AI…",
                                }),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .w_full()
                            .h(px(2.))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .h_full()
                                    .w_full()
                                    .rounded_full()
                                    .bg(rgb(if action_error { 0xff4d4f } else { 0x54a4db }))
                                    .map(|line| {
                                        if !indexing {
                                            return line.into_any_element();
                                        }
                                        line.with_animation(
                                            "indexing",
                                            Animation::new(Duration::from_millis(1150)).repeat(),
                                            |line, progress| {
                                                let pulse = (1.
                                                    - (progress * std::f32::consts::TAU).cos())
                                                    / 2.;
                                                line.w(relative(0.38 + 0.62 * pulse))
                                            },
                                        )
                                        .into_any_element()
                                    }),
                            ),
                    ),
            )
            .when(self.ai_mode, |view| view.child(self.render_chat(cx)))
            .when(!self.ai_mode, |view| {
                view.child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            uniform_list("results", count, move |range, window, cx| {
                                weak.update(cx, |this, cx| this.rows(range, window, cx))
                                    .unwrap_or_default()
                            })
                            .track_scroll(&self.scroll)
                            .size_full(),
                        )
                        .when(count > 0, |list| {
                            list.child(Scrollbar::vertical(&self.scroll))
                        }),
                )
            })
            .when_some(self.timing.clone(), |element, (id, started, painted)| {
                let view = cx.weak_entity();
                element.child(canvas(
                    |_, _, _| (),
                    move |_, _, _, cx| {
                        // Last child: rows have entered CPU paint, not necessarily GPU presentation.
                        if view.upgrade().is_some_and(|view| {
                            let view = view.read(cx);
                            !view.ai_mode && view.results.accepts_icons(id) && !view.results.replacing
                        }) && !painted.replace(true) {
                            log::debug!(target: "rotor_search_latency", "search_latency id={} stage=results_painted elapsed_us={}", id.0, started.elapsed().as_micros());
                        }
                    },
                ).absolute().size_full())
            })
            .into_any_element()
    }
}

fn is_chinese(config: &rotor_common::Config) -> bool {
    config.locale().is_chinese()
}

fn search_title(config: &rotor_common::Config) -> &'static str {
    if is_chinese(config) {
        "Rotor · 文件搜索"
    } else {
        "Rotor · File search"
    }
}

// Only simplify application suffixes in the label; opening always uses the
// original result path, and ordinary file extensions remain visible.
fn result_label<'a>(name: &'a str, alias: Option<&'a str>) -> (&'a str, bool) {
    let is_app = name.rsplit_once('.').is_some_and(|(_, extension)| {
        ["exe", "lnk", "app"]
            .iter()
            .any(|app| extension.eq_ignore_ascii_case(app))
    });
    let title = alias.filter(|alias| !alias.is_empty()).unwrap_or(name);
    let label = if is_app {
        title
            .rsplit_once('.')
            .filter(|(stem, _)| !stem.is_empty())
            .map_or(title, |(stem, _)| stem)
    } else {
        title
    };
    (label, is_app)
}

fn search_height(count: usize) -> f32 {
    SEARCH_HEADER_HEIGHT + SEARCH_ROW_HEIGHT * count.min(7) as f32
}

#[cfg(test)]
mod tests {
    use super::{SearchView, result_label, search_height};
    use gpui_kit::component::Root;
    use gpui_kit::{AppContext, TestAppContext};
    use rotor_runtime::{OperationId, RuntimeEvent, ServiceOptions, Services};
    use std::sync::{Arc, Mutex};

    #[gpui::test]
    fn timing_paint_waits_for_the_current_request(cx: &mut TestAppContext) {
        use rotor_runtime::{QueryId, SearchBatch};
        use std::{cell::Cell, rc::Rc, time::Instant};
        let directory = tempfile::tempdir().unwrap();
        let (services, _events) = Services::new(
            Arc::new(Mutex::new(
                rotor_common::ConfigService::load_from(directory.path()).unwrap(),
            )),
            None,
            ServiceOptions { index_files: false },
        )
        .unwrap();
        cx.update(gpui_kit::component::init);
        let mut view = None;
        let painted = Rc::new(Cell::new(false));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let search = cx.new(|cx| SearchView::new(Arc::new(services), window, cx));
            search.update(cx, |view, _| {
                view.results.begin(QueryId(2), "fixture".into(), false);
                view.timing = Some((QueryId(2), Instant::now(), painted.clone()));
            });
            view = Some(search.clone());
            Root::new(search, window, cx)
        });
        let view = view.unwrap();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(!painted.get());
        for (id, expected) in [(1, false), (2, true)] {
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.handle_event(
                        &RuntimeEvent::Search(SearchBatch {
                            outcome: rotor_runtime::SearchOutcome::Complete,
                            id: QueryId(id),
                            query: "fixture".into(),
                            items: vec![],
                            append: false,
                        }),
                        window,
                        cx,
                    );
                });
                window.draw(cx).clear(cx);
            });
            assert_eq!(painted.get(), expected);
        }
        painted.set(false);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.results.begin(QueryId(3), "next".into(), false);
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        assert!(
            !painted.get(),
            "replacement must not paint the previous request's timing"
        );
    }

    #[gpui::test]
    fn failed_open_keeps_the_window_and_shows_the_error(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let (services, _events) = Services::new(
            Arc::new(Mutex::new(
                rotor_common::ConfigService::load_from(directory.path()).unwrap(),
            )),
            None,
            ServiceOptions { index_files: false },
        )
        .unwrap();
        let services = Arc::new(services);
        cx.update(gpui_kit::component::init);
        let mut view = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let search = cx.new(|cx| SearchView::new(services.clone(), window, cx));
            view = Some(search.clone());
            Root::new(search, window, cx)
        });
        let view = view.unwrap();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.opening = Some(OperationId(4));
                view.message.clear();
                view.handle_event(
                    &RuntimeEvent::FileOpened {
                        id: OperationId(3),
                        result: Err("stale".into()),
                    },
                    window,
                    cx,
                );
                assert_eq!(view.opening, Some(OperationId(4)));
                assert!(view.message.is_empty());
                view.handle_event(
                    &RuntimeEvent::FileOpened {
                        id: OperationId(4),
                        result: Err("access denied".into()),
                    },
                    window,
                    cx,
                );
                assert!(view.opening.is_none());
                assert_eq!(view.message, "access denied");
            });
        });
        // The window still exists and renders the failure.
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.read_with(cx, |view, _| assert_eq!(view.message, "access denied"));
    }

    #[test]
    fn empty_search_collapses_and_results_grow_to_seven_rows() {
        assert_eq!(search_height(0), 50.);
        assert_eq!(search_height(1), 110.);
        assert_eq!(search_height(7), 470.);
        assert_eq!(search_height(100), 470.);
    }

    #[test]
    fn labels_prefer_aliases_but_classify_by_original_extension() {
        assert_eq!(result_label("Editor.EXE", None), ("Editor", true));
        assert_eq!(
            result_label("Editor.lnk", Some("编辑器.lnk")),
            ("编辑器", true)
        );
        assert_eq!(result_label("Editor.exe", Some("编辑器")), ("编辑器", true));
        assert_eq!(
            result_label("notes.txt", Some("笔记.txt")),
            ("笔记.txt", false)
        );
        assert_eq!(result_label("notes.txt", Some("")), ("notes.txt", false));
    }
}
