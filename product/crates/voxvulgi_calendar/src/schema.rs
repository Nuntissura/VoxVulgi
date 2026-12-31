//! The calendar tables and indexes (VV-0362-TD-044), each additive; the host runs them inside the
//! schema step after `ADOPT_SCHEMA` and before the repair, timed as `calendar_index_ms`.

pub const CALENDAR_SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_event TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_event_origin TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_event_subject TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_placement TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_attachment TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_cal_import TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_vault_link TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_video_evidence TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_video_evidence_resolution TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_event_day ON sb_event FIELDS state, sort_day, event_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_event_import ON sb_event FIELDS import_id, label_basis, event_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_evsub_day ON sb_event_subject FIELDS subject_id, state, sort_day, event_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_evsub_event ON sb_event_subject FIELDS event_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_place_event ON sb_placement FIELDS event_id, state, item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_place_item ON sb_placement FIELDS item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_place_batch ON sb_placement FIELDS batch_id, item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_attach_event ON sb_attachment FIELDS event_id, state, added_at_ms, attachment_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_video_evidence_subject ON sb_video_evidence FIELDS subject_id, evidence_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_video_evidence_event ON sb_video_evidence FIELDS subject_id, event_id, evidence_id;",
];
