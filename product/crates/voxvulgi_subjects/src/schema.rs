//! The packet-5 tables, their indexes, kinds and limits (lead decisions schema and subject-model;
//! VV-0361-TD-005, TD-023).

use serde::{Deserialize, Serialize};
use voxvulgi_kernel::SbError;

/// Defined by the host's schema step after the tag indexes, each through `StorePort::define`
/// (each passes `kernel::schema::is_additive`; no CONCURRENTLY).
pub const SUBJECT_SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_subject TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_member TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_source TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_source_link TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_book_item TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_subject_fold ON sb_subject FIELDS name_fold;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_member_person ON sb_member FIELDS person_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_member_group ON sb_member FIELDS group_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_source_link_source ON sb_source_link FIELDS source_key;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_source_link_subject ON sb_source_link FIELDS subject_id;",
    // D-2026-12-04-wp0361-book-index: item_id last, so ORDER BY book_when_ms DESC, item_id DESC
    // with LIMIT reads the index backward without sorting every row of the book.
    "DEFINE INDEX IF NOT EXISTS idx_sb_book_when ON sb_book_item FIELDS subject_id, in_book, hidden_in_book, book_when_ms, item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_book_item ON sb_book_item FIELDS item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_book_item_subject ON sb_book_item FIELDS subject_id, item_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_source_state ON sb_source FIELDS state, source_key;",
];

/// The state of an old job's account (service x): never read, linkable (WP-0363).
pub const OUT_OF_REACH: &str = "out_of_reach";

/// Active subjects per library (start value, open decision 4).
pub const MAX_ACTIVE_SUBJECTS: usize = 1_000;
/// Names of one subject.
pub const MAX_NAMES: usize = 32;
/// Linked members of one group.
pub const MAX_MEMBERS: usize = 50;
/// Linked sources of one subject.
pub const MAX_SOURCES: usize = 64;
/// WP-0373: linked listings (`sourcebook.source.add`) of one subject.
pub const MAX_LISTINGS: usize = 1_000;
/// Items in one book.
pub const MAX_BOOK_ITEMS: usize = 50_000;
/// Items of one book save (sync, book actions, restore).
pub const CHUNK_ITEMS: usize = 200;
/// Ids of one archiver or record-key read.
pub const READ_CHUNK: usize = 400;
/// Ids of one IN list (spike 8: bitmap index scans at 32 or fewer).
pub const IN_BATCH: usize = 32;
/// Profile links in the link list.
pub const MAX_LINK_LIST: usize = 2_000;
/// Member items of a source view ("Everything from this source").
pub const MAX_SOURCE_ITEMS: usize = 20_000;
/// Changes a retire run keeps for Undo.
pub const MAX_CHANGES: usize = 20_000;
/// The pause between two chunks of a run.
pub const CHUNK_PAUSE_MS: u64 = 50;

pub const SYNC_COMMAND: &str = "sourcebook.book.sync";
pub const RETIRE_COMMAND: &str = "sourcebook.subject.retire";
pub const LINK_COMMAND: &str = "sourcebook.source.link";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Person,
    Group,
    Brand,
    Other,
}

impl SubjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SubjectKind::Person => "person",
            SubjectKind::Group => "group",
            SubjectKind::Brand => "brand",
            SubjectKind::Other => "other",
        }
    }

    pub fn parse(text: &str) -> Result<SubjectKind, SbError> {
        match text {
            "person" => Ok(SubjectKind::Person),
            "group" => Ok(SubjectKind::Group),
            "brand" => Ok(SubjectKind::Brand),
            "other" => Ok(SubjectKind::Other),
            _ => Err(SbError::invalid_input(format!("'{text}' is not a subject kind; use person, group, brand or other."))),
        }
    }

    /// The noun of sentences ("person", "group", "brand", "subject").
    pub fn noun(self) -> &'static str {
        match self {
            SubjectKind::Other => "subject",
            kind => kind.as_str(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0361_subject_schema_is_additive() {
        assert_eq!(SUBJECT_SCHEMA.len(), 14);
        for statement in SUBJECT_SCHEMA {
            assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
            assert!(!statement.to_ascii_uppercase().contains("CONCURRENTLY"));
        }
        for table in ["sb_subject", "sb_member", "sb_source", "sb_source_link", "sb_book_item"] {
            assert!(SUBJECT_SCHEMA.contains(&format!("DEFINE TABLE IF NOT EXISTS {table} TYPE NORMAL SCHEMALESS PERMISSIONS NONE;").as_str()));
        }
        assert!(SUBJECT_SCHEMA.contains(&"DEFINE INDEX IF NOT EXISTS idx_sb_book_when ON sb_book_item FIELDS subject_id, in_book, hidden_in_book, book_when_ms, item_id;"));
        assert!(SUBJECT_SCHEMA.contains(&"DEFINE INDEX IF NOT EXISTS idx_sb_book_item_subject ON sb_book_item FIELDS subject_id, item_id;"));
        for kind in [SubjectKind::Person, SubjectKind::Group, SubjectKind::Brand, SubjectKind::Other] {
            assert_eq!(SubjectKind::parse(kind.as_str()).unwrap(), kind);
            assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!(kind.as_str()));
        }
        assert!(SubjectKind::parse("Person").is_err());
        assert_eq!((MAX_ACTIVE_SUBJECTS, MAX_NAMES, MAX_MEMBERS, MAX_SOURCES, MAX_BOOK_ITEMS), (1_000, 32, 50, 64, 50_000));
    }
}
