//! The tables of the toolbox (VV-0373-TD-004, TD-010, TD-012), additive. The host defines them in
//! the schema step after `FETCH_SCHEMA` and `GATE_SCHEMA`.

/// `sb_site`: one row per site key, record key [`crate::site_record_key`] (read by key and by one scan).
pub const SITE_TABLE: &str = "DEFINE TABLE IF NOT EXISTS sb_site TYPE NORMAL SCHEMALESS PERMISSIONS NONE;";
pub const NOTICE_TABLE: &str = "DEFINE TABLE IF NOT EXISTS sb_notice TYPE NORMAL SCHEMALESS PERMISSIONS NONE;";
pub const SEARCH_TABLE: &str = "DEFINE TABLE IF NOT EXISTS sb_search TYPE NORMAL SCHEMALESS PERMISSIONS NONE;";
pub const BRANCH_TABLE: &str = "DEFINE TABLE IF NOT EXISTS sb_branch TYPE NORMAL SCHEMALESS PERMISSIONS NONE;";

/// Every statement of the toolbox's crates, in one list for the host's schema step: `sb_site`,
/// then the page cache, the visit rows and the picture-link index of `voxvulgi_pages`.
pub const TOOLBOX_SCHEMA: &[&str] = &[SITE_TABLE, voxvulgi_pages::PAGE_TABLE, voxvulgi_pages::VISIT_TABLE, voxvulgi_pages::FETCHED_LINK_INDEX, NOTICE_TABLE, BRANCH_TABLE, SEARCH_TABLE];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0373_schema_is_additive() {
        assert_eq!(TOOLBOX_SCHEMA, [
            "DEFINE TABLE IF NOT EXISTS sb_site TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE TABLE IF NOT EXISTS sb_page TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE TABLE IF NOT EXISTS sb_visit TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE INDEX IF NOT EXISTS idx_sb_fetched_link ON sb_fetched FIELDS picture_link;",
            "DEFINE TABLE IF NOT EXISTS sb_notice TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE TABLE IF NOT EXISTS sb_branch TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE TABLE IF NOT EXISTS sb_search TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
        ]);
        for statement in TOOLBOX_SCHEMA {
            assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
        }
    }
}
