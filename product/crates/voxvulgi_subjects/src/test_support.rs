//! Unit-test helpers (ids, contexts, rows). The fake store and sync host of the run tests live in
//! `tests/fake` (WP-0361: the crate's src stays under 5,000 lines).

use crate::names::normalise_names;
use crate::rows::{BookBasis, BookDates, BookRow, SourceRow, SubjectRow};
use crate::schema::SubjectKind;
use voxvulgi_annotations::{ItemIdentity, SaveContext};

pub const OP: &str = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";
pub const OTHER: &str = "11111111-2222-4333-8444-555555555555";

/// A subject id for tests: `s(1)` = `00000000-0000-4000-8000-000000000001`.
pub fn s(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

pub fn ctx(op: &str) -> SaveContext {
    SaveContext { save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(), op_id: op.into(), op_hash: "a".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000 }
}

pub fn identity(id: &str) -> ItemIdentity {
    ItemIdentity { item_id: id.into(), media_path: Some(format!("D_media/{id}.mp4")), service: Some("youtube".into()), media_id: Some(format!("v{id}")), hash: None, created_at_ms: 1_700_000_000_000 }
}

pub fn subject_row(id: &str, kind: SubjectKind, names: &[&str], rev: u64) -> SubjectRow {
    let names = normalise_names(&names.iter().map(|n| (n.to_string(), true)).collect::<Vec<_>>()).unwrap();
    SubjectRow {
        subject_id: id.into(), kind, name: names[0].name.clone(), name_fold: names[0].fold.clone(), names, begin_date: None, sb_state: "active".into(),
        merged_into: None, rev, field_save: Default::default(), last_op_id: Some(OTHER.into()), last_op_hash: Some("b".repeat(64)),
    }
}

pub fn source_row(service: &str, link: &str, rev: u64) -> SourceRow {
    SourceRow {
        source_key: crate::profile::source_key(link), service: service.into(), profile_link: link.into(), profile_id: None, label: link.into(),
        via: "subscription".into(), state: "listed".into(), added_by: None, added_at_ms: None, added_verified: None, rev, field_save: Default::default(), last_op_id: Some(OTHER.into()), last_op_hash: None,
    }
}

pub fn book_row(subject: &str, item: &str, basis: BookBasis, hidden: bool, dates: BookDates) -> BookRow {
    let (when, when_basis) = dates.when();
    BookRow {
        subject_id: subject.into(), item_id: item.into(), in_book: basis.in_book(), basis, hidden_in_book: hidden, book_when_ms: when,
        when_basis: when_basis.into(), upload_at_ms: dates.upload_at_ms, item_created_at_ms: dates.item_created_at_ms, rev: 1,
        field_save: Default::default(), last_op_id: Some(OTHER.into()), last_op_hash: None,
    }
}
