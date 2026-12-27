//! Restore's subject planners (lead decision restore; VV-0361-TD-027): subject mapping and the fill
//! rule for subjects, sources, members, source links, book rows and subject notes. Inputs are plain
//! structs (no journal types): `voxvulgi_restore` folds the copy with the journal crate's
//! `SubjectFolder` and `ItemFacts.books` and converts.
//!
//! Mapping per source subject: (1) a subject of this profile with the same id; (2) else exactly one
//! active subject of the same kind whose display fold equals the source's latest display fold
//! (`name`: this profile's subject keeps its id and names); (3) else a new subject with the source
//! id (`created`; two or more candidates also make a new subject and count `ambiguous`). Sources
//! need no mapping: their key comes from the profile link.
//!
//! Fill rule (VV-0364-TD-014): a value is written only where this profile has no row for it; an
//! existing row counts `already` when equal, else `kept`. Nothing here creates, changes or deletes a
//! subscription.

use crate::names::{names_input, names_value, normalise_begin_date, normalise_names};
use crate::plan::{book_entry_key, link_entry_key, link_fields, member_entry_key, names_key, new_source_fields, new_subject_fields, parse_state, plan_of, source_entry_key, subject_key, BOOK_COMMIT_SQL, MEMBER_COMMIT_SQL, SOURCE_COMMIT_SQL, SOURCE_LINK_COMMIT_SQL, SUBJECT_COMMIT_SQL};
use crate::rows::{book_key, link_key_of, link_value, member_key, BookBasis, BookDates, BookRow, LinkAdded, MemberRow, SourceLinkRow, SourceRow, SubjectRow};
use crate::schema::{SubjectKind, CHUNK_ITEMS};
use crate::{check_source_key, check_subject_id};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_annotations::{draft, fold_tag_name, normalise_note_text, replay, subject_note_key, ItemIdentity, NoteRow, PlanOutcome, Replay, RestoreTally, SaveContext, NOTE_COMMIT_SQL};
use voxvulgi_kernel::{EntryKind, ErrorCode, ItemId, SbError, StorePort};

/// The folded facts of one source subject (journal `SubjectFacts` converted): `names` is the after
/// of `subject.names` (`[{name, match}]`), `info` of `subject.info` (`{kind, begin_date}`), `state`
/// of `subject.state`; None: the copy holds no fact.
#[derive(Debug, Clone, Default)]
pub struct RestoreSubjectFields {
    pub subject_id: String,
    /// The `subject_kind` of the names line's key.
    pub subject_kind: Option<String>,
    pub names: Option<Value>,
    pub info: Option<Value>,
    pub state: Option<String>,
}

impl RestoreSubjectFields {
    /// The kind: the info's kind, else the names key's kind.
    pub fn kind(&self) -> Option<SubjectKind> {
        self.info.as_ref().and_then(|i| i["kind"].as_str()).or(self.subject_kind.as_deref()).and_then(|k| SubjectKind::parse(k).ok())
    }

    /// The display fold of the latest names.
    pub fn display_fold(&self) -> Option<String> {
        let names = names_input(self.names.as_ref()?).ok()?;
        names.first().map(|(n, _)| fold_tag_name(n.trim()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MappedBy {
    Id,
    Name,
    Created,
    Ambiguous,
}

impl MappedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            MappedBy::Id => "id",
            MappedBy::Name => "name",
            MappedBy::Created => "created",
            MappedBy::Ambiguous => "ambiguous",
        }
    }
}

/// Source subject id -> this profile's subject id and how it was found.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SubjectMapping {
    pub targets: BTreeMap<String, String>,
    pub by: BTreeMap<String, MappedBy>,
}

impl SubjectMapping {
    pub fn target(&self, source_id: &str) -> Option<&str> {
        self.targets.get(source_id).map(String::as_str)
    }

    /// `subjects_mapped_by {id, name, created, ambiguous}` (ambiguous ones also count created).
    pub fn counts(&self) -> BTreeMap<String, u64> {
        let mut out: BTreeMap<String, u64> = ["id", "name", "created", "ambiguous"].iter().map(|k| (k.to_string(), 0)).collect();
        for by in self.by.values() {
            *out.get_mut(by.as_str()).expect("key") += 1;
            if *by == MappedBy::Ambiguous {
                *out.get_mut("created").expect("key") += 1;
            }
        }
        out
    }

