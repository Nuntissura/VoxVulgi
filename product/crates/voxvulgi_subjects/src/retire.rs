//! Retire (delete, merge) and Undo of a subject (lead decision retire-and-undo; VV-0361-TD-026).
//!
//! Delete marks the subject `deleted`; its links, members and book rows stay as they are and every
//! list, filter, count and sync ignores it. Merge (same kind only) appends the source's names to
//! the target's (duplicates by fold dropped, at most 32), moves its source links and member links
//! (detached on the source, linked on the target), moves its added and hidden book rows onto the
//! target, marks the source `merged:<target>`, then syncs the target. Every write is recorded as a
//! [`Change`] (at most 20,000); Undo writes back only rows that still hold the run's value.
//!
//! Change encoding (the shape of `voxvulgi_sourcebook::bulk::Change`): `subject_state` (tag_id =
//! the retired subject, item_id empty, "active" -> "deleted" | "merged:<target>"),
//! `subject_names` (tag_id = the target, `[{name, match}]`), `source_linked` (tag_id = the subject,
//! item_id = the source key, bool; WP-0373: the link's value with its added facts for a link
//! `sourcebook.source.add` made), `member_linked` (tag_id = the group, item_id = the person,
//! bool), `book_basis` (tag_id = the subject, item_id = the item, `{sources, group_sources,
//! added}`), `book_hidden` (same ids, bool).

use crate::names::{names_input, names_value, normalise_names};
use crate::plan::{plan_book, plan_member, plan_source_link_as, plan_subject_define, plan_subject_state};
use crate::reads::{book_rows, book_rows_every, groups_of, link_row, links_of, member_row, members_of, sources, subject_row};
use crate::rows::{link_state, BookBasis, BookRow, LinkAdded, SourceLinkRow, SubjectRow};
use crate::schema::{SubjectKind, CHUNK_ITEMS, CHUNK_PAUSE_MS, MAX_CHANGES, MAX_LISTINGS, MAX_MEMBERS, MAX_NAMES, MAX_SOURCES, RETIRE_COMMAND};
use crate::sync::{concerned_subjects, run_sync_with_changes, save_context, Progress, SyncHost, SyncReport};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};
use voxvulgi_annotations::{ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_kernel::{now_ms, CancelFlag, ErrorCode, SbError, StorePort};

/// The undo command the saves of an undo carry.
pub const UNDO_COMMAND: &str = "sourcebook.bulk.undo";

/// One field change of a retire run (see the module text for the encoding).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub tag_id: String,
    pub item_id: String,
    pub field: String,
    pub before: Value,
    pub after: Value,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RetireReport {
    /// `delete` or `merge`
    pub action: String,
    pub subject_id: String,
    pub into: Option<String>,
    pub names_added: u64,
    pub links_moved: u64,
    pub members_moved: u64,
    pub book_rows_moved: u64,
    pub sync: Option<SyncReport>,
    pub chunks: u64,
    pub cancelled: bool,
    /// `available` while the change list fits [`MAX_CHANGES`], else `not_available`.
    pub undo: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct UndoTally {
    pub changed: u64,
    pub changed_since: u64,
    pub not_found: u64,
}

impl UndoTally {
    pub fn add(&mut self, other: &UndoTally) {
        self.changed += other.changed;
        self.changed_since += other.changed_since;
        self.not_found += other.not_found;
    }
}

fn not_found() -> SbError {
    SbError::new(ErrorCode::NotFound, "This subject no longer exists; reload the subjects.")
}

fn active(row: Option<SubjectRow>) -> Result<SubjectRow, SbError> {
    let row = row.ok_or_else(not_found)?;
    if !row.is_active() {
        return Err(SbError::invalid_input(format!("{} was removed; bring it back with Undo first.", row.name)));
    }
    Ok(row)
}

struct Run<'a> {
    port: &'a dyn StorePort,
    host: &'a dyn SyncHost,
    cancel: &'a CancelFlag,
    changes: Vec<Change>,
    overflow: bool,
    chunks: u64,
}

impl Run<'_> {
    fn record(&mut self, change: Change) {
        if self.changes.len() < MAX_CHANGES {
            self.changes.push(change);
        } else {
            self.overflow = true;
        }
    }

    /// One save; `plan` gets a fresh context on every call. True when it applied.
    fn save(&mut self, items: usize, plan: &mut dyn FnMut(&SaveContext) -> Result<PlanOutcome, SbError>) -> Result<bool, SbError> {
        let host = self.host;
        let mut wrapped = || plan(&save_context(host, now_ms()));
        let saved = host.save(RETIRE_COMMAND, items, self.cancel, &mut wrapped)?;
        if saved.applied {
            self.chunks += 1;
        }
        Ok(saved.applied)
    }

    /// Sets a link to `linked` with the added facts `added` (None: the row keeps its own), so a
    /// moved link keeps who added it, its note and its listing mark (WP-0373).
    fn link(&mut self, subject_id: &str, source_key: &str, linked: bool, added: Option<&LinkAdded>) -> Result<bool, SbError> {
        let port = self.port;
        let mut before = json!(false);
        let applied = self.save(1, &mut |ctx| {
            let subject = subject_row(port, subject_id)?.ok_or_else(not_found)?;
            let source = sources(port, &[source_key.to_owned()])?.into_iter().next().ok_or_else(|| SbError::new(ErrorCode::NotFound, "A source of this subject is missing; reload."))?;
            let row = link_row(port, subject_id, source_key)?;
            before = row.as_ref().map_or(json!(false), SourceLinkRow::link_value);
            plan_source_link_as(&subject, &source, row.as_ref(), linked, added, ctx)
        })?;
        if applied {
            let after = link_row(port, subject_id, source_key)?.map_or(json!(linked), |r| r.link_value());
            self.record(Change { tag_id: subject_id.into(), item_id: source_key.into(), field: "source_linked".into(), before, after });
        }
        Ok(applied)
    }

    fn member(&mut self, group_id: &str, person_id: &str, linked: bool) -> Result<bool, SbError> {
        let port = self.port;
        let applied = self.save(1, &mut |ctx| {
            let group = subject_row(port, group_id)?.ok_or_else(not_found)?;
            let person = subject_row(port, person_id)?.ok_or_else(not_found)?;
            plan_member(&group, &person, member_row(port, group_id, person_id)?.as_ref(), linked, ctx)
        })?;
        if applied {
            self.record(Change { tag_id: group_id.into(), item_id: person_id.into(), field: "member_linked".into(), before: json!(!linked), after: json!(linked) });
        }
        Ok(applied)
    }

    fn state(&mut self, subject_id: &str, state: &str) -> Result<bool, SbError> {
        let port = self.port;
        let mut before = String::new();
        let applied = self.save(1, &mut |ctx| {
            let row = subject_row(port, subject_id)?.ok_or_else(not_found)?;
            before = row.state_text();
            plan_subject_state(&row, state, ctx)
        })?;
        if applied {
            self.record(Change { tag_id: subject_id.into(), item_id: String::new(), field: "subject_state".into(), before: json!(before), after: json!(state) });
        }
        Ok(applied)
    }
}

