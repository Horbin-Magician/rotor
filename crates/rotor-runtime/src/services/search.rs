use super::*;
use rotor_platform::file_util::FileAction;
use rotor_searcher::SearchResultItem;

#[derive(Clone, Copy)]
pub enum SearchAction {
    Open,
    OpenFolder,
    #[cfg(target_os = "windows")]
    OpenAsAdmin,
}

impl Services {
    pub fn search_page(&self, query: String, append: bool) -> Result<QueryId, String> {
        self.ensure_running()?;
        self.searcher
            .as_ref()
            .ok_or("file indexing is disabled")?
            .find_page(query, append)
            .map_err(|error| error.to_string())
    }

    pub fn update_search(&self) {
        if let Some(searcher) = &self.searcher {
            searcher.update();
        }
    }
    pub fn release_search(&self) {
        if let Some(searcher) = &self.searcher {
            searcher.release();
        }
    }
    pub fn rebuild_search(&self) {
        if let Some(searcher) = &self.searcher {
            searcher.rebuild_index(
                lock(&self.published_config)
                    .get(rotor_common::settings::keys::SEARCH_EXCLUDED_DIRS)
                    .cloned()
                    .unwrap_or_default(),
            );
        }
    }

    pub fn request_index_status(&self) -> Result<OperationId, String> {
        let reader = self
            .searcher
            .as_ref()
            .ok_or("file indexing is disabled")?
            .index_status_reader();
        self.spawn_job(
            move || Ok(reader.index_status()),
            |id, result| RuntimeEvent::IndexStatus { id, result },
        )
    }

    pub fn capture_selection(&self) -> Result<OperationId, String> {
        let mut selection = lock(&self.selection);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let id = self.spawn_job(
            move || {
                rotor_platform::clipboard::capture_selected_text(|| {
                    worker_cancelled.load(Ordering::Acquire)
                })
            },
            |id, result| RuntimeEvent::SelectionFinished { id, result },
        )?;
        if let Some(previous) = selection.replace(cancelled) {
            previous.store(true, Ordering::Release);
        }
        Ok(id)
    }

    pub fn cancel_selection(&self) {
        if let Some(cancelled) = lock(&self.selection).take() {
            cancelled.store(true, Ordering::Release);
        }
    }

    pub fn clear_search_usage(&self) -> Result<OperationId, String> {
        let usage = self.search_usage.clone();
        self.spawn_job(
            move || usage.clear().map_err(|error| error.to_string()),
            |id, result| RuntimeEvent::SearchUsageCleared { id, result },
        )
    }

    pub fn open_search_result(
        &self,
        item: &SearchResultItem,
        action: SearchAction,
    ) -> Result<OperationId, String> {
        let action = match action {
            SearchAction::OpenFolder => return self.open_file(item.path.clone()),
            SearchAction::Open => FileAction::Open,
            #[cfg(target_os = "windows")]
            SearchAction::OpenAsAdmin => FileAction::OpenAsAdmin,
        };
        self.launch_file(item.file_path.clone(), action, true)
    }

    pub fn open_file(&self, path: String) -> Result<OperationId, String> {
        self.launch_file(path, FileAction::Open, false)
    }

    pub fn reveal_file(&self, path: String) -> Result<OperationId, String> {
        self.launch_file(path, FileAction::Reveal, false)
    }

    fn launch_file(
        &self,
        path: String,
        action: FileAction,
        record_usage: bool,
    ) -> Result<OperationId, String> {
        // Capture the epoch at submission so clearing usage also excludes queued opens.
        let usage = record_usage.then(|| (self.search_usage.clone(), self.search_usage.epoch()));
        self.spawn_job(
            move || {
                action.run(&path).map_err(|error| error.to_string())?;
                if let Some((usage, epoch)) = usage {
                    if let Err(error) = usage.record_open(&path, epoch) {
                        log::warn!("Cannot save search usage: {error}");
                    }
                }
                Ok(())
            },
            |id, result| RuntimeEvent::FileOpened { id, result },
        )
    }
}
