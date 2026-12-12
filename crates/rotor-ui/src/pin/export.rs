use super::*;

impl PinView {
    pub(super) fn export(
        &mut self,
        target: PinExportTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_export(ExportIntent::Target(target), window, cx);
    }
    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_export(ExportIntent::Save, window, cx);
    }
    fn request_export(
        &mut self,
        intent: ExportIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_finish.is_some()
            || self.dialog
            || self.preparing_export
            || self.queued_export.is_some()
            || self.mode.is_cropping()
            || !self.can_request_export()
        {
            return;
        }
        self.ensure_canvas(window, cx);
        if self.pending_create.is_some() {
            self.message = if matches!(&intent, ExportIntent::Target(PinExportTarget::Clipboard)) {
                String::new()
            } else {
                self.t("正在准备导出…", "Preparing export…").into()
            };
            self.queued_export = Some(intent);
            cx.notify();
            return;
        }
        self.finish_export_request(intent, window, cx);
    }
    pub(super) fn resume_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.queued_export.is_none() || self.pending_create.is_some() {
            return;
        }
        if self.can_request_export() {
            let intent = self.queued_export.take().unwrap();
            self.finish_export_request(intent, window, cx);
        } else {
            self.queued_export = None;
            self.message = self
                .canvas
                .error
                .clone()
                .unwrap_or_else(|| self.t("图像尚未就绪", "Image is not ready").into());
        }
    }
    fn finish_export_request(
        &mut self,
        intent: ExportIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scene = self.canvas.export_scene();
        let output = rotor_canvas::ImageSize {
            width: scene.crop.width,
            height: scene.crop.height,
        };
        let source = Arc::new(self.image.clone());
        let services = self.services.clone();
        self.preparing_export = true;
        self.message = if matches!(&intent, ExportIntent::Target(PinExportTarget::Clipboard)) {
            String::new()
        } else {
            self.t("正在准备导出…", "Preparing export…").into()
        };
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            // Render the document at source resolution, independent of display zoom.
            let result = services.render_canvas(source, scene, output).await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.preparing_export = false;
                    match result {
                        Ok(image) => {
                            this.message.clear();
                            match intent {
                                ExportIntent::Save => this.save_ready(image, window, cx),
                                ExportIntent::Target(target) => {
                                    this.export_frame(target, image, cx)
                                }
                            }
                        }
                        Err(error) => this.message = error,
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
    fn export_frame(
        &mut self,
        target: PinExportTarget,
        image: Arc<image::RgbaImage>,
        cx: &mut Context<Self>,
    ) {
        if self.pending_create.is_some() || self.pending_finish.is_some() || self.dialog {
            return;
        }
        self.flush(cx);
        let remember_directory = match &target {
            PinExportTarget::File(path)
                if self
                    .settings
                    .get("if_auto_change_save_path")
                    .is_none_or(|value| value != "false") =>
            {
                path.parent()
                    .and_then(|path| path.to_str())
                    .map(str::to_owned)
            }
            _ => None,
        };
        let copying = matches!(&target, PinExportTarget::Clipboard);
        match self.services.export_pin_frame(self.id, image, target) {
            Ok(request) => {
                self.pending_finish = Some(PendingFinish {
                    id: request,
                    remember_directory,
                });
                self.message = if copying {
                    String::new()
                } else {
                    self.t("正在导出…", "Exporting…").into()
                };
            }
            Err(error) => self.message = error,
        }
        cx.notify();
    }
    fn save_ready(
        &mut self,
        frame: Arc<image::RgbaImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The accepted document snapshot is already rendered; display resizes
        // during that work must not discard the requested export.
        if self.busy() {
            return;
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let name = format!("Rotor_{stamp}.png");
        let configured = self
            .settings
            .get("save_path")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        if self
            .settings
            .get("if_ask_save_path")
            .is_some_and(|value| value == "false")
            && let Some(directory) = configured.as_ref()
        {
            self.export_frame(PinExportTarget::File(directory.join(name)), frame, cx);
            return;
        }
        let directory = configured.or_else(std::env::home_dir).unwrap_or_default();
        let receiver = cx.prompt_for_new_path(&directory, Some(&name));
        self.dialog = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = receiver.await;
            let _ = view.update(cx, |this, cx| {
                this.dialog = false;
                match result {
                    Ok(Ok(Some(path))) => {
                        if path
                            .extension()
                            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
                        {
                            this.export_frame(PinExportTarget::File(path), frame, cx);
                        } else {
                            this.message =
                                this.t("请使用 .png 文件名", "Use a .png filename").into();
                        }
                    }
                    Ok(Ok(None)) => this.message.clear(),
                    Ok(Err(error)) => this.message = error.to_string(),
                    Err(error) => this.message = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
