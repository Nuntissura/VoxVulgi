//! VoxVulgi library query contract: the plain serde types shared by the engine's library
//! search and its hosts. The queries themselves run in the engine against SurrealDB.

mod types;
pub use types::{LibraryQueryOptions, LibrarySearchMatchReason, LibrarySelectionSnapshot};
