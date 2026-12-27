//! Pure write plans of the packet-5 records (VV-0361-TD-005, TD-008, TD-009, TD-014, TD-019,
//! TD-020, TD-032): each plan holds the journal drafts and one conditional transaction over
//! `$rows` (the commit shape of `voxvulgi_annotations`), and writes exactly the lines of decision
//! journal-kinds. Nothing is deleted: a member leaves by `linked` false, a source is unlinked by
//! `linked` false, an item leaves a book by `in_book` false with its row kept.

use crate::names::{names_value, normalise_begin_date, normalise_names};
use crate::profile::{source_key, ProfileLink};
use crate::rows::{book_key, link_key_of, link_value, member_key, BookBasis, BookDates, BookRow, LinkAdded, MemberRow, SourceLinkRow, SourceRow, SubjectRow};
use crate::schema::{SubjectKind, CHUNK_ITEMS};
use crate::{check_source_key, check_subject_id};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use voxvulgi_annotations::{check_chunk_bytes, draft, identity_key, replay, rows_param, ItemIdentity, PlanOutcome, Replay, SaveContext, WritePlan};
use voxvulgi_kernel::{EntryDraft, EntryKind, ErrorCode, ItemId, SbError};

/// Seats may propose new subjects, but cannot edit a book or bypass a matching name.
pub fn check_seat_create(input: &Value) -> Result<(), SbError> {
    if !input["subject_id"].is_null()
        || input.get("expected_rev").is_some_and(|v| v.as_u64() != Some(0))
        || input.get("confirm_duplicate").is_some_and(|v| v.as_bool() != Some(false))
    {
        return Err(SbError::new(ErrorCode::NotPermitted, "A seat can only create a new subject. Look up matching names before creating one."));
    }
    Ok(())
}

/// The conditional commit of `voxvulgi_annotations` (`commit_sql!`), for one table of this crate;
/// free text through `voxvulgi_kernel::text` (WP-0372).
macro_rules! commit_sql {
    ($table:literal) => {
        concat!(
            "LET $current = $rows.map(|$r| (SELECT VALUE rev FROM ONLY type::record('",
            $table,
            "', $r.key)) ?? 0); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record('",
            $table,
            "', $r.key) MERGE ",
            voxvulgi_kernel::text_merge!(),
            " RETURN NONE; }; }; RETURN $current;"
        )
    };
}

pub const SUBJECT_COMMIT_SQL: &str = commit_sql!("sb_subject");
pub const MEMBER_COMMIT_SQL: &str = commit_sql!("sb_member");
pub const SOURCE_COMMIT_SQL: &str = commit_sql!("sb_source");
pub const SOURCE_LINK_COMMIT_SQL: &str = commit_sql!("sb_source_link");
pub const BOOK_COMMIT_SQL: &str = commit_sql!("sb_book_item");
/// Subject notes go through the note planner and `voxvulgi_annotations::NOTE_COMMIT_SQL`.
pub use voxvulgi_annotations::NOTE_COMMIT_SQL;

pub(crate) fn plan_of(entries: Vec<EntryDraft>, commit_sql: &'static str, rows: Vec<(String, u64, Value)>) -> Result<PlanOutcome, SbError> {
    check_chunk_bytes(&entries)?;
    let (params, expected) = rows_param(rows);
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql, params, expected }))
}

