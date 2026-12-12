use super::*;

impl Services {
    pub fn search(&self, query: String) -> Result<QueryId, String> {
        self.search_page(query, false)
    }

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

    /// Only result activation counts; revealing its parent or opening settings paths does not.
    pub fn open_search_result(&self, path: String, as_admin: bool) -> Result<OperationId, String> {
        let usage = self.search_usage.clone();
        let epoch = usage.epoch();
        self.spawn_job(
            move || {
                let result = if as_admin {
                    rotor_platform::file_util::open_file_as_admin(path.clone())
                } else {
                    rotor_platform::file_util::open_file(path.clone())
                }
                .map_err(|error| error.to_string());
                if result.is_ok() {
                    if let Err(error) = usage.record_open(&path, epoch) {
                        log::warn!("Cannot save search usage: {error}");
                    }
                }
                result
            },
            |id, result| RuntimeEvent::FileOpened { id, result },
        )
    }

    pub fn open_file(&self, path: String, as_admin: bool) -> Result<OperationId, String> {
        self.spawn_job(
            move || {
                if as_admin {
                    rotor_platform::file_util::open_file_as_admin(path)
                } else {
                    rotor_platform::file_util::open_file(path)
                }
                .map_err(|error| error.to_string())
            },
            |id, result| RuntimeEvent::FileOpened { id, result },
        )
    }

    pub fn reveal_file(&self, path: String) -> Result<OperationId, String> {
        self.spawn_job(
            move || {
                rotor_platform::file_util::reveal_in_folder(path).map_err(|error| error.to_string())
            },
            |id, result| RuntimeEvent::FileOpened { id, result },
        )
    }
}
