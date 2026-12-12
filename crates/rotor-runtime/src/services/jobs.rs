use super::*;

impl Services {
    pub(super) fn spawn_job<T, F, E>(&self, work: F, event: E) -> Result<OperationId, String>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, String> + Send + 'static,
        E: FnOnce(OperationId, Result<T, String>) -> RuntimeEvent + Send + 'static,
    {
        let mut tasks = lock(&self.background);
        self.ensure_running()?;
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| "background work queue is busy".to_string())?;
        let id = next_operation();
        let events = self.events.clone();
        let stopped = self.stopped.clone();
        let task = self.runtime().spawn(async move {
            let _permit = permit;
            if stopped.load(Ordering::Acquire) {
                return;
            }
            let result = tokio::task::spawn_blocking(work)
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            let _ = events.send(event(id, result)).await;
        });
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
        Ok(id)
    }
}