fn key_of(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

/// The journal key of `subject.names`: `{subject_id, subject_kind}`.
pub fn names_key(subject_id: &str, kind: SubjectKind) -> Map<String, Value> {
    key_of(&[("subject_id", json!(subject_id)), ("subject_kind", json!(kind.as_str()))])
}

/// The journal key of `subject.info` and `subject.state`: `{subject_id}`.
pub fn subject_key(subject_id: &str) -> Map<String, Value> {
    key_of(&[("subject_id", json!(subject_id))])
}

/// The journal key of `subject.member`: `{group_id, person_id}`.
pub fn member_entry_key(group_id: &str, person_id: &str) -> Map<String, Value> {
    key_of(&[("group_id", json!(group_id)), ("person_id", json!(person_id))])
}

/// The journal key of `source.def`: `{source_key, service, profile_link}`.
pub fn source_entry_key(source: &SourceRow) -> Map<String, Value> {
    key_of(&[("source_key", json!(source.source_key)), ("service", json!(source.service)), ("profile_link", json!(source.profile_link))])
}

/// The journal key of `source.link`: `{subject_id, source_key, service, profile_link}`.
pub fn link_entry_key(subject_id: &str, source: &SourceRow) -> Map<String, Value> {
    let mut key = source_entry_key(source);
    key.insert("subject_id".into(), json!(subject_id));
    key
}

/// The journal key of `book.member` and `book.hidden`: the item identity plus `subject_id`.
pub fn book_entry_key(identity: &ItemIdentity, subject_id: &str) -> Map<String, Value> {
    let mut key = identity_key(identity, None);
    key.insert("subject_id".into(), json!(subject_id));
    key
}

fn subject_answer(row_id: &str, rev: u64, created: bool) -> Value {
    json!({"subject_id": row_id, "rev": rev, "created": created})
}

/// A short form of a subject for answers (`similar`).
pub fn subject_summary(row: &SubjectRow) -> Value {
    json!({"subject_id": row.subject_id, "kind": row.kind.as_str(), "name": row.name, "names": row.names_value(), "begin_date": row.begin_date, "state": row.state_text(), "rev": row.rev})
}

fn op_fields(fields: &mut Value, ctx: &SaveContext) {
    fields["last_op_id"] = json!(ctx.op_id);
    fields["last_op_hash"] = json!(ctx.op_hash);
    fields["actor"] = json!(ctx.actor);
    fields["updated_at_ms"] = json!(ctx.at_ms);
}

/// The fields of a new subject row (create and restore).
pub(crate) fn new_subject_fields(subject_id: &str, kind: SubjectKind, names: &[crate::names::SubjectName], begin_date: Option<&str>, state: &str, ctx: &SaveContext) -> Value {
    let (sb_state, merged_into) = match state.strip_prefix("merged:") {
        Some(into) => ("merged", json!(into)),
        None => (state, Value::Null),
    };
    let mut fields = json!({
        "subject_id": subject_id,
        "kind": kind.as_str(),
        "names": names,
        "name": names[0].name,
        "name_fold": names[0].fold,
        "begin_date": begin_date,
        "sb_state": sb_state,
        "merged_into": merged_into,
        "rev": 1,
        "field_save": {"subject_names": ctx.save_id, "subject_info": ctx.save_id, "subject_state": ctx.save_id},
        "created_at_ms": ctx.at_ms,
    });
    op_fields(&mut fields, ctx);
    fields
}

/// Plan `sourcebook.subject.define` (VV-0361-TD-005). `existing` None creates `new_id` of `kind`
/// with one `subject.names`, one `subject.info` and one `subject.state` line (rev 1); Some changes
/// its names and info (`subject.names` and/or `subject.info`, one each when changed).
///
/// `similar` is an active subject of `kind` whose display fold equals the new display name's fold
/// (prefer the one whose `last_op_id` is this operation): a create that meets it answers
/// NothingToDo `{similar: [summary]}` unless `confirm_duplicate`; the same operation answers its
/// stored outcome. A kind change is checked by the caller (`reads::check_kind_change`).
#[allow(clippy::too_many_arguments)]
pub fn plan_subject_define(
    new_id: &str,
    existing: Option<&SubjectRow>,
    names: &[(String, bool)],
    kind: SubjectKind,
    begin_date: Option<&str>,
    expected_rev: u64,
    similar: Option<&SubjectRow>,
    confirm_duplicate: bool,
    ctx: &SaveContext,
) -> Result<PlanOutcome, SbError> {
    let names = normalise_names(names)?;
    let begin_date = normalise_begin_date(begin_date)?;
    let Some(row) = existing else {
        check_subject_id(new_id)?;
        if let Some(holder) = similar.filter(|s| s.is_active() && s.kind == kind && s.name_fold == names[0].fold) {
            if replay(holder.last_op_id.as_deref(), holder.last_op_hash.as_deref(), ctx)? == Replay::Same {
                return Ok(PlanOutcome::AlreadyApplied(subject_answer(&holder.subject_id, holder.rev, holder.rev == 1)));
            }
            if !confirm_duplicate {
                return Ok(PlanOutcome::NothingToDo(json!({"similar": [subject_summary(holder)]})));
            }
        }
        if expected_rev != 0 {
            return Err(SbError::new(ErrorCode::RevConflict, format!("No subject {new_id} exists yet; send expected_rev 0 to create it.")));
        }
        let fields = new_subject_fields(new_id, kind, &names, begin_date.as_deref(), "active", ctx);
        let entries = vec![
            draft(EntryKind::SubjectNames, names_key(new_id, kind), 1, names_value(&names), ctx),
            draft(EntryKind::SubjectInfo, subject_key(new_id), 1, json!({"kind": kind.as_str(), "begin_date": begin_date}), ctx),
            draft(EntryKind::SubjectState, subject_key(new_id), 1, json!("active"), ctx),
        ];
        return plan_of(entries, SUBJECT_COMMIT_SQL, vec![(new_id.to_owned(), 0, fields)]);
    };
    check_subject_id(&row.subject_id)?;
    if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
        return Ok(PlanOutcome::AlreadyApplied(subject_answer(&row.subject_id, row.rev, false)));
    }
    if !row.is_active() {
        return Err(SbError::invalid_input(format!("{} was removed; bring it back with Undo before changing it.", row.name)));
    }
    if row.rev != expected_rev {
        return Err(SbError::new(ErrorCode::RevConflict, format!("{} changed elsewhere (current rev {}); reload it before saving.", row.name, row.rev)));
    }
    let names_changed = names_value(&names) != row.names_value();
    let info_changed = kind != row.kind || begin_date != row.begin_date;
    if !names_changed && !info_changed {
        return Ok(PlanOutcome::NothingToDo(subject_answer(&row.subject_id, row.rev, false)));
    }
    let rev = row.rev + 1;
    let mut fields = json!({"rev": rev, "sb_state": "active"});
    let mut field_save = Map::new();
    let mut entries = Vec::new();
    if names_changed {
        fields["names"] = json!(names);
        fields["name"] = json!(names[0].name);
        fields["name_fold"] = json!(names[0].fold);
        field_save.insert("subject_names".into(), json!(ctx.save_id));
        entries.push(draft(EntryKind::SubjectNames, names_key(&row.subject_id, kind), rev, names_value(&names), ctx));
    }
    if info_changed {
        fields["kind"] = json!(kind.as_str());
        fields["begin_date"] = json!(begin_date);
        field_save.insert("subject_info".into(), json!(ctx.save_id));
        entries.push(draft(EntryKind::SubjectInfo, subject_key(&row.subject_id), rev, json!({"kind": kind.as_str(), "begin_date": begin_date}), ctx));
    }
    fields["field_save"] = Value::Object(field_save);
    op_fields(&mut fields, ctx);
    plan_of(entries, SUBJECT_COMMIT_SQL, vec![(row.subject_id.clone(), row.rev, fields)])
}

/// `active`, `deleted` or `merged:<another subject id>`.
pub(crate) fn parse_state(state: &str, own_id: &str) -> Result<(&'static str, Option<String>), SbError> {
    match state {
        "active" => Ok(("active", None)),
        "deleted" => Ok(("deleted", None)),
        _ => match state.strip_prefix("merged:") {
            Some(into) if crate::is_subject_id(into) && into != own_id => Ok(("merged", Some(into.to_owned()))),
            _ => Err(SbError::invalid_input(format!("'{state}' is not a subject state; use active, deleted or merged:<another subject id>."))),
        },
    }
}

/// Plan a subject's state (`active`, `deleted` or `merged:<subject_id>`): one `subject.state` line.
pub fn plan_subject_state(row: &SubjectRow, state: &str, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    check_subject_id(&row.subject_id)?;
    let (sb_state, into) = parse_state(state, &row.subject_id)?;
    let value = |rev: u64, now: &str| json!({"subject_id": row.subject_id, "state": now, "rev": rev});
    if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
        return Ok(PlanOutcome::AlreadyApplied(value(row.rev, &row.state_text())));
    }
    if row.state_text() == state {
        return Ok(PlanOutcome::NothingToDo(value(row.rev, state)));
    }
    let rev = row.rev + 1;
    let mut fields = json!({"sb_state": sb_state, "merged_into": into, "rev": rev, "field_save": {"subject_state": ctx.save_id}});
    op_fields(&mut fields, ctx);
    let entries = vec![draft(EntryKind::SubjectState, subject_key(&row.subject_id), rev, json!(state), ctx)];
    plan_of(entries, SUBJECT_COMMIT_SQL, vec![(row.subject_id.clone(), row.rev, fields)])
}

