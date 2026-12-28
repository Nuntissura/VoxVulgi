//! The restore run (lead decisions restore-run, restore-fill, restore-damage, restore-source,
//! restore-journaling, registration; VV-0364-TD-013 to TD-018).
//!
//! Phases: (1) check the source (read-only pass 1), (2) fold facts and identities (pass 2),
//! (3) hash this profile's pictures that have none when the source holds a hash fact, (4) map
//! every source item through the ladder, (5) register pictures from the pictures folder, (6) write
//! the folded facts this profile lacks in chunks of at most 200 lines and 262,144 bytes through
//! the save sequence, 50 ms apart, (7) report. A preview runs 1, 2, 4, the read-only part of 5
//! and the planning of 6, and writes nothing.
//!
//! WP-0361 (VV-0361-TD-027): the copy's subjects, members, sources, source links, books and
//! subject notes are folded too, subjects mapped (`ladder_subjects`) and written after the tags in
//! the decided order; after a run that wrote anything the host syncs the mapped subjects' books.
//!
//! WP-0365 (VV-0365-TD-029): the copy's `batch.def` and `capture.def` lines are folded too; after
//! items are mapped or registered, batch rows and then capture rows (item mapped by scrape id,
//! `ladder_adopt`) are written before the existing item facts, tags and subject records.
//!
//! WP-0362 (VV-0362-TD-038): the copy's eight calendar kinds are folded too (`ladder_calendar`;
//! the item path drops the `event.place` values `ItemFolder` folds with the item facts); after the
//! subject records, import records, events with their subject links, notes matches, placements
//! (items mapped) and attachments are written, attachment picture files copied before the saves.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_annotations::tags::{link_key, plan_restore_tag_defs, plan_restore_tag_links, LinkRow, RestoreTagFields, TagRow, READ_LINKS_SQL};
use voxvulgi_annotations::{
    plan_restore_items, plan_restore_notes, ItemIdentity, ItemRow, NoteRow, PlanOutcome, RestoreItemFields, RestoreTally,
    SaveContext, MAX_ITEMS_PER_CHUNK,
};
use voxvulgi_calendar::restore::{restore_attachment_files, CalendarRestoreCounts, RestoreMaps};
use voxvulgi_journal::{check_source, fold_source, AdoptFolder, CalendarFolder, DefinitionFolder, FoldValue, ItemFacts, ItemFolder, Line, SourceIdentity, SubjectFolder, TagFacts};
use voxvulgi_kernel::{CancelFlag, EntryKind, ErrorCode, SbError, StorePort};

use crate::hashing::{run_picture_hashing, HashLimits};
use crate::ladder::{is_sha256, map_batch, read_final, read_identities, Mapping, LADDER_BATCH};
use crate::ladder_adopt::{self as adopt, AdoptChunk};
use crate::ladder_calendar::{self as calendar, CalendarChunk};
use crate::ladder_subjects::{self as subjects, BookWant, SubjectChunk};
use crate::ladder_tags::{map_tags, name_of, read_tags, MappedTag, TagMapping};
use crate::paths::{PathPrefix, MAX_PATH_PREFIXES};
use crate::report::RestoreReport;
use crate::{fresh_context, inside, Env, Progress};

/// A source larger than this (segments only) is refused (start value).
pub const MAX_SOURCE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Pause between write chunks so other saves and cancel get in.
pub const CHUNK_PAUSE: Duration = Duration::from_millis(50);
/// Note text bytes per chunk before the line overhead (the journal cap is 262,144 bytes).
const NOTE_CHUNK_TEXT_BYTES: usize = 160 * 1024;
const NOTE_LINE_OVERHEAD: usize = 700;
const DISAGREEMENT_SAMPLE: usize = 20;
const UNMATCHED_SAMPLE: usize = 50;
const COMMAND: &str = "sourcebook.restore.run";
/// New tags per chunk (two lines each) and links per chunk (at most two lines each).
const TAG_DEFS_PER_CHUNK: usize = 100;
const LINKS_PER_CHUNK: usize = 100;

#[derive(Debug, Clone, Deserialize)]
pub struct RestoreInput {
    pub source_dir: String,
    pub pictures_dir: Option<String>,
    #[serde(default)]
    pub path_prefixes: Vec<PathPrefix>,
    #[serde(default)]
    pub allow_partial: bool,
}

/// The checked input: canonical folders and the source's segment bytes.
#[derive(Debug, Clone)]
pub struct ValidInput {
    pub source: PathBuf,
    pub pictures: Option<PathBuf>,
    pub source_bytes: u64,
}

fn plain(message: impl Into<String>) -> SbError {
    SbError::invalid_input(message)
}

fn is_segment_name(name: &str) -> bool {
    name.len() == 18 && name.starts_with("sbj_") && name.ends_with(".jsonl") && name[4..12].bytes().all(|b| b.is_ascii_digit())
}

fn folder(text: &str, what: &str) -> Result<PathBuf, SbError> {
    let path = PathBuf::from(text.trim());
    if path.as_os_str().is_empty() {
        return Err(plain(format!("Choose the {what}.")));
    }
    if !path.is_absolute() {
        return Err(plain(format!("Choose the {what} by its full path.")));
    }
    if !path.is_dir() {
        return Err(plain(format!("The {what} {} does not exist; choose another folder.", path.display())));
    }
    path.canonicalize().map_err(|e| plain(format!("The {what} cannot be opened ({e}); choose another folder.")))
}

/// Checks a restore input before any reading (INVALID_INPUT with a plain sentence): the folders
/// exist; the source is not one of `refused` (this profile's own primary and mirror); on an
/// isolated profile both folders lie inside it; at most 8 path changes; the source holds
/// `sbj_<8 digits>.jsonl` segments of at most 4 GiB together.
pub fn validate_input(input: &RestoreInput, isolated_root: Option<&Path>, refused: &[PathBuf]) -> Result<ValidInput, SbError> {
    let source = folder(&input.source_dir, "safety copy folder")?;
    for own in refused {
        if own.canonicalize().is_ok_and(|own| own == source) {
            return Err(plain("This is this profile's own safety copy; choose a copy from another profile or an older folder."));
        }
    }
    let pictures = match input.pictures_dir.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(text) => Some(folder(text, "pictures folder")?),
        None => None,
    };
    if let Some(root) = isolated_root {
        let outside = |path: &Path| !inside(root, &path.to_string_lossy());
        if outside(&source) || pictures.as_deref().is_some_and(outside) {
            return Err(plain("An isolated proof profile restores only from folders inside the profile; choose a folder there."));
        }
    }
    if input.path_prefixes.len() > MAX_PATH_PREFIXES {
        return Err(plain(format!("Send at most {MAX_PATH_PREFIXES} path changes ({} were sent).", input.path_prefixes.len())));
    }
    if input.path_prefixes.iter().any(|p| p.from.trim().is_empty() || p.to.trim().is_empty()) {
        return Err(plain("Fill in both sides of every path change, or remove the empty one."));
    }
    let mut segments = 0u64;
    let mut source_bytes = 0u64;
    let entries = std::fs::read_dir(&source).map_err(|e| plain(format!("The safety copy folder cannot be read ({e}).")))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_segment_name(&name) {
            segments += 1;
            source_bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    if segments == 0 {
        return Err(plain("This folder holds no safety copy (no sbj_ files); choose the safety_copy folder of the copy to restore."));
    }
    if source_bytes > MAX_SOURCE_BYTES {
        return Err(plain("This safety copy is larger than 4 GiB; VoxVulgi restores copies up to 4 GiB."));
    }
    Ok(ValidInput { source, pictures, source_bytes })
}