/// WP-0373: the added facts a merged link gets on the target. The link counts when the moved
/// link counts or the target's own linked link does; else it stays a listing. The target's own
/// facts stay when it is linked already, else the moved link's come along.
fn moved_facts(moved: &SourceLinkRow, target: Option<&SourceLinkRow>) -> Option<LinkAdded> {
    let target_linked = target.is_some_and(|t| t.linked);
    let counts = moved.counts() || target.is_some_and(SourceLinkRow::counts);
    let (own, theirs) = (target.and_then(SourceLinkRow::added), moved.added());
    let facts = if target_linked { own.or(theirs) } else { theirs.or(own) };
    facts.map(|a| LinkAdded { listing: !counts, ..a })
}

/// `sourcebook.subject.retire` (run kind `subject_retire`): delete (`into` None) or merge into a
/// subject of the same kind. A merge across kinds and a merge that would pass a limit are refused
/// before any write.
pub fn run_retire(port: &dyn StorePort, host: &dyn SyncHost, subject_id: &str, into: Option<&str>, progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<(RetireReport, Vec<Change>), SbError> {
    let started = Instant::now();
    crate::check_subject_id(subject_id)?;
    let subject = active(subject_row(port, subject_id)?)?;
    let mut run = Run { port, host, cancel, changes: Vec::new(), overflow: false, chunks: 0 };
    let mut report = RetireReport { action: "delete".into(), subject_id: subject_id.into(), into: into.map(str::to_owned), undo: "available".into(), ..RetireReport::default() };
    let Some(into) = into else {
        progress(Progress { phase: "state", done: 0, total: 1 });
        run.state(subject_id, "deleted")?;
        report.chunks = run.chunks;
        report.elapsed_ms = started.elapsed().as_millis() as u64;
        return Ok((report, run.changes));
    };
    report.action = "merge".into();
    crate::check_subject_id(into)?;
    if into == subject_id {
        return Err(SbError::invalid_input("Choose another subject to merge into."));
    }
    let target = active(subject_row(port, into)?)?;
    if target.kind != subject.kind {
        return Err(SbError::invalid_input(format!("{} is a {} and {} is a {}; a subject merges only into one of the same kind.", subject.name, subject.kind.noun(), target.name, target.kind.noun())));
    }
    // every check before any write
    let mut merged: Vec<(String, bool)> = target.names.iter().map(|n| (n.name.clone(), n.r#match)).collect();
    let folds: BTreeSet<String> = target.names.iter().map(|n| n.fold.clone()).collect();
    let added_names: Vec<(String, bool)> = subject.names.iter().filter(|n| !folds.contains(&n.fold)).map(|n| (n.name.clone(), n.r#match)).collect();
    merged.extend(added_names.iter().cloned());
    if merged.len() > MAX_NAMES {
        return Err(SbError::new(ErrorCode::TooLarge, format!("{} would have {} names; a subject has at most {MAX_NAMES}. Remove names before merging.", target.name, merged.len())));
    }
    let merged_value = names_value(&normalise_names(&merged)?);
    // WP-0373: the 64-source limit holds for the links that count; listings have their own limit
    let target_rows: BTreeMap<String, SourceLinkRow> = links_of(port, into)?.into_iter().map(|l| (l.source_key.clone(), l)).collect();
    let moving_rows_links: Vec<SourceLinkRow> = links_of(port, subject_id)?.into_iter().filter(|l| l.linked).collect();
    let moving_links: Vec<String> = moving_rows_links.iter().map(|l| l.source_key.clone()).collect();
    let counting: BTreeSet<&String> = target_rows.values().chain(&moving_rows_links).filter(|l| l.counts()).map(|l| &l.source_key).collect();
    let listed: BTreeSet<&String> = target_rows.values().chain(&moving_rows_links).filter(|l| l.linked && l.is_listing() && !counting.contains(&l.source_key)).map(|l| &l.source_key).collect();
    if counting.len() > MAX_SOURCES {
        return Err(SbError::new(ErrorCode::TooLarge, format!("{} would have more than {MAX_SOURCES} sources; unlink some before merging.", target.name)));
    }
    if listed.len() > MAX_LISTINGS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("{} would have more than {MAX_LISTINGS} added sources; unlink some before merging.", target.name)));
    }
    // (group, person) pairs to move: a group's members, or a person's groups
    let moving_members: Vec<(String, String)> = match subject.kind {
        SubjectKind::Group => {
            let have: BTreeSet<String> = members_of(port, into)?.into_iter().map(|m| m.person_id).collect();
            let moving: Vec<String> = members_of(port, subject_id)?.into_iter().map(|m| m.person_id).filter(|p| p != into).collect();
            if have.len() + moving.iter().filter(|p| !have.contains(*p)).count() > MAX_MEMBERS {
                return Err(SbError::new(ErrorCode::TooLarge, format!("{} would have more than {MAX_MEMBERS} members; remove some before merging.", target.name)));
            }
            moving.into_iter().map(|p| (subject_id.to_owned(), p)).collect()
        }
        SubjectKind::Person => {
            let groups: Vec<String> = groups_of(port, subject_id)?.into_iter().map(|m| m.group_id).collect();
            for group in &groups {
                let members = members_of(port, group)?;
                if !members.iter().any(|m| m.person_id == into) && members.len() >= MAX_MEMBERS {
                    return Err(SbError::new(ErrorCode::TooLarge, format!("A group of {} has {MAX_MEMBERS} members; remove one before merging.", subject.name)));
                }
            }
            groups.into_iter().map(|g| (g, subject_id.to_owned())).collect()
        }
        _ => Vec::new(),
    };
    let moving_rows: Vec<BookRow> = book_rows_every(port, subject_id)?.into_iter().filter(|r| r.basis.added || r.hidden_in_book).collect();

    // names
    progress(Progress { phase: "names", done: 0, total: 1 });
    if !added_names.is_empty() {
        let mut before = Value::Null;
        let applied = run.save(1, &mut |ctx| {
            let row = subject_row(port, into)?.ok_or_else(not_found)?;
            before = row.names_value();
            let mut list = names_input(&before)?;
            let have: BTreeSet<String> = row.names.iter().map(|n| n.fold.clone()).collect();
            list.extend(subject.names.iter().filter(|n| !have.contains(&n.fold)).map(|n| (n.name.clone(), n.r#match)));
            plan_subject_define(into, Some(&row), &list, row.kind, row.begin_date.as_deref(), row.rev, None, false, ctx)
        })?;
        if applied {
            report.names_added = added_names.len() as u64;
            run.record(Change { tag_id: into.into(), item_id: String::new(), field: "subject_names".into(), before, after: merged_value.clone() });
        }
    }
    // source links
    for (i, key) in moving_links.iter().enumerate() {
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        progress(Progress { phase: "links", done: i as u64, total: moving_links.len() as u64 });
        run.link(into, key, true, moved_facts(&moving_rows_links[i], target_rows.get(key)).as_ref())?;
        run.link(subject_id, key, false, None)?;
        report.links_moved += 1;
    }
    // member links
    for (i, (group, person)) in moving_members.iter().enumerate() {
        if report.cancelled || cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        progress(Progress { phase: "members", done: i as u64, total: moving_members.len() as u64 });
        let (to_group, to_person) = if subject.kind == SubjectKind::Group { (into, person.as_str()) } else { (group.as_str(), into) };
        run.member(to_group, to_person, true)?;
        run.member(group, person, false)?;
        report.members_moved += 1;
    }
    // added and hidden book rows
    let by_item: BTreeMap<String, BookRow> = moving_rows.into_iter().map(|r| (r.item_id.clone(), r)).collect();
    let ids: Vec<String> = by_item.keys().cloned().collect();
    for (index, chunk) in ids.chunks(CHUNK_ITEMS).enumerate() {
        if report.cancelled || cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        if index > 0 {
            std::thread::sleep(Duration::from_millis(CHUNK_PAUSE_MS));
        }
        progress(Progress { phase: "books", done: (index * CHUNK_ITEMS) as u64, total: ids.len() as u64 });
        let identities: HashMap<String, ItemIdentity> = host.identities(chunk)?.into_iter().map(|i| (i.item_id.clone(), i)).collect();
        let mut planned: Vec<(String, Option<BookRow>, BookBasis, bool)> = Vec::new();
        let applied = run.save(chunk.len(), &mut |ctx| {
            planned.clear();
            let target = subject_row(port, into)?.ok_or_else(not_found)?;
            let rows = book_rows(port, into, chunk)?;
            let mut items = Vec::new();
            for (id, current) in chunk.iter().zip(rows) {
                let (Some(identity), Some(from)) = (identities.get(id), by_item.get(id)) else { continue };
                let mut basis = current.as_ref().map(|r| r.basis.normalised()).unwrap_or_default();
                basis.added |= from.basis.added;
                let hidden = current.as_ref().is_some_and(|r| r.hidden_in_book) || from.hidden_in_book;
                let dates = current.as_ref().map(BookRow::dates).unwrap_or(from.dates());
                planned.push((id.clone(), current.clone(), basis.clone(), hidden));
                items.push((identity.clone(), current, Some(basis), Some(hidden), dates));
            }
            if items.is_empty() {
                return Ok(PlanOutcome::NothingToDo(Value::Null));
            }
            plan_book(&items, &target, ctx)
        })?;
        if applied {
            for (id, before, basis, hidden) in planned {
                let before_basis = before.as_ref().map(|r| r.basis.normalised()).unwrap_or_default();
                let before_hidden = before.as_ref().is_some_and(|r| r.hidden_in_book);
                if before.is_none() || before_basis != basis {
                    run.record(Change { tag_id: into.into(), item_id: id.clone(), field: "book_basis".into(), before: before_basis.value(), after: basis.value() });
                }
                if before_hidden != hidden {
                    run.record(Change { tag_id: into.into(), item_id: id.clone(), field: "book_hidden".into(), before: json!(before_hidden), after: json!(hidden) });
                }
                report.book_rows_moved += 1;
            }
        }
    }
    if !report.cancelled && !cancel.is_cancelled() {
        progress(Progress { phase: "state", done: 0, total: 1 });
        run.state(subject_id, &format!("merged:{into}"))?;
        let concerned = concerned_subjects(port, into)?;
        let (sync, sync_changes) = run_sync_with_changes(port, host, &concerned, progress, cancel)?;
        for change in sync_changes {
            run.record(change);
        }
        report.cancelled |= sync.cancelled;
        report.sync = Some(sync);
    } else {
        report.cancelled = true;
    }
    report.chunks = run.chunks;
    if run.overflow {
        report.undo = "not_available".into();
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok((report, run.changes))
}

fn field_rank(field: &str) -> u8 {
    match field {
        "subject_state" => 0,
        "subject_names" => 1,
        "source_linked" => 2,
        "member_linked" => 3,
        _ => 4,
    }
}

/// The undo groups of a run's changes: one table each, in the order subject_state (so the source
/// is active again), subject_names, source_linked, member_linked, then book rows per subject in
/// chunks of at most 200 items (book_basis and book_hidden of one item together). Several changes
/// of one field of one row become one (the first `before`, the last `after`).
pub fn undo_groups(changes: &[Change]) -> Vec<Vec<Change>> {
    let mut merged: Vec<Change> = Vec::new();
    let mut at: HashMap<(String, String, String), usize> = HashMap::new();
    for change in changes {
        let key = (change.tag_id.clone(), change.item_id.clone(), change.field.clone());
        match at.get(&key) {
            Some(i) => merged[*i].after = change.after.clone(),
            None => {
                at.insert(key, merged.len());
                merged.push(change.clone());
            }
        }
    }
    let mut groups: Vec<Vec<Change>> = Vec::new();
    for rank in 0..4 {
        groups.extend(merged.iter().filter(|c| field_rank(&c.field) == rank).map(|c| vec![c.clone()]));
    }
    let mut books: BTreeMap<String, BTreeMap<String, Vec<Change>>> = BTreeMap::new();
    for change in merged.iter().filter(|c| field_rank(&c.field) == 4) {
        books.entry(change.tag_id.clone()).or_default().entry(change.item_id.clone()).or_default().push(change.clone());
    }
    for items in books.into_values() {
        let items: Vec<Vec<Change>> = items.into_values().collect();
        for chunk in items.chunks(CHUNK_ITEMS) {
            groups.push(chunk.iter().flatten().cloned().collect());
        }
    }
    groups
}

/// The plan of one undo group (fresh reads): writes each change's `before` only where the row still
/// holds its `after` (others count `changed_since`). `identities` are needed for book groups only
/// (an item without one counts `not_found`).
pub fn plan_undo(port: &dyn StorePort, group: &[Change], identities: &[ItemIdentity], ctx: &SaveContext) -> Result<(PlanOutcome, UndoTally), SbError> {
    let mut tally = UndoTally::default();
    let Some(first) = group.first() else { return Ok((PlanOutcome::NothingToDo(Value::Null), tally)) };
    let since = |tally: &mut UndoTally, n: usize| {
        tally.changed_since += n as u64;
        Ok((PlanOutcome::NothingToDo(Value::Null), *tally))
    };
    match first.field.as_str() {
        "subject_state" => {
            let row = subject_row(port, &first.tag_id)?.ok_or_else(not_found)?;
            if json!(row.state_text()) != first.after {
                return since(&mut tally, 1);
            }
            tally.changed = 1;
            Ok((plan_subject_state(&row, first.before.as_str().unwrap_or("active"), ctx)?, tally))
        }
        "subject_names" => {
            let row = subject_row(port, &first.tag_id)?.ok_or_else(not_found)?;
            if row.names_value() != first.after {
                return since(&mut tally, 1);
            }
            tally.changed = 1;
            let names = names_input(&first.before)?;
            Ok((plan_subject_define(&row.subject_id, Some(&row), &names, row.kind, row.begin_date.as_deref(), row.rev, None, false, ctx)?, tally))
        }
        "source_linked" => {
            let subject = subject_row(port, &first.tag_id)?.ok_or_else(not_found)?;
            let Some(source) = sources(port, std::slice::from_ref(&first.item_id))?.into_iter().next() else { return since(&mut tally, 1) };
            let row = link_row(port, &first.tag_id, &first.item_id)?;
            if row.as_ref().map_or(json!(false), SourceLinkRow::link_value) != first.after {
                return since(&mut tally, 1);
            }
            tally.changed = 1;
            // WP-0373: the link goes back to what it was, a listing as a listing
            let (linked, added) = link_state(&first.before).unwrap_or((false, None));
            Ok((plan_source_link_as(&subject, &source, row.as_ref(), linked, added.as_ref(), ctx)?, tally))
        }
        "member_linked" => {
            let group_row = subject_row(port, &first.tag_id)?.ok_or_else(not_found)?;
            let person = subject_row(port, &first.item_id)?.ok_or_else(not_found)?;
            let row = member_row(port, &first.tag_id, &first.item_id)?;
            if json!(row.as_ref().is_some_and(|r| r.linked)) != first.after {
                return since(&mut tally, 1);
            }
            tally.changed = 1;
            Ok((plan_member(&group_row, &person, row.as_ref(), first.before.as_bool().unwrap_or(false), ctx)?, tally))
        }
        _ => {
            let subject_id = &first.tag_id;
            let subject = subject_row(port, subject_id)?.ok_or_else(not_found)?;
            let ids: Vec<String> = group.iter().map(|c| c.item_id.clone()).collect::<BTreeSet<_>>().into_iter().collect();
            let rows = book_rows(port, subject_id, &ids)?;
            let identity_of: HashMap<&str, &ItemIdentity> = identities.iter().map(|i| (i.item_id.as_str(), i)).collect();
            let mut items = Vec::new();
            for (id, current) in ids.iter().zip(rows) {
                let Some(identity) = identity_of.get(id.as_str()) else {
                    tally.not_found += group.iter().filter(|c| &c.item_id == id).count() as u64;
                    continue;
                };
                let mut wanted_basis = None;
                let mut wanted_hidden = None;
                for change in group.iter().filter(|c| &c.item_id == id) {
                    match change.field.as_str() {
                        "book_basis" => {
                            let now = current.as_ref().map(|r| r.basis.value()).unwrap_or_else(|| BookBasis::default().value());
                            if now == change.after {
                                wanted_basis = BookBasis::from_value(&change.before);
                                tally.changed += 1;
                            } else {
                                tally.changed_since += 1;
                            }
                        }
                        "book_hidden" => {
                            if json!(current.as_ref().is_some_and(|r| r.hidden_in_book)) == change.after {
                                wanted_hidden = change.before.as_bool();
                                tally.changed += 1;
                            } else {
                                tally.changed_since += 1;
                            }
                        }
                        _ => tally.changed_since += 1,
                    }
                }
                if wanted_basis.is_none() && wanted_hidden.is_none() {
                    continue;
                }
                let dates = current.as_ref().map(BookRow::dates).unwrap_or(crate::rows::BookDates { upload_at_ms: None, item_created_at_ms: identity.created_at_ms });
                items.push(((*identity).clone(), current, wanted_basis, wanted_hidden, dates));
            }
            if items.is_empty() {
                return Ok((PlanOutcome::NothingToDo(Value::Null), tally));
            }
            Ok((plan_book(&items, &subject, ctx)?, tally))
        }
    }
}

/// Undo of a retire run through [`undo_groups`] and [`plan_undo`] (the same path
/// `voxvulgi_sourcebook::bulk::run_undo` takes with its own host).
pub fn run_undo(port: &dyn StorePort, host: &dyn SyncHost, changes: &[Change], progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<UndoTally, SbError> {
    if changes.is_empty() {
        return Err(SbError::invalid_input("This run changed nothing; there is nothing to undo."));
    }
    let groups = undo_groups(changes);
    let mut total = UndoTally::default();
    for (index, group) in groups.iter().enumerate() {
        if cancel.is_cancelled() {
            break;
        }
        progress(Progress { phase: "undo", done: index as u64, total: groups.len() as u64 });
        let identities = if field_rank(&group[0].field) == 4 { host.identities(&group.iter().map(|c| c.item_id.clone()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>())? } else { Vec::new() };
        let mut tally = UndoTally::default();
        let mut plan = || -> Result<PlanOutcome, SbError> {
            let (outcome, t) = plan_undo(port, group, &identities, &save_context(host, now_ms()))?;
            tally = t;
            Ok(outcome)
        };
        host.save(UNDO_COMMAND, group.len(), cancel, &mut plan)?;
        total.add(&tally);
    }
    Ok(total)
}
