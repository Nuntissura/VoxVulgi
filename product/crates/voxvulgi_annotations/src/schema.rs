//! The Sourcebook tables of this packet and their limits (Appendix C, Appendix E).

/// Defined by the schema step after database readiness, each through `StorePort::define`.
/// The DEFINE TABLE form is the one spike 6 ran on the pinned server.
pub const SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_item TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_item_hash ON sb_item FIELDS hash;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_item_hidden ON sb_item FIELDS hidden_everywhere, item_created_at_ms;",
    "DEFINE TABLE IF NOT EXISTS sb_note TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_note_target ON sb_note FIELDS target_kind, target_id;",
    // WP-0364 (VV-0364-TD-005): sb_meta:store {store_id, created_at_ms} and sb_meta:upkeep.
    "DEFINE TABLE IF NOT EXISTS sb_meta TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
];

/// Characters of one note after line endings are normalised.
pub const MAX_NOTE_CHARS: usize = 20_000;
/// Items of one hide chunk.
pub const MAX_ITEMS_PER_CHUNK: usize = 200;
/// Journal bytes of one chunk ("chunk 200 rows or 256 KiB").
pub const MAX_CHUNK_BYTES: usize = 262_144;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_schema_is_additive_only() {
        assert_eq!(SCHEMA.len(), 6);
        assert_eq!(SCHEMA[5], "DEFINE TABLE IF NOT EXISTS sb_meta TYPE NORMAL SCHEMALESS PERMISSIONS NONE;", "sb_meta is the last statement");
        for statement in SCHEMA {
            assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
        }
    }
}