/// Plan `sourcebook.member.set` (VV-0361-TD-008): a person into a group (`linked` true) or out
/// (`linked` false, the row kept). Only a person into a group, never into itself; linking needs both
/// active. One `subject.member` line. The 50-member limit is checked by the caller
/// (`reads::check_member_room`). Answers `{changed, rev}`.
pub fn plan_member(group: &SubjectRow, person: &SubjectRow, row: Option<&MemberRow>, linked: bool, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    check_subject_id(&group.subject_id)?;
    check_subject_id(&person.subject_id)?;
    if group.subject_id == person.subject_id {
        return Err(SbError::invalid_input("A subject cannot be a member of itself."));
    }
    if group.kind != SubjectKind::Group {
        return Err(SbError::invalid_input(format!("{} is a {}; members can be added only to a group.", group.name, group.kind.noun())));
    }
    if person.kind != SubjectKind::Person {
        return Err(SbError::invalid_input(format!("{} is a {}; only a person can be a member of a group.", person.name, person.kind.noun())));
    }
    if let Some(row) = row {
        if row.group_id != group.subject_id || row.person_id != person.subject_id {
            return Err(SbError::invalid_input("The member row belongs to another group or person; reload and try again."));
        }
        if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
            return Ok(PlanOutcome::AlreadyApplied(json!({"changed": true, "rev": row.rev})));
        }
    }
    let now = row.is_some_and(|r| r.linked);
    if now == linked {
        return Ok(PlanOutcome::NothingToDo(json!({"changed": false, "rev": row.map(|r| r.rev).unwrap_or(0)})));
    }
    if linked && (!group.is_active() || !person.is_active()) {
        return Err(SbError::invalid_input("Both the group and the person must be active; bring them back with Undo first."));
    }
    let expected = row.map(|r| r.rev).unwrap_or(0);
    let rev = expected + 1;
    let mut fields = json!({
        "group_id": group.subject_id, "person_id": person.subject_id, "linked": linked, "rev": rev,
        "field_save": {"member_linked": ctx.save_id},
    });
    if row.is_none() {
        fields["created_at_ms"] = json!(ctx.at_ms);
    }
    op_fields(&mut fields, ctx);
    let entries = vec![draft(EntryKind::SubjectMember, member_entry_key(&group.subject_id, &person.subject_id), rev, json!(linked), ctx)];
    plan_of(entries, MEMBER_COMMIT_SQL, vec![(member_key(&group.subject_id, &person.subject_id), expected, fields)])
}

/// Plan the definition of a source (VV-0361-TD-009): a source not defined yet is written with its
/// profile link, profile id, `label`, via `subscription` and state `listed` (one `source.def`
/// line); a defined source is left as it is, except that a profile id it lacks is added. Answers
/// `{source_key, created}`.
pub fn plan_source_def(row: Option<&SourceRow>, link: &ProfileLink, label: &str, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let key = source_key(&link.link);
    if !crate::profile::SERVICES.contains(&link.service.as_str()) {
        return Err(SbError::invalid_input(format!("'{}' is not a service; use youtube, instagram, tiktok or image.", link.service)));
    }
    if link.link.is_empty() || link.link.chars().count() > 2_048 {
        return Err(SbError::invalid_input("A profile link has 1 to 2,048 characters."));
    }
    let label: String = label.trim().chars().take(256).collect();
    if let Some(row) = row {
        if row.source_key != key {
            return Err(SbError::invalid_input("The source row belongs to another profile link; reload and try again."));
        }
        if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
            return Ok(PlanOutcome::AlreadyApplied(json!({"source_key": key, "created": row.rev == 1})));
        }
        let Some(profile_id) = link.profile_id.as_ref().filter(|_| row.profile_id.is_none()) else {
            return Ok(PlanOutcome::NothingToDo(json!({"source_key": key, "created": false})));
        };
        let mut updated = row.clone();
        updated.profile_id = Some(profile_id.clone());
        let rev = row.rev + 1;
        let mut fields = json!({"profile_id": profile_id, "rev": rev, "field_save": {"source_def": ctx.save_id}});
        op_fields(&mut fields, ctx);
        let entries = vec![draft(EntryKind::SourceDef, source_entry_key(row), rev, updated.def_value(), ctx)];
        return plan_of(entries, SOURCE_COMMIT_SQL, vec![(key, row.rev, fields)]);
    }
    let source = SourceRow {
        source_key: key.clone(), service: link.service.clone(), profile_link: link.link.clone(), profile_id: link.profile_id.clone(),
        label, via: "subscription".into(), state: "listed".into(), added_by: None, added_at_ms: None, added_verified: None, rev: 1, field_save: Default::default(), last_op_id: None, last_op_hash: None,
    };
    plan_of(
        vec![draft(EntryKind::SourceDef, source_entry_key(&source), 1, source.def_value(), ctx)],
        SOURCE_COMMIT_SQL,
        vec![(key, 0, new_source_fields(&source, ctx))],
    )
}

/// The fields of a new source row (the added facts only for an added source, WP-0373).
pub fn new_source_fields(source: &SourceRow, ctx: &SaveContext) -> Value {
    let mut fields = json!({
        "source_key": source.source_key, "service": source.service, "profile_link": source.profile_link, "profile_id": source.profile_id,
        "label": source.label, "via": source.via, "state": source.state, "rev": 1, "field_save": {"source_def": ctx.save_id},
        "created_at_ms": ctx.at_ms,
    });
    if let Some(by) = &source.added_by {
        fields["added_by"] = json!(by);
        fields["added_at_ms"] = json!(source.added_at_ms);
        fields["added_verified"] = json!(source.added_verified.unwrap_or(false));
    }
    op_fields(&mut fields, ctx);
    fields
}

/// WP-0373: the fields of a source link write at `rev` (a new row when `new`); the added facts
/// are written only when given (else the row keeps its own).
pub fn link_fields(subject_id: &str, source_key: &str, linked: bool, rev: u64, new: bool, added: Option<&LinkAdded>, ctx: &SaveContext) -> Value {
    let mut fields = json!({"subject_id": subject_id, "source_key": source_key, "linked": linked, "rev": rev, "field_save": {"source_linked": ctx.save_id}});
    if new {
        fields["synced_at_ms"] = Value::Null;
        fields["sync"] = json!({});
        fields["created_at_ms"] = json!(ctx.at_ms);
    }
    if let Some(added) = added {
        fields["added_by"] = json!(added.added_by);
        fields["added_at_ms"] = json!(added.added_at_ms);
        fields["added_verified"] = json!(added.added_verified);
        fields["added_via"] = json!(added.via);
        fields["note"] = json!(added.note);
        fields["listing"] = json!(added.listing);
    }
    op_fields(&mut fields, ctx);
    fields
}

/// Plan the operator's linking (`linked` true) or unlinking (`linked` false, the row kept) of one
/// source to one subject: one `source.link` line. Linking needs an active subject; the 64-source
/// limit is checked by the caller (`reads::check_source_room`). WP-0373: the operator's link
/// counts, so linking a listing of `sourcebook.source.add` clears its mark (its added facts
/// stay); unlinking keeps the row as it is. Answers `{source_key, changed, rev}`.
pub fn plan_source_link(subject: &SubjectRow, source: &SourceRow, row: Option<&SourceLinkRow>, linked: bool, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let counting = row.and_then(SourceLinkRow::added).filter(|a| linked && a.listing).map(|a| LinkAdded { listing: false, ..a });
    plan_source_link_as(subject, source, row, linked, counting.as_ref(), ctx)
}

