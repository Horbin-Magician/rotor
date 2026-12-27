use super::*;
use gpui_kit::component::{
    Sizable,
    progress::Progress,
    text::{TextView, TextViewStyle},
};
use rotor_runtime::UpdatePhase;

// Render the modal in its own entity so it can observe settings without borrowing
// SettingsView again while its dialog layer is being built.
struct UpdateDialog {
    settings: WeakEntity<SettingsView>,
    _subscription: Subscription,
}

impl Render for UpdateDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settings
            .update(cx, |settings, cx| settings.update_dialog_content(cx))
            .unwrap_or_else(|_| div())
    }
}

impl SettingsView {
    fn update_action_error(&mut self, code: &str, error: &str) {
        log::error!("[{code}] {error}");
        self.message = format!("{code} · {}", self.t("操作失败", "Action failed"));
    }

    fn update_label(&self) -> String {
        if let Some(code) = self.update.error_code() {
            let label = match code {
                "E-UPD-003" | "E-UPD-004" => self.t("安装失败", "Install failed"),
                "E-UPD-002" => self.t("下载失败", "Download failed"),
                _ => self.t("检查失败", "Check failed"),
            };
            return format!("{code} · {label}");
        }
        match self.update.phase {
            UpdatePhase::Idle => self.t("检查更新", "Check for updates"),
            UpdatePhase::Checking => self.t("正在检查…", "Checking…"),
            UpdatePhase::Current => self.t("已是最新版本", "Up to date"),
            UpdatePhase::Available => self.t("有可用更新", "Update available"),
            UpdatePhase::Downloading => return self.download_label(),
            UpdatePhase::Ready if self.update.error.is_some() => {
                self.t("安装失败，点击重试", "Installation failed · Retry")
            }
            UpdatePhase::Ready => self.t("更新已就绪", "Ready to install"),
            UpdatePhase::Installing => self.t("正在启动安装程序…", "Starting installer…"),
            UpdatePhase::HandedOff => self.t("安装程序已启动", "Installer started"),
            UpdatePhase::Failed if self.update.release.is_some() => {
                self.t("下载失败，点击重试", "Download failed · Retry")
            }
            UpdatePhase::Failed => self.t("检查失败，点击重试", "Check failed · Retry"),
        }
        .into()
    }

    fn download_percent(&self) -> Option<f64> {
        self.update
            .total
            .filter(|total| *total > 0)
            .map(|total| self.update.downloaded.min(total) as f64 / total as f64 * 100.)
    }

    fn download_label(&self) -> String {
        if let Some(percent) = self.download_percent() {
            if percent >= 100. {
                return self.t("正在校验更新…", "Verifying update…").into();
            }
            return format!(
                "{} {:.0}%",
                self.t("正在下载", "Downloading"),
                percent.round().min(99.)
            );
        }
        format!(
            "{} {:.1} MiB",
            self.t("正在下载", "Downloading"),
            self.update.downloaded as f64 / 1048576.
        )
    }

