//! The bring-in run driver (VV-0365-TD-015, TD-016, TD-023 to TD-025) behind [`AdoptHost`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_annotations::{plan_hashes_set, plan_hidden_set, ItemIdentity, ItemRow, PlanOutcome, SaveContext, READ_ITEMS_SQL};
use voxvulgi_handoff::{recover_part, How, Placed, Placer};
use voxvulgi_kernel::{CancelFlag, EntryKind, SbError, StorePort};
use voxvulgi_subjects::plan::{plan_source_defs, SourceDefInput};
use voxvulgi_subjects::rows::{BookBasis, BookDates};

use crate::fs::{allowed_open, JobFs};
use crate::job::Lane;
use crate::plans::{merge_plans, plan_batch, plan_captures};
use crate::preview::{Plan, PlannedPicture};
use crate::rows::{capture_id, known_states, normal_item_id, read_batches, read_captures, BatchRow, CaptureRow, KnownState};
use crate::{BOOK_CHUNK, CHUNK_JOURNAL_BYTES, CHUNK_PICTURES, FORMAT, FREE_SPACE_FLOOR, PAUSE_BETWEEN_CHUNKS_MS, PAUSE_BETWEEN_PICTURES_MS};

/// The command a bring-in's saves and trace rows name.
pub const COMMAND: &str = "sourcebook.adopt.start";
/// Journal bytes a chunk is planned to stay under (the cap less room for the batch and sources).
const CHUNK_BYTES_TARGET: usize = CHUNK_JOURNAL_BYTES - 32 * 1024;
/// Estimated journal bytes of one capture line beyond its claims, and of one hide line.
const CAPTURE_LINE_BYTES: usize = 900;
const HIDE_LINE_BYTES: usize = 700;

/// One picture already at its store name, to register by hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterAdopt {
    pub path: PathBuf,
    pub scrape_id: String,
    pub size: u64,
}

/// register_by_hash's answer with the library item id: the hash was known (item present), a library
/// item already had the store path, or the engine's local import registered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterAnswer {
    Known(String),
    Linked(String),
    Registered(String),
}

impl RegisterAnswer {
    pub fn item_id(&self) -> &str {
        match self {
            RegisterAnswer::Known(id) | RegisterAnswer::Linked(id) | RegisterAnswer::Registered(id) => id,
        }
    }
}

/// What one save of the host's save sequence did (`applied` false: nothing differed or the same
/// operation was already applied), and how long it held the save gate.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveResult {
    pub applied: bool,
    pub seqs: Vec<u64>,
    pub hold_ms: u64,
}