/// WP-0373: plan a link as `linked` with the added facts `added` (None: the row keeps its own):
/// `sourcebook.source.add` (a listing), merge and Undo (a link moved or put back as it was). One
/// `source.link` line whose after is [`link_value`]; nothing to do when the row already is so.
pub fn plan_source_link_as(subject: &SubjectRow, source: &SourceRow, row: Option<&SourceLinkRow>, linked: bool, added: Option<&LinkAdded>, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    check_subject_id(&subject.subject_id)?;
    check_source_key(&source.source_key)?;
    if let Some(row) = row {
        if row.subject_id != subject.subject_id || row.source_key != source.source_key {
            return Err(SbError::invalid_input("The link row belongs to another subject or source; reload and try again."));
        }
        if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
            return Ok(PlanOutcome::AlreadyApplied(json!({"source_key": source.source_key, "changed": true, "rev": row.rev})));
        }
    }
    let now = (row.is_some_and(|r| r.linked), row.and_then(SourceLinkRow::added));
    let wanted = added.cloned().or_else(|| now.1.clone());
    if now.0 == linked && now.1 == wanted {
        return Ok(PlanOutcome::NothingToDo(json!({"source_key": source.source_key, "changed": false, "rev": row.map(|r| r.rev).unwrap_or(0)})));
    }
    if linked && !subject.is_active() {
        return Err(SbError::invalid_input(format!("{} was removed; bring it back with Undo before linking.", subject.name)));
    }
    let expected = row.map(|r| r.rev).unwrap_or(0);
    let rev = expected + 1;
    let fields = link_fields(&subject.subject_id, &source.source_key, linked, rev, row.is_none(), added, ctx);
    let entries = vec![draft(EntryKind::SourceLink, link_entry_key(&subject.subject_id, source), rev, link_value(linked, wanted.as_ref()), ctx)];
    plan_of(entries, SOURCE_LINK_COMMIT_SQL, vec![(link_key_of(&subject.subject_id, &source.source_key), expected, fields)])
}

/// The fields of a book row write (new rows carry every field).
fn book_fields(row: Option<&BookRow>, subject_id: &str, item_id: &str, basis: &BookBasis, hidden: bool, dates: &BookDates, rev: u64, field_save: Map<String, Value>, ctx: &SaveContext) -> Value {
    let (when, when_basis) = dates.when();
    let mut fields = json!({
        "subject_id": subject_id, "item_id": item_id, "basis": basis.normalised(), "in_book": basis.in_book(),
        "hidden_in_book": hidden, "book_when_ms": when, "when_basis": when_basis, "upload_at_ms": dates.upload_at_ms,
        "item_created_at_ms": dates.item_created_at_ms, "rev": rev, "field_save": Value::Object(field_save),
    });
    if row.is_none() {
        fields["created_at_ms"] = json!(ctx.at_ms);
    }
    op_fields(&mut fields, ctx);
    fields
}

/// Plan one chunk of book rows of one active subject (sync, book actions, merge, undo): per item
/// `(identity, current row, wanted basis (None keeps the current), wanted hidden (None keeps the
/// current), the dates)`, 1 to 200 items. Rows whose basis, hide and dates all equal are left out;
/// one `book.member` line per basis change and one `book.hidden` line per hide change (a dates-only
/// change writes the row without a line: upload dates are the archiver's facts, not journaled). An
/// item without a row and without a wanted basis that brings it into the book writes nothing.
/// Answers `{changed, unchanged, journal_seqs, retries}`.
#[allow(clippy::type_complexity)]
pub fn plan_book(items: &[(ItemIdentity, Option<BookRow>, Option<BookBasis>, Option<bool>, BookDates)], subject: &SubjectRow, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    check_subject_id(&subject.subject_id)?;
    if items.is_empty() {
        return Err(SbError::invalid_input("Choose at least one item for the book."));
    }
    if items.len() > CHUNK_ITEMS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("Send at most {CHUNK_ITEMS} items to a book at once ({} were sent).", items.len())));
    }
    if !subject.is_active() {
        return Err(SbError::invalid_input(format!("{} was removed; bring it back with Undo before changing its book.", subject.name)));
    }
    let mut seen = BTreeSet::new();
    let (mut applied, mut unchanged, mut rows, mut entries) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (identity, current, wanted_basis, wanted_hidden, dates) in items {
        let id = ItemId::try_from(identity.item_id.as_str())?;
        if !seen.insert(id.clone()) {
            return Err(SbError::invalid_input(format!("Item {id} is listed twice for one book; send each item once.")));
        }
        if let Some(row) = current {
            if row.subject_id != subject.subject_id || row.item_id != id.as_str() {
                return Err(SbError::invalid_input(format!("The book row of item {id} belongs to another subject or item; reload and try again.")));
            }
            if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
                applied.push(id.to_string());
                continue;
            }
        }
        let now_basis = current.as_ref().map(|r| r.basis.normalised()).unwrap_or_default();
        let basis = wanted_basis.as_ref().map(BookBasis::normalised).unwrap_or_else(|| now_basis.clone());
        let now_hidden = current.as_ref().is_some_and(|r| r.hidden_in_book);
        let hidden = wanted_hidden.unwrap_or(now_hidden);
        if current.is_none() && !basis.in_book() && !hidden {
            unchanged.push(id.to_string());
            continue;
        }
        let basis_change = current.is_none() || basis != now_basis;
        let hidden_change = hidden != now_hidden || (current.is_none() && hidden);
        let dates_change = current.as_ref().is_some_and(|r| {
            let (when, when_basis) = dates.when();
            r.book_when_ms != when || r.when_basis != when_basis || r.upload_at_ms != dates.upload_at_ms || r.item_created_at_ms != dates.item_created_at_ms || r.in_book != basis.in_book()
        });
        if !basis_change && !hidden_change && !dates_change {
            unchanged.push(id.to_string());
            continue;
        }
        let expected = current.as_ref().map(|r| r.rev).unwrap_or(0);
        let rev = expected + 1;
        let mut field_save = Map::new();
        let key = book_entry_key(identity, &subject.subject_id);
        if basis_change {
            field_save.insert("book_basis".into(), json!(ctx.save_id));
            entries.push(draft(EntryKind::BookMember, key.clone(), rev, basis.value(), ctx));
        }
        if hidden_change {
            field_save.insert("book_hidden".into(), json!(ctx.save_id));
            entries.push(draft(EntryKind::BookHidden, key, rev, json!(hidden), ctx));
        }
        rows.push((book_key(&subject.subject_id, id.as_str()), expected, book_fields(current.as_ref(), &subject.subject_id, id.as_str(), &basis, hidden, dates, rev, field_save, ctx)));
    }
    if rows.is_empty() {
        let value = json!({"changed": applied, "unchanged": unchanged, "journal_seqs": null, "retries": 0});
        return Ok(if applied.is_empty() { PlanOutcome::NothingToDo(value) } else { PlanOutcome::AlreadyApplied(value) });
    }
    plan_of(entries, BOOK_COMMIT_SQL, rows)
}

