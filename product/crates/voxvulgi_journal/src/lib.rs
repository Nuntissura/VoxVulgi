//! Sourcebook safety copy (WP-0359; decisions journal-format and journal-location).
//!
//! One line per field change, RFC 8785 bytes from the shared asset `handshake_canonical_json`
//! (`jcs_bytes`, `jcs_from_slice`) plus `\n`, chained by the SHA-256 of the previous line. Lines go
//! to segments `sbj_<8 digits>.jsonl` in the primary folder (closed at 8 MiB since WP-0360 D8,
//! 64 MiB before) with one write and one `sync_data` per chunk; a checkpoint line follows every
//! 100 other lines; a background mirror copies whole lines to the mirror folder; `fold` replays the lines into the last value per field.
//! WP-0364: checkpoints name the store they belong to (`set_store_id`, `bound_store_id`); the
//! read-only source reader (`check_source`, `fold_source`) and `ItemFolder` serve restore and `vv`.
//! WP-0360: `fold` keys by (kind, subject, field) (`voxvulgi_kernel::subject_of`); `ItemFolder`
//! also folds each item's tag and album links; `DefinitionFolder` folds tag names and states.
//! WP-0361: `SubjectFolder` folds subjects, members, sources, source links and subject notes;
//! `ItemFolder` also folds each item's books and skips subject notes; unknown kinds are skipped and
//! counted.
//! WP-0365: `AdoptFolder` folds `capture.def` per capture id and `batch.def` per batch id.
//! WP-0362: `CalendarFolder` folds the eight calendar kinds into `FoldedCalendar`.
//! Appends happen only while the host holds a `SaveGuard`; the journal keeps its own mutex for
//! the file handle.

mod adopt;
pub mod binding;
mod calendar;
mod definitions;
mod file;
mod fold;
pub mod folder;
mod item_fold;
mod line;
mod mirror;
mod ophash;
mod source;
mod status;
mod subjects;

use std::fmt;
use std::path::PathBuf;
use voxvulgi_kernel::{ErrorCode, SbError};

pub use adopt::{AdoptDefinitions, AdoptFolder, BatchFacts, CaptureFacts};
pub use calendar::{AttachmentFacts, CalendarFolder, EventFacts, FoldedCalendar, ImportFacts, PlacementFacts, VaultLinkFacts};
pub use definitions::{DefinitionFolder, TagFacts};
pub use file::{Appended, Journal, JournalConfig, CHECKPOINT_EVERY, SEGMENT_MAX_BYTES};
pub use fold::{fold, Fold, FoldKey, FoldValue};
pub use item_fold::{BookFacts, ItemFacts, ItemFolder, LinkFacts, SourceIdentity};
pub use line::{decode_line, encode_canonical, encode_line, line_sha256, verify_chain, Line, MAX_LINE_BYTES, ZERO_PREV};
pub use ophash::canonical_sha256;
pub use source::{check_source, fold_source, Damage, SourceSummary};
pub use status::{same_volume, JournalStatus, MirrorStatus, STATUS_FILE};
pub use subjects::{unknown_kind_lines, MemberFacts, SourceFacts, SourceLinkFacts, SubjectDefinitions, SubjectFacts, SubjectFolder};

#[derive(Debug)]
pub enum JournalError {
    Unavailable { dir: PathBuf, reason: String },
    WriteFailed(String),
    Corrupt { segment: String, line: u64, reason: String },
    ChainBroken { seq: u64 },
    TooLarge { bytes: usize },
    IntegerTooLarge,
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JournalError::Unavailable { dir, reason } => write!(f, "safety copy folder {} is not available: {reason}", dir.display()),
            JournalError::WriteFailed(reason) => write!(f, "safety copy write failed: {reason}"),
            JournalError::Corrupt { segment, line, reason } => write!(f, "safety copy {segment} line {line} is damaged: {reason}"),
            JournalError::ChainBroken { seq } => write!(f, "safety copy chain is broken at line {seq}"),
            JournalError::TooLarge { bytes } => write!(f, "safety copy line or read of {bytes} bytes is too large"),
            JournalError::IntegerTooLarge => write!(f, "a number is larger than 9007199254740991"),
        }
    }
}