/// What the host gives a preview and a bring-in: the store, the folders, register-by-hash (the
/// engine's local import), the save sequence, the trace and the clock.
pub trait AdoptHost: Send + Sync {
    fn port(&self) -> &dyn StorePort;
    /// The Sourcebook data folder (the picture store's root).
    fn data_root(&self) -> PathBuf;
    /// The app data folder (an old job inside it is refused).
    fn app_data(&self) -> PathBuf;
    /// register_by_hash for one file already at its store name, without writing `item.hash`: the run
    /// writes the hashes of a chunk in one save of its own (VV-0365-TD-050).
    fn register(&self, file: &RegisterAdopt) -> Result<RegisterAnswer, SbError>;
    /// One save of the save sequence; `plan` reads fresh on every call; stale chunks planned again.
    fn save(&self, command: &str, op_id: &str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError>;
    /// One `sourcebook_adopt` trace row (counts only: no names, paths or URLs).
    fn trace(&self, row: Value);
    /// Free bytes on the disk of `path` (None when unknown).
    fn free_bytes(&self, path: &Path) -> Option<u64>;
    /// Whether two folders are on one volume (default: the path prefix compare of
    /// `voxvulgi_journal::same_volume`).
    fn same_volume(&self, a: &Path, b: &Path) -> bool {
        same_volume_prefix(a, b)
    }
    /// The drive or volume name of the data folder, for the report (default: its path prefix).
    fn data_folder_disk(&self) -> String {
        disk_of(&self.data_root())
    }
    fn now_ms(&self) -> i64 {
        voxvulgi_kernel::now_ms()
    }
    /// `n` fresh UUID v4 strings (save and operation ids).
    fn new_ids(&self, n: usize) -> Vec<String> {
        voxvulgi_subjects::sync::pseudo_ids(n)
    }
    /// The library identities of existing items (missing ids are left out), for the rejects'
    /// `item.hidden_everywhere` lines and the book's `book.member` lines.
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError>;
    /// Library pictures without a scrape id, for the report (default 0).
    fn pictures_without_scrape_id(&self) -> u64 {
        0
    }
    /// WP-0367: one journal checkpoint now (a fetch job's end).
    fn checkpoint(&self) -> Result<(), SbError> {
        Ok(())
    }
    /// WP-0367: saves on, the journal bound or adopted and the last start's capture check finished.
    fn capture_ready(&self) -> Result<(), SbError> {
        Ok(())
    }
}

/// The drive or volume prefix of `path` (`D:`, `\\server\share`), else empty.
pub fn disk_of(path: &Path) -> String {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    match canonical.components().next() {
        Some(Component::Prefix(prefix)) => {
            let text = prefix.as_os_str().to_string_lossy().into_owned();
            text.strip_prefix(r"\\?\UNC\").map(|t| format!(r"\\{t}")).or_else(|| text.strip_prefix(r"\\?\").map(str::to_owned)).unwrap_or(text).to_ascii_uppercase()
        }
        _ => String::new(),
    }
}

/// Both folders exist and share their path prefix (the journal crate's rule).
pub fn same_volume_prefix(a: &Path, b: &Path) -> bool {
    let existing = |p: &Path| p.ancestors().find(|q| q.exists()).map(Path::to_path_buf);
    match (existing(a), existing(b)) {
        (Some(a), Some(b)) => {
            let (da, db) = (disk_of(&a), disk_of(&b));
            !da.is_empty() && da.eq_ignore_ascii_case(&db)
        }
        _ => false,
    }
}

/// Run progress (same JSON shape as the bulk Progress plus `per_item_ms`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    pub per_item_ms: u64,
}

/// Handed to a run by the host: its id, cancel flag and where progress goes.
pub struct RunCtx<'a> {
    pub run_id: String,
    pub cancel: CancelFlag,
    pub progress: &'a dyn Fn(&Progress),
}

/// An approved start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartInput {
    pub preview_run_id: String,
    pub report_hash: String,
    pub copy_allowed: bool,
    pub include_unlisted: bool,
    pub book_subject_id: Option<String>,
    /// The bring-in's run id (its operation id).
    pub run_id: String,
    pub actor: String,
    pub actor_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailedPicture {
    pub name: String,
    pub reason: String,
}

/// `sourcebook.run.status`'s report of a bring-in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AdoptReport {
    pub batch_id: String,
    pub pictures: u64,
    pub registered: u64,
    pub linked: u64,
    pub copied: u64,
    pub known: u64,
    pub removed_skipped: u64,
    pub changed: u64,
    /// At most 200.
    pub failed: Vec<FailedPicture>,
    pub failed_total: u64,
    pub captures_written: u64,
    /// `item.hash` lines the run wrote (one save per chunk, VV-0365-TD-050).
    pub hashes_written: u64,
    pub hidden_set: u64,
    pub accounts_defined: u64,
    pub book_added: u64,
    pub chunks: u64,
    pub max_hold_ms: u64,
    pub cancelled: bool,
    pub elapsed_ms: u64,
}

/// Brings in the pictures of an approved preview plan: per picture outside the save gate the known
/// check, part recovery, placement and registration (without its hash); per chunk one save of the
/// registered pictures' `item.hash`, then one save of captures, rejects' Hide everywhere and (first
/// chunk) the batch and roster sources; then the optional book.
pub fn run_adopt(host: &dyn AdoptHost, fs: &dyn JobFs, plan: &Plan, start: &StartInput, ctx: &RunCtx, cancel: &CancelFlag) -> Result<AdoptReport, SbError> {
    match run_inner(host, fs, plan, start, ctx, cancel) {
        (report, None) => Ok(report),
        (_, Some(error)) => Err(error),
    }
}

/// The primary lane: rejects if present, else kept, else small.
pub fn primary_lane(lanes: &[Lane]) -> Lane {
    [Lane::Rejects, Lane::Kept, Lane::Small].into_iter().find(|l| lanes.contains(l)).unwrap_or(Lane::Kept)
}

