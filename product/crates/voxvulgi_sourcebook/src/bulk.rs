//! The bulk run driver (WP-0360 decisions bulk-runs, undo, tag-retire, order-keys;
//! VV-0360-TD-020 to TD-022): link or unlink a picked selection (up to 2,000) or a whole view
//! (walked server-side, up to 20,000), delete or merge a tag, respace an album's order keys, and
//! undo any of these runs. Each chunk of at most 200 items goes through the host's save sequence
//! (`BulkHost::save`: fresh reads in `plan`, journal append and conditional commit under the save
//! gate), 50 ms apart, cancel honoured between chunks. Every write is a new change; nothing is
//! deleted (an unlink detaches the row).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_annotations::order_key::keys_between;
use voxvulgi_annotations::tags::{check_tags_per_item, plan_tag_links, plan_tag_state, LinkRow, TagKind, TagRow, MAX_ALBUM_ITEMS, MAX_TAGS_PER_ITEM};
use voxvulgi_annotations::{ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_kernel::{CancelFlag, ErrorCode, ItemId, SbError, StorePort};

use crate::tags::{album_last_pos, album_sorted, all_linked, link_rows, linked_count, state_text, tag_row, tags_per_item};

pub const CHUNK_ITEMS: usize = 200;
pub const CHUNK_PAUSE: Duration = Duration::from_millis(50);
pub const MAX_SELECTION: usize = 2_000;
pub const MAX_VIEW_ITEMS: usize = 20_000;
pub const MAX_CHANGES: usize = 20_000;

pub const BULK_COMMAND: &str = "sourcebook.bulk.apply";
pub const UNDO_COMMAND: &str = "sourcebook.bulk.undo";
pub const RETIRE_COMMAND: &str = "sourcebook.tag.retire";
pub const RESPACE_COMMAND: &str = "sourcebook.tag.move";

/// What the host gives a run.
pub trait BulkHost: Send + Sync {
    /// One save of the host's save sequence; `plan` reads fresh on every call.
    fn save(&self, command: &'static str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError>;
    /// Identities of existing library items (missing ids are left out).
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError>;
    /// The canonical item ids of a gallery view (`GalleryRequest`), walked server-side, at most
    /// `cap + 1`.
    fn view_ids(&self, view: &Value, cap: usize, cancel: &CancelFlag) -> Result<ViewIds, SbError>;
    /// `n` fresh UUID v4 strings.
    fn new_ids(&self, n: usize) -> Vec<String>;
    /// Who the run's saves are by: (actor, actor_verified). The host overrides it with the
    /// requester of the run.
    fn actor(&self) -> (String, bool) {
        ("operator".to_owned(), false)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SavedChunk {
    pub applied: bool,
    pub seqs: Vec<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct ViewIds {
    pub ids: Vec<String>,
    pub over_cap: bool,
}

/// One field change of a run: `field` is `linked`, `tag_pos` or `tag_state` (`item_id` empty).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub tag_id: String,
    pub item_id: String,
    pub field: String,
    pub before: Value,
    pub after: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Link,
    Unlink,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum BulkTarget {
    Items { item_ids: Vec<String> },
    View { view: Value },
}

/// `sourcebook.bulk.apply`'s input (without operation_id).
#[derive(Debug, Clone, Deserialize)]
pub struct BulkInput {
    pub action: Action,
    pub tag_id: String,
    pub target: BulkTarget,
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
}

/// A run's report (`undo` is `available` while the change list fits `MAX_CHANGES`).
#[derive(Debug, Clone, Serialize)]
pub struct BulkReport {
    pub action: String,
    pub tag_id: String,
    pub kind: TagKind,
    pub items: u64,
    pub changed: u64,
    pub already: u64,
    /// Undo: rows that no longer hold the run's value and were kept.
    pub changed_since: u64,
    /// Items left out because they already have 64 tags.
    pub refused_over_limit: u64,
    /// Items whose library row no longer exists.
    pub not_found: u64,
    pub chunks: u64,
    pub cancelled: bool,
    pub undo: &'static str,
    pub elapsed_ms: u64,
}

impl BulkReport {
    fn new(action: &str, tag: &TagRow) -> BulkReport {
        BulkReport {
            action: action.to_owned(), tag_id: tag.tag_id.clone(), kind: tag.kind, items: 0, changed: 0, already: 0,
            changed_since: 0, refused_over_limit: 0, not_found: 0, chunks: 0, cancelled: false, undo: "available", elapsed_ms: 0,
        }
    }
}

/// The change list of a run, capped at `MAX_CHANGES` (past it, undo is not available).
#[derive(Default)]
struct Changes {
    list: Vec<Change>,
    overflow: bool,
}

impl Changes {
    fn add(&mut self, change: Change) {
        if self.list.len() < MAX_CHANGES {
            self.list.push(change);
        } else {
            self.overflow = true;
        }
    }
}

/// What a chunk wants of one item: an exact order key, and for undo the value the row must still
/// hold (`expect_linked`, `expect_pos`), else the item is kept and counted "changed since".
#[derive(Debug, Clone, Default)]
struct Want {
    item_id: String,
    pos: Option<String>,
    expect_linked: Option<bool>,
    expect_pos: Option<Option<String>>,
}

impl Want {
    fn item(id: &str) -> Want {
        Want { item_id: id.to_owned(), ..Want::default() }
    }
}

/// Where new album members go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// After the album's last member, in the chunk's order (bulk link, merge into an album).
    Append,
    /// The wanted key of each item, else none (tags, unlink, respace, undo).
    Exact,
}

#[derive(Default)]
struct ChunkCounts {
    changed: u64,
    already: u64,
    changed_since: u64,
    refused: u64,
    not_found: u64,
}

fn context(host: &dyn BulkHost, now_ms: i64) -> SaveContext {
    let ids = host.new_ids(4);
    let hex = |s: &String| s.replace('-', "");
    let (actor, actor_verified) = host.actor();
    SaveContext {
        save_id: ids[0].clone(),
        op_id: ids[1].clone(),
        op_hash: format!("{}{}", hex(&ids[2]), hex(&ids[3])),
        actor,
        actor_verified,
        at_ms: now_ms,
    }
}

fn pos_value(pos: Option<&String>) -> Value {
    pos.map_or(Value::Null, |p| json!(p))
}

/// One chunk of links of one tag through the save sequence. A chunk too large for one save is
/// split in two. Returns false when cancelled.
#[allow(clippy::too_many_arguments)]
fn link_chunk(
    port: &dyn StorePort, host: &dyn BulkHost, command: &'static str, tag_id: &str, wants: &[Want], linked: bool, place: Place,
    cancel: &CancelFlag, counts: &mut ChunkCounts, changes: &mut Changes,
) -> Result<bool, SbError> {
    let mut planned: (Vec<Change>, ChunkCounts) = Default::default();
    let result = {
        let mut plan = || -> Result<PlanOutcome, SbError> {
            planned = Default::default();
            let tag = tag_row(port, tag_id)?;
            let ids: Vec<String> = wants.iter().map(|w| w.item_id.clone()).collect();
            let identities: HashMap<String, ItemIdentity> = host.identities(&ids)?.into_iter().map(|i| (i.item_id.clone(), i)).collect();
            let rows = link_rows(port, tag_id, &ids)?;
            let album = tag.kind == TagKind::Album;
            let mut chosen: Vec<(&Want, Option<LinkRow>)> = Vec::new();
            for (want, row) in wants.iter().zip(rows) {
                if !identities.contains_key(&want.item_id) {
                    planned.1.not_found += 1;
                    continue;
                }
                let is_linked = row.as_ref().is_some_and(|r| r.linked);
                let row_pos = row.as_ref().filter(|r| r.linked).and_then(|r| r.pos.clone());
                if want.expect_linked.is_some_and(|e| e != is_linked) || want.expect_pos.as_ref().is_some_and(|e| *e != row_pos) {
                    planned.1.changed_since += 1;
                    continue;
                }
                chosen.push((want, row));
            }
            // The 64-tags limit for items gaining a tag of kind tag.
            if linked && !album {
                let gaining: Vec<String> = chosen.iter().filter(|(_, r)| !r.as_ref().is_some_and(|r| r.linked)).map(|(w, _)| w.item_id.clone()).collect();
                let counts = tags_per_item(port, &gaining)?;
                let full: HashSet<String> = gaining.iter().filter(|id| counts.get(*id).copied().unwrap_or(0) >= MAX_TAGS_PER_ITEM).cloned().collect();
                planned.1.refused += full.len() as u64;
                chosen.retain(|(w, _)| !full.contains(&w.item_id));
                let checked: Vec<(String, usize)> = gaining.iter().filter(|id| !full.contains(*id)).map(|id| (id.clone(), counts.get(id).copied().unwrap_or(0))).collect();
                check_tags_per_item(&checked)?;
            }
            // Order keys of new album members.
            let mut keys: Vec<String> = Vec::new();
            if linked && album && place == Place::Append {
                let fresh = chosen.iter().filter(|(_, r)| !r.as_ref().is_some_and(|r| r.linked)).count();
                if fresh > 0 {
                    keys = keys_between(album_last_pos(port, tag_id)?.as_deref(), None, fresh)?;
                }
            }
            let mut keys = keys.into_iter();
            let mut items: Vec<(ItemIdentity, Option<LinkRow>, Option<String>)> = Vec::new();
            for (want, row) in chosen {
                let was_linked = row.as_ref().is_some_and(|r| r.linked);
                let was_pos = row.as_ref().filter(|r| r.linked).and_then(|r| r.pos.clone());
                let wanted_pos = match (linked, album, place) {
                    (true, true, Place::Append) if !was_linked => keys.next(),
                    (true, true, _) => want.pos.clone(),
                    _ => None,
                };
                let after_pos = if !linked { None } else if wanted_pos.is_some() { wanted_pos.clone() } else { was_pos.clone() };
                let mut any = false;
                if was_linked != linked {
                    planned.0.push(Change { tag_id: tag_id.to_owned(), item_id: want.item_id.clone(), field: "linked".into(), before: json!(was_linked), after: json!(linked) });
                    any = true;
                }
                if album && after_pos != was_pos {
                    planned.0.push(Change { tag_id: tag_id.to_owned(), item_id: want.item_id.clone(), field: "tag_pos".into(), before: pos_value(was_pos.as_ref()), after: pos_value(after_pos.as_ref()) });
                    any = true;
                }
                if any { planned.1.changed += 1 } else { planned.1.already += 1 }
                items.push((identities[&want.item_id].clone(), row, wanted_pos));
            }
            if items.is_empty() || planned.1.changed == 0 {
                return Ok(PlanOutcome::NothingToDo(Value::Null));
            }
            plan_tag_links(&items, &tag, linked, &context(host, voxvulgi_kernel::now_ms()))
        };
        host.save(command, wants.len(), cancel, &mut plan)
    };
    match result {
        Ok(saved) => {
            let (list, c) = std::mem::take(&mut planned);
            if saved.applied {
                list.into_iter().for_each(|change| changes.add(change));
                counts.changed += c.changed;
                counts.already += c.already;
            } else {
                counts.already += c.changed + c.already;
            }
            counts.changed_since += c.changed_since;
            counts.refused += c.refused;
            counts.not_found += c.not_found;
            Ok(true)
        }
        Err(error) if error.code == ErrorCode::Cancelled => Ok(false),
        Err(error) if error.code == ErrorCode::TooLarge && wants.len() > 1 => {
            let (a, b) = wants.split_at(wants.len() / 2);
            Ok(link_chunk(port, host, command, tag_id, a, linked, place, cancel, counts, changes)?
                && link_chunk(port, host, command, tag_id, b, linked, place, cancel, counts, changes)?)
        }
        Err(error) => Err(error),
    }
}

/// Links or unlinks `wants` in chunks of `CHUNK_ITEMS`, 50 ms apart, cancel between chunks.
#[allow(clippy::too_many_arguments)]
fn run_chunks(
    port: &dyn StorePort, host: &dyn BulkHost, command: &'static str, tag_id: &str, wants: &[Want], linked: bool, place: Place,
    progress: &dyn Fn(Progress), cancel: &CancelFlag, report: &mut BulkReport, changes: &mut Changes,
) -> Result<bool, SbError> {
    let mut counts = ChunkCounts::default();
    let total = wants.len() as u64;
    let mut done = 0u64;
    let mut finished = true;
    for (index, chunk) in wants.chunks(CHUNK_ITEMS).enumerate() {
        if cancel.is_cancelled() {
            finished = false;
            break;
        }
        if index > 0 || report.chunks > 0 {
            std::thread::sleep(CHUNK_PAUSE);
        }
        progress(Progress { phase: "write", done, total });
        report.chunks += 1;
        if !link_chunk(port, host, command, tag_id, chunk, linked, place, cancel, &mut counts, changes)? {
            finished = false;
            break;
        }
        done += chunk.len() as u64;
    }
    report.changed += counts.changed;
    report.already += counts.already;
    report.changed_since += counts.changed_since;
    report.refused_over_limit += counts.refused;
    report.not_found += counts.not_found;
    if !finished {
        report.cancelled = true;
    }
    Ok(finished)
}

fn active(tag: TagRow) -> Result<TagRow, SbError> {
    if tag.sb_state != "active" {
        return Err(SbError::invalid_input("This tag or album was deleted or merged; reload the tag list."));
    }
    Ok(tag)
}

fn finish(mut report: BulkReport, changes: Changes, started: Instant) -> (BulkReport, Vec<Change>) {
    if changes.overflow {
        report.undo = "not_available";
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    (report, changes.list)
}

/// Refuses an album that would pass `MAX_ALBUM_ITEMS` with these items before any write.
fn check_album_room(port: &dyn StorePort, album: &TagRow, ids: &[String]) -> Result<(), SbError> {
    let now = linked_count(port, &album.tag_id)? as usize;
    if now + ids.len() <= MAX_ALBUM_ITEMS {
        return Ok(());
    }
    let already = ids.chunks(crate::gallery_plans::ID_BATCH)
        .map(|batch| link_rows(port, &album.tag_id, batch).map(|rows| rows.iter().flatten().filter(|r| r.linked).count()))
        .sum::<Result<usize, SbError>>()?;
    if now + ids.len() - already > MAX_ALBUM_ITEMS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("An album holds at most {MAX_ALBUM_ITEMS} items; add fewer or make a second album.")));
    }
    Ok(())
}

/// `sourcebook.bulk.apply`: link or unlink a selection or a view.
pub fn run_bulk(port: &dyn StorePort, host: &dyn BulkHost, input: &BulkInput, progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<(BulkReport, Vec<Change>), SbError> {
    let started = Instant::now();
    let tag = active(tag_row(port, &input.tag_id)?)?;
    let ids: Vec<String> = match &input.target {
        BulkTarget::Items { item_ids } => {
            if item_ids.is_empty() || item_ids.len() > MAX_SELECTION {
                return Err(SbError::invalid_input(format!("Pick 1 to {MAX_SELECTION} items.")));
            }
            let mut seen = HashSet::new();
            let ids: Vec<String> = item_ids.iter().map(|id| id.trim().to_owned()).filter(|id| seen.insert(id.clone())).collect();
            if !ids.iter().all(|id| ItemId::is_valid(id)) {
                return Err(SbError::invalid_input("Use item ids as the gallery gives them."));
            }
            ids
        }
        BulkTarget::View { view } => {
            progress(Progress { phase: "walk", done: 0, total: 0 });
            let found = host.view_ids(view, MAX_VIEW_ITEMS, cancel)?;
            if found.over_cap || found.ids.len() > MAX_VIEW_ITEMS {
                return Err(SbError::new(ErrorCode::TooLarge, "This view has more than 20,000 items; narrow it with Find, a tag or a kind."));
            }
            found.ids
        }
    };
    let linked = input.action == Action::Link;
    if linked && tag.kind == TagKind::Album {
        check_album_room(port, &tag, &ids)?;
    }
    let mut report = BulkReport::new(if linked { "link" } else { "unlink" }, &tag);
    report.items = ids.len() as u64;
    let mut changes = Changes::default();
    let wants: Vec<Want> = ids.iter().map(|id| Want::item(id)).collect();
    run_chunks(port, host, BULK_COMMAND, &tag.tag_id, &wants, linked, Place::Append, progress, cancel, &mut report, &mut changes)?;
    Ok(finish(report, changes, started))
}

/// Sets a tag's state in one save, recording the change.
fn save_state(port: &dyn StorePort, host: &dyn BulkHost, command: &'static str, tag_id: &str, state: &str, expect: Option<&str>, cancel: &CancelFlag, changes: &mut Changes) -> Result<bool, SbError> {
    let mut before = None;
    let saved = {
        let mut plan = || -> Result<PlanOutcome, SbError> {
            let tag = tag_row(port, tag_id)?;
            let now = state_text(&tag);
            before = Some(now.clone());
            if expect.is_some_and(|e| e != now) || now == state {
                return Ok(PlanOutcome::NothingToDo(Value::Null));
            }
            plan_tag_state(&tag, state, &context(host, voxvulgi_kernel::now_ms()))
        };
        host.save(command, 1, cancel, &mut plan)?
    };
    if saved.applied {
        changes.add(Change { tag_id: tag_id.to_owned(), item_id: String::new(), field: "tag_state".into(), before: json!(before), after: json!(state) });
    }
    Ok(saved.applied)
}

/// `sourcebook.tag.retire`: delete (detach every link, then mark deleted) or merge into a tag of
/// the same kind (link the target, detach the source, then mark `merged:<target>`).
pub fn run_retire(port: &dyn StorePort, host: &dyn BulkHost, tag_id: &str, into: Option<&str>, progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<(BulkReport, Vec<Change>), SbError> {
    let started = Instant::now();
    let tag = active(tag_row(port, tag_id)?)?;
    let target = match into {
        None => None,
        Some(into) if into == tag_id => return Err(SbError::invalid_input("Choose another tag to merge into.")),
        Some(into) => {
            let target = active(tag_row(port, into)?)?;
            if target.kind != tag.kind {
                return Err(SbError::invalid_input("A tag merges only into a tag, and an album only into an album."));
            }
            Some(target)
        }
    };
    progress(Progress { phase: "walk", done: 0, total: 0 });
    let mut members = all_linked(port, tag_id, MAX_VIEW_ITEMS)?;
    if members.len() > MAX_VIEW_ITEMS {
        return Err(SbError::new(ErrorCode::TooLarge, "This tag is on more than 20,000 items; remove it from some items first."));
    }
    if tag.kind == TagKind::Album {
        members = album_sorted(members);
    }
    let ids: Vec<String> = members.iter().map(|r| r.item_id.clone()).collect();
    if let Some(target) = &target {
        if target.kind == TagKind::Album {
            check_album_room(port, target, &ids)?;
        }
    }
    let mut report = BulkReport::new(if target.is_some() { "merge" } else { "delete" }, &tag);
    report.items = ids.len() as u64;
    let mut changes = Changes::default();
    let wants: Vec<Want> = ids.iter().map(|id| Want::item(id)).collect();
    let mut finished = true;
    for (index, chunk) in wants.chunks(CHUNK_ITEMS).enumerate() {
        if cancel.is_cancelled() {
            finished = false;
            break;
        }
        if index > 0 {
            std::thread::sleep(CHUNK_PAUSE);
        }
        progress(Progress { phase: "write", done: (index * CHUNK_ITEMS) as u64, total: wants.len() as u64 });
        let mut steps: Vec<(&str, bool)> = Vec::new();
        match &target {
            None => steps.push((tag_id, false)),
            // A tag item never passes 64 tags in a merge: the source goes first.
            Some(t) if t.kind == TagKind::Tag => { steps.push((tag_id, false)); steps.push((t.tag_id.as_str(), true)); }
            // An album member is never out of both albums: the target comes first.
            Some(t) => { steps.push((t.tag_id.as_str(), true)); steps.push((tag_id, false)); }
        }
        for (step_tag, linked) in steps {
            let mut step = BulkReport::new("", &tag);
            if !run_chunks(port, host, RETIRE_COMMAND, step_tag, chunk, linked, Place::Append, &|_| {}, cancel, &mut step, &mut changes)? {
                finished = false;
            }
            report.chunks += step.chunks;
            report.refused_over_limit += step.refused_over_limit;
            report.not_found += step.not_found;
            if !linked {
                report.changed += step.changed;
                report.already += step.already;
            }
            if !finished {
                break;
            }
        }
        if !finished {
            break;
        }
    }
    if finished {
        let state = match &target {
            None => "deleted".to_owned(),
            Some(t) => format!("merged:{}", t.tag_id),
        };
        progress(Progress { phase: "state", done: wants.len() as u64, total: wants.len() as u64 });
        save_state(port, host, RETIRE_COMMAND, tag_id, &state, Some("active"), cancel, &mut changes)?;
    } else {
        report.cancelled = true;
    }
    Ok(finish(report, changes, started))
}

/// `album_respace`: new evenly spaced keys for every member in the current order. The new keys
/// lie below the first member's key, so a cancelled respace still leaves the order unchanged.
pub fn run_respace(port: &dyn StorePort, host: &dyn BulkHost, album_id: &str, progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<(BulkReport, Vec<Change>), SbError> {
    let started = Instant::now();
    let album = active(tag_row(port, album_id)?)?;
    if album.kind != TagKind::Album {
        return Err(SbError::invalid_input("Only an album has an order to respace."));
    }
    let members = album_sorted(all_linked(port, album_id, MAX_ALBUM_ITEMS)?);
    let first = members.first().and_then(|r| r.pos.clone());
    let keys = match keys_between(None, first.as_deref(), members.len()) {
        Ok(keys) => keys,
        Err(_) => keys_between(None, None, members.len())?,
    };
    let wants: Vec<Want> = members.iter().zip(keys).map(|(row, key)| Want {
        item_id: row.item_id.clone(), pos: Some(key), expect_linked: Some(true), expect_pos: Some(row.pos.clone()),
    }).collect();
    let mut report = BulkReport::new("respace", &album);
    report.items = wants.len() as u64;
    let mut changes = Changes::default();
    run_chunks(port, host, RESPACE_COMMAND, album_id, &wants, true, Place::Exact, progress, cancel, &mut report, &mut changes)?;
    Ok(finish(report, changes, started))
}

/// `sourcebook.bulk.undo`: writes each change's `before` back only where the row still holds its
/// `after` (others are counted `changed_since`); tag states first, so the tags are active again.
pub fn run_undo(port: &dyn StorePort, host: &dyn BulkHost, changes: &[Change], progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<BulkReport, SbError> {
    let started = Instant::now();
    let first_tag = changes.first().map(|c| c.tag_id.clone()).ok_or_else(|| SbError::invalid_input("This run changed nothing; there is nothing to undo."))?;
    let mut report = BulkReport::new("undo", &tag_row(port, &first_tag)?);
    let mut redone = Changes::default();
    for change in changes.iter().filter(|c| c.field == "tag_state") {
        let (Some(before), Some(after)) = (change.before.as_str(), change.after.as_str()) else { continue };
        if save_state(port, host, UNDO_COMMAND, &change.tag_id, before, Some(after), cancel, &mut redone)? {
            report.changed += 1;
        } else {
            report.changed_since += 1;
        }
    }
    // Per (tag, item): the linked and position values to write back and to expect.
    let mut items: BTreeMap<(String, String), (Option<(bool, bool)>, Option<(Option<String>, Option<String>)>)> = BTreeMap::new();
    let mut order: Vec<(String, String)> = Vec::new();
    for change in changes.iter().filter(|c| c.field != "tag_state") {
        let key = (change.tag_id.clone(), change.item_id.clone());
        if !items.contains_key(&key) {
            order.push(key.clone());
        }
        let slot = items.entry(key).or_default();
        match change.field.as_str() {
            "linked" => slot.0 = Some((change.before.as_bool().unwrap_or(false), change.after.as_bool().unwrap_or(false))),
            "tag_pos" => slot.1 = Some((change.before.as_str().map(str::to_owned), change.after.as_str().map(str::to_owned))),
            _ => {}
        }
    }
    report.items = order.len() as u64;
    // Groups per tag: back to linked (with the exact key) or back to unlinked.
    let mut groups: BTreeMap<(String, bool), Vec<Want>> = BTreeMap::new();
    let mut tags_in_order: Vec<(String, bool)> = Vec::new();
    for key in &order {
        let (linked, pos) = &items[key];
        let back_linked = linked.map_or(true, |(before, _)| before);
        let want = Want {
            item_id: key.1.clone(),
            pos: if back_linked { pos.as_ref().and_then(|(before, _)| before.clone()) } else { None },
            expect_linked: Some(linked.map_or(true, |(_, after)| after)),
            expect_pos: pos.as_ref().map(|(_, after)| after.clone()),
        };
        let group = (key.0.clone(), back_linked);
        if !groups.contains_key(&group) {
            tags_in_order.push(group.clone());
        }
        groups.entry(group).or_default().push(want);
    }
    let total: u64 = groups.values().map(|g| g.len() as u64).sum();
    let mut done = 0u64;
    for group in tags_in_order {
        let wants = &groups[&group];
        let finished = run_chunks(port, host, UNDO_COMMAND, &group.0, wants, group.1, Place::Exact,
            &|p| progress(Progress { phase: p.phase, done: done + p.done, total }), cancel, &mut report, &mut redone)?;
        done += wants.len() as u64;
        if !finished {
            break;
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

#[cfg(test)]
mod tests;