/// Write the sync statistics of source links (`synced_at_ms`, `sync`) without a journal line (they
/// are the archiver's counts, read again on each sync); used only when the counts changed.
pub fn plan_link_stats(rows: &[(SourceLinkRow, Value)], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let mut out = Vec::new();
    for (row, sync) in rows {
        if &row.sync == sync {
            continue;
        }
        let fields = json!({"sync": sync, "synced_at_ms": ctx.at_ms, "rev": row.rev + 1, "updated_at_ms": ctx.at_ms});
        out.push((link_key_of(&row.subject_id, &row.source_key), row.rev, fields));
    }
    if out.is_empty() {
        return Ok(PlanOutcome::NothingToDo(json!({"changed": 0})));
    }
    plan_of(Vec::new(), SOURCE_LINK_COMMIT_SQL, out)
}

/// WP-0365 (VV-0365-TD-022): a source to define directly (not from a subscription): an old job's
/// roster account is service `x`, profile link `x:@<handle lowercase>`, via `old_job`, state
/// `out_of_reach`. The subscription values (the four services, via `subscription`, state `listed`)
/// are accepted too.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceDefInput {
    pub service: String,
    pub profile_link: String,
    pub profile_id: Option<String>,
    pub label: String,
    pub via: String,
    pub state: String,
}

/// The values a directly defined source may carry: (service, via, state).
fn source_values_allowed(def: &SourceDefInput) -> bool {
    let subscription = crate::profile::SERVICES.contains(&def.service.as_str()) && def.via == "subscription" && def.state == "listed";
    let old_job = def.service == "x" && def.via == "old_job" && def.state == "out_of_reach" && def.profile_link.starts_with("x:@");
    subscription || old_job
}

