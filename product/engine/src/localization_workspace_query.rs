use crate::library::LibraryItem;
use serde::{Deserialize, Serialize};

#[cfg(not(feature = "surreal_only"))]
#[path = "localization_workspace_query_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

#[derive(Debug, Deserialize, Serialize)]
pub struct WorkspacePage {
    pub items: Vec<LibraryItem>,
    pub total: usize,
}
