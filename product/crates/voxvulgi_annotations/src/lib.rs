//! Sourcebook annotations (WP-0359, WP-0364, WP-0360): the `sb_item`, `sb_note` and `sb_meta`
//! records, notes under the item, Hide everywhere, the item hash, the removal mark, tags and albums
//! (the engine's `tag` and `library_item_tag` tables, names, fold and album order keys) and
//! restore's fill-rule plans, as pure write plans.
//!
//! A plan holds the journal entry drafts and one conditional transaction over `$rows` that applies
//! the whole chunk only when every row's rev still equals the expected rev, and returns the current
//! revs so [`commit_outcome`] can tell Applied from Stale. No store, no file work here.

pub mod items;
pub mod notes;
pub mod operations;
pub mod order_key;
pub mod plan;
pub mod restore;
pub mod schema;
pub mod tags;
pub mod verify_rows;
pub mod depth;
pub mod face_review;
pub mod facial_tag;

pub use items::{plan_hash_set, plan_hashes_set, plan_hidden_set, plan_removed_set, ItemRow, ITEM_COMMIT_SQL, READ_ITEMS_SQL};
pub use notes::{normalise_note_text, note_key, plan_note_set, subject_note_key, NoteRow, NoteTarget, NOTE_COMMIT_SQL, READ_NOTE_SQL};
pub use operations::Operations;
pub use plan::{check_chunk_bytes, commit_outcome, draft, identity_key, replay, rows_param, CommitOutcome, ItemIdentity, PlanOutcome, Replay, SaveContext, WritePlan};
pub use restore::{plan_restore_items, plan_restore_notes, RestoreItemFields, RestoreTally};
pub use schema::{MAX_CHUNK_BYTES, MAX_ITEMS_PER_CHUNK, MAX_NOTE_CHARS, SCHEMA};
pub use tags::{
    check_tag_id, check_tags_per_item, fold_tag_name, link_key, nfc_text, normalise_display_name, normalise_tag_name, plan_restore_tag_defs, plan_restore_tag_links, plan_tag_define,
    plan_tag_links, plan_tag_move, plan_tag_state, LinkRow, RestoreTagFields, TagKind, TagRow, FOLD_HELD_REV, LINK_COMMIT_SQL, MAX_ACTIVE_ALBUMS,
    MAX_ACTIVE_TAGS, MAX_ALBUM_ITEMS, MAX_TAGS_PER_ITEM, MAX_TAG_CHARS, READ_LINKS_SQL, READ_TAGS_SQL, TAG_COMMIT_SQL, TAG_ITEM_INDEX, TAG_POS_INDEX,
    TAG_SCHEMA,
};
pub use verify_rows::row_fields;