/// WP-0365: plan `source.def` lines for `defs` (at most `CHUNK_ITEMS`): a new source is created; an
/// existing one whose `{profile_id, label, via, state}` differs is updated (rev + 1); one equal to
/// its def writes nothing. Answers `NothingToDo({defined: 0})` when nothing differs.
pub fn plan_source_defs(port: &dyn voxvulgi_kernel::StorePort, defs: &[SourceDefInput], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    if defs.len() > CHUNK_ITEMS {
        return Err(SbError::invalid_input(format!("Define at most {CHUNK_ITEMS} sources at once.")));
    }
    for def in defs {
        if !source_values_allowed(def) {
            return Err(SbError::invalid_input(format!("'{}' with via '{}' and state '{}' is not a source this version defines.", def.service, def.via, def.state)));
        }
        if def.profile_link.is_empty() || def.profile_link.chars().count() > 2_048 {
            return Err(SbError::invalid_input("A profile link has 1 to 2,048 characters."));
        }
    }
    let keys: Vec<String> = defs.iter().map(|d| source_key(&d.profile_link)).collect();
    let existing = crate::rows::source_rows(port, &keys)?;
    let (mut entries, mut rows, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (def, key) in defs.iter().zip(keys) {
        if !seen.insert(key.clone()) {
            continue;
        }
        let label: String = def.label.trim().chars().take(256).collect();
        let held = existing.iter().find(|r| r.source_key == key);
        // WP-0373: a source `sourcebook.source.add` listed first keeps who added it (the row keeps
        // those fields, so the line and the compare carry them too).
        let wanted = SourceRow {
            source_key: key.clone(), service: def.service.clone(), profile_link: def.profile_link.clone(), profile_id: def.profile_id.clone(),
            label, via: def.via.clone(), state: def.state.clone(), added_by: held.and_then(|r| r.added_by.clone()), added_at_ms: held.and_then(|r| r.added_at_ms),
            added_verified: held.and_then(|r| r.added_verified), rev: 1, field_save: Default::default(), last_op_id: None, last_op_hash: None,
        };
        match held {
            None => {
                entries.push(draft(EntryKind::SourceDef, source_entry_key(&wanted), 1, wanted.def_value(), ctx));
                rows.push((key, 0, new_source_fields(&wanted, ctx)));
            }
            Some(row) if row.def_value() == wanted.def_value() => {}
            Some(row) => {
                let rev = row.rev + 1;
                let mut fields = json!({"profile_id": wanted.profile_id, "label": wanted.label, "via": wanted.via, "state": wanted.state, "rev": rev, "field_save": {"source_def": ctx.save_id}});
                op_fields(&mut fields, ctx);
                entries.push(draft(EntryKind::SourceDef, source_entry_key(row), rev, wanted.def_value(), ctx));
                rows.push((key, row.rev, fields));
            }
        }
    }
    if entries.is_empty() {
        return Ok(PlanOutcome::NothingToDo(json!({"defined": 0})));
    }
    plan_of(entries, SOURCE_COMMIT_SQL, rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{book_row, ctx, identity, s, source_row, subject_row, OP, OTHER};

    fn planned(outcome: PlanOutcome) -> WritePlan {
        match outcome {
            PlanOutcome::Planned(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        }
    }

    fn input(names: &[&str]) -> Vec<(String, bool)> {
        names.iter().map(|n| (n.to_string(), true)).collect()
    }

    #[test]
    fn wp0361_plan_subject_define_lines() {
        // create: three lines, rev 1, the row complete
        let id = s(1);
        let plan = planned(plan_subject_define(&id, None, &input(&["Summer", "\u{C368}\u{BA38}"]), SubjectKind::Person, Some("2004"), 0, None, false, &ctx(OP)).unwrap());
        assert_eq!(plan.entries.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["subject.names", "subject.info", "subject.state"]);
        assert!(plan.entries.iter().all(|e| e.rev == 1 && e.field == e.kind.field().unwrap()));
        assert_eq!(serde_json::Value::Object(plan.entries[0].key.clone()), json!({"subject_id": id, "subject_kind": "person"}));
        assert_eq!(plan.entries[0].after, json!([{"name": "Summer", "match": true}, {"name": "\u{C368}\u{BA38}", "match": true}]));
        assert_eq!(plan.entries[1].after, json!({"kind": "person", "begin_date": "2004"}));
        assert_eq!(plan.entries[2].after, json!("active"));
        let row = &plan.params["rows"][0];
        assert_eq!((row["key"].clone(), row["expected_rev"].clone()), (json!(id), json!(0)));
        let (f, t) = (&row["fields"], &row["text"]);
        assert_eq!((t["name"].clone(), t["name_fold"].clone(), f["sb_state"].clone(), f["rev"].clone()), (json!("~Summer"), json!("~summer"), json!("active"), json!(1)));
        assert_eq!((t["begin_date"].clone(), t["actor"].clone(), t["names"][1]["name"].clone(), t["names"][1]["match"].clone()), (json!("~2004"), json!("~operator"), json!("~\u{C368}\u{BA38}"), json!(true)));
        assert!(f.get("name").is_none() && f.get("names").is_none() && f.get("begin_date").is_none(), "free text only guarded (WP-0372)");
        assert_eq!(f["field_save"], json!({"subject_names": ctx(OP).save_id, "subject_info": ctx(OP).save_id, "subject_state": ctx(OP).save_id}));
        assert_eq!(plan.commit_sql, SUBJECT_COMMIT_SQL);
        // the same display fold of an active subject of the kind: similar, unless confirmed
        let held = subject_row(&s(2), SubjectKind::Person, &["SUMMER"], 3);
        match plan_subject_define(&id, None, &input(&["summer"]), SubjectKind::Person, None, 0, Some(&held), false, &ctx(OP)).unwrap() {
            PlanOutcome::NothingToDo(v) => assert_eq!(v["similar"][0]["subject_id"], json!(s(2))),
            other => panic!("{other:?}"),
        }
        assert!(matches!(plan_subject_define(&id, None, &input(&["summer"]), SubjectKind::Person, None, 0, Some(&held), true, &ctx(OP)).unwrap(), PlanOutcome::Planned(_)));
        // another kind is not similar
        assert!(matches!(plan_subject_define(&id, None, &input(&["summer"]), SubjectKind::Group, None, 0, Some(&held), false, &ctx(OP)).unwrap(), PlanOutcome::Planned(_)));
        // the same operation returns its stored outcome
        let mut created = subject_row(&s(2), SubjectKind::Person, &["Summer"], 1);
        created.last_op_id = Some(OP.into());
        created.last_op_hash = Some("a".repeat(64));
        assert!(matches!(plan_subject_define(&id, None, &input(&["Summer"]), SubjectKind::Person, None, 0, Some(&created), false, &ctx(OP)).unwrap(), PlanOutcome::AlreadyApplied(_)));
        // limits and ids
        let many: Vec<String> = (0..33).map(|i| format!("n{i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(plan_subject_define(&id, None, &input(&refs), SubjectKind::Person, None, 0, None, false, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(plan_subject_define(&id, None, &input(&[&"x".repeat(65)]), SubjectKind::Person, None, 0, None, false, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(plan_subject_define("not-a-uuid", None, &input(&["a"]), SubjectKind::Person, None, 0, None, false, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(plan_subject_define(&id, None, &input(&["a"]), SubjectKind::Person, None, 2, None, false, &ctx(OP)).unwrap_err().code, ErrorCode::RevConflict);

        // rename: one subject.names line; info: one subject.info line; both: two lines
        let row = subject_row(&id, SubjectKind::Person, &["Summer"], 3);
        let rename = planned(plan_subject_define(&id, Some(&row), &input(&["Summer", "\u{C368}\u{BA38}"]), SubjectKind::Person, None, 3, None, false, &ctx(OP)).unwrap());
        assert_eq!(rename.entries.iter().map(|e| (e.kind.as_str(), e.rev)).collect::<Vec<_>>(), [("subject.names", 4)]);
        assert_eq!(rename.params["rows"][0]["fields"]["field_save"], json!({"subject_names": ctx(OP).save_id}));
        assert_eq!(rename.params["rows"][0]["expected_rev"], 3);
        let info = planned(plan_subject_define(&id, Some(&row), &input(&["Summer"]), SubjectKind::Person, Some("2004-11-30"), 3, None, false, &ctx(OP)).unwrap());
        assert_eq!(info.entries.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["subject.info"]);
        assert_eq!(info.entries[0].after, json!({"kind": "person", "begin_date": "2004-11-30"}));
        let kind = planned(plan_subject_define(&id, Some(&row), &input(&["Sun"]), SubjectKind::Other, None, 3, None, false, &ctx(OP)).unwrap());
        assert_eq!(kind.entries.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["subject.names", "subject.info"]);
        assert_eq!(kind.entries[0].key["subject_kind"], json!("other"));
        // nothing changed; stale rev; removed subject
        assert!(matches!(plan_subject_define(&id, Some(&row), &input(&["Summer"]), SubjectKind::Person, None, 3, None, false, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        assert_eq!(plan_subject_define(&id, Some(&row), &input(&["Sun"]), SubjectKind::Person, None, 2, None, false, &ctx(OP)).unwrap_err().code, ErrorCode::RevConflict);
        let mut gone = row.clone();
        gone.sb_state = "deleted".into();
        assert_eq!(plan_subject_define(&id, Some(&gone), &input(&["Sun"]), SubjectKind::Person, None, 3, None, false, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);

        // state: one line; merged needs another subject id
        let state = planned(plan_subject_state(&row, &format!("merged:{}", s(9)), &ctx(OP)).unwrap());
        assert_eq!(state.entries.iter().map(|e| (e.kind.as_str(), e.after.clone())).collect::<Vec<_>>(), [("subject.state", json!(format!("merged:{}", s(9))))]);
        assert_eq!(state.params["rows"][0]["fields"]["sb_state"], "merged");
        assert_eq!(state.params["rows"][0]["fields"]["merged_into"], json!(s(9)));
        assert!(plan_subject_state(&row, &format!("merged:{id}"), &ctx(OP)).is_err());
        assert!(plan_subject_state(&row, "gone", &ctx(OP)).is_err());
        assert!(matches!(plan_subject_state(&row, "active", &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        let mut other_op = row.clone();
        other_op.last_op_id = Some(OP.into());
        other_op.last_op_hash = Some("b".repeat(64));
        assert_eq!(plan_subject_state(&other_op, "deleted", &ctx(OP)).unwrap_err().code, ErrorCode::OperationReused);
        let _ = OTHER;
    }

    #[test]
    fn wp0361_plan_member_rules() {
        let group = subject_row(&s(1), SubjectKind::Group, &["ODD YOUTH"], 1);
        let person = subject_row(&s(2), SubjectKind::Person, &["Summer"], 1);
        let brand = subject_row(&s(3), SubjectKind::Brand, &["Label"], 1);
        let other_group = subject_row(&s(4), SubjectKind::Group, &["Other"], 1);
        let plan = planned(plan_member(&group, &person, None, true, &ctx(OP)).unwrap());
        assert_eq!(plan.entries.len(), 1);
        assert_eq!(plan.entries[0].kind, EntryKind::SubjectMember);
        assert_eq!(serde_json::Value::Object(plan.entries[0].key.clone()), json!({"group_id": s(1), "person_id": s(2)}));
        assert_eq!(plan.entries[0].after, json!(true));
        assert_eq!(plan.params["rows"][0]["key"], json!(format!("{}.{}", s(1), s(2))));
        assert_eq!(plan.commit_sql, MEMBER_COMMIT_SQL);
        // detach keeps the row (linked false)
        let row = MemberRow { group_id: s(1), person_id: s(2), linked: true, rev: 1, field_save: Default::default(), last_op_id: Some(OTHER.into()), last_op_hash: None };
        let out = planned(plan_member(&group, &person, Some(&row), false, &ctx(OP)).unwrap());
        assert_eq!(out.params["rows"][0]["fields"]["linked"], false);
        assert_eq!(out.params["rows"][0]["expected_rev"], 1);
        assert_eq!(out.entries[0].after, json!(false));
        assert!(matches!(plan_member(&group, &person, Some(&row), true, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        // a group into a group, a person into herself, into a brand: refused
        for (g, p) in [(&group, &other_group), (&person, &person), (&brand, &person), (&group, &brand), (&person, &group)] {
            assert_eq!(plan_member(g, p, None, true, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        }
        // linking a removed person is refused, removing is allowed
        let mut gone = person.clone();
        gone.sb_state = "deleted".into();
        assert!(plan_member(&group, &gone, None, true, &ctx(OP)).is_err());
        assert!(matches!(plan_member(&group, &gone, Some(&row), false, &ctx(OP)).unwrap(), PlanOutcome::Planned(_)));
    }

    #[test]
    fn wp0361_plan_source_link_lines() {
        let link = crate::profile::profile_link("youtube", "http://www.youtube.com/@ODD_YOUTH/shorts", None);
        let def = planned(plan_source_def(None, &link, " ODD YOUTH shorts ", &ctx(OP)).unwrap());
        let key = source_key("youtube:@odd_youth/shorts");
        assert_eq!(def.entries.len(), 1);
        assert_eq!(def.entries[0].kind, EntryKind::SourceDef);
        assert_eq!(serde_json::Value::Object(def.entries[0].key.clone()), json!({"source_key": key, "service": "youtube", "profile_link": "youtube:@odd_youth/shorts"}));
        assert_eq!(def.entries[0].after, json!({"profile_id": null, "label": "ODD YOUTH shorts", "via": "subscription", "state": "listed"}));
        assert_eq!(def.params["rows"][0]["key"], json!(key));
        assert_eq!(def.commit_sql, SOURCE_COMMIT_SQL);
        // defined: nothing, unless a profile id arrives
        let row = source_row("youtube", "youtube:@odd_youth/shorts", 1);
        assert!(matches!(plan_source_def(Some(&row), &link, "x", &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        let ig_row = source_row("instagram", "instagram:odd.youth", 1);
        let ig = crate::profile::profile_link("instagram", "https://instagram.com/odd.youth", Some("4242"));
        let with_id = planned(plan_source_def(Some(&ig_row), &ig, "x", &ctx(OP)).unwrap());
        assert_eq!(with_id.entries[0].after["profile_id"], json!("4242"));
        // WP-0373: a source an agent listed first is left as it is when the operator links it from the list
        let mut listed = source_row("youtube", "youtube:@odd_youth/shorts", 2);
        (listed.via, listed.added_by, listed.added_at_ms, listed.added_verified) = ("agent".into(), Some("seat-1".into()), Some(7), Some(true));
        assert!(matches!(plan_source_def(Some(&listed), &link, "x", &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        // link and unlink: one source.link line each, the row kept
        let subject = subject_row(&s(1), SubjectKind::Group, &["ODD YOUTH"], 1);
        let plan = planned(plan_source_link(&subject, &row, None, true, &ctx(OP)).unwrap());
        assert_eq!(plan.entries.len(), 1);
        assert_eq!(plan.entries[0].kind, EntryKind::SourceLink);
        assert_eq!(serde_json::Value::Object(plan.entries[0].key.clone()), json!({"subject_id": s(1), "source_key": row.source_key, "service": "youtube", "profile_link": "youtube:@odd_youth/shorts"}));
        assert_eq!(plan.params["rows"][0]["key"], json!(format!("{}.{}", s(1), row.source_key)));
        assert_eq!(plan.params["rows"][0]["fields"]["sync"], json!({}));
        let linked = SourceLinkRow { subject_id: s(1), source_key: row.source_key.clone(), linked: true, synced_at_ms: None, sync: json!({}), added_by: None, added_at_ms: None, added_verified: None, added_via: None, note: None, listing: None, rev: 1, field_save: Default::default(), last_op_id: None, last_op_hash: None };
        let unlink = planned(plan_source_link(&subject, &row, Some(&linked), false, &ctx(OP)).unwrap());
        assert_eq!(unlink.entries[0].after, json!(false));
        assert_eq!(unlink.params["rows"][0]["fields"]["linked"], false);
        assert!(unlink.params["rows"][0]["fields"].get("sync").is_none(), "unlink keeps the statistics");
        assert!(matches!(plan_source_link(&subject, &row, Some(&linked), true, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        let mut gone = subject.clone();
        gone.sb_state = "merged".into();
        assert!(plan_source_link(&gone, &row, None, true, &ctx(OP)).is_err());
    }

    #[test]
    fn wp0373_listing_links_and_the_operators_link() {
        let subject = subject_row(&s(1), SubjectKind::Person, &["Summer"], 1);
        let source = source_row("youtube", "youtube:@odd_youth/shorts", 1);
        let facts = LinkAdded { added_by: "seat-1".into(), added_at_ms: 7, added_verified: true, via: "agent".into(), note: Some("2004-02-29".into()), listing: true };
        let value = |linked: bool, listing: bool| json!({"linked": linked, "added_by": "seat-1", "added_at_ms": 7, "added_verified": true, "via": "agent", "note": "2004-02-29", "listing": listing});
        // sourcebook.source.add: a listing; the line's after carries the added facts, its key is the plain link key
        let add = planned(plan_source_link_as(&subject, &source, None, true, Some(&facts), &ctx(OP)).unwrap());
        assert_eq!((add.entries.len(), add.entries[0].kind, add.entries[0].after.clone(), add.entries[0].rev), (1, EntryKind::SourceLink, value(true, true), 1));
        assert_eq!(Value::Object(add.entries[0].key.clone()), json!({"subject_id": s(1), "source_key": source.source_key, "service": "youtube", "profile_link": "youtube:@odd_youth/shorts"}));
        let (f, t) = (&add.params["rows"][0]["fields"], &add.params["rows"][0]["text"]);
        assert_eq!((f["linked"].clone(), f["listing"].clone(), f["added_verified"].clone(), f["added_via"].clone(), f["added_at_ms"].clone(), f["sync"].clone()), (json!(true), json!(true), json!(true), json!("agent"), json!(7), json!({})));
        assert_eq!((t["added_by"].clone(), t["note"].clone()), (json!("~seat-1"), json!("~2004-02-29")), "free text rides guarded");
        let listing = SourceLinkRow {
            subject_id: s(1), source_key: source.source_key.clone(), linked: true, synced_at_ms: None, sync: json!({}), added_by: Some("seat-1".into()), added_at_ms: Some(7),
            added_verified: Some(true), added_via: Some("agent".into()), note: Some("2004-02-29".into()), listing: Some(true), rev: 1, field_save: Default::default(), last_op_id: None, last_op_hash: None,
        };
        assert!(matches!(plan_source_link_as(&subject, &source, Some(&listing), true, Some(&facts), &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        assert!(matches!(plan_source_link_as(&subject, &source, Some(&listing), true, None, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)), "none keeps the row's facts");
        // the operator's link of the same subject clears the mark and keeps who added it and the note
        let counts = planned(plan_source_link(&subject, &source, Some(&listing), true, &ctx(OP)).unwrap());
        assert_eq!((counts.entries[0].after.clone(), counts.entries[0].rev, counts.params["rows"][0]["expected_rev"].clone()), (value(true, false), 2, json!(1)));
        let f = &counts.params["rows"][0]["fields"];
        assert_eq!((f["listing"].clone(), f["linked"].clone(), counts.params["rows"][0]["text"]["added_by"].clone()), (json!(false), json!(true), json!("~seat-1")));
        let mut counting = listing.clone();
        counting.listing = Some(false);
        assert!(matches!(plan_source_link(&subject, &source, Some(&counting), true, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        // unlinking keeps the row's facts (the line says what the row holds)
        let unlink = planned(plan_source_link(&subject, &source, Some(&listing), false, &ctx(OP)).unwrap());
        assert_eq!(unlink.entries[0].after, value(false, true));
        assert!(unlink.params["rows"][0]["fields"].get("listing").is_none() && unlink.params["rows"][0]["text"].get("note").is_none());
        // put back as it was (Undo, the operator's own add): linked again, still a listing
        let mut unlinked = listing.clone();
        (unlinked.linked, unlinked.rev) = (false, 2);
        let back = planned(plan_source_link_as(&subject, &source, Some(&unlinked), true, None, &ctx(OP)).unwrap());
        assert_eq!((back.entries[0].after.clone(), back.entries[0].rev), (value(true, true), 3));
        // the operator's link of an unlinked listing counts
        assert_eq!(planned(plan_source_link(&subject, &source, Some(&unlinked), true, &ctx(OP)).unwrap()).entries[0].after, value(true, false));
    }

    #[test]
    fn wp0361_plan_book_unchanged_left_out() {
        let subject = subject_row(&s(1), SubjectKind::Person, &["Summer"], 1);
        let k = "0123456789abcdef0123456789abcdef".to_string();
        let dates = BookDates { upload_at_ms: Some(1_700_000_000_000), item_created_at_ms: 1_750_000_000_000 };
        let in_basis = BookBasis::new([k.clone()], [], false);
        let existing = book_row(&s(1), "i2", in_basis.clone(), false, dates);
        let items = vec![
            (identity("i1"), None, Some(in_basis.clone()), None, dates),                             // new: one book.member line
            (identity("i2"), Some(existing.clone()), Some(in_basis.clone()), None, dates),           // unchanged: left out
            (identity("i3"), None, Some(BookBasis::default()), None, dates),                         // no row and not in the book: nothing
            (identity("i4"), Some(book_row(&s(1), "i4", in_basis.clone(), false, dates)), None, Some(true), dates), // hide: one book.hidden line
            (identity("i5"), Some(book_row(&s(1), "i5", in_basis.clone(), false, dates)), Some(BookBasis::default()), None, dates), // leaves: in_book false, row kept
            (identity("i6"), Some(book_row(&s(1), "i6", in_basis.clone(), false, BookDates { upload_at_ms: None, item_created_at_ms: 1_750_000_000_000 })), Some(in_basis.clone()), None, dates), // a date arrived: no line
        ];
        let plan = planned(plan_book(&items, &subject, &ctx(OP)).unwrap());
        let keys: Vec<String> = plan.params["rows"].as_array().unwrap().iter().map(|r| r["key"].as_str().unwrap().to_owned()).collect();
        assert_eq!(keys, [format!("{}.i1", s(1)), format!("{}.i4", s(1)), format!("{}.i5", s(1)), format!("{}.i6", s(1))]);
        assert_eq!(plan.entries.iter().map(|e| (e.kind.as_str(), e.key["item_id"].as_str().unwrap().to_owned())).collect::<Vec<_>>(),
            [("book.member", "i1".to_owned()), ("book.hidden", "i4".to_owned()), ("book.member", "i5".to_owned())]);
        let first = &plan.params["rows"][0]["fields"];
        assert_eq!((first["in_book"].clone(), first["book_when_ms"].clone(), first["when_basis"].clone()), (json!(true), json!(1_700_000_000_000i64), json!("upload")));
        assert_eq!(first["basis"], json!({"sources": [k], "group_sources": [], "added": false}));
        assert_eq!(plan.entries[0].after, json!({"sources": [k], "group_sources": [], "added": false}));
        assert_eq!(plan.entries[0].key["subject_id"], json!(s(1)));
        let left = &plan.params["rows"][2]["fields"];
        assert_eq!((left["in_book"].clone(), left["hidden_in_book"].clone()), (json!(false), json!(false)));
        let dated = &plan.params["rows"][3]["fields"];
        assert_eq!((dated["when_basis"].clone(), dated["upload_at_ms"].clone()), (json!("upload"), json!(1_700_000_000_000i64)));
        assert_eq!(dated["field_save"], json!({}), "a dates-only write saves no journaled field");
        // everything unchanged: nothing to do
        assert!(matches!(plan_book(&items[1..2], &subject, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        // limits, duplicates and an inactive subject
        let many: Vec<_> = (0..201).map(|i| (identity(&format!("x{i}")), None, Some(in_basis.clone()), None, dates)).collect();
        assert_eq!(plan_book(&many, &subject, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(plan_book(&[items[0].clone(), items[0].clone()], &subject, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        let mut gone = subject.clone();
        gone.sb_state = "deleted".into();
        assert!(plan_book(&items[..1], &gone, &ctx(OP)).is_err());
        assert_eq!(plan.commit_sql, BOOK_COMMIT_SQL);
        // the commit SQL has the shape of the annotations commit
        assert_eq!(BOOK_COMMIT_SQL.replace("sb_book_item", "sb_note"), voxvulgi_annotations::NOTE_COMMIT_SQL);
    }
}
