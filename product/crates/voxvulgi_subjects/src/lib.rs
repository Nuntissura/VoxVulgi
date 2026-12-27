//! Sourcebook subjects (WP-0361, VV-0361-TD-004 to TD-032): subjects (person, group, brand,
//! other) with names, a begin date and state; members (persons in groups); sources (one per
//! profile link of the operator's YouTube, Instagram, TikTok and image subscriptions) and their
//! links to subjects; books (which library items belong to which subject, with per-book hide).
//!
//! Pure write plans (the conditional-commit shape of `voxvulgi_annotations`), reads over
//! `voxvulgi_kernel::StorePort`, read-only archiver reads, the book sync driver over the
//! [`sync::SyncHost`] trait, retire (delete, merge) and undo, and restore's planners. No engine,
//! no journal, no restore crate: only the host names the engine. Nothing here deletes a row:
//! unlink, leaving a book, leaving a group and deleting a subject keep their rows.

pub mod archiver;
pub mod book_plans;
pub mod names;
pub mod plan;
pub mod profile;
pub mod reads;
pub mod restore;
pub mod retire;
pub mod rows;
pub mod schema;
pub mod site;
pub mod sync;

#[cfg(test)]
pub(crate) mod test_support;

use voxvulgi_kernel::SbError;

pub use names::{is_spaced_letter, names_title, normalise_begin_date, normalise_names, SubjectName};
pub use profile::{added_link, profile_link, site_key, site_key_of, source_key, ProfileLink};
pub use rows::{book_key, link_key_of, member_key, BookBasis, BookDates, BookRow, LinkAdded, MemberRow, SourceLinkRow, SourceRow, SubjectRow};
pub use schema::{SubjectKind, MAX_ACTIVE_SUBJECTS, MAX_BOOK_ITEMS, MAX_LISTINGS, MAX_MEMBERS, MAX_NAMES, MAX_SOURCES, SUBJECT_SCHEMA};
pub use sync::{SubscriptionRef, SyncHost, SyncReport};

/// WP-0373: the subject id in `field` of a command's input: a UUID, answered lowercase; else INVALID_INPUT naming the field.
pub fn subject_id_input(input: &serde_json::Value, field: &str) -> Result<String, SbError> {
    let id = input.get(field).and_then(serde_json::Value::as_str).map(|t| t.trim().to_ascii_lowercase()).unwrap_or_default();
    if is_subject_id(&id) { Ok(id) } else { Err(SbError::invalid_input(format!("Send {field} as the id of a subject."))) }
}

/// True for a hyphenated 8-4-4-4-12 lowercase hex id (subject ids are host-made UUID v4).
pub fn is_subject_id(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// Refuses an id that is not a lowercase UUID.
pub fn check_subject_id(text: &str) -> Result<(), SbError> {
    if is_subject_id(text) {
        Ok(())
    } else {
        Err(SbError::invalid_input("Use a subject id that is a lowercase UUID; reload the subjects and try again."))
    }
}

/// True for a source key: 32 lowercase hex characters.
pub fn is_source_key(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Refuses a source key that is not 32 lowercase hex characters.
pub fn check_source_key(text: &str) -> Result<(), SbError> {
    if is_source_key(text) {
        Ok(())
    } else {
        Err(SbError::invalid_input("Use a source key of 32 lowercase hex characters; reload the sources and try again."))
    }
}

/// True for the hyphenated 8-4-4-4-12 hex form, any case (archiver ids stored as uuid values).
pub(crate) fn is_uuid_shape(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}