    pub(super) fn update_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let checking = self.update.phase == UpdatePhase::Checking;
        let failed = self.update.error.is_some();
        let button = appearance::button("check-updates")
            .h(px(32.))
            .label(self.update_label())
            .when(checking, |button| {
                button
                    .info()
                    .child(gpui_kit::component::spinner::Spinner::new().small())
            })
            .when(failed, |button| button.danger())
            .when(
                !failed && self.update.phase == UpdatePhase::Current,
                |button| button.success(),
            )
            .when(!failed && self.update.release.is_some(), |button| {
                button.primary()
            })
            .disabled(self.controls_locked())
            .tooltip(if self.update.error.is_some() {
                self.update_label()
            } else {
                if checking {
                    self.t("点击取消检查", "Click to cancel check")
                } else if self.update.release.is_some() {
                    self.t("查看更新内容与进度", "View release notes and progress")
                } else {
                    self.t("检查是否有新版本", "Check for a new version")
                }
                .into()
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if this.update.phase == UpdatePhase::Checking {
                    this.services.cancel_update_check();
                } else if this.update.release.is_some() {
                    this.show_update_dialog(window, cx);
                } else {
                    if let Err(error) = this.services.check_updates() {
                        this.update_action_error("E-UPD-001", &error);
                    }
                    this.update = this.services.update_snapshot();
                    if this.update.phase == UpdatePhase::Available {
                        this.show_update_dialog(window, cx);
                    }
                    cx.notify();
                }
            }));
        div()
            .id("update-row")
            .debug_selector(|| "update-row".into())
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .min_h(px(36.))
            .pl(px(12.))
            .child(format!(
                "{} {}",
                self.t("当前版本：", "Current version:"),
                env!("CARGO_PKG_VERSION")
            ))
            .child(button)
    }

    pub(super) fn show_update_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.update_dialog_open || self.update.release.is_none() {
            return;
        }
        self.update_dialog_open = true;
        let settings = cx.entity();
        let content = cx.new(|cx| UpdateDialog {
            settings: settings.downgrade(),
            _subscription: cx.observe(&settings, |_, _, cx| cx.notify()),
        });
        let title = self.t("Rotor 软件更新", "Rotor Software Update");
        let settings = settings.downgrade();
        window.open_dialog(cx, move |dialog, window, _| {
            let settings = settings.clone();
            let viewport = window.viewport_size();
            let height = (viewport.height - px(64.)).min(px(480.));
            dialog
                .title(title)
                .h(height)
                .w((viewport.width - px(48.)).min(px(560.)))
                .margin_top((viewport.height - height) / 2.)
                .overlay_closable(false)
                .content({
                    let content = content.clone();
                    move |body, _, _| body.min_h_0().child(content.clone())
                })
                .on_close(move |_, _, cx| {
                    let _ = settings.update(cx, |settings, cx| {
                        settings.update_dialog_open = false;
                        cx.notify();
                    });
                })
        });
        cx.notify();
    }

    fn update_dialog_content(&self, cx: &mut Context<Self>) -> Div {
        let Some(release) = &self.update.release else {
            return div();
        };
        let notes = if release.notes.trim().is_empty() {
            self.t("此版本未提供更新说明。", "No release notes were provided.")
                .to_owned()
        } else {
            release.notes.clone()
        };
        let notes_style = TextViewStyle::default()
            .paragraph_gap(rems(0.6))
            .heading_font_size(|level, _| px(if level == 1 { 16. } else { 14. }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(env!("CARGO_PKG_VERSION"))
                    .child(Icon::new(IconName::ArrowRight).size(px(18.)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .px_2()
                            .py(px(2.))
                            .rounded_md()
                            .text_color(cx.theme().primary)
                            .bg(cx.theme().primary.opacity(0.12))
                            .child(release.version.clone()),
                    ),
            )
            // Only the notes can shrink. Keep the controls outside the scroll viewport.
            .child(
                div()
                    .id("update-release-notes")
                    .debug_selector(|| "update-release-notes".into())
                    .flex_1()
                    .min_h_0()
                    .rounded_lg()
                    .bg(cx.theme().muted)
                    .overflow_hidden()
                    .child(
                        div().size_full().overflow_y_scrollbar().child(
                            div().p_3().text_size(px(13.)).child(
                                TextView::markdown("update-notes-markdown", notes)
                                    .style(notes_style)
                                    .selectable(true)
                                    .scrollable(false),
                            ),
                        ),
                    ),
            )
            .child(self.update_dialog_actions(cx))
    }

    fn download_progress(&self, cx: &App) -> Div {
        let percent = self.download_percent();
        let downloading = self
            .update
            .total
            .filter(|&total| self.update.downloaded < total);
        let label = if let Some(total) = downloading {
            format!(
                "{} {:.1} / {:.1} MiB",
                self.t("正在下载", "Downloading"),
                self.update.downloaded as f64 / 1048576.,
                total as f64 / 1048576.
            )
        } else {
            self.download_label()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        appearance::caption(label, cx)
                            .debug_selector(|| "update-status".into())
                            .truncate(),
                    )
                    .when_some(percent.filter(|_| downloading.is_some()), |row, value| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{:.0}%", value.round().min(99.))),
                        )
                    }),
            )
            .child(
                div().debug_selector(|| "update-progress".into()).child(
                    Progress::new("update-download-progress")
                        .small()
                        .color(cx.theme().primary)
                        .accessibility_label(self.t("下载进度", "Download progress"))
                        .loading(percent.is_none())
                        .value(percent.unwrap_or_default() as f32),
                ),
            )
    }

    fn update_dialog_actions(&self, cx: &mut Context<Self>) -> Div {
        let footer = div()
            .debug_selector(|| "update-actions".into())
            .flex()
            .flex_shrink_0();
        if self.update.phase == UpdatePhase::Downloading {
            return footer.child(self.download_progress(cx));
        }
        let ready = self.update.phase == UpdatePhase::Ready;
        let stack_actions = ready && self.update.error.is_some();
        let status = match self.update.phase {
            UpdatePhase::Available => div().flex_1(),
            _ => div()
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .when(!stack_actions, |row| row.flex_1())
                .when(ready && !stack_actions, |row| {
                    row.child(
                        Icon::new(IconName::CircleCheck)
                            .size(px(16.))
                            .text_color(cx.theme().success),
                    )
                })
                .child(
                    appearance::caption(self.update_label(), cx)
                        .debug_selector(|| "update-status".into())
                        .truncate()
                        .when(self.update.error_code().is_some(), |status| {
                            status.text_color(cx.theme().danger)
                        }),
                ),
        };
        let button = |id: &'static str| appearance::button(id).h(px(34.)).rounded(px(8.));
        let mut actions = div()
            .flex()
            .flex_shrink_0()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_2();
        if self.update.phase == UpdatePhase::Available {
            actions = actions.child(
                button("defer-update")
                    .ghost()
                    .label(self.t("稍后", "Later"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.update_dialog_open = false;
                        window.close_dialog(cx);
                        cx.notify();
                    })),
            );
        }
        if self.update.path.is_some() {
            actions = actions.child(
                button("show-update-folder")
                    .ghost()
                    .icon(IconName::FolderOpen)
                    .label(self.t("打开目录", "Show folder"))
                    .disabled(self.controls_locked())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(parent) =
                            this.update.path.as_ref().and_then(|path| path.parent())
                            && let Err(error) = this
                                .services
                                .open_file(parent.to_string_lossy().into_owned())
                        {
                            this.update_action_error("E-UPD-005", &error);
                            cx.notify();
                        }
                    })),
            );
        }
        if ready {
            actions = actions.child(
                button("install-update")
                    .primary()
                    .icon(IconName::ArrowRight)
                    .label(self.t("退出并安装", "Quit and install"))
                    .disabled(
                        self.controls_locked()
                            || self.autosave.has_pending()
                            || self.autosave.has_composition()
                            || self.autosave.has_failures()
                            || self.manual_failed,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Err(error) = this.services.install_update() {
                            this.update_action_error("E-UPD-003", &error);
                        }
                        this.update = this.services.update_snapshot();
                        cx.notify();
                    })),
            );
        } else if !self.update.busy() {
            actions = actions.child(
                button("download-update")
                    .primary()
                    .icon(if self.update.phase == UpdatePhase::Failed {
                        Icon::new(IconName::RotateCw)
                    } else {
                        Icon::new(gpui_kit::assets::IconName::Download)
                    })
                    .label(if self.update.phase == UpdatePhase::Failed {
                        self.t("重新下载", "Retry download")
                    } else {
                        self.t("下载更新", "Download update")
                    })
                    .disabled(self.controls_locked())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Err(error) = this.services.download_update() {
                            this.update_action_error("E-UPD-002", &error);
                        }
                        this.update = this.services.update_snapshot();
                        cx.notify();
                    })),
            );
        }
        footer
            .when(stack_actions, |footer| footer.flex_col().gap_2())
            .when(!stack_actions, |footer| footer.items_center().gap_3())
            .child(status)
            .child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Section, SettingsView};
    use gpui::{AppContext, px};
    use gpui_kit::component::{Root, WindowExt};
    use rotor_runtime::{RuntimeEvent, UpdatePhase, UpdateSnapshot};
    use std::sync::Arc;

    #[test]
    fn update_dialog_tracks_events_without_growing_the_settings_row() {
        std::thread::Builder::new()
            .name("update-dialog-main-stack".into())
            .stack_size(1024 * 1024)
            .spawn(|| {
                let (_profile, services, _events) = crate::test_services(&[]);
                let mut cx = gpui::TestAppContext::single();
                cx.update(gpui_kit::component::init);
                let mut settings = None;
                let (_, cx) = cx.add_window_view(|window, cx| {
                    let view = cx.new(|cx| SettingsView::new(services.settings_snapshot(), services.clone(), window, cx));
                    view.update(cx, |view, _| view.section = Section::General);
                    settings = Some(view.clone());
                    Root::new(view, window, cx)
                });
                let view = settings.unwrap();
                cx.simulate_resize(gpui::size(px(500.), px(400.)));
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let initial_row = cx.debug_bounds("update-row").unwrap();
                for phase in [UpdatePhase::Checking, UpdatePhase::Current, UpdatePhase::Failed] {
                    view.update(cx, |view, cx| {
                        view.update = Arc::new(UpdateSnapshot {
                            phase,
                            error: (phase == UpdatePhase::Failed).then(|| rotor_runtime::UpdateError::Check("Synthetic network error".into())),
                            ..Default::default()
                        });
                        cx.notify();
                    });
                    cx.update(|window, cx| window.draw(cx).clear(cx));
                    assert_eq!(cx.debug_bounds("update-row").unwrap(), initial_row);
                    assert!(cx.debug_bounds("dialog-layer").is_none());
                }
                let mut snapshot = UpdateSnapshot {
                    revision: 10,
                    phase: UpdatePhase::Available,
                    release: Some(Arc::new(rotor_updater::Release {
                        version: "99.0.0".into(),
                        notes: "# Release notes\n\n## Improvements\n\n- **Search** improvements\n- Screenshot fixes\n\n".repeat(30),
                        artifact: rotor_updater::Artifact { signature: String::new(), url: String::new() },
                        target: String::new(),
                    })),
                    ..Default::default()
                };
                cx.update(|window, cx| {
                    view.update(cx, |view, cx| view.handle_event(RuntimeEvent::Update(Arc::new(snapshot.clone())), window, cx));
                    window.draw(cx).clear(cx);
                    assert!(window.has_active_dialog(cx));
                });
                assert!(cx.debug_bounds("dialog-layer").is_some());
                let notes_bounds = cx.debug_bounds("update-release-notes").unwrap();
                assert!(notes_bounds.size.height > px(100.), "{notes_bounds:?}");
                assert_eq!(cx.debug_bounds("update-row").unwrap(), initial_row);
                for (phase, total) in [
                    (UpdatePhase::Downloading, None),
                    (UpdatePhase::Downloading, Some(0)),
                    (UpdatePhase::Downloading, Some(100)),
                    (UpdatePhase::Downloading, Some(50)),
                    (UpdatePhase::Failed, Some(100)),
                    (UpdatePhase::Ready, Some(50)),
                    (UpdatePhase::Installing, Some(50)),
                ] {
                    snapshot.revision += 1;
                    snapshot.phase = phase;
                    snapshot.path = matches!(phase, UpdatePhase::Ready | UpdatePhase::Installing)
                        .then(|| "synthetic/update.zip".into());
                    snapshot.downloaded = 50;
                    snapshot.total = total;
                    snapshot.error = match phase {
                        UpdatePhase::Failed => Some(rotor_runtime::UpdateError::Download(rotor_updater::DownloadError::Failed("Synthetic download error\n".repeat(100)))),
                        UpdatePhase::Ready => Some(rotor_runtime::UpdateError::Install(rotor_updater::InstallError::IdentityMismatch)),
                        _ => None,
                    };
                    cx.update(|window, cx| {
                        view.update(cx, |view, cx| view.handle_event(RuntimeEvent::Update(Arc::new(snapshot.clone())), window, cx));
                        window.draw(cx).clear(cx);
                        assert!(window.has_active_dialog(cx));
                    });
                    assert_eq!(cx.debug_bounds("update-row").unwrap(), initial_row);
                    let notes = cx.debug_bounds("update-release-notes").unwrap();
                    let dialog = cx.debug_bounds("dialog-0").unwrap();
                    let actions = cx.debug_bounds("update-actions").unwrap();
                    assert!(actions.bottom() <= dialog.bottom() - px(16.), "{phase:?} {actions:?} {dialog:?}");
                    assert!(actions.size.height >= px(30.), "{phase:?} {actions:?}");
                    assert!(notes.size.height > px(100.) && notes.bottom() < actions.top(), "{notes:?} {actions:?}");
                    let progress = cx.debug_bounds("update-progress");
                    assert_eq!(progress.is_some(), phase == UpdatePhase::Downloading);
                    if let Some(bar) = progress {
                        assert_eq!(bar.size.width, actions.size.width);
                        assert!(bar.size.height >= px(6.), "{bar:?}");
                        assert!(bar.bottom() <= actions.bottom());
                    }
                    let status = cx.debug_bounds("update-status").unwrap();
                    assert!(status.size.height <= px(24.), "{status:?}");
                    view.read_with(cx, |view, _| {
                        let label = view.update_label();
                        assert!(!label.contains('\n'));
                        assert!(!label.contains("Synthetic"));
                        if phase == UpdatePhase::Downloading {
                            match total {
                                Some(100) => assert!(label.contains("50%")),
                                Some(50) => assert_eq!(label, view.t("正在校验更新…", "Verifying update…")),
                                _ => assert!(label.contains("MiB")),
                            }
                        }
                        if phase == UpdatePhase::Ready {
                            assert!(label.contains("E-UPD-004"));
                        }
                    });
                }
                // Closing must restore the entry point; old/duplicate events must
                // not reopen the dialog or replace a newer download state.
                cx.simulate_keystrokes("escape");
                cx.update(|window, cx| window.draw(cx).clear(cx));
                view.read_with(cx, |view, _| assert!(!view.update_dialog_open));
                snapshot.revision = 10;
                snapshot.phase = UpdatePhase::Available;
                cx.update(|window, cx| {
                    view.update(cx, |view, cx| view.handle_event(RuntimeEvent::Update(Arc::new(snapshot)), window, cx));
                    window.draw(cx).clear(cx);
                    assert!(!window.has_active_dialog(cx));
                    view.update(cx, |view, cx| view.show_update_dialog(window, cx));
                    window.draw(cx).clear(cx);
                    assert!(window.has_active_dialog(cx));
                });
                services.shutdown();
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
