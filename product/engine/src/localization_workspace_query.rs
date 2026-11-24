use crate::library::LibraryItem;
use serde::{Deserialize, Serialize};

#[path = "localization_workspace_query_sqlite.rs"]
mod sqlite;
pub use sqlite::*;

#[derive(Debug, Deserialize, Serialize)]
pub struct WorkspacePage {
    pub items: Vec<LibraryItem>,
    pub total: usize,
}
