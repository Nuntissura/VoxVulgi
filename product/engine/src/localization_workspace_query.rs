use crate::library::LibraryItem;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub struct WorkspacePage {
    pub items: Vec<LibraryItem>,
    pub total: usize,
}
