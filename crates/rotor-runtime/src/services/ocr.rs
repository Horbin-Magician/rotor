use super::*;

impl Services {
    pub fn recognize_text(
        &self,
        pin_id: u32,
        revision: u64,
        image: Arc<RgbaImage>,
    ) -> Result<OperationId, String> {
        self.recognize_text_cancellable(pin_id, revision, image, crate::CancellationFlag::default())
    }

    pub fn recognize_text_cancellable(
        &self,
        pin_id: u32,
        revision: u64,
        image: Arc<RgbaImage>,
        cancelled: crate::CancellationFlag,
    ) -> Result<OperationId, String> {
        let root = self
            .resources
            .as_ref()
            .ok_or("OCR resources are unavailable")?
            .resolve(Path::new("model"))
            .map_err(|error| error.to_string())?;
        let work_cancelled = cancelled.clone();
        self.spawn_ocr_job(
            cancelled,
            move || {
                img_util::img2text_cancellable(
                    &root,
                    &DynamicImage::ImageRgba8(Arc::unwrap_or_clone(image)),
                    || work_cancelled.is_cancelled(),
                )
                .map_err(|error| error.to_string())
            },
            move |id, result| RuntimeEvent::OcrFinished {
                id,
                pin_id,
                revision,
                result,
            },
        )
    }

    pub(super) fn spawn_ocr_job<T, F, E>(
        &self,
        cancelled: crate::CancellationFlag,
        work: F,
        event: E,
    ) -> Result<OperationId, String>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, String> + Send + 'static,
        E: FnOnce(OperationId, Result<T, String>) -> RuntimeEvent + Send + 'static,
    {
        // Hold the task list while spawning so shutdown cannot drain it
        // between the running check and the push, which would leak the task.
        let mut tasks = lock(&self.background);
        self.ensure_running()?;
        let queued = self
            .ocr_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| "OCR queue is busy")?;
        let serial = self.ocr_serial.clone();
        let id = next_operation();
        let events = self.events.clone();
        let stopped = self.stopped.clone();
        let task = self.runtime().spawn(async move {
            let running = tokio::select! {
                result = serial.acquire_owned() => result,
                _ = cancelled.cancelled() => return,
            };
            let Ok(running) = running else {
                return;
            };
            if cancelled.is_cancelled() || stopped.load(Ordering::Acquire) {
                return;
            }
            let check = cancelled.clone();
            let result = tokio::task::spawn_blocking(move || {
                // Permits belong to the actual work, even if its async waiter is
                // dropped. Queued OCR never occupies a general worker slot.
                let (_queued, _running) = (queued, running);
                if check.is_cancelled() {
                    return Err("OCR cancelled".into());
                }
                work()
            })
            .await
            .map_err(|error| error.to_string())
            .and_then(|result| result);
            if !cancelled.is_cancelled() && !stopped.load(Ordering::Acquire) {
                let _ = events.send(event(id, result)).await;
            }
        });
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
        Ok(id)
    }
}
