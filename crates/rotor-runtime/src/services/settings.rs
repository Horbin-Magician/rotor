use super::*;

impl Services {
    /// Accepted patches execute serially, including when fields are edited fast.
    pub fn save_settings(&self, changes: Vec<(String, String)>) -> Result<OperationId, String> {
        let mut tail = lock(&self.settings_tail);
        self.ensure_running()?;
        let id = next_operation();
        self.settings
            .try_send(SettingsCommand::Save(SettingsPatch { id, changes }))
            .map_err(|_| "configuration queue is busy or closed".to_string())?;
        // Later automatic edits must queue after this explicit transaction.
        *tail = None;
        Ok(id)
    }

    /// Merge only into the last unconsumed automatic batch. A returned ID may
    /// be shared by multiple fields; its SettingsSaved snapshot covers them all.
    pub fn save_settings_coalesced(
        &self,
        changes: Vec<(String, String)>,
    ) -> Result<OperationId, String> {
        let mut tail = lock(&self.settings_tail);
        self.ensure_running()?;
        if let Some(batch) = tail.as_ref().and_then(Weak::upgrade) {
            if let Some(patch) = lock(&batch).as_mut() {
                merge_settings_changes(&mut patch.changes, changes)?;
                return Ok(patch.id);
            }
        }
        let mut merged = Vec::new();
        merge_settings_changes(&mut merged, changes)?;
        let id = next_operation();
        let batch = Arc::new(Mutex::new(Some(SettingsPatch {
            id,
            changes: merged,
        })));
        self.settings
            .try_send(SettingsCommand::Coalesced(batch.clone()))
            .map_err(|_| "configuration queue is busy or closed".to_string())?;
        *tail = Some(Arc::downgrade(&batch));
        Ok(id)
    }
}
