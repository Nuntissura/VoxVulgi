//! The bring-in tables and indexes (VV-0365-TD-032), each additive; the host runs them inside the
//! schema step after the subject DEFINEs and before the repair, timed as `adopt_index_ms`.

pub const ADOPT_SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_capture TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_adopt_batch TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_capture_day ON sb_capture FIELDS batch_id, claim_day, item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_capture_lane ON sb_capture FIELDS batch_id, lane, claim_day, item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_capture_item ON sb_capture FIELDS item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_capture_scrape ON sb_capture FIELDS scrape_id;",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0365_adopt_schema_is_additive() {
        assert_eq!(ADOPT_SCHEMA.len(), 6);
        for statement in ADOPT_SCHEMA {
            assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
            assert!(statement.contains("IF NOT EXISTS"), "{statement}");
        }
    }
}