/// The capture of one planned picture.
pub fn capture_of(batch_id: &str, picture: &PlannedPicture, how: &str, item_id: &str) -> CaptureRow {
    CaptureRow {
        capture_id: capture_id(batch_id, &picture.hash), batch_id: batch_id.to_owned(), scrape_id: picture.hash.clone(), item_id: normal_item_id(item_id),
        lanes: picture.lanes.iter().map(|l| l.as_str().to_owned()).collect(), lane: primary_lane(&picture.lanes).as_str().to_owned(),
        file_type: picture.file_type.clone(), size: picture.size, how: how.to_owned(), claims_json: picture.claims_json.clone(),
        claims_dropped: picture.claims_dropped, claim_day: picture.claim_day, claim_day_basis: picture.claim_day_basis.map(str::to_owned),
        listed: picture.listed, ledger_hash_differs: picture.ledger_hash_differs, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    }
}

/// The roster's accounts as sources out of reach (service x, profile link `x:@<handle lowercase>`).
pub fn account_sources(plan: &Plan) -> Vec<SourceDefInput> {
    plan.accounts.iter().map(|a| SourceDefInput {
        service: "x".into(), profile_link: format!("x:@{}", a.handle.to_ascii_lowercase()), profile_id: Some(a.uid.clone()).filter(|u| !u.is_empty()),
        label: crate::preview::plain_word(&a.handle), via: "old_job".into(), state: "out_of_reach".into(),
    }).collect()
}

#[derive(Deserialize)]
struct KeyedItemRow {
    #[serde(deserialize_with = "item_id_text")]
    item_id: String,
    #[serde(flatten)]
    row: ItemRow,
}

fn item_id_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(normal_item_id(&String::deserialize(d)?))
}

/// The sb_item rows of `ids` (absent: no row yet).
fn item_rows(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, ItemRow>, SbError> {
    let rows: Vec<KeyedItemRow> = voxvulgi_kernel::store_ext::read_last(port, READ_ITEMS_SQL, json!({"item_ids": ids}))?;
    Ok(rows.into_iter().map(|r| (r.item_id, r.row)).collect())
}

/// Counts of a planned chunk by line kind: (captures, hides, sources, books, hashes).
fn kinds_of(outcome: &PlanOutcome) -> (u64, u64, u64, u64, u64) {
    let PlanOutcome::Planned(plan) = outcome else { return (0, 0, 0, 0, 0) };
    let count = |kind: EntryKind| plan.entries.iter().filter(|e| e.kind == kind).count() as u64;
    (count(EntryKind::CaptureDef), count(EntryKind::ItemHidden), count(EntryKind::SourceDef), count(EntryKind::BookMember), count(EntryKind::ItemHash))
}

struct Runner<'a> {
    host: &'a dyn AdoptHost,
    plan: &'a Plan,
    start: &'a StartInput,
    data_root: PathBuf,
    placer: Placer,
    copying: bool,
    report: AdoptReport,
    saves: u64,
    /// Item ids of this run's kept and small captures (the optional book).
    book: Vec<String>,
    /// (item id, scrape id) of the pictures registered since the last chunk save, whose
    /// `item.hash` the next chunk boundary writes.
    hashes: Vec<(String, String)>,
}

