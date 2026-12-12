//! Tables of this crate (interface.gates.sb_host, interface.gates.sb_image_source): runtime state, not journaled.

/// `sb_host` (pacing state per host key) and `sb_image_source` (Sourcebook-owned image sources).
pub const GATE_SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_host TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_image_source TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
];
