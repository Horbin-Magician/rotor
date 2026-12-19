use super::*;

impl Services {
    pub fn capture(&self) -> Result<OperationId, String> {
        self.capture_after_overlay_change(true, std::time::Instant::now())
    }

    pub fn start_long_capture(
        &self,
        id: OperationId,
        monitor: MonitorConfig,
        rect: rotor_canvas::ImageRect,
        first: Arc<RgbaImage>,
    ) -> Result<LongCaptureControl, String> {
        self.ensure_running()?;
        long_capture::start(
            id,
            monitor,
            rect,
            first,
            self.capture_id.clone(),
            self.events.clone(),
        )
    }

    pub fn start_screen_record(
        &self,
        id: OperationId,
        monitor: MonitorConfig,
        rect: rotor_canvas::ImageRect,
        fps: u32,
        audio: rotor_common::recording::AudioSources,
    ) -> Result<ScreenRecordControl, String> {
        self.ensure_running()?;
        screen_record::start(
            id,
            monitor,
            rect,
            fps,
            audio,
            self.capture_id.clone(),
            self.events.clone(),
        )
    }

    pub fn capture_after_overlay_change(
        &self,
        settle: bool,
        started: std::time::Instant,
    ) -> Result<OperationId, String> {
        self.ensure_running()?;
        let id = next_operation();
        self.capture_worker.submit(CaptureRequest {
            id,
            settle,
            submitted: started,
        })?;
        Ok(id)
    }

    pub async fn detect_capture_rectangles<T: crate::CapturePixels>(
        &self,
        session: OperationId,
        image: Arc<T>,
    ) -> Result<Vec<rotor_canvas::ImageRect>, String> {
        self.ensure_running()?;
        let permit = self
            .slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "capture detection is stopped")?;
        self.ensure_running()?;
        let current = self.capture_id.clone();
        self.runtime()
            .spawn_blocking(move || {
                let _permit = permit;
                Ok(img_util::detect_pixels_cancellable(image.as_ref(), || {
                    !current.is_current(session)
                })?
                .into_iter()
                .map(|(x, y, width, height)| rotor_canvas::ImageRect {
                    x,
                    y,
                    width,
                    height,
                })
                .collect())
            })
            .await
            .map_err(|error| error.to_string())?
    }

    /// An in-flight OS capture cannot be interrupted; its result is dropped.
    pub fn cancel_capture(&self) {
        self.capture_id.invalidate();
    }
}