/// The hash a source item is known by: its `item.hash` fact, else its folded key hash.
fn hash_of(facts: &ItemFacts) -> Option<String> {
    facts.values.get(&EntryKind::ItemHash).and_then(|v| v.after.as_str()).map(str::to_owned)
        .or_else(|| facts.identity.hash.clone())
        .filter(|h| is_sha256(h))
}

fn removed(facts: &ItemFacts) -> bool {
    facts.values.get(&EntryKind::ItemRemoved).and_then(|v| v.after.as_bool()).unwrap_or(false)
}

/// Flat, sharded and filed pictures. Skip ambiguous homes regardless of directory iteration order.
fn picture_index(dir: &Path) -> HashMap<String, PathBuf> {
    use voxvulgi_handoff::filing::plain;
    let mut out = HashMap::new();
    if !matches!(plain(dir, true), Ok(true)) {
        return out;
    }
    let mut duplicates = std::collections::HashSet::new();
    let mut record = |hash: String, path: PathBuf| {
        if matches!(plain(&path, false), Ok(true)) && out.insert(hash.clone(), path).is_some() {
            duplicates.insert(hash);
        }
    };
    let stem = |name: &str| name.split_once('.').filter(|(_, ext)| !ext.is_empty()).map(|(stem, _)| stem.to_owned());
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_file() {
            if let Some(hash) = stem(&name).filter(|s| is_sha256(s)) {
                record(hash, entry.path());
            }
        } else if kind.is_dir() && matches!(name.len(), 3 | 32) && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && matches!(plain(&entry.path(), true), Ok(true)) {
            for inner in std::fs::read_dir(entry.path()).into_iter().flatten().flatten() {
                let inner_name = inner.file_name().to_string_lossy().into_owned();
                if inner.file_type().is_ok_and(|t| t.is_file()) {
                    if let Some(hash) = stem(&inner_name).filter(|s| is_sha256(s) && (name.len() == 32 || s.starts_with(&name))) {
                        record(hash, inner.path());
                    }
                }
            }
        }
    }
    out.retain(|hash, _| !duplicates.contains(hash));
    out
}

/// What one target item receives: per kind the value of the latest source line.
#[derive(Default)]
struct Target {
    values: BTreeMap<EntryKind, FoldValue>,
    /// Registered by this run (its hash line came from register-by-hash).
    registered: bool,
    /// A preview's would-be registration: no library item yet.
    pending: bool,
    /// WP-0360: per mapped tag id the latest source `linked` and `pos`.
    links: BTreeMap<String, (Option<FoldValue>, Option<FoldValue>)>,
    /// WP-0361: per mapped subject id the latest source book basis and hide.
    books: BTreeMap<String, BookWant>,
}

/// Keeps the value of the later source line.
fn latest(slot: &mut Option<FoldValue>, value: &Option<FoldValue>) {
    if let Some(value) = value {
        if slot.as_ref().is_none_or(|have| have.seq < value.seq) {
            *slot = Some(value.clone());
        }
    }
}

/// The state of a source tag with a merge target mapped to this profile's tag.
fn mapped_state(facts: &TagFacts, mapping: &TagMapping) -> Option<String> {
    let state = facts.state.as_ref().and_then(|v| v.after.as_str())?;
    Some(match state.strip_prefix("merged:") {
        Some(into) => format!("merged:{}", mapping.target(into).unwrap_or(into)),
        None => state.to_owned(),
    })
}

/// The row a preview plans links against for a tag it would make.
fn made_row(mapped: &MappedTag, name: Option<String>, state: Option<String>) -> TagRow {
    let state = state.unwrap_or_else(|| "active".to_owned());
    let (sb_state, merged_into) = match state.strip_prefix("merged:") {
        Some(into) => ("merged".to_owned(), Some(into.to_owned())),
        None => (state, None),
    };
    let name = name.unwrap_or_default();
    TagRow {
        tag_id: mapped.target.clone(), name_fold: voxvulgi_annotations::tags::fold_tag_name(&name), name, kind: mapped.kind,
        sb_state, merged_into, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    }
}

pub(crate) const NOTE_ROWS_SQL: &str = "SELECT target_id, text, rev, last_op_id, last_op_hash, updated_at_ms FROM $keys.map(|$k| type::record('sb_note', $k));";

#[derive(Deserialize)]
struct NoteRowKeyed {
    target_id: String,
    #[serde(flatten)]
    row: NoteRow,
}

fn note_rows(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, NoteRow>, SbError> {
    let keys: Vec<String> = ids.iter().map(|id| format!("item.{id}")).collect();
    let rows: Vec<NoteRowKeyed> = read_final(port, NOTE_ROWS_SQL, json!({"keys": keys}))?;
    Ok(rows.into_iter().map(|r| (r.target_id, r.row)).collect())
}

fn add_tally(report: &mut RestoreReport, tally: &RestoreTally) {
    for (kind, n) in &tally.written {
        report.kind(kind).restored += n;
    }
    for (kind, n) in &tally.already {
        report.kind(kind).already += n;
    }
    for (kind, n) in &tally.kept {
        report.kind(kind).kept += n;
    }
}

/// One link to restore: the mapped item and tag, and the latest source `linked` and `pos`.
#[derive(Debug, Clone)]
struct LinkWant {
    item: String,
    tag: String,
    linked: Option<FoldValue>,
    pos: Option<FoldValue>,
}

impl LinkWant {
    fn kinds(&self) -> Vec<&'static str> {
        let mut kinds = Vec::new();
        if self.linked.is_some() {
            kinds.push(EntryKind::TagLink.as_str());
        }
        if self.pos.is_some() {
            kinds.push(EntryKind::TagPos.as_str());
        }
        kinds
    }
}

