# VoxVulgi library query

This host-specific crate queries VoxVulgi's canonical SQLite library schema. It
does not open files, own connections, migrate the schema or mutate media.

The serde types `LibraryQueryOptions`, `LibrarySelectionSnapshot` and
`LibrarySearchMatchReason` live in `src/types.rs` and build without SQLite. The
queries in `src/sqlite.rs` and `src/search_reason.rs` are compiled only with the
`sqlite` cargo feature, which the engine enables (WP-0354).

The engine admits a read connection through `AppDatabase`, calls
`configure_connection` with its existing display-title resolver, and starts a read
transaction. `query_page` returns bounded ordered IDs plus the complete matching
count. `query_ids_snapshot` returns the complete explicit matching ID set for
reviewed cross-page actions. The engine hydrates page rows within that same
transaction and returns product-facing types.

Filters apply before pagination. Search includes stored/imported and displayed
titles, provider IDs, uploader/channel metadata, URLs, paths, codecs, tags and source
membership titles. Favorites are explicit canonical IDs supplied by the host;
an empty favorite set matches nothing. Source membership is independent of folder
placement. Stored tag names and smart-tag kinds/values are searchable.

Unicode text and queries use the same Rust lowercase operation. This provides
Unicode lowercase substring matching, not accent removal, transliteration or
token stemming. Missing/corrupt schema returns a database error; the caller must
not represent that as an empty successful search.

For an already selected page, `query_match_reasons` uses the same text predicates
to return the highest priority matching field per requested item. It follows
indexed item and source keys from those IDs. It returns no reason when a later
hydration snapshot no longer matches the query.

Run the engine's `wp0341` focused tests for integration against its migrated
schema. Do not use an unadmitted production connection or run physical deletion
as a query test. A selection is explicit IDs, not permission to delete them.
