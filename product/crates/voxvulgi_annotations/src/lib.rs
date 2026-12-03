//! Sourcebook annotations (WP-0359, WP-0364): the `sb_item`, `sb_note` and `sb_meta` records,
//! notes under the item, Hide everywhere, the item hash, the removal mark and restore's fill-rule
//! plans, as pure write plans.
//!
//! A plan holds the journal entry drafts and one conditional transaction over `$rows` that applies
//! the whole chunk only when every row's rev still equals the expected rev, and returns the current
//! revs so [`commit_outcome`] can tell Applied from Stale. No store, no file work here.

pub mod items;
pub mod notes;
pub mod plan;
pub mod restore;
pub mod schema;

pub use items::{plan_hash_set, plan_hashes_set, plan_hidden_set, plan_removed_set, ItemRow, ITEM_COMMIT_SQL, READ_ITEMS_SQL};
pub use notes::{normalise_note_text, note_key, plan_note_set, NoteRow, NOTE_COMMIT_SQL, READ_NOTE_SQL};
pub use plan::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome, SaveContext, WritePlan};
pub use restore::{plan_restore_items, plan_restore_notes, RestoreItemFields, RestoreTally};
pub use schema::{MAX_CHUNK_BYTES, MAX_ITEMS_PER_CHUNK, MAX_NOTE_CHARS, SCHEMA};
