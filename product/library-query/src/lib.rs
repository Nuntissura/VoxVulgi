//! VoxVulgi library query contract.
//!
//! The serde types in [`types`] carry no SQLite. The read-only queries over VoxVulgi's canonical
//! SQLite library schema are compiled only with the `sqlite` feature.

mod types;
pub use types::{LibraryQueryOptions, LibrarySearchMatchReason, LibrarySelectionSnapshot};

#[cfg(feature = "sqlite")]
mod sqlite;
#[cfg(feature = "sqlite")]
pub use sqlite::*;
