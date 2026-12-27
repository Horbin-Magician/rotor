use super::*;

impl Services {
    pub fn update_snapshot(&self) -> Arc<crate::UpdateSnapshot> {
        self.updates.snapshot()
    }
    pub fn check_updates(&self) -> Result<(), String> {
        self.updates.check()
    }
    pub fn download_update(&self) -> Result<(), String> {
        self.updates.download()
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub fn install_update(&self) -> Result<(), String> {
        self.updates.install(
            self.data_directory.clone(),
            lock(&self.startup_flags).clone(),
        )
    }
    pub fn cancel_update_check(&self) {
        self.updates.cancel_check();
    }

    pub fn settings_snapshot(&self) -> Arc<Config> {
        lock(&self.published_config).clone()
    }
    pub fn startup_warning(&self) -> Option<String> {
        self.startup_warning.clone()
    }
    pub fn configure_startup_flags(&self, flags: Vec<String>) {
        *lock(&self.startup_flags) = flags;
    }
    fn startup_parameters(&self) -> Result<(std::path::PathBuf, Vec<String>), String> {
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let mut args = vec![
            "--background".into(),
            "--data-dir".into(),
            self.data_directory
                .to_str()
                .ok_or("Data directory is not Unicode")?
                .into(),
        ];
        if let Some(resources) = &self.resources {
            args.extend([
                "--resource-dir".into(),
                resources
                    .root()
                    .to_str()
                    .ok_or("Resource directory is not Unicode")?
                    .into(),
            ]);
        }
        args.extend(lock(&self.startup_flags).iter().cloned());
        Ok((executable, args))
    }
    pub fn request_overview(&self) -> Result<OperationId, String> {
        let (executable, args) = self.startup_parameters()?;
        let data_directory = self.data_directory.display().to_string();
        self.spawn_job(
            move || {
                Ok(Overview {
                    version: env!("CARGO_PKG_VERSION"),
                    platform: std::env::consts::OS,
                    architecture: std::env::consts::ARCH,
                    data_directory,
                    resident_bytes: rotor_platform::sys_util::resident_bytes()
                        .map_err(|error| error.to_string()),
                    permissions: rotor_platform::sys_util::get_permission_statuses(),
                    autostart: rotor_platform::startup::enabled(&executable, &args),
                    ocr_loaded: rotor_screenshot::img_util::ocr_cache_loaded(),
                })
            },
            |id, result| RuntimeEvent::Overview { id, result },
        )
    }
    pub fn set_autostart(&self, enabled: bool) -> Result<OperationId, String> {
        let (executable, args) = self.startup_parameters()?;
        self.spawn_job(
            move || {
                rotor_platform::startup::set_enabled(enabled, &executable, &args)?;
                rotor_platform::startup::enabled(&executable, &args)
            },
            |id, result| RuntimeEvent::StartupChanged { id, result },
        )
    }
    pub fn open_url(&self, url: String) -> Result<OperationId, String> {
        self.spawn_job(
            move || rotor_platform::desktop::open_url(&url),
            |id, result| RuntimeEvent::FileOpened { id, result },
        )
    }
    /// Let the shell take part in shortcut prepare/finish handshakes.
    pub fn coordinate_shortcuts(&self) {
        self.coordinate_shortcuts.store(true, Ordering::Release);
    }
    pub fn shortcut_recording_flag(&self) -> Arc<crate::shortcuts::ShortcutRecording> {
        self.shortcut_recording.clone()
    }
    pub fn set_shortcut_recording(&self, recording: bool) {
        self.shortcut_recording.set(recording);
    }
    pub fn quick_actions(&self) -> Result<Vec<crate::QuickAction>, String> {
        crate::quick::actions_from_config(&self.settings_snapshot())
    }
    /// The editor waits for its previous receipt before flushing another draft.
    /// An unchanged draft needs neither a write nor a new operation ID.
    pub fn save_quick_actions_if_changed(
        &self,
        actions: Vec<crate::QuickAction>,
    ) -> Result<Option<OperationId>, String> {
        self.ensure_running()?;
        let actions =
            crate::quick::normalize_actions(actions).map_err(|error| error.to_string())?;
        if self.quick_actions().as_ref() == Ok(&actions) {
            return Ok(None);
        }
        self.save_settings(vec![(
            rotor_common::settings::keys::QUICK_ACTIONS.into(),
            serde_json::to_string(&actions).map_err(|error| error.to_string())?,
        )])
        .map(Some)
    }
    pub fn run_quick_action(&self, action_id: String) -> Result<OperationId, String> {
        let action = self
            .quick_actions()?
            .into_iter()
            .find(|action| action.id == action_id && action.enabled)
            .ok_or("Quick action is missing or disabled")?;
        self.spawn_job(
            move || crate::quick::run_command(&action.command).map_err(|error| error.to_string()),
            move |id, result| RuntimeEvent::QuickFinished {
                id,
                action_id,
                result,
            },
        )
    }
}
