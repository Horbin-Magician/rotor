use super::*;

impl Services {
    pub fn translate(&self, text: String) -> Result<OperationId, String> {
        self.ensure_running()?;
        if text.trim().is_empty() {
            return Err("translation text is empty".into());
        }
        let config = EngineConfig::from_config(&self.settings_snapshot());
        let events = self.events.clone();
        let runtime = self.runtime();
        self.translation.begin(
            || self.ensure_running(),
            move |id, current| {
                runtime.spawn(async move {
                    let progress_id = current.clone();
                    let relay = ProgressRelay::start(
                        events.clone(),
                        move || progress_id.is_current(id),
                        move |event| RuntimeEvent::Translation { id, event },
                    );
                    let result = engine::translate_with_config(&config, &text, relay.callback())
                        .await
                        .map_err(|error| config.redact_error(error.to_string()));
                    relay.finish().await;
                    if current.is_current(id) {
                        let _ = events
                            .send(RuntimeEvent::TranslationFinished { id, result })
                            .await;
                    }
                })
            },
        )
    }

    pub(super) fn cancel_translation(&self) {
        self.translation.cancel(None);
    }

    pub fn cancel_translation_request(&self, id: OperationId) {
        self.translation.cancel(Some(id));
    }
}