impl Runner<'_> {
    fn fail(&mut self, name: &str, reason: impl Into<String>) {
        self.report.failed_total += 1;
        if self.report.failed.len() < crate::MAX_SAMPLE_NAMES {
            self.report.failed.push(FailedPicture { name: name.to_owned(), reason: reason.into() });
        }
    }

    fn context(&self, op_id: &str) -> SaveContext {
        let ids = self.host.new_ids(1);
        let op_hash = hex::encode(Sha256::digest(format!("{}\n{op_id}", self.start.run_id).as_bytes()));
        SaveContext { save_id: ids[0].clone(), op_id: op_id.to_owned(), op_hash, actor: self.start.actor.clone(), actor_verified: self.start.actor_verified, at_ms: self.host.now_ms() }
    }

    /// One save of the parts `parts` plans (fresh reads each try); counts what an applied save wrote.
    fn save(&mut self, items: usize, parts: &mut dyn FnMut(&SaveContext) -> Result<Vec<PlanOutcome>, SbError>) -> Result<SaveResult, SbError> {
        let op_id = self.host.new_ids(1).remove(0);
        let mut last = (0, 0, 0, 0, 0);
        let result = {
            let this: &Runner = self;
            let mut plan = || -> Result<PlanOutcome, SbError> {
                let ctx = this.context(&op_id);
                let merged = merge_plans(parts(&ctx)?, json!({}))?;
                last = kinds_of(&merged);
                Ok(merged)
            };
            // Saves never wait on the run's cancel flag: a cancelled run still saves what it holds.
            self.host.save(COMMAND, &op_id, items, &CancelFlag::new(), &mut plan)?
        };
        self.saves += 1;
        self.report.max_hold_ms = self.report.max_hold_ms.max(result.hold_ms);
        if result.applied {
            self.report.captures_written += last.0;
            self.report.hidden_set += last.1;
            self.report.accounts_defined += last.2;
            self.report.book_added += last.3;
            self.report.hashes_written += last.4;
        }
        Ok(result)
    }

    /// One chunk: the batch row (when given), the roster sources (first save), the captures and
    /// Hide everywhere for the rejects whose capture is new (`hidden`: item id, capture id), so a
    /// reject the operator showed again stays shown on a rerun.
    fn save_chunk(&mut self, batch: Option<&BatchRow>, sources: bool, captures: &[CaptureRow], hidden: &[(String, String)]) -> Result<(), SbError> {
        self.save_hashes()?;
        let host = self.host;
        let port = host.port();
        let defs = if sources { account_sources(self.plan) } else { Vec::new() };
        let batch_row = self.batch_row_for_captures(batch);
        let items = captures.len() + hidden.len() + defs.len() + usize::from(batch.is_some());
        let mut parts = |ctx: &SaveContext| -> Result<Vec<PlanOutcome>, SbError> {
            let mut out = Vec::new();
            if let Some(batch) = batch {
                out.push(plan_batch(port, batch, ctx)?);
            }
            for chunk in defs.chunks(voxvulgi_subjects::schema::CHUNK_ITEMS) {
                out.push(plan_source_defs(port, chunk, ctx)?);
            }
            if !captures.is_empty() {
                out.push(plan_captures(port, &batch_row, captures, ctx)?);
            }
            let capture_ids: Vec<String> = hidden.iter().map(|(_, c)| c.clone()).collect();
            let captured: BTreeSet<String> = if hidden.is_empty() { BTreeSet::new() } else { read_captures(port, &capture_ids)?.into_iter().map(|c| c.capture_id).collect() };
            let mut new_rejects: Vec<String> = hidden.iter().filter(|(_, c)| !captured.contains(c)).map(|(i, _)| i.clone()).collect();
            new_rejects.sort();
            new_rejects.dedup();
            if !new_rejects.is_empty() {
                let identities = host.identities(&new_rejects)?;
                let mut rows = item_rows(port, &new_rejects)?;
                let pairs: Vec<(ItemIdentity, Option<ItemRow>)> = identities.into_iter().map(|i| {
                    let row = rows.remove(&normal_item_id(&i.item_id));
                    (i, row)
                }).collect();
                if !pairs.is_empty() {
                    out.push(plan_hidden_set(&pairs, true, ctx)?);
                }
            }
            Ok(out)
        };
        let saved = self.save(items, &mut parts)?;
        self.report.chunks += 1;
        self.host.trace(json!({
            "run_id": self.start.run_id, "phase": "chunk", "pictures": self.report.pictures, "linked": self.report.linked, "copied": self.report.copied,
            "known": self.report.known, "registered": self.report.registered, "removed_skipped": self.report.removed_skipped, "changed": self.report.changed,
            "failed": self.report.failed_total, "chunks": self.report.chunks, "max_hold_ms": self.report.max_hold_ms, "applied": saved.applied,
        }));
        Ok(())
    }

    /// The chunk boundary's hash save (VV-0365-TD-050): the `item.hash` of the pictures registered
    /// since the last chunk, in saves of their own of at most `CHUNK_PICTURES` items, before the
    /// chunk's capture save (never merged into it: a reject's row would take `item.hash` and
    /// `item.hidden_everywhere` from two planners in one save). Rows already holding the hash are
    /// left out. When a hash save fails, its pairs and every later chunk's go back to the list, so
    /// the next chunk boundary (the closing save after a stop) tries them first and a capture is
    /// never saved before its item's hash.
    fn save_hashes(&mut self) -> Result<(), SbError> {
        let mut pairs = std::mem::take(&mut self.hashes);
        pairs.sort();
        pairs.dedup_by(|a, b| a.0 == b.0);
        let host = self.host;
        let port = host.port();
        let chunks: Vec<Vec<(String, String)>> = pairs.chunks(CHUNK_PICTURES).map(<[_]>::to_vec).collect();
        for (n, chunk) in chunks.iter().enumerate() {
            let ids: Vec<String> = chunk.iter().map(|(id, _)| id.clone()).collect();
            let hash_of: HashMap<&str, &str> = chunk.iter().map(|(id, h)| (id.as_str(), h.as_str())).collect();
            let mut parts = |ctx: &SaveContext| -> Result<Vec<PlanOutcome>, SbError> {
                let mut rows = item_rows(port, &ids)?;
                let items: Vec<(ItemIdentity, Option<ItemRow>, String)> = host.identities(&ids)?.into_iter().filter_map(|identity| {
                    let id = normal_item_id(&identity.item_id);
                    let hash = (*hash_of.get(id.as_str())?).to_owned();
                    let row = rows.remove(&id);
                    (row.as_ref().and_then(|r| r.hash.as_deref()) != Some(hash.as_str())).then_some((identity, row, hash))
                }).collect();
                if items.is_empty() {
                    return Ok(Vec::new());
                }
                Ok(vec![plan_hashes_set(&items, ctx)?])
            };
            if let Err(error) = self.save(chunk.len(), &mut parts) {
                self.hashes = chunks[n..].concat();
                return Err(error);
            }
        }
        Ok(())
    }

    /// A batch row naming only the batch id, for checking that captures belong to it.
    fn batch_row_for_captures(&self, batch: Option<&BatchRow>) -> BatchRow {
        batch.cloned().unwrap_or_else(|| BatchRow {
            batch_id: self.plan.batch_id.clone(), label: String::new(), format: String::new(), root_display: String::new(), store_root: String::new(),
            lists: Value::Null, state: String::new(), runs: 0, started_at_ms: 0, finished_at_ms: None, rev: 0, field_save: BTreeMap::new(),
            last_op_id: None, last_op_hash: None, planned: 0, failed: 0, book_subject_id: None,
        })
    }

    fn default_how(&self) -> &'static str {
        if self.plan.same_volume { "link" } else { "copy" }
    }

    /// Place (or recover) and register one new picture. `Ok(None)`: skipped (counted); `Err`: the
    /// run stops after this picture.
    fn bring(&mut self, picture: &PlannedPicture) -> Result<Option<(String, String)>, SbError> {
        let hash = &picture.hash;
        let (lane, name) = picture.names.first().cloned().unwrap_or((Lane::Kept, String::new()));
        let source = self.plan.job.folders.iter().find(|(l, _)| *l == lane).map(|(_, d)| d.join(&name)).unwrap_or_default();
        if !allowed_open(&self.plan.job.task_dir, &source) {
            self.fail(&name, "outside the old job's three folders");
            return Ok(None);
        }
        let (_guard, path) = voxvulgi_handoff::filing::locked_path(&self.data_root, hash, &picture.file_type)
            .map_err(|e| SbError::invalid_input(format!("Cannot inspect the Sourcebook picture home ({e}).")))?;
        let folder = path.parent().ok_or_else(|| SbError::invalid_input("Missing Sourcebook picture folder."))?.to_owned();
        if let Err(e) = std::fs::create_dir_all(&folder) {
            self.fail(&name, format!("the store folder cannot be made ({e})"));
            return Ok(None);
        }
        let how = match recover_part(&folder, hash, &picture.file_type) {
            Placed::AlreadyThere { .. } | Placed::Placed { .. } => self.default_how().to_owned(),
            Placed::Conflict { name: taken } => {
                self.fail(&name, format!("a different file holds {taken} in the store; it was left as it is"));
                return Ok(None);
            }
            _ => {
                if self.copying {
                    let free = self.host.free_bytes(&self.data_root).ok_or_else(|| SbError::invalid_input(
                        "The free space on the Sourcebook data folder's disk cannot be read, so nothing is copied (25 GB must stay free); move the data folder to the job's disk, then check again.",
                    ))?;
                    if free < picture.size.saturating_add(FREE_SPACE_FLOOR) {
                        return Err(SbError::invalid_input(format!(
                            "Copying stopped: the next picture would leave less than 25 GB free on {}; free some space or move the data folder, then check again.",
                            self.host.data_folder_disk(),
                        )));
                    }
                }
                match self.placer.place(&source, &folder, Some(hash), false) {
                    Placed::Placed { scrape_id, how, .. } if &scrape_id == hash => match how {
                        How::Link => {
                            self.report.linked += 1;
                            "link".to_owned()
                        }
                        How::Copy => {
                            self.report.copied += 1;
                            "copy".to_owned()
                        }
                    },
                    Placed::Placed { .. } => {
                        // the file changed since the check: its bytes now hash otherwise
                        self.report.changed += 1;
                        return Ok(None);
                    }
                    Placed::AlreadyThere { .. } => self.default_how().to_owned(),
                    Placed::Unreadable { reason } if reason.starts_with("not linkable") && !self.start.copy_allowed => {
                        self.fail(&name, reason);
                        return Err(SbError::invalid_input("Hard links are not possible between these folders; check again and tick Copy instead."));
                    }
                    Placed::Conflict { name: taken } => {
                        self.fail(&name, format!("a different file holds {taken} in the store; it was left as it is"));
                        return Ok(None);
                    }
                    Placed::Unreadable { reason } => {
                        self.fail(&name, reason);
                        return Ok(None);
                    }
                    Placed::RemovedSince { .. } => {
                        self.fail(&name, "not placed");
                        return Ok(None);
                    }
                }
            }
        };
        drop(_guard);
        let file = RegisterAdopt { path, scrape_id: hash.clone(), size: picture.size };
        match self.host.register(&file) {
            Ok(answer) => {
                match answer {
                    RegisterAnswer::Known(_) => self.report.known += 1,
                    RegisterAnswer::Linked(_) | RegisterAnswer::Registered(_) => self.report.registered += 1,
                }
                let id = answer.item_id().to_owned();
                self.hashes.push((normal_item_id(&id), hash.clone()));
                Ok(Some((how, id)))
            }
            Err(error) => {
                self.fail(&name, error.message);
                Ok(None)
            }
        }
    }

    /// The optional book: this run's kept and small pictures that are not hidden, `added` true.
    fn add_to_book(&mut self, subject_id: &str) -> Result<(), SbError> {
        let host = self.host;
        let port = host.port();
        let mut ids = std::mem::take(&mut self.book);
        ids.sort();
        ids.dedup();
        for chunk in ids.chunks(BOOK_CHUNK) {
            let mut parts = |ctx: &SaveContext| -> Result<Vec<PlanOutcome>, SbError> {
                let subject = voxvulgi_subjects::reads::subject_row(port, subject_id)?.filter(|s| s.is_active())
                    .ok_or_else(|| SbError::invalid_input("The book's subject was deleted or merged; the pictures came in without the book."))?;
                let hidden: BTreeSet<String> = item_rows(port, chunk)?.into_iter().filter(|(_, r)| r.hidden_everywhere).map(|(id, _)| id).collect();
                let wanted: Vec<String> = chunk.iter().filter(|id| !hidden.contains(*id)).cloned().collect();
                let identities = host.identities(&wanted)?;
                let ordered: Vec<String> = identities.iter().map(|i| normal_item_id(&i.item_id)).collect();
                let rows = voxvulgi_subjects::reads::book_rows(port, subject_id, &ordered)?;
                let fresh: Vec<(String, String)> = identities.iter().zip(&rows).filter(|(_, r)| r.is_none())
                    .filter_map(|(i, _)| i.service.clone().zip(i.media_id.clone())).collect();
                let uploads = if fresh.is_empty() { HashMap::new() } else { voxvulgi_subjects::archiver::upload_dates(port, &fresh, &[])? };
                let mut items = Vec::new();
                for (identity, row) in identities.into_iter().zip(rows) {
                    let before = row.as_ref().map(|r| r.basis.clone()).unwrap_or_default();
                    let mut after: BookBasis = before.clone();
                    after.added = true;
                    if after == before {
                        continue;
                    }
                    let dates = row.as_ref().map_or_else(|| BookDates {
                        upload_at_ms: identity.service.clone().zip(identity.media_id.clone()).and_then(|k| uploads.get(&k).copied()),
                        item_created_at_ms: identity.created_at_ms,
                    }, |r| r.dates());
                    items.push((identity, row, Some(after), None, dates));
                }
                if items.is_empty() {
                    return Ok(Vec::new());
                }
                Ok(vec![voxvulgi_subjects::plan::plan_book(&items, &subject, ctx)?])
            };
            self.save(chunk.len(), &mut parts)?;
        }
        Ok(())
    }
}