impl std::error::Error for JournalError {}

impl From<JournalError> for SbError {
    fn from(error: JournalError) -> SbError {
        match error {
            JournalError::Unavailable { .. } => SbError::new(
                ErrorCode::JournalUnavailable,
                format!("The Sourcebook safety copy folder is not available; check the folder in Options ({error})."),
            ),
            JournalError::TooLarge { .. } | JournalError::IntegerTooLarge => SbError::new(
                ErrorCode::TooLarge,
                format!("This change is too large for the safety copy; save less at once ({error})."),
            ),
            other => SbError::new(
                ErrorCode::JournalFailed,
                format!("The Sourcebook safety copy could not be written, so nothing was saved; try again or restart VoxVulgi ({other})."),
            ),
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use voxvulgi_kernel::{EntryDraft, EntryKind};

    /// A fresh folder inside the cargo target directory (next to the test executable), never in
    /// the user's folders. Left in place (standing rule: tests delete nothing).
    pub fn test_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let exe = std::env::current_exe().expect("test executable path");
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = exe
            .parent()
            .expect("deps folder")
            .join("wp0359_journal_test_dirs")
            .join(format!("{name}_{}_{nanos}_{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    pub const SAVE: &str = "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10";
    pub const OP: &str = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";

    pub fn note(item: &str, rev: u64, text: &str) -> EntryDraft {
        let mut key = serde_json::Map::new();
        for (k, v) in [("item_id", serde_json::json!(item)), ("media_path", serde_json::Value::Null), ("service", serde_json::Value::Null), ("media_id", serde_json::Value::Null), ("hash", serde_json::Value::Null)] {
            key.insert(k.into(), v);
        }
        EntryDraft {
            kind: EntryKind::NoteText,
            key,
            field: "text".into(),
            rev,
            after: serde_json::json!(text),
            save_id: SAVE.into(),
            op_id: Some(OP.into()),
            actor: "operator".into(),
            actor_verified: true,
            at_ms: 1_764_000_000_000,
        }
    }

    /// A tag line: `kind` with `key` {tag_id, tag_kind} (definitions) or the item key plus tag_id
    /// and tag_kind (links).
    pub fn tag_line(kind: EntryKind, item: Option<&str>, tag: &str, tag_kind: &str, rev: u64, after: serde_json::Value) -> EntryDraft {
        let mut d = match item {
            Some(item) => note(item, rev, ""),
            None => {
                let mut d = note("x", rev, "");
                d.key = serde_json::Map::new();
                d
            }
        };
        d.kind = kind;
        d.field = kind.field().unwrap().into();
        d.key.insert("tag_id".into(), serde_json::json!(tag));
        d.key.insert("tag_kind".into(), serde_json::json!(tag_kind));
        d.after = after;
        d
    }

    /// WP-0361: a line of `kind` whose key is exactly `pairs` (all strings).
    pub fn subject_line(kind: EntryKind, pairs: &[(&str, &str)], rev: u64, after: serde_json::Value) -> EntryDraft {
        let mut d = note("x", rev, "");
        d.key = pairs.iter().map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect();
        d.kind = kind;
        d.field = kind.field().unwrap().into();
        d.after = after;
        d
    }

    /// WP-0361: a note on a subject (key `{target_kind: 'subject', subject_id}`).
    pub fn subject_note(subject: &str, rev: u64, text: &str) -> EntryDraft {
        subject_line(EntryKind::NoteText, &[("target_kind", "subject"), ("subject_id", subject)], rev, serde_json::json!(text))
    }

    pub fn hidden(item: &str, rev: u64, value: bool) -> EntryDraft {
        let mut draft = note(item, rev, "");
        draft.kind = EntryKind::ItemHidden;
        draft.field = "hidden_everywhere".into();
        draft.after = serde_json::json!(value);
        draft
    }
}