    /// A state with its merge target mapped (`merged:<source id>` -> `merged:<this profile's id>`).
    pub fn map_state(&self, state: &str) -> String {
        match state.strip_prefix("merged:") {
            Some(into) => format!("merged:{}", self.target(into).unwrap_or(into)),
            None => state.to_owned(),
        }
    }

    /// True when the source subject is made here with its own id (created or ambiguous).
    pub fn is_new(&self, source_id: &str) -> bool {
        matches!(self.by.get(source_id), Some(MappedBy::Created | MappedBy::Ambiguous))
    }
}

/// Maps every source subject (decision restore): by id, else by kind and unique display fold among
/// this profile's active subjects, else created with the source id.
pub fn map_subjects(port: &dyn StorePort, defs: &[RestoreSubjectFields]) -> Result<SubjectMapping, SbError> {
    let here: Vec<SubjectRow> = voxvulgi_kernel::store_ext::read_last(port, &crate::reads::all_subjects_sql(), json!({}))?;
    let ids: BTreeSet<&str> = here.iter().map(|r| r.subject_id.as_str()).collect();
    let mut mapping = SubjectMapping::default();
    for def in defs {
        check_subject_id(&def.subject_id)?;
        if ids.contains(def.subject_id.as_str()) {
            mapping.targets.insert(def.subject_id.clone(), def.subject_id.clone());
            mapping.by.insert(def.subject_id.clone(), MappedBy::Id);
            continue;
        }
        let candidates: Vec<&SubjectRow> = match (def.kind(), def.display_fold()) {
            (Some(kind), Some(fold)) => here.iter().filter(|r| r.is_active() && r.kind == kind && r.name_fold == fold).collect(),
            _ => Vec::new(),
        };
        let (target, by) = match candidates.as_slice() {
            [one] => (one.subject_id.clone(), MappedBy::Name),
            [] => (def.subject_id.clone(), MappedBy::Created),
            _ => (def.subject_id.clone(), MappedBy::Ambiguous),
        };
        mapping.targets.insert(def.subject_id.clone(), target);
        mapping.by.insert(def.subject_id.clone(), by);
    }
    Ok(mapping)
}

fn count(map: &mut BTreeMap<String, u64>, kind: EntryKind) {
    RestoreTally::count(map, kind);
}

fn fill(tally: &mut RestoreTally, kind: EntryKind, already: bool) {
    count(if already { &mut tally.already } else { &mut tally.kept }, kind);
}

fn check_items(n: usize, what: &str) -> Result<(), SbError> {
    if n == 0 {
        return Err(SbError::invalid_input(format!("Send at least one {what} to restore.")));
    }
    if n > CHUNK_ITEMS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("Restore at most {CHUNK_ITEMS} {what}s per save ({n} were sent).")));
    }
    Ok(())
}

fn finish(rows: Vec<(String, u64, Value)>, entries: Vec<voxvulgi_kernel::EntryDraft>, commit_sql: &'static str, tally: RestoreTally) -> Result<(PlanOutcome, RestoreTally), SbError> {
    if rows.is_empty() {
        return Ok((PlanOutcome::NothingToDo(json!({"tally": tally, "journal_seqs": null, "retries": 0})), tally));
    }
    if entries.len() > CHUNK_ITEMS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("This restore chunk would write {} safety-copy lines; send fewer so a save holds at most {CHUNK_ITEMS} lines.", entries.len())));
    }
    Ok((plan_of(entries, commit_sql, rows)?, tally))
}

