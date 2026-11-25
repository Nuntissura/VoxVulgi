# VoxVulgi library query

This host-specific crate holds the plain serde types of VoxVulgi's library query
contract: `LibraryQueryOptions`, `LibrarySelectionSnapshot` and
`LibrarySearchMatchReason` (`src/types.rs`). It opens no files, owns no
connection and has no database dependency.

The queries run in the engine against SurrealDB
(`product/engine/src/surreal_desktop_library/`). The SQLite queries this crate
once carried were removed with the SQLite runtime in WP-0354.

Filters apply before pagination. A selection is explicit IDs, not permission to
delete them. `LibraryQueryOptions.favorite_item_ids`: `None` means unrestricted,
an empty set matches nothing.
