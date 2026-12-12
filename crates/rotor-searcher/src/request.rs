use crate::file_data::SearchResultItem;

/// Process-local identity; repeated text searches must still have distinct IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QueryId(pub u64);

#[derive(Clone, Copy, Debug)]
pub struct SearchUnavailable;

impl std::fmt::Display for SearchUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("search service is stopped")
    }
}
impl std::error::Error for SearchUnavailable {}

#[derive(Clone, Debug)]
pub struct SearchRequest {
    pub id: QueryId,
    pub query: String,
    pub append: bool,
}

/// Only a complete empty result may trigger the launcher's AI fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchOutcome {
    Complete,
    Partial,
    Unavailable,
    Cancelled,
}

#[derive(Clone)]
pub struct SearchBatch {
    pub outcome: SearchOutcome,
    pub id: QueryId,
    pub query: String,
    pub items: Vec<SearchResultItem>,
    pub append: bool,
}

#[derive(Clone)]
pub struct SearchIconBatch {
    /// Identity of the first page in the current query, retained across paging.
    pub id: QueryId,
    pub icons: Vec<(String, std::sync::Arc<image::RgbaImage>)>,
}
