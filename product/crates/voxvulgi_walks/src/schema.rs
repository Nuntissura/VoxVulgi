//! The two tables (decision schema), each additive; read by record key only, so no index. The host
//! runs them inside the schema step after `CALENDAR_SCHEMA`, timed as `walks_index_ms`.

pub const WALK_SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_walk TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_cell TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
];