/// Restore's subjects (fill rule) for 1 to 200 source subjects, each `(this profile's mapped row,
/// the source facts with the state already mapped by [`SubjectMapping::map_state`])`: a mapped row
/// keeps its names, info and state (counted `already` or `kept`); a source subject without a row is
/// made with its id, names, info and state (`subject.names`, `subject.info`, `subject.state` lines);
/// one without names is not made.
pub fn plan_restore_subjects(items: &[(Option<SubjectRow>, RestoreSubjectFields)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_items(items.len(), "subject")?;
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (current, wanted) in items {
        let target = current.as_ref().map(|r| r.subject_id.clone()).unwrap_or(wanted.subject_id.clone());
        check_subject_id(&target)?;
        if !seen.insert(target.clone()) {
            return Err(SbError::invalid_input(format!("Subject {target} is listed twice; send each subject once.")));
        }
        if let Some(row) = current {
            let same = replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same;
            if let Some(names) = &wanted.names {
                fill(&mut tally, EntryKind::SubjectNames, same || &row.names_value() == names);
            }
            if let Some(info) = &wanted.info {
                fill(&mut tally, EntryKind::SubjectInfo, same || &row.info_value() == info);
            }
            if let Some(state) = &wanted.state {
                fill(&mut tally, EntryKind::SubjectState, same || &row.state_text() == state);
            }
            continue;
        }
        let (Some(names), Some(kind)) = (wanted.names.as_ref(), wanted.kind()) else { continue };
        let names = normalise_names(&names_input(names)?)?;
        let begin_date = normalise_begin_date(wanted.info.as_ref().and_then(|i| i["begin_date"].as_str()))?;
        let state = wanted.state.clone().unwrap_or_else(|| "active".to_owned());
        parse_state(&state, &target)?;
        for kind in [EntryKind::SubjectNames, EntryKind::SubjectInfo, EntryKind::SubjectState] {
            count(&mut tally.written, kind);
        }
        entries.push(draft(EntryKind::SubjectNames, names_key(&target, kind), 1, names_value(&names), ctx));
        entries.push(draft(EntryKind::SubjectInfo, subject_key(&target), 1, json!({"kind": kind.as_str(), "begin_date": begin_date}), ctx));
        entries.push(draft(EntryKind::SubjectState, subject_key(&target), 1, json!(state), ctx));
        rows.push((target.clone(), 0, new_subject_fields(&target, kind, &names, begin_date.as_deref(), &state, ctx)));
    }
    finish(rows, entries, SUBJECT_COMMIT_SQL, tally)
}

/// The folded facts of one source (journal `SourceFacts` converted): `def` is the after of
/// `source.def` (`{profile_id, label, via, state}`).
#[derive(Debug, Clone, Default)]
pub struct RestoreSourceFields {
    pub source_key: String,
    pub service: String,
    pub profile_link: String,
    pub def: Value,
}

/// Restore's sources (fill rule): a source key this profile has counts `already` or `kept`; a
/// missing one is written (one `source.def` line). Its subscription need not exist here ("Not found
/// in your subscriptions" until linked); nothing touches a subscription.
pub fn plan_restore_sources(items: &[(Option<SourceRow>, RestoreSourceFields)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_items(items.len(), "source")?;
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (current, wanted) in items {
        check_source_key(&wanted.source_key)?;
        if !seen.insert(wanted.source_key.clone()) {
            return Err(SbError::invalid_input(format!("Source {} is listed twice; send each source once.", wanted.source_key)));
        }
        if crate::profile::source_key(&wanted.profile_link) != wanted.source_key {
            return Err(SbError::invalid_input(format!("Source {} does not match its profile link; the safety copy is damaged.", wanted.source_key)));
        }
        if let Some(row) = current {
            let same = replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same;
            fill(&mut tally, EntryKind::SourceDef, same || row.def_value() == wanted.def);
            continue;
        }
        let text = |f: &str, d: &str| wanted.def[f].as_str().unwrap_or(d).to_owned();
        let source = SourceRow {
            source_key: wanted.source_key.clone(), service: wanted.service.clone(), profile_link: wanted.profile_link.clone(),
            profile_id: wanted.def["profile_id"].as_str().map(str::to_owned), label: text("label", ""), via: text("via", "subscription"),
            state: text("state", "listed"), added_by: wanted.def["added_by"].as_str().map(str::to_owned), added_at_ms: wanted.def["added_at_ms"].as_i64(),
            added_verified: wanted.def["added_verified"].as_bool(), rev: 1, field_save: Default::default(), last_op_id: None, last_op_hash: None,
        };
        count(&mut tally.written, EntryKind::SourceDef);
        entries.push(draft(EntryKind::SourceDef, source_entry_key(&source), 1, source.def_value(), ctx));
        rows.push((source.source_key.clone(), 0, new_source_fields(&source, ctx)));
    }
    finish(rows, entries, SOURCE_COMMIT_SQL, tally)
}

/// Restore's member links (fill rule) for 1 to 200 `(this profile's row of (mapped group, mapped
/// person), mapped group id, mapped person id, folded linked)`: written (one `subject.member` line)
/// only where no row exists and the copy says linked; a "not linked" without a row counts `already`.
pub fn plan_restore_members(items: &[(Option<MemberRow>, String, String, bool)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_items(items.len(), "member")?;
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (current, group, person, linked) in items {
        check_subject_id(group)?;
        check_subject_id(person)?;
        let key = member_key(group, person);
        if !seen.insert(key.clone()) {
            return Err(SbError::invalid_input(format!("Member {key} is listed twice; send each member once.")));
        }
        if let Some(row) = current {
            let same = replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same;
            fill(&mut tally, EntryKind::SubjectMember, same || row.linked == *linked);
            continue;
        }
        if !linked || group == person {
            count(&mut tally.already, EntryKind::SubjectMember);
            continue;
        }
        count(&mut tally.written, EntryKind::SubjectMember);
        entries.push(draft(EntryKind::SubjectMember, member_entry_key(group, person), 1, json!(true), ctx));
        let fields = json!({"group_id": group, "person_id": person, "linked": true, "rev": 1, "field_save": {"member_linked": ctx.save_id},
            "last_op_id": ctx.op_id, "last_op_hash": ctx.op_hash, "actor": ctx.actor, "created_at_ms": ctx.at_ms, "updated_at_ms": ctx.at_ms});
        rows.push((key, 0, fields));
    }
    finish(rows, entries, MEMBER_COMMIT_SQL, tally)
}

/// Restore's source links (fill rule) for 1 to 200 `(this profile's row of (mapped subject, source),
/// mapped subject id, the source row, folded linked, the added facts of `sourcebook.source.add`
/// with the listing mark)`: written (one `source.link` line) only where no row exists and the copy
/// says linked.
#[allow(clippy::type_complexity)]
pub fn plan_restore_links(items: &[(Option<SourceLinkRow>, String, SourceRow, bool, Option<LinkAdded>)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_items(items.len(), "link")?;
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (current, subject_id, source, linked, added) in items {
        check_subject_id(subject_id)?;
        check_source_key(&source.source_key)?;
        let key = link_key_of(subject_id, &source.source_key);
        if !seen.insert(key.clone()) {
            return Err(SbError::invalid_input(format!("Link {key} is listed twice; send each link once.")));
        }
        if let Some(row) = current {
            let same = replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same;
            fill(&mut tally, EntryKind::SourceLink, same || row.linked == *linked);
            continue;
        }
        if !linked {
            count(&mut tally.already, EntryKind::SourceLink);
            continue;
        }
        count(&mut tally.written, EntryKind::SourceLink);
        entries.push(draft(EntryKind::SourceLink, link_entry_key(subject_id, source), 1, link_value(true, added.as_ref()), ctx));
        rows.push((key, 0, link_fields(subject_id, &source.source_key, true, 1, true, added.as_ref(), ctx)));
    }
    finish(rows, entries, SOURCE_LINK_COMMIT_SQL, tally)
}

/// Restore's book rows (fill rule) for 1 to 200 `(this profile's item identity, this profile's row
/// of (mapped subject, item), mapped subject id, folded basis, folded hidden)`: written only where
/// no row exists (one `book.member` and, when hidden, one `book.hidden` line), dated by the item's
/// download time until the sync after the restore reads upload dates; an existing row counts per
/// kind `already` or `kept`. Every folded fact (a basis, a hide true or false) is counted once, so
/// per kind written + already + kept equals the facts in the copy (WP-0361 D2): a hide false on a
/// new row counts `already` (the row is written not hidden, without a `book.hidden` line).
#[allow(clippy::type_complexity)]
pub fn plan_restore_books(items: &[(ItemIdentity, Option<BookRow>, String, Option<BookBasis>, Option<bool>)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_items(items.len(), "book item")?;
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (identity, current, subject_id, basis, hidden) in items {
        check_subject_id(subject_id)?;
        let id = ItemId::try_from(identity.item_id.as_str())?;
        let key = book_key(subject_id, id.as_str());
        if !seen.insert(key.clone()) {
            return Err(SbError::invalid_input(format!("Book item {key} is listed twice; send each once.")));
        }
        if let Some(row) = current {
            let same = replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same;
            if let Some(basis) = basis {
                fill(&mut tally, EntryKind::BookMember, same || row.basis.normalised() == basis.normalised());
            }
            if let Some(hidden) = hidden {
                fill(&mut tally, EntryKind::BookHidden, same || row.hidden_in_book == *hidden);
            }
            continue;
        }
        // every folded fact is counted once in its column (D2): a fact equal to "no row" (not in
        // the book, not hidden) counts `already`, a written one `written`
        let basis_fact = basis.as_ref().map(BookBasis::normalised);
        let basis = basis_fact.clone().unwrap_or_default();
        let hidden_fact = *hidden;
        let hidden = hidden_fact.unwrap_or(false);
        if !basis.in_book() && !hidden {
            if basis_fact.is_some() {
                count(&mut tally.already, EntryKind::BookMember);
            }
            if hidden_fact.is_some() {
                count(&mut tally.already, EntryKind::BookHidden);
            }
            continue;
        }
        let entry_key = book_entry_key(identity, subject_id);
        if basis_fact.is_some() {
            count(&mut tally.written, EntryKind::BookMember);
        }
        entries.push(draft(EntryKind::BookMember, entry_key.clone(), 1, basis.value(), ctx));
        let mut field_save = serde_json::Map::new();
        field_save.insert("book_basis".into(), json!(ctx.save_id));
        match hidden_fact {
            Some(true) => {
                count(&mut tally.written, EntryKind::BookHidden);
                entries.push(draft(EntryKind::BookHidden, entry_key, 1, json!(true), ctx));
                field_save.insert("book_hidden".into(), json!(ctx.save_id));
            }
            // not hidden: the new row's hidden_in_book false equals the fact, no line
            Some(false) => count(&mut tally.already, EntryKind::BookHidden),
            None => {}
        }
        let dates = BookDates { upload_at_ms: None, item_created_at_ms: identity.created_at_ms };
        let (when, when_basis) = dates.when();
        let fields = json!({"subject_id": subject_id, "item_id": id.as_str(), "basis": basis, "in_book": basis.in_book(), "hidden_in_book": hidden,
            "book_when_ms": when, "when_basis": when_basis, "upload_at_ms": null, "item_created_at_ms": dates.item_created_at_ms, "rev": 1,
            "field_save": Value::Object(field_save), "last_op_id": ctx.op_id, "last_op_hash": ctx.op_hash, "actor": ctx.actor,
            "created_at_ms": ctx.at_ms, "updated_at_ms": ctx.at_ms});
        rows.push((key, 0, fields));
    }
    finish(rows, entries, BOOK_COMMIT_SQL, tally)
}

/// Restore's subject notes (fill rule) for 1 to 200 `(mapped subject id, this profile's note row of
/// it, folded text)`: written (one `note.text` line, key `{target_kind: 'subject', subject_id}`) only
/// where the subject has no note row; tallied under `note.text` (the report row "note.text
/// (subjects)").
pub fn plan_restore_subject_notes(items: &[(String, Option<NoteRow>, String)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_items(items.len(), "subject note")?;
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (subject_id, current, text) in items {
        check_subject_id(subject_id)?;
        if !seen.insert(subject_id.clone()) {
            return Err(SbError::invalid_input(format!("Subject {subject_id} is listed twice; send each note once.")));
        }
        let text = normalise_note_text(text)?;
        if let Some(row) = current {
            let same = replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same;
            fill(&mut tally, EntryKind::NoteText, same || row.text == text);
            continue;
        }
        count(&mut tally.written, EntryKind::NoteText);
        let mut key = serde_json::Map::new();
        key.insert("target_kind".into(), json!("subject"));
        key.insert("subject_id".into(), json!(subject_id));
        entries.push(draft(EntryKind::NoteText, key, 1, json!(text), ctx));
        let fields = json!({"target_kind": "subject", "target_id": subject_id, "text": text, "rev": 1, "field_save": {"text": ctx.save_id},
            "last_op_id": ctx.op_id, "last_op_hash": ctx.op_hash, "actor": ctx.actor, "updated_at_ms": ctx.at_ms, "created_at_ms": ctx.at_ms});
        rows.push((subject_note_key(subject_id), 0, fields));
    }
    finish(rows, entries, NOTE_COMMIT_SQL, tally)
}