enum Chunk<'a> {
    Items(Vec<(&'a String, RestoreItemFields)>),
    Notes(Vec<(&'a String, String)>),
    /// Tag definitions: (this profile's tag id, the source facts mapped).
    TagDefs(Vec<RestoreTagFields>),
    /// Links, with the rows a preview uses for tags it has not made.
    Links(Vec<LinkWant>, BTreeMap<String, TagRow>),
    /// WP-0361: subjects, sources, members, source links, books or subject notes.
    Subjects(SubjectChunk),
    /// WP-0365: old-job batches or brought-in captures.
    Adopt(AdoptChunk),
    /// WP-0362: calendar records of one kind.
    Calendar(CalendarChunk<'a>),
}

impl Chunk<'_> {
    fn len(&self) -> usize {
        match self {
            Chunk::Items(items) => items.len(),
            Chunk::Notes(notes) => notes.len(),
            Chunk::TagDefs(defs) => defs.len(),
            Chunk::Links(links, _) => links.len(),
            Chunk::Subjects(chunk) => chunk.len(),
            Chunk::Adopt(chunk) => chunk.len(),
            Chunk::Calendar(chunk) => chunk.len(),
        }
    }

    fn split(self) -> (Self, Self) {
        match self {
            Chunk::Items(mut items) => {
                let rest = items.split_off(items.len() / 2);
                (Chunk::Items(items), Chunk::Items(rest))
            }
            Chunk::Notes(mut notes) => {
                let rest = notes.split_off(notes.len() / 2);
                (Chunk::Notes(notes), Chunk::Notes(rest))
            }
            Chunk::TagDefs(mut defs) => {
                let rest = defs.split_off(defs.len() / 2);
                (Chunk::TagDefs(defs), Chunk::TagDefs(rest))
            }
            Chunk::Links(mut links, made) => {
                let rest = links.split_off(links.len() / 2);
                (Chunk::Links(links, made.clone()), Chunk::Links(rest, made))
            }
            Chunk::Subjects(chunk) => {
                let (a, b) = chunk.split();
                (Chunk::Subjects(a), Chunk::Subjects(b))
            }
            Chunk::Adopt(chunk) => {
                let (a, b) = chunk.split();
                (Chunk::Adopt(a), Chunk::Adopt(b))
            }
            Chunk::Calendar(chunk) => {
                let (a, b) = chunk.split();
                (Chunk::Calendar(a), Chunk::Calendar(b))
            }
        }
    }

    fn ids(&self) -> Vec<String> {
        match self {
            Chunk::Items(items) => items.iter().map(|(id, _)| (*id).clone()).collect(),
            Chunk::Notes(notes) => notes.iter().map(|(id, _)| (*id).clone()).collect(),
            Chunk::TagDefs(_) | Chunk::Subjects(_) | Chunk::Adopt(_) | Chunk::Calendar(_) => Vec::new(),
            Chunk::Links(links, _) => {
                let mut ids: Vec<String> = links.iter().map(|l| l.item.clone()).collect();
                ids.sort();
                ids.dedup();
                ids
            }
        }
    }

    /// Fresh reads, then the fill-rule planner. Targets whose library row went away are left out
    /// and returned so their facts count as not matched.
    fn plan(&self, port: &dyn StorePort, ctx: &SaveContext) -> Result<Planned, SbError> {
        match self {
            Chunk::TagDefs(defs) => return plan_tag_defs(port, defs, ctx),
            Chunk::Links(links, made) => return plan_links(port, links, made, ctx),
            Chunk::Subjects(chunk) => {
                let (plan, tally, gone) = chunk.plan(port, ctx)?;
                return Ok(Planned { plan, tally, gone, unmatched: Vec::new(), calendar: CalendarRestoreCounts::default() });
            }
            Chunk::Adopt(chunk) => {
                let (plan, tally, unmatched) = chunk.plan(port, ctx)?;
                return Ok(Planned { plan, tally, gone: Vec::new(), unmatched, calendar: CalendarRestoreCounts::default() });
            }
            Chunk::Calendar(chunk) => {
                let (plan, tally, calendar, unmatched) = chunk.plan(port, ctx)?;
                return Ok(Planned { plan, tally, gone: Vec::new(), unmatched, calendar });
            }
            _ => {}
        }
        let ids = self.ids();
        let found = read_identities(port, &ids)?;
        let gone: Vec<String> = ids.iter().filter(|id| !found.contains_key(*id)).cloned().collect();
        let (plan, tally) = match self {
            Chunk::Items(items) => {
                let rows: Vec<(ItemIdentity, Option<ItemRow>, RestoreItemFields)> = items.iter()
                    .filter_map(|(id, fields)| found.get(*id).map(|(identity, row)| (identity.clone(), row.clone(), fields.clone())))
                    .collect();
                if rows.is_empty() {
                    return Ok(Planned::nothing(gone));
                }
                plan_restore_items(&rows, ctx)?
            }
            Chunk::Notes(notes) => {
                let present: Vec<String> = notes.iter().filter(|(id, _)| found.contains_key(*id)).map(|(id, _)| (*id).clone()).collect();
                let mut current = note_rows(port, &present)?;
                let rows: Vec<(ItemIdentity, Option<NoteRow>, String)> = notes.iter()
                    .filter_map(|(id, text)| found.get(*id).map(|(identity, _)| (identity.clone(), current.remove(*id), text.clone())))
                    .collect();
                if rows.is_empty() {
                    return Ok(Planned::nothing(gone));
                }
                plan_restore_notes(&rows, ctx)?
            }
            Chunk::TagDefs(_) | Chunk::Links(..) | Chunk::Subjects(_) | Chunk::Adopt(_) | Chunk::Calendar(_) => unreachable!("planned above"),
        };
        Ok(Planned { plan, tally, gone, unmatched: Vec::new(), calendar: CalendarRestoreCounts::default() })
    }

    /// The kinds a target that went away loses with this chunk.
    fn gone_kinds(&self, id: &str, targets: &BTreeMap<String, Target>) -> Vec<&'static str> {
        match self {
            Chunk::Notes(_) => targets.get(id).filter(|t| t.values.contains_key(&EntryKind::NoteText)).map(|_| vec![EntryKind::NoteText.as_str()]).unwrap_or_default(),
            Chunk::Items(_) => targets.get(id).map(|t| t.values.keys().filter(|k| **k != EntryKind::NoteText).map(|k| k.as_str()).collect()).unwrap_or_default(),
            Chunk::TagDefs(_) | Chunk::Adopt(_) | Chunk::Calendar(_) => Vec::new(),
            Chunk::Links(links, _) => links.iter().filter(|l| l.item == id).flat_map(LinkWant::kinds).collect(),
            Chunk::Subjects(chunk) => chunk.gone_kinds(id),
        }
    }
}

/// Fresh reads of this profile's tag rows, then the fill-rule planner of tag definitions.
fn plan_tag_defs(port: &dyn StorePort, defs: &[RestoreTagFields], ctx: &SaveContext) -> Result<Planned, SbError> {
    let rows = read_tags(port, &defs.iter().map(|d| d.tag_id.clone()).collect::<Vec<_>>())?;
    let pairs: Vec<(Option<TagRow>, RestoreTagFields)> = defs.iter().map(|d| (rows.get(&d.tag_id).cloned(), d.clone())).collect();
    let (plan, tally) = plan_restore_tag_defs(&pairs, ctx)?;
    Ok(Planned { plan, tally, gone: Vec::new(), unmatched: Vec::new(), calendar: CalendarRestoreCounts::default() })
}

/// Fresh reads of the items, tags and link rows, then the fill-rule planner of links. Links of a
/// tag this profile does not hold (a definition kept because its name was taken) are not matched.
fn plan_links(port: &dyn StorePort, links: &[LinkWant], made: &BTreeMap<String, TagRow>, ctx: &SaveContext) -> Result<Planned, SbError> {
    let mut ids: Vec<String> = links.iter().map(|l| l.item.clone()).collect();
    ids.sort();
    ids.dedup();
    let found = read_identities(port, &ids)?;
    let gone: Vec<String> = ids.iter().filter(|id| !found.contains_key(*id)).cloned().collect();
    let mut tag_ids: Vec<String> = links.iter().map(|l| l.tag.clone()).collect();
    tag_ids.sort();
    tag_ids.dedup();
    let mut tags = read_tags(port, &tag_ids)?;
    for (id, row) in made {
        tags.entry(id.clone()).or_insert_with(|| row.clone());
    }
    let keys: Vec<String> = links.iter().map(|l| link_key(&l.tag, &l.item)).collect();
    let mut rows: HashMap<(String, String), LinkRow> = HashMap::new();
    for batch in keys.chunks(200) {
        let found: Vec<LinkRow> = read_final(port, READ_LINKS_SQL, json!({"keys": batch}))?;
        rows.extend(found.into_iter().map(|r| ((r.sb_tag_id.clone(), r.item_id.clone()), r)));
    }
    let mut planned = Planned::nothing(gone);
    let mut items = Vec::new();
    for link in links {
        let (Some((identity, _)), Some(tag)) = (found.get(&link.item), tags.get(&link.tag)) else {
            if found.contains_key(&link.item) {
                // The tag is not on this profile: its facts are not matched.
                planned.unmatched.extend(link.kinds());
            }
            continue;
        };
        let linked = link.linked.as_ref().and_then(|v| v.after.as_bool());
        let pos = link.pos.as_ref().map(|v| v.after.as_str().map(str::to_owned));
        items.push((identity.clone(), rows.remove(&(link.tag.clone(), link.item.clone())), tag.clone(), linked, pos));
    }
    if !items.is_empty() {
        let (plan, tally) = plan_restore_tag_links(&items, ctx)?;
        planned.plan = plan;
        planned.tally = tally;
    }
    Ok(planned)
}

/// A chunk's plan: the save plan, its tally, targets whose library row went away, the kinds of
/// facts whose tag this profile does not hold and (WP-0362) a calendar chunk's counts.
struct Planned {
    plan: PlanOutcome,
    tally: RestoreTally,
    gone: Vec<String>,
    unmatched: Vec<&'static str>,
    calendar: CalendarRestoreCounts,
}

impl Planned {
    fn nothing(gone: Vec<String>) -> Planned {
        Planned { plan: PlanOutcome::NothingToDo(Value::Null), tally: RestoreTally::default(), gone, unmatched: Vec::new(), calendar: CalendarRestoreCounts::default() }
    }
}

/// What a chunk did.
enum Written {
    Done(Planned),
    Busy,
    Cancelled,
}

fn write_chunk(env: &Env, chunk: &Chunk, dry_run: bool, cancel: &CancelFlag) -> Result<Written, SbError> {
    if dry_run {
        let ctx = fresh_context(COMMAND, (env.now_ms)());
        return Ok(Written::Done(chunk.plan(env.port, &ctx)?));
    }
    let mut last = Planned::nothing(Vec::new());
    let result = {
        let mut plan = || {
            let ctx = fresh_context(COMMAND, (env.now_ms)());
            let mut planned = chunk.plan(env.port, &ctx)?;
            let plan = std::mem::replace(&mut planned.plan, PlanOutcome::NothingToDo(Value::Null));
            last = planned;
            Ok(plan)
        };
        env.saver.save(COMMAND, chunk.len(), cancel, &mut plan)
    };
    match result {
        Ok(_) => Ok(Written::Done(last)),
        Err(error) if error.code == ErrorCode::StoreConflict => Ok(Written::Busy),
        Err(error) if error.code == ErrorCode::Cancelled => Ok(Written::Cancelled),
        Err(error) => Err(error),
    }
}

/// Writes (or, in a preview, plans) one chunk; a chunk too large for one save is split in two.
fn write_or_split(env: &Env, chunk: Chunk, dry_run: bool, cancel: &CancelFlag, report: &mut RestoreReport, targets: &BTreeMap<String, Target>) -> Result<bool, SbError> {
    match write_chunk(env, &chunk, dry_run, cancel) {
        Ok(Written::Done(planned)) => {
            add_tally(report, &planned.tally);
            report.calendar.add(&planned.calendar);
            // A target whose library row went away after mapping: its facts were not written.
            for id in planned.gone {
                for kind in chunk.gone_kinds(&id, targets) {
                    report.kind(kind).not_matched += 1;
                }
            }
            for kind in planned.unmatched {
                report.kind(kind).not_matched += 1;
            }
            Ok(true)
        }
        Ok(Written::Busy) => {
            report.busy_chunks += 1;
            Ok(true)
        }
        Ok(Written::Cancelled) => Ok(false),
        Err(error) if error.code == ErrorCode::TooLarge && chunk.len() > 1 => {
            let (a, b) = chunk.split();
            Ok(write_or_split(env, a, dry_run, cancel, report, targets)? && write_or_split(env, b, dry_run, cancel, report, targets)?)
        }
        Err(error) => Err(error),
    }
}

fn damage_error(report: &RestoreReport) -> SbError {
    let damage = report.source.damage.as_ref();
    SbError::invalid_input(format!(
        "The safety copy is damaged in {} at line {} (line number {} of the copy); nothing was restored. Restore the part before the damage, or choose another copy.",
        damage.map_or("?", |d| d.segment.as_str()), damage.map_or(0, |d| d.line_in_segment), damage.map_or(0, |d| d.seq),
    ))
}

/// The report of a restore refused for damage (the run failed and wrote nothing; this report
/// names the segment, line and seq), or `None` when the source is not damaged or unreadable.
pub fn damage_report(input: &RestoreInput, isolated_root: Option<&Path>) -> Option<RestoreReport> {
    let valid = validate_input(input, isolated_root, &[]).ok()?;
    let summary = check_source(&valid.source, MAX_SOURCE_BYTES).ok()?;
    summary.damage.is_some().then(|| RestoreReport::new(false, summary))
}

/// Runs a restore (or a preview with `dry_run`). Cancel is honoured between chunks and between
/// files; the report then holds what was written so far, and a rerun completes the rest.
pub fn run_restore(env: &Env, input: &RestoreInput, dry_run: bool, progress: &dyn Fn(Progress), cancel: &CancelFlag) -> Result<RestoreReport, SbError> {
    let started = Instant::now();
    let valid = validate_input(input, env.isolated_root.as_deref(), &[])?;
    // (1) Check the source.
    progress(Progress { phase: "check", done: 0, total: valid.source_bytes });
    let summary = check_source(&valid.source, MAX_SOURCE_BYTES)?;
    let mut report = RestoreReport::new(dry_run, summary.clone()).with_tag_kinds();
    if summary.damage.is_some() && !dry_run && !input.allow_partial {
        return Err(damage_error(&report));
    }
    // (2) Fold facts and identities up to the last good line.
    progress(Progress { phase: "fold", done: 0, total: summary.lines });
    let mut folder = ItemFolder::default();
    let mut definitions = DefinitionFolder::default();
    let mut subject_folder = SubjectFolder::default();
    let mut adopt_folder = AdoptFolder::default();
    let mut calendar_folder = CalendarFolder::default();
    let mut held_face_rows = std::collections::BTreeSet::new();
    fold_source(&valid.source, &summary, &mut |line: &Line| {
        folder.push(line);
        definitions.push(line);
        subject_folder.push(line);
        adopt_folder.push(line);
        calendar_folder.push(line);
        if !summary.voided.contains(&line.seq)
            && (line.kind == EntryKind::FaceReview || (line.kind == EntryKind::Repair && line.field == "face_review"))
        {
            if let Some(key) = voxvulgi_kernel::subject_of(EntryKind::FaceReview, &line.key) {
                held_face_rows.insert(key);
            }
        }
    })?;
    report.unknown_kind_lines = subject_folder.unknown_kind_lines();
    if !held_face_rows.is_empty() {
        // FaceIds and review receipts belong to the originating workspace. A foreign safety copy
        // can contain this evidence without proving that the receiving workspace owns those facts.
        let counts = report.kind(EntryKind::FaceReview.as_str());
        counts.in_copy = held_face_rows.len() as u64;
        counts.not_matched = counts.in_copy;
    }
    let facts = calendar::without_placements(folder.finish());
    let defs = definitions.finish();
    let subject_defs = subject_folder.finish();
    subjects::count_in_copy(&subject_defs, &mut report);
    // WP-0365: the copy's old-job batches and brought-in captures.
    let (adopt_batches, captures) = adopt::folded(&adopt_folder.finish());
    adopt::count_in_copy(&adopt_batches, &captures, &mut report);
    // WP-0362: the copy's calendar records.
    let calendar_facts = calendar::folded(&calendar_folder.finish())?;
    calendar::count_in_copy(&calendar_facts, &mut report);
    for item in facts.values() {
        for kind in item.values.keys() {
            if kind.field().is_some() {
                report.kind(kind.as_str()).in_copy += 1;
            }
        }
        for link in item.links.values() {
            for (kind, present) in [(EntryKind::TagLink, link.linked.is_some()), (EntryKind::TagPos, link.pos.is_some())] {
                if present {
                    report.kind(kind.as_str()).in_copy += 1;
                }
            }
        }
        for book in item.books.values() {
            report.kind(EntryKind::BookMember.as_str()).in_copy += u64::from(book.basis.is_some());
            report.kind(EntryKind::BookHidden.as_str()).in_copy += u64::from(book.hidden.is_some());
        }
    }
    for def in defs.values() {
        for (kind, present) in [(EntryKind::TagName, def.name.is_some()), (EntryKind::TagState, def.state.is_some())] {
            if present {
                report.kind(kind.as_str()).in_copy += 1;
            }
        }
    }
    let any_hash = facts.values().any(|f| hash_of(f).is_some());
    // (3) Hash this profile's pictures that have none (not in a preview).
    if any_hash && !dry_run {
        let limits = HashLimits { max_files: usize::MAX, max_bytes: u64::MAX, max_ms: u64::MAX, max_file_bytes: crate::hashing::MAX_FILE_BYTES };
        let hashed = run_picture_hashing(env, limits, &|p| progress(Progress { phase: "hash", done: p.done, total: p.total }), cancel)?;
        report.hashed = hashed.hashed;
    }
    if cancel.is_cancelled() {
        report.elapsed_ms = started.elapsed().as_millis() as u64;
        return Ok(report);
    }
    // (4) Map every source item.
    let sources: Vec<(&String, &ItemFacts, SourceIdentity)> = facts.iter().map(|(id, f)| {
        let mut identity = f.identity.clone();
        identity.hash = hash_of(f);
        (id, f, identity)
    }).collect();
    let mut mappings: Vec<Mapping> = Vec::with_capacity(sources.len());
    for (index, batch) in sources.chunks(LADDER_BATCH).enumerate() {
        if cancel.is_cancelled() {
            report.elapsed_ms = started.elapsed().as_millis() as u64;
            return Ok(report);
        }
        progress(Progress { phase: "map", done: (index * LADDER_BATCH) as u64, total: sources.len() as u64 });
        let identities: Vec<&SourceIdentity> = batch.iter().map(|(_, _, identity)| identity).collect();
        mappings.extend(map_batch(env.port, &identities, &input.path_prefixes)?);
    }
    for ((id, _, _), mapping) in sources.iter().zip(&mappings) {
        if let Some(rung) = mapping.rung {
            *report.mapped_by.entry(rung.as_str().to_owned()).or_insert(0) += 1;
        }
        report.ambiguous += u64::from(mapping.ambiguous);
        if let (Some((other_rung, other)), Some(rung), Some(chosen)) = (&mapping.disagreement, mapping.rung, &mapping.target) {
            report.ladder_disagreements += 1;
            if report.disagreement_sample.len() < DISAGREEMENT_SAMPLE {
                report.disagreement_sample.push(json!({
                    "item_id": id, "rung": rung.as_str(), "chosen": chosen, "other_rung": other_rung.as_str(), "other": other,
                }));
            }
        }
    }
    if dry_run && any_hash {
        let unhashed_pictures = !env.pictures.pictures_without_hash(None, 1)?.is_empty();
        if unhashed_pictures {
            report.needs_hashing = sources.iter().zip(&mappings)
                .filter(|((_, _, identity), mapping)| mapping.target.is_none() && identity.hash.is_some()).count() as u64;
        }
    }
    // (5) Register pictures of unmatched items from the pictures folder.
    let mut targets_of: Vec<Option<(String, bool, bool)>> = mappings.iter().map(|m| m.target.clone().map(|t| (t, false, false))).collect();
    if let Some(pictures) = &valid.pictures {
        let index = picture_index(pictures);
        let candidates: Vec<usize> = (0..sources.len()).filter(|&i| targets_of[i].is_none() && sources[i].2.hash.is_some()).collect();
        for (done, i) in candidates.iter().copied().enumerate() {
            if cancel.is_cancelled() {
                report.elapsed_ms = started.elapsed().as_millis() as u64;
                return Ok(report);
            }
            progress(Progress { phase: "register", done: done as u64, total: candidates.len() as u64 });
            let (_, facts, identity) = &sources[i];
            let hash = identity.hash.clone().expect("candidates have a hash");
            let Some(path) = index.get(&hash) else {
                if !removed(facts) {
                    report.file_missing += 1;
                }
                continue;
            };
            if removed(facts) {
                report.removed_not_registered += 1;
                continue;
            }
            let check = || cancel.is_cancelled();
            let (actual, size) = match voxvulgi_handoff::sha256_file(path, &check) {
                Ok(read) => read,
                Err(_) if cancel.is_cancelled() => {
                    report.elapsed_ms = started.elapsed().as_millis() as u64;
                    return Ok(report);
                }
                Err(_) => {
                    report.file_missing += 1;
                    continue;
                }
            };
            if actual != hash {
                report.hash_mismatch += 1;
                continue;
            }
            if dry_run {
                report.registered += 1;
                targets_of[i] = Some((format!("\u{0}pending.{}", sources[i].0), false, true));
                continue;
            }
            if let Ok(item_id) = env.registrar.register(path, &hash, size) {
                report.registered += 1;
                targets_of[i] = Some((item_id, true, false));
            }
        }
    }
    // WP-0365: each capture's item by its scrape id: the target of the source item with that hash
    // (a preview's would-be registration stands in as the source item id), else this profile's.
    let mut by_hash: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for ((id, _, identity), target) in sources.iter().zip(&targets_of) {
        if let (Some(hash), Some((target, _, pending))) = (&identity.hash, target) {
            by_hash.entry(hash.clone()).or_insert_with(|| (if *pending { (*id).clone() } else { target.clone() }, *pending));
        }
    }
    let capture_targets = adopt::targets(env.port, &captures, &by_hash)?;
    // WP-0360: map every source tag (reads only, so a preview maps as the run does).
    let tag_map = if defs.is_empty() { TagMapping::default() } else { map_tags(env.port, &defs)? };
    for mapped in tag_map.tags.values() {
        *report.tags_mapped_by.entry(mapped.rung.as_str().to_owned()).or_insert(0) += 1;
    }
    // WP-0361: map every source subject (reads only, as the tags).
    let subject_map = subjects::map(env.port, &subject_defs)?;
    report.subjects_mapped_by = subject_map.counts();
    let book_kinds = |book: &voxvulgi_journal::BookFacts| BookWant { basis: book.basis.clone(), hidden: book.hidden.clone() }.kinds();
    // (6) Merge per target: per kind the value of the latest source line; count collisions.
    let mut targets: BTreeMap<String, Target> = BTreeMap::new();
    for ((_, facts, identity), target) in sources.iter().zip(&targets_of) {
        let Some((target_id, registered, pending)) = target else {
            for kind in facts.values.keys().filter(|k| k.field().is_some()) {
                report.kind(kind.as_str()).not_matched += 1;
            }
            for (tag, link) in &facts.links {
                if tag_map.target(tag).is_none() {
                    report.links_tag_not_found += 1;
                    continue;
                }
                for (kind, present) in [(EntryKind::TagLink, link.linked.is_some()), (EntryKind::TagPos, link.pos.is_some())] {
                    if present {
                        report.kind(kind.as_str()).not_matched += 1;
                    }
                }
            }
            for book in facts.books.values() {
                report.book_items_not_found += 1;
                for kind in book_kinds(book) {
                    report.kind(kind).not_matched += 1;
                }
            }
            if report.unmatched_sample.len() < UNMATCHED_SAMPLE {
                report.unmatched_sample.push(identity.clone());
            }
            continue;
        };
        let entry = targets.entry(target_id.clone());
        let slot = match entry {
            std::collections::btree_map::Entry::Occupied(slot) => {
                report.collided += 1;
                slot.into_mut()
            }
            std::collections::btree_map::Entry::Vacant(slot) => slot.insert(Target::default()),
        };
        slot.registered |= *registered;
        slot.pending |= *pending;
        for (kind, value) in &facts.values {
            if kind.field().is_none() {
                continue;
            }
            match slot.values.get(kind) {
                Some(have) if have.seq >= value.seq => {}
                _ => {
                    slot.values.insert(*kind, value.clone());
                }
            }
        }
        for (tag, link) in &facts.links {
            let Some(mapped) = tag_map.target(tag) else {
                report.links_tag_not_found += 1;
                continue;
            };
            let want = slot.links.entry(mapped.to_owned()).or_default();
            latest(&mut want.0, &link.linked);
            latest(&mut want.1, &link.pos);
        }
        for (subject, book) in &facts.books {
            let Some(mapped) = subject_map.target(subject) else {
                // A book of a subject the copy does not define.
                book_kinds(book).into_iter().for_each(|kind| report.kind(kind).not_matched += 1);
                continue;
            };
            let want = slot.books.entry(mapped.to_owned()).or_default();
            latest(&mut want.basis, &book.basis);
            latest(&mut want.hidden, &book.hidden);
        }
    }
    // Would-be registrations of a preview: a new item holds nothing, so every fact is restored.
    for target in targets.values().filter(|t| t.pending) {
        for kind in target.values.keys() {
            report.kind(kind.as_str()).restored += 1;
        }
        // Fill rule on an item with no link rows: a link is made only where the copy says linked.
        for (linked, pos) in target.links.values() {
            let made = linked.as_ref().and_then(|v| v.after.as_bool()) == Some(true);
            for (kind, present) in [(EntryKind::TagLink, linked.is_some()), (EntryKind::TagPos, pos.is_some())] {
                if present {
                    let counts = report.kind(kind.as_str());
                    if made { counts.restored += 1 } else { counts.already += 1 }
                }
            }
        }
        for want in target.books.values() {
            subjects::count_pending_books(want, &mut report);
        }
    }
    let mut item_chunks: Vec<Chunk> = Vec::new();
    let mut note_chunks: Vec<Chunk> = Vec::new();
    let (mut items, mut item_lines) = (Vec::new(), 0usize);
    let (mut notes, mut note_bytes) = (Vec::new(), 0usize);
    for (id, target) in targets.iter().filter(|(_, t)| !t.pending) {
        let get = |kind: EntryKind| target.values.get(&kind).map(|v| v.after.clone());
        let mut fields = RestoreItemFields {
            hidden_everywhere: get(EntryKind::ItemHidden).and_then(|v| v.as_bool()),
            hash: get(EntryKind::ItemHash).and_then(|v| v.as_str().map(str::to_owned)).filter(|h| is_sha256(h)),
            removed: get(EntryKind::ItemRemoved).and_then(|v| v.as_bool()),
        };
        if target.registered && fields.hash.take().is_some() {
            // register-by-hash wrote this item's hash line; restore caused it.
            report.kind("item.hash").restored += 1;
        }
        let lines = [fields.hidden_everywhere.is_some(), fields.hash.is_some(), fields.removed.is_some()].iter().filter(|b| **b).count();
        if lines > 0 {
            if item_lines + lines > MAX_ITEMS_PER_CHUNK {
                item_chunks.push(Chunk::Items(std::mem::take(&mut items)));
                item_lines = 0;
            }
            items.push((id, fields));
            item_lines += lines;
        }
        if let Some(text) = get(EntryKind::NoteText).and_then(|v| v.as_str().map(str::to_owned)) {
            let bytes = text.len() + NOTE_LINE_OVERHEAD;
            if !notes.is_empty() && (notes.len() == MAX_ITEMS_PER_CHUNK || note_bytes + bytes > NOTE_CHUNK_TEXT_BYTES) {
                note_chunks.push(Chunk::Notes(std::mem::take(&mut notes)));
                note_bytes = 0;
            }
            notes.push((id, text));
            note_bytes += bytes;
        }
    }
    if !items.is_empty() {
        item_chunks.push(Chunk::Items(items));
    }
    if !notes.is_empty() {
        note_chunks.push(Chunk::Notes(notes));
    }
    // WP-0360: tag definitions first, then links and positions.
    let mut made: BTreeMap<String, TagRow> = BTreeMap::new();
    let mut tag_defs: Vec<RestoreTagFields> = Vec::new();
    let mut defined = std::collections::BTreeSet::new();
    for (source_id, facts) in &defs {
        let Some(mapped) = tag_map.tags.get(source_id) else { continue };
        let (name, state) = (name_of(facts), mapped_state(facts, &tag_map));
        if !defined.insert(mapped.target.clone()) {
            // A second source tag mapped by name onto the same tag: this profile keeps its own.
            for (kind, present) in [(EntryKind::TagName, name.is_some()), (EntryKind::TagState, state.is_some())] {
                if present {
                    report.kind(kind.as_str()).kept += 1;
                }
            }
            continue;
        }
        if dry_run && mapped.row.is_none() {
            made.insert(mapped.target.clone(), made_row(mapped, name.clone(), state.clone()));
        }
        tag_defs.push(RestoreTagFields { tag_id: mapped.target.clone(), kind: mapped.kind, name, state });
    }
    let def_chunks: Vec<Chunk> = tag_defs.chunks(TAG_DEFS_PER_CHUNK).map(|c| Chunk::TagDefs(c.to_vec())).collect();
    let link_wants: Vec<LinkWant> = targets.iter().filter(|(_, t)| !t.pending).flat_map(|(item, t)| {
        t.links.iter().map(move |(tag, (linked, pos))| LinkWant { item: item.clone(), tag: tag.clone(), linked: linked.clone(), pos: pos.clone() })
    }).collect();
    let link_chunks: Vec<Chunk> = link_wants.chunks(LINKS_PER_CHUNK).map(|c| Chunk::Links(c.to_vec(), made.clone())).collect();
    // WP-0361: subjects, sources, members, source links, books, subject notes, in that order.
    let books: BTreeMap<(String, String), BookWant> = targets.iter().filter(|(_, t)| !t.pending)
        .flat_map(|(item, t)| t.books.iter().map(move |(subject, want)| ((item.clone(), subject.clone()), want.clone()))).collect();
    let subject_chunks: Vec<Chunk> = subjects::chunks(&subject_defs, &subject_map, &books, &mut report).into_iter().map(Chunk::Subjects).collect();
    // WP-0365: batches, then captures, before the existing item facts (hidden marks) and sources.
    let adopt_chunks: Vec<Chunk> = adopt::chunks(adopt_batches, captures, capture_targets).into_iter().map(Chunk::Adopt).collect();
    // WP-0362: calendar records after the subjects, with the copy's subjects and items mapped (a
    // preview's would-be registration stands in as its source item id); picture files first.
    let maps = RestoreMaps {
        subjects: subject_map.targets.clone(),
        items: sources.iter().zip(&targets_of)
            .filter_map(|((id, _, _), target)| target.as_ref().map(|(t, _, pending)| ((*id).clone(), if *pending { (*id).clone() } else { t.clone() })))
            .collect(),
    };
    let calendar_chunks: Vec<Chunk> = calendar::chunks(&calendar_facts, &maps).into_iter().map(Chunk::Calendar).collect();
    if let Some(root) = env.data_root.as_deref().filter(|_| !calendar_facts.attachments.is_empty() && !cancel.is_cancelled()) {
        let (copied, missing) = if dry_run {
            calendar::files_preview(root, valid.pictures.as_deref(), &calendar_facts)
        } else {
            restore_attachment_files(root, valid.pictures.as_deref(), &calendar_facts)
        };
        report.calendar.attachments_copied += copied;
        report.calendar.attachments_file_missing += missing;
    }
    let total = (adopt_chunks.len() + item_chunks.len() + note_chunks.len() + def_chunks.len() + link_chunks.len() + subject_chunks.len() + calendar_chunks.len()) as u64;
    let mut cancelled = false;
    let chunks = adopt_chunks.into_iter().chain(item_chunks).chain(note_chunks).chain(def_chunks).chain(link_chunks).chain(subject_chunks).chain(calendar_chunks);
    for (done, chunk) in chunks.enumerate() {
        if cancel.is_cancelled() {
            cancelled = true;
            break;
        }
        if done > 0 && !dry_run {
            std::thread::sleep(CHUNK_PAUSE);
        }
        progress(Progress { phase: "write", done: done as u64, total });
        if !write_or_split(env, chunk, dry_run, cancel, &mut report, &targets)? {
            cancelled = true;
            break;
        }
    }
    // WP-0361: after a run that wrote anything, the host syncs the books of the mapped subjects.
    let wrote = report.registered > 0 || report.per_kind.values().any(|k| k.restored > 0);
    if !dry_run && !cancelled && wrote && !subject_map.targets.is_empty() {
        let ids: Vec<String> = subject_map.targets.values().cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        (env.after_run)(&ids);
    }
    progress(Progress { phase: "report", done: total, total });
    report.adopt_counts();
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{draft, source_copy, test_dir, Fake};
    use voxvulgi_kernel::EntryKind::{ItemHash, ItemHidden, ItemRemoved, NoteText};

    fn input(source: &Path) -> RestoreInput {
        RestoreInput { source_dir: source.to_string_lossy().into_owned(), pictures_dir: None, path_prefixes: vec![], allow_partial: false }
    }

    fn sha(c: char) -> String {
        c.to_string().repeat(64)
    }

    fn counts(report: &RestoreReport, kind: &str) -> (u64, u64, u64, u64, u64) {
        let k = report.per_kind[kind];
        (k.in_copy, k.restored, k.already, k.kept, k.not_matched)
    }

    fn snapshot(fake: &Fake) -> String {
        let t = fake.tables();
        json!({"items": t.sb_item, "notes": t.sb_note, "library": t.library}).to_string()
    }

    fn library(fake: &Fake, n: usize) {
        for i in 0..n {
            fake.library_item(&format!("lib-{i}"), "available", i as i64, &format!("m/lib-{i}.mkv"));
        }
    }

    #[test]
    fn wp0364_preview_writes_nothing() {
        let mut drafts = Vec::new();
        for i in 0..5 {
            drafts.push(draft(NoteText, &format!("lib-{i}"), None, None, json!(format!("note {i}"))));
            drafts.push(draft(ItemHidden, &format!("lib-{}", i + 5), None, None, json!(true)));
        }
        drafts.push(draft(ItemHash, "lib-0", None, Some(&sha('a')), json!(sha('a'))));
        drafts.push(draft(NoteText, "old-gone", Some("m/nowhere.mkv"), None, json!("lost")));
        let source = source_copy("preview", &drafts);
        let fake = Fake::default();
        library(&fake, 10);
        fake.sb_note("lib-1", "mine");
        fake.sb_note("lib-2", "note 2");
        let env = fake.env(None);
        let before = snapshot(&fake);
        let preview = run_restore(&env, &input(&source), true, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!(snapshot(&fake), before, "a preview writes nothing");
        assert!(fake.saves().is_empty());
        assert!(preview.dry_run);
        assert_eq!(counts(&preview, "note.text"), (6, 3, 1, 1, 1));
        assert_eq!(counts(&preview, "item.hidden_everywhere"), (5, 5, 0, 0, 0));
        assert_eq!(counts(&preview, "item.hash"), (1, 1, 0, 0, 0));
        assert_eq!(preview.mapped_by["item_id"], 10);
        assert_eq!(preview.unmatched_sample.len(), 1);
        assert_eq!(preview.unmatched_sample[0].item_id, "old-gone");
        // The run that follows has the same per-kind counts and writes as actor restore.
        let run = run_restore(&env, &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!(run.per_kind, preview.per_kind);
        assert!(fake.saves().iter().all(|s| s.actor == "restore" && s.command == "sourcebook.restore.run"));
        let lines: usize = fake.saves().iter().map(|s| s.lines).sum();
        assert_eq!(lines, 3 + 5 + 1, "one line per written field");
        assert_eq!(fake.tables().sb_note["item.lib-1"]["text"], "mine", "kept, never overwritten");
        // A second restore writes nothing.
        let saves = fake.saves().len();
        let again = run_restore(&env, &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!(fake.saves().len(), saves);
        assert_eq!(counts(&again, "note.text"), (6, 0, 4, 1, 1));
        assert_eq!(counts(&again, "item.hidden_everywhere"), (5, 0, 5, 0, 0));
    }

    #[test]
    fn wp0364_chunks_200_lines_256k() {
        let mut drafts = Vec::new();
        for i in 0..450 {
            drafts.push(draft(ItemHidden, &format!("lib-{i}"), None, None, json!(true)));
            drafts.push(draft(ItemHash, &format!("lib-{i}"), None, Some(&format!("{i:064x}")), json!(format!("{i:064x}"))));
        }
        for i in 0..300 {
            drafts.push(draft(NoteText, &format!("lib-{i}"), None, None, json!(format!("{i} {}", "n".repeat(2_000)))));
        }
        let source = source_copy("chunks", &drafts);
        let fake = Fake::default();
        library(&fake, 450);
        let env = fake.env(None);
        let started = std::time::Instant::now();
        let report = run_restore(&env, &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!(counts(&report, "item.hidden_everywhere").1, 450);
        assert_eq!(counts(&report, "note.text").1, 300);
        let saves = fake.saves();
        assert!(saves.iter().all(|s| s.lines <= 200 && s.bytes <= 262_144), "{:?}", saves.iter().map(|s| (s.lines, s.bytes)).collect::<Vec<_>>());
        assert!(saves.len() >= 5 + 3);
        assert!(started.elapsed() >= CHUNK_PAUSE * (saves.len() as u32 - 1), "50 ms between chunks");
    }

    #[test]
    fn wp0364_cancel_between_chunks() {
        let drafts: Vec<_> = (0..450).map(|i| draft(ItemHidden, &format!("lib-{i}"), None, None, json!(true))).collect();
        let source = source_copy("cancel", &drafts);
        let fake = Fake::default();
        library(&fake, 450);
        let cancel = CancelFlag::new();
        *fake.saver.cancel_after.lock().unwrap() = Some((1, cancel.clone()));
        let env = fake.env(None);
        let first = run_restore(&env, &input(&source), false, &|_| {}, &cancel).unwrap();
        assert_eq!(fake.saves().len(), 1, "the run stopped after the chunk it was in");
        assert_eq!(counts(&first, "item.hidden_everywhere").1, 200);
        // Written chunks stay; a rerun completes the rest.
        *fake.saver.cancel_after.lock().unwrap() = None;
        let rest = run_restore(&env, &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!(counts(&rest, "item.hidden_everywhere"), (450, 250, 200, 0, 0));
    }

    #[test]
    fn wp0364_damage_stops_and_partial() {
        let drafts: Vec<_> = (0..10).map(|i| draft(NoteText, &format!("lib-{i}"), None, None, json!(format!("note {i}")))).collect();
        let source = source_copy("damage", &drafts);
        // A new copy with one changed byte at line 6 (its first byte; the original is not edited).
        let damaged = test_dir("damage_copy");
        let bytes = std::fs::read(source.join("sbj_00000001.jsonl")).unwrap();
        let mut starts = vec![0usize];
        starts.extend(bytes.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1));
        let mut changed = bytes.clone();
        changed[starts[5]] = b' ';
        std::fs::write(damaged.join("sbj_00000001.jsonl"), &changed).unwrap();
        let fake = Fake::default();
        library(&fake, 10);
        let env = fake.env(None);
        let preview = run_restore(&env, &input(&damaged), true, &|_| {}, &CancelFlag::new()).unwrap();
        let damage = preview.source.damage.clone().expect("damage reported");
        assert_eq!((damage.segment.as_str(), damage.line_in_segment, damage.seq), ("sbj_00000001.jsonl", 6, 6));
        assert_eq!(preview.last_seq_used, 5);
        // Without allow_partial the run fails and writes nothing.
        let error = run_restore(&env, &input(&damaged), false, &|_| {}, &CancelFlag::new()).unwrap_err();
        assert!(error.message.contains("damaged") && error.message.contains("nothing was restored"), "{}", error.message);
        assert!(fake.saves().is_empty());
        let failed = damage_report(&input(&damaged), None).expect("the failed run's report names the damage");
        assert_eq!(failed.source.damage.unwrap().seq, 6);
        assert!(!failed.dry_run && damage_report(&input(&source), None).is_none());
        // With allow_partial only the lines before the damage are used.
        let partial = RestoreInput { allow_partial: true, ..input(&damaged) };
        let report = run_restore(&env, &partial, false, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!((report.last_seq_used, counts(&report, "note.text").1), (5, 5));
        assert!(fake.tables().sb_note.contains_key("item.lib-4") && !fake.tables().sb_note.contains_key("item.lib-5"));
    }

    #[test]
    fn wp0378_restore_bucket_and_ambiguous_homes() {
        let dir = test_dir("restore_bucket");
        let bucket = dir.join("a".repeat(32));
        let hash = sha('b');
        let name = format!("{hash}.jpg");
        let filed = bucket.join(&name);
        std::fs::create_dir(&bucket).unwrap();
        std::fs::write(&filed, b"picture").unwrap();
        assert_eq!(picture_index(&dir).get(&hash), Some(&filed));
        std::fs::write(dir.join(&name), b"another").unwrap();
        assert!(!picture_index(&dir).contains_key(&hash));
    }

    #[test]
    fn wp0364_registration_rules() {
        let pictures = test_dir("registration_pictures");
        let write = |relative: &str, bytes: &[u8]| {
            let path = pictures.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let scratch = test_dir("registration_hash");
        let hash = |bytes: &[u8]| {
            let path = scratch.join(format!("{}.bin", bytes.len() * 1000 + bytes[bytes.len() - 1] as usize));
            std::fs::write(&path, bytes).unwrap();
            voxvulgi_handoff::sha256_file(&path, &|| false).unwrap().0
        };
        let (a, b, c, d) = (b"picture a".as_slice(), b"picture b".as_slice(), b"picture c".as_slice(), b"picture d".as_slice());
        let (ha, hb, hc, hd) = (hash(a), hash(b), hash(c), hash(d));
        write(&format!("{}/{ha}.jpg", &ha[..3]), a);
        write(&format!("{hb}.png"), b);
        // c's file does not hash to its name; d is folded removed.
        let mismatch = write(&format!("{}/{hc}.jpg", &hc[..3]), b"not c");
        write(&format!("{hd}.jpg"), d);
        let mut drafts = Vec::new();
        for (item, h) in [("old-a", &ha), ("old-b", &hb), ("old-c", &hc), ("old-d", &hd), ("old-e", &sha('e'))] {
            drafts.push(draft(ItemHash, item, None, Some(h), json!(h)));
            drafts.push(draft(NoteText, item, None, Some(h), json!(format!("note of {item}"))));
        }
        drafts.push(draft(ItemRemoved, "old-d", None, Some(&hd), json!(true)));
        let source = source_copy("registration", &drafts);
        let fake = Fake::default();
        let env = fake.env(None);
        let with_pictures = RestoreInput { pictures_dir: Some(pictures.to_string_lossy().into_owned()), ..input(&source) };
        let preview = run_restore(&env, &with_pictures, true, &|_| {}, &CancelFlag::new()).unwrap();
        assert!(fake.registrar.calls.lock().unwrap().is_empty(), "a preview registers nothing");
        let report = run_restore(&env, &with_pictures, false, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!((report.registered, report.hash_mismatch, report.removed_not_registered, report.file_missing), (2, 1, 1, 1));
        assert_eq!(preview.registered, report.registered);
        let calls = fake.registrar.calls.lock().unwrap().clone();
        let registered: Vec<&str> = calls.iter().map(|(_, h, _)| h.as_str()).collect();
        assert_eq!(registered, [ha.as_str(), hb.as_str()]);
        assert_eq!(std::fs::read(&mismatch).unwrap(), b"not c", "a mismatching file is left as it is");
        // The registered items got their notes; the hash counts as restored.
        assert_eq!(counts(&report, "note.text").1, 2);
        assert_eq!(counts(&report, "item.hash").1, 2);
        assert_eq!(preview.per_kind["note.text"].restored, 2);
        // Without a pictures folder nothing is registered.
        let fake = Fake::default();
        let report = run_restore(&fake.env(None), &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!((report.registered, report.file_missing), (0, 0));
    }

    #[test]
    fn wp0364_collided_later_line_wins() {
        let drafts = vec![
            draft(NoteText, "old-1", Some("m/lib-0.mkv"), None, json!("older")),
            draft(ItemHidden, "old-1", Some("m/lib-0.mkv"), None, json!(true)),
            draft(NoteText, "old-2", Some("M:/../m/LIB-0.mkv"), None, json!("never")),
            draft(NoteText, "old-3", Some("m\\lib-0.mkv"), None, json!("newer")),
        ];
        let source = source_copy("collided", &drafts);
        let fake = Fake::default();
        library(&fake, 1);
        let report = run_restore(&fake.env(None), &input(&source), false, &|_| {}, &CancelFlag::new()).unwrap();
        assert_eq!(report.collided, 1);
        assert_eq!(report.mapped_by["path"], 2);
        assert_eq!(fake.tables().sb_note["item.lib-0"]["text"], "newer", "the later source line wins");
        assert_eq!(fake.tables().sb_item["lib-0"]["hidden_everywhere"], true);
    }

    #[test]
    fn wp0364_validation_sentences() {
        let source = source_copy("validate", &[draft(NoteText, "a", None, None, json!("x"))]);
        assert!(validate_input(&input(&source), None, &[]).is_ok());
        let own = validate_input(&input(&source), None, &[source.clone()]).unwrap_err();
        assert!(own.message.contains("own safety copy"), "{}", own.message);
        let empty = test_dir("validate_empty");
        assert!(validate_input(&input(&empty), None, &[]).unwrap_err().message.contains("no safety copy"));
        let outside = test_dir("validate_profile");
        assert!(validate_input(&input(&source), Some(&outside), &[]).unwrap_err().message.contains("isolated"));
        let many = RestoreInput { path_prefixes: (0..9).map(|i| PathPrefix { from: format!("a{i}"), to: "b".into() }).collect(), ..input(&source) };
        assert!(validate_input(&many, None, &[]).unwrap_err().message.contains("at most 8"));
        assert_eq!(validate_input(&input(Path::new("relative")), None, &[]).unwrap_err().code, ErrorCode::InvalidInput);
    }
}

#[cfg(test)]
#[path = "run_tag_tests.rs"]
mod tag_tests;