/// [`run_adopt`] with the report kept when the run stops: (report, why it stopped).
/// Placement links the job's files by path inside the three folders (checked with
/// [`allowed_open`]); `JobFs` stays the door for every read of the job (the preview).
pub(crate) fn run_inner(host: &dyn AdoptHost, _fs: &dyn JobFs, plan: &Plan, start: &StartInput, ctx: &RunCtx, cancel: &CancelFlag) -> (AdoptReport, Option<SbError>) {
    let started = Instant::now();
    let data_root = host.data_root();
    let mut runner = Runner {
        host, plan, start, data_root: data_root.clone(), placer: if start.copy_allowed { Placer::new() } else { Placer::link_only() },
        copying: start.copy_allowed && !plan.same_volume, report: AdoptReport { batch_id: plan.batch_id.clone(), ..AdoptReport::default() }, saves: 0, book: Vec::new(), hashes: Vec::new(),
    };
    if data_root != plan.data_root {
        return (runner.report, Some(SbError::invalid_input("The Sourcebook data folder changed since the check; check again.")));
    }
    if runner.copying && host.free_bytes(&data_root).is_none() {
        return (runner.report, Some(SbError::invalid_input(
            "The free space on the Sourcebook data folder's disk cannot be read, so nothing is copied (25 GB must stay free); move the data folder to the job's disk, then check again.",
        )));
    }
    let pictures: Vec<&PlannedPicture> = plan.pictures.iter().chain(plan.unlisted.iter().filter(|_| start.include_unlisted)).collect();
    runner.report.pictures = pictures.len() as u64;
    let prior = match read_batches(host.port(), std::slice::from_ref(&plan.batch_id)) {
        Ok(rows) => rows.into_iter().next(),
        Err(error) => return (runner.report, Some(error)),
    };
    let mut batch = BatchRow {
        batch_id: plan.batch_id.clone(), label: plan.job.task_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        format: FORMAT.to_owned(), root_display: plan.job.task_dir.to_string_lossy().into_owned(), store_root: data_root.to_string_lossy().into_owned(),
        lists: plan.lists.clone(), state: "running".into(), runs: prior.as_ref().map_or(0, |b| b.runs) + 1, started_at_ms: host.now_ms(), finished_at_ms: None,
        rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, planned: pictures.len() as u64, failed: 0,
        book_subject_id: start.book_subject_id.clone(),
    };
    host.trace(json!({"run_id": start.run_id, "phase": "start", "pictures": pictures.len()}));
    let mut stop: Option<SbError> = None;
    let mut first = true;
    let (mut pending, mut hidden, mut bytes): (Vec<CaptureRow>, Vec<(String, String)>, usize) = (Vec::new(), Vec::new(), 0);
    let total = pictures.len() as u64;
    let mut done = 0u64;
    let timer = Instant::now();
    'chunks: for group in pictures.chunks(CHUNK_PICTURES) {
        if cancel.is_cancelled() {
            break;
        }
        let hashes: Vec<String> = group.iter().map(|p| p.hash.clone()).collect();
        let known = match known_states(host.port(), &hashes) {
            Ok(known) => known,
            Err(error) => {
                stop = Some(error);
                break;
            }
        };
        for picture in group {
            if cancel.is_cancelled() {
                break 'chunks;
            }
            (ctx.progress)(&Progress { phase: "bringing", done, total, per_item_ms: if done > 0 { timer.elapsed().as_millis() as u64 / done } else { 0 } });
            let outcome = match known.get(&picture.hash) {
                Some(KnownState::Removed) => {
                    runner.report.removed_skipped += 1;
                    Ok(None)
                }
                Some(KnownState::Item(id)) => {
                    runner.report.known += 1;
                    Ok(Some(("known".to_owned(), id.clone())))
                }
                None => runner.bring(picture),
            };
            done += 1;
            match outcome {
                Ok(Some((how, item_id))) => {
                    let capture = capture_of(&plan.batch_id, picture, &how, &item_id);
                    let estimate = capture.claims_json.len() + CAPTURE_LINE_BYTES + if capture.lane == "rejects" { HIDE_LINE_BYTES } else { 0 };
                    if !pending.is_empty() && bytes + estimate > CHUNK_BYTES_TARGET {
                        let batch_now = first.then_some(&batch);
                        if let Err(error) = runner.save_chunk(batch_now, first, &pending, &hidden) {
                            stop = Some(error);
                            break 'chunks;
                        }
                        first = false;
                        (pending, hidden, bytes) = (Vec::new(), Vec::new(), 0);
                    }
                    if capture.lane == "rejects" {
                        hidden.push((capture.item_id.clone(), capture.capture_id.clone()));
                    } else {
                        runner.book.push(capture.item_id.clone());
                    }
                    bytes += estimate;
                    pending.push(capture);
                }
                Ok(None) => {}
                Err(error) => {
                    stop = Some(error);
                    break 'chunks;
                }
            }
            std::thread::sleep(Duration::from_millis(PAUSE_BETWEEN_PICTURES_MS));
            if pending.len() >= CHUNK_PICTURES {
                let batch_now = first.then_some(&batch);
                if let Err(error) = runner.save_chunk(batch_now, first, &pending, &hidden) {
                    stop = Some(error);
                    break 'chunks;
                }
                first = false;
                (pending, hidden, bytes) = (Vec::new(), Vec::new(), 0);
                std::thread::sleep(Duration::from_millis(PAUSE_BETWEEN_CHUNKS_MS));
            }
        }
    }
    // The chunk it holds (also after a cancel or a stop), and the batch's start when nothing was saved.
    if !pending.is_empty() || first {
        let batch_now = first.then_some(&batch);
        match runner.save_chunk(batch_now, first, &pending, &hidden) {
            Ok(()) => first = false,
            Err(error) => stop = stop.or(Some(error)),
        }
    }
    runner.report.cancelled = cancel.is_cancelled();
    if !first {
        batch.state = if stop.is_some() || runner.report.cancelled { "stopped" } else { "done" }.into();
        batch.finished_at_ms = Some(host.now_ms());
        batch.failed = runner.report.failed_total;
        let end = runner.save(1, &mut |ctx: &SaveContext| Ok(vec![plan_batch(host.port(), &batch, ctx)?]));
        if let Err(error) = end {
            stop = stop.or(Some(error));
        }
    }
    if let (Some(subject), None, false) = (start.book_subject_id.as_deref(), stop.as_ref(), runner.report.cancelled) {
        if let Err(error) = runner.add_to_book(subject) {
            stop = Some(error);
        }
    }
    (ctx.progress)(&Progress { phase: "done", done, total, per_item_ms: if done > 0 { timer.elapsed().as_millis() as u64 / done } else { 0 } });
    runner.report.elapsed_ms = started.elapsed().as_millis() as u64;
    let r = &runner.report;
    host.trace(json!({
        "run_id": start.run_id, "phase": "end", "pictures": r.pictures, "linked": r.linked, "copied": r.copied, "known": r.known, "registered": r.registered,
        "removed_skipped": r.removed_skipped, "changed": r.changed, "failed": r.failed_total, "chunks": r.chunks, "max_hold_ms": r.max_hold_ms,
        "elapsed_ms": r.elapsed_ms, "cancelled": r.cancelled, "error": stop.as_ref().map(|e| e.code.as_str()),
    }));
    (runner.report, stop)
}
