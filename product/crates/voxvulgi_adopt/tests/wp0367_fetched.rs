//! WP-0367 (decisions capture-sequence, hard-link, fetched-rows, registration, repair-rule; A09,
//! A10, A13, A17, A30, A51): the capture steps and the capture repair with an in-memory store and
//! host (the WP-0365 test support pattern) over real temp folders, fault injection by failing
//! saves, BUSY answers, failing links and observers that crash (unwind) at each crash point; and the
//! same steps once on the pinned SurrealDB server. Folders are new per test under the cargo target
//! folder; files are removed only inside them (the lost-name case).

#[path = "../../voxvulgi_sourcebook/tests/support/store.rs"]
mod store;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_adopt::fetched::{self, fetch_id, store_media_path, FetchLine, FetchedRow, FETCH_COMMIT_SQL, FETCH_SCHEMA, KNOWN_SQL, PATH_SQL, PENDING_SQL, ROWS_SQL, SCRAPE_ROWS_SQL};
use voxvulgi_adopt::fetched_repair::{self, FetchRepairReport};
use voxvulgi_adopt::plans::ADOPT_COMMIT_SQL;
use voxvulgi_adopt::run::{AdoptHost, RegisterAdopt, RegisterAnswer, SaveResult};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome, READ_ITEMS_SQL};
use voxvulgi_handoff::capture::{self, part_path, store_path, Files, StdFiles};
use voxvulgi_handoff::LINK_UNSUPPORTED_CODES;
use voxvulgi_kernel::fetch::{CaptureInput, CaptureStep, Captured, SkipReason, StopReason};
use voxvulgi_kernel::{CancelFlag, EntryDraft, EntryKind, ErrorCode, SbError, StoreError, StorePort};

use CaptureStep::*;

fn fresh(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0367_adopt_{name}_{}_{nanos}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn jpeg(n: u32) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xFE, 0x00, 0x0A];
    b.extend_from_slice(format!("c{n:07}").as_bytes());
    b.extend((0..2_000u32).map(|i| (i.wrapping_mul(n + 7) % 251) as u8));
    b.extend_from_slice(&[0xFF, 0xD9]);
    b
}

const JOB: &str = "11111111-1111-4111-8111-111111111111";
/// Text shaped like a record id, a datetime and a uuid: stored and read back as text.
const SOURCE_ID: &str = "a:b";
const SOURCE_URL: &str = "http://127.0.0.1:9/";
const PAGE: &str = "http://127.0.0.1:9/2026-08-15T08:46:44Z";

// ---------------------------------------------------------------------------------------------
// In-memory store port: exactly the statements fetched.rs and fetched_repair.rs send.

type Tables = BTreeMap<String, BTreeMap<String, Value>>;

#[derive(Default)]
struct Port {
    tables: Mutex<Tables>,
    reads: Mutex<Vec<String>>,
    fail_commits: AtomicUsize,
}

fn texts(params: &Value, name: &str) -> Vec<String> {
    params[name].as_array().cloned().unwrap_or_default().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
}

impl Port {
    fn table(&self, name: &str) -> BTreeMap<String, Value> {
        self.tables.lock().unwrap().get(name).cloned().unwrap_or_default()
    }
    fn put(&self, table: &str, key: &str, row: Value) {
        self.tables.lock().unwrap().entry(table.into()).or_default().insert(key.into(), row);
    }
}

impl StorePort for Port {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.reads.lock().unwrap().push(sql.to_owned());
        let fetched = self.table("sb_fetched");
        let list = |rows: Vec<&Value>| json!(rows.into_iter().cloned().collect::<Vec<_>>());
        let ids = texts(&params, "ids");
        match sql {
            ROWS_SQL => Ok(vec![list(ids.iter().filter_map(|i| fetched.get(i)).collect())]),
            SCRAPE_ROWS_SQL => Ok(vec![list(fetched.values().filter(|r| ids.iter().any(|i| r["scrape_id"] == json!(i))).collect())]),
            PENDING_SQL => Ok(vec![json!(fetched.values().filter(|r| r["state"] == "pending").take(params["limit"].as_u64().unwrap() as usize).cloned().collect::<Vec<_>>())]),
            KNOWN_SQL => {
                let items = self.table("sb_item");
                let library = self.table("library_item");
                let rows: Vec<&Value> = items.values().filter(|r| r["hash"] == params["hash"]).collect();
                let present: Vec<&Value> = rows.iter().filter_map(|r| library.get(r["item_id"].as_str()?)).collect();
                let homes = self.table("sb_home");
                let found = homes.get(params["hash"].as_str().unwrap()).into_iter().collect();
                Ok(vec![list(rows), list(found), Value::Null, list(present)])
            }
            PATH_SQL => {
                let paths: Vec<String> = texts(&params, "bound").iter().map(|p| p.trim_start_matches('~').to_owned()).collect();
                let library = self.table("library_item");
                Ok(vec![Value::Null, list(library.values().filter(|r| r["media_path"].as_str().is_some_and(|m| paths.contains(&m.to_lowercase()))).collect())])
            }
            READ_ITEMS_SQL => {
                let items = self.table("sb_item");
                Ok(vec![list(texts(&params, "item_ids").iter().filter_map(|i| items.get(i)).collect())])
            }
            _ => panic!("the fake store does not know this statement: {sql}"),
        }
    }

    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let fetch = sql == FETCH_COMMIT_SQL;
        assert!(fetch || sql == ADOPT_COMMIT_SQL, "a capture commit uses one of the two commits");
        if self.fail_commits.load(Ordering::SeqCst) > 0 {
            self.fail_commits.fetch_sub(1, Ordering::SeqCst);
            return Err(StoreError::Slow("storage is slow".into()));
        }
        let rows = params["rows"].as_array().cloned().unwrap_or_default();
        let table_of = |r: &Value| if fetch { "sb_fetched".to_owned() } else { r["table"].as_str().unwrap().to_owned() };
        let mut tables = self.tables.lock().unwrap();
        let current: Vec<u64> = rows.iter().map(|r| tables.get(&table_of(r)).and_then(|t| t.get(r["key"].as_str().unwrap())).and_then(|row| row["rev"].as_u64()).unwrap_or(0)).collect();
        if current.iter().zip(&rows).all(|(c, r)| Some(*c) == r["expected_rev"].as_u64()) {
            for r in &rows {
                let row = tables.entry(table_of(r)).or_default().entry(r["key"].as_str().unwrap().into()).or_insert_with(|| json!({}));
                for (k, v) in r["fields"].as_object().unwrap() {
                    row[k] = v.clone();
                }
                for (k, v) in voxvulgi_kernel::text::unguarded(&r["text"]) {
                    row[k] = v;
                }
                if fetch {
                    for field in ["picture_link", "page_link", "source_id", "source_url", "job_id", "reason"] {
                        row[field] = match r["text"][field].as_str() {
                            Some(text) => json!(text.strip_prefix('~').expect("free text goes through the ~ guard")),
                            None => Value::Null,
                        };
                    }
                }
            }
        }
        Ok(vec![Value::Null, Value::Null, json!(current)])
    }

    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Ok(())
    }

    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

// ---------------------------------------------------------------------------------------------
// Fake host: the save sequence (lines first, then the commit), BUSY and failure injection.

struct Host<P: StorePort = Port> {
    port: P,
    root: PathBuf,
    app: PathBuf,
    journal: Mutex<Vec<EntryDraft>>,
    saves: AtomicUsize,
    /// Saves with these numbers (1 = the host's first) append their lines, then fail their commit.
    fail_saves: Mutex<BTreeSet<usize>>,
    /// The next this many save calls answer BUSY.
    busy: AtomicUsize,
    /// Free bytes of (data folder, database folder).
    free: Mutex<(Option<u64>, Option<u64>)>,
    ready_error: Mutex<Option<String>>,
    ids: AtomicU64,
    traces: Mutex<Vec<Value>>,
    plans_handed: AtomicUsize,
}

impl Host<Port> {
    fn new(name: &str) -> Host {
        Host::with_port(name, Port::default())
    }
}

impl<P: StorePort> Host<P> {
    fn with_port(name: &str, port: P) -> Host<P> {
        let base = fresh(name);
        let (root, app) = (base.join("profile").join("sourcebook_data"), base.join("profile"));
        fs::create_dir_all(&root).unwrap();
        Host {
            port, root, app, journal: Mutex::default(), saves: AtomicUsize::new(0), fail_saves: Mutex::default(), busy: AtomicUsize::new(0),
            free: Mutex::new((Some(u64::MAX / 2), Some(u64::MAX / 2))), ready_error: Mutex::new(None), ids: AtomicU64::new(1), traces: Mutex::default(),
            plans_handed: AtomicUsize::new(0),
        }
    }

    /// The journal's fetch lines as the host hands them to the repair (seq = position + 1).
    fn lines(&self) -> Vec<FetchLine> {
        self.journal.lock().unwrap().iter().enumerate().filter(|(_, e)| EntryKind::FETCH_KINDS.contains(&e.kind))
            .map(|(i, e)| FetchLine { seq: i as u64 + 1, kind: e.kind, key: e.key.clone(), after: e.after.clone(), save_id: e.save_id.clone() }).collect()
    }

    fn kinds(&self) -> Vec<EntryKind> {
        self.journal.lock().unwrap().iter().map(|e| e.kind).collect()
    }

    /// Every file of the store (not `.staging`) as `<3 hex>/<name>`.
    fn store_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        for folder in fs::read_dir(&self.root).unwrap().flatten().filter(|f| f.file_name() != ".staging") {
            for file in fs::read_dir(folder.path()).unwrap().flatten() {
                out.push(format!("{}/{}", folder.file_name().to_string_lossy(), file.file_name().to_string_lossy()));
            }
        }
        out.sort();
        out
    }

    fn parts(&self) -> Vec<String> {
        capture::list_parts(&self.root).unwrap()
    }

    /// The repair with the startup budget; its voids appended as void lines (as the host does).
    fn repair(&self) -> (FetchRepairReport, Vec<u64>) {
        self.repair_until(Instant::now() + Duration::from_millis(2_000))
    }

    fn repair_until(&self, deadline: Instant) -> (FetchRepairReport, Vec<u64>) {
        let (report, voids) = fetched_repair::run(self, &self.lines(), deadline).unwrap();
        let mut journal = self.journal.lock().unwrap();
        for seq in &voids {
            let mut key = serde_json::Map::new();
            key.insert("of_seq".into(), json!(seq));
            journal.push(EntryDraft { kind: EntryKind::Void, key, field: String::new(), rev: 0, after: Value::Null, save_id: "void".into(), op_id: None, actor: "voxvulgi".into(), actor_verified: true, at_ms: 1 });
        }
        (report, voids)
    }
}

impl Host<Port> {
    fn rows(&self) -> BTreeMap<String, FetchedRow> {
        self.port.table("sb_fetched").into_iter().map(|(k, v)| (k, serde_json::from_value(v).unwrap())).collect()
    }

    fn row(&self, fetch_id: &str) -> FetchedRow {
        self.rows().remove(fetch_id).unwrap_or_else(|| panic!("no row {fetch_id}"))
    }

    /// A library item (as the engine's transaction writes it) and, with `hash`, its sb_item hash.
    fn item(&self, id: &str, media_path: &str, status: &str, hash: Option<&str>) {
        self.port.put("library_item", id, json!({"vv_id": id, "media_path": media_path, "file_status": status, "created_at_ms": 5}));
        if let Some(hash) = hash {
            self.port.put("sb_item", id, json!({"item_id": id, "hash": hash, "rev": 1, "hidden_everywhere": false}));
        }
    }

    /// The engine's S6 for a placed picture: a library item at the exact store media path.
    fn engine_commit(&self, pic: &Pic, file_type: &str) -> String {
        let id = format!("00000000-0000-4000-8000-{:012}", 500 + self.ids.fetch_add(1, Ordering::SeqCst));
        self.item(&id, &store_media_path(&self.root, &pic.scrape, file_type).unwrap(), "available", None);
        id
    }

    fn sb_hash(&self, item: &str) -> Option<String> {
        self.port.table("sb_item").get(item).and_then(|r| r["hash"].as_str().map(str::to_owned))
    }
}

impl<P: StorePort> AdoptHost for Host<P> {
    fn port(&self) -> &dyn StorePort {
        &self.port
    }
    fn data_root(&self) -> PathBuf {
        self.root.clone()
    }
    fn app_data(&self) -> PathBuf {
        self.app.clone()
    }
    fn register(&self, _: &RegisterAdopt) -> Result<RegisterAnswer, SbError> {
        panic!("a capture never registers through register_by_hash")
    }
    fn save(&self, _command: &str, _op_id: &str, _items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        if self.busy.load(Ordering::SeqCst) > 0 {
            self.busy.fetch_sub(1, Ordering::SeqCst);
            return Err(SbError::new(ErrorCode::Busy, "Sourcebook is saving other changes; try again in a moment.").with_retry_after(1));
        }
        for _ in 0..4 {
            self.plans_handed.fetch_add(1, Ordering::SeqCst);
            let PlanOutcome::Planned(plan) = plan()? else { return Ok(SaveResult::default()) };
            let first = self.journal.lock().unwrap().len() as u64 + 1;
            self.journal.lock().unwrap().extend(plan.entries.iter().cloned());
            let seqs: Vec<u64> = (first..first + plan.entries.len() as u64).collect();
            let number = self.saves.fetch_add(1, Ordering::SeqCst) + 1;
            if self.fail_saves.lock().unwrap().contains(&number) {
                return Err(SbError::new(ErrorCode::StoreSlow, "storage is slow"));
            }
            let results = self.port.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            match commit_outcome(&plan, &results)? {
                CommitOutcome::Applied => return Ok(SaveResult { applied: true, seqs, hold_ms: 1 }),
                CommitOutcome::Stale { .. } => continue,
            }
        }
        Err(SbError::new(ErrorCode::StoreConflict, "stale four times"))
    }
    fn trace(&self, row: Value) {
        self.traces.lock().unwrap().push(row);
    }
    fn free_bytes(&self, path: &Path) -> Option<u64> {
        let free = *self.free.lock().unwrap();
        if path == self.root { free.0 } else { free.1 }
    }
    fn now_ms(&self) -> i64 {
        1_796_000_000_000
    }
    fn new_ids(&self, n: usize) -> Vec<String> {
        (0..n).map(|_| format!("00000000-0000-4000-8000-{:012}", self.ids.fetch_add(1, Ordering::SeqCst))).collect()
    }
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        Ok(ids.iter().map(|id| ItemIdentity { item_id: id.clone(), media_path: None, service: None, media_id: None, hash: None, created_at_ms: 5 }).collect())
    }
    fn capture_ready(&self) -> Result<(), SbError> {
        match self.ready_error.lock().unwrap().clone() {
            Some(message) => Err(SbError::new(ErrorCode::NotReady, message)),
            None => Ok(()),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Pictures and steps

struct Pic {
    bytes: Vec<u8>,
    scrape: String,
    link: String,
}

impl Pic {
    fn new(bytes: Vec<u8>, link: &str) -> Pic {
        Pic { scrape: sha(&bytes), bytes, link: link.to_owned() }
    }
    fn input(&self) -> CaptureInput<'_> {
        CaptureInput { subject_id: None, event_id: None, job_id: JOB, source_id: SOURCE_ID, source_url: SOURCE_URL, page_link: PAGE, picture_link: &self.link, bytes: &self.bytes, scrape_id: &self.scrape, type_hint: "jpg" }
    }
    fn fid(&self) -> String {
        fetch_id(&self.link, &self.scrape)
    }
}

/// An observer recording every step.
#[derive(Default)]
struct Steps(Mutex<Vec<CaptureStep>>);

impl Steps {
    fn take(&self) -> Vec<CaptureStep> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
    fn see(&self) -> impl Fn(CaptureStep) + '_ {
        move |s| self.0.lock().unwrap().push(s)
    }
}

/// S1 to S8 as the engine drives them for an unknown picture: place, the engine's transaction, settle.
fn capture_all(host: &Host, pic: &Pic) -> String {
    let none = |_| {};
    let Captured::Placed { save_id, .. } = fetched::place(host, &pic.input(), &none).unwrap() else { panic!("placed") };
    let item = host.engine_commit(pic, "jpg");
    assert!(matches!(fetched::settle(host, &pic.input(), &save_id, &item, &none).unwrap(), Captured::Placed { .. }));
    item
}

fn link(n: u32) -> String {
    format!("http://127.0.0.1:9/pictures/{n}.jpg")
}

// ---------------------------------------------------------------------------------------------
// The capture steps

#[test]
fn wp0367_capture_sequence_order() {
    let host = Host::new("sequence");
    let pic = Pic::new(jpeg(1), &link(1));
    let steps = Steps::default();
    let Captured::Placed { path, save_id } = fetched::place(&host, &pic.input(), &steps.see()).unwrap() else { panic!("placed") };
    assert_eq!(steps.take(), [PartHalfWritten, PartWritten, LineSaved, Placed]);
    assert_eq!(path, store_path(&host.root, &pic.scrape, "jpg"));
    let row = host.row(&pic.fid());
    assert_eq!((row.state.as_str(), row.how.as_str(), row.rev, row.save_id.as_str()), ("pending", "stored", 1, save_id.as_str()));
    assert_eq!(row.field_save.get("fetch_capture"), Some(&save_id));
    assert_eq!((row.picture_link.as_str(), row.page_link.as_str(), row.source_id.as_str(), row.job_id.as_str()), (pic.link.as_str(), PAGE, SOURCE_ID, JOB));
    assert_eq!((row.store_path.clone(), row.size, row.file_type.as_str()), (format!("{}/{}.jpg", &pic.scrape[..3], pic.scrape), pic.bytes.len() as u64, "jpg"));
    assert_eq!(host.parts(), vec![pic.scrape.clone()], "the part stays until the rows are written");
    let line = host.journal.lock().unwrap()[0].clone();
    assert_eq!((line.kind, line.field.as_str(), line.rev), (EntryKind::FetchCapture, "fetch_capture", 1));
    assert_eq!(line.key.keys().collect::<Vec<_>>(), ["fetch_id", "scrape_id"]);
    assert_eq!(line.after, row.after(EntryKind::FetchCapture));
    assert_eq!(line.after["event_id"], Value::Null);
    let item = host.engine_commit(&pic, "jpg");
    assert!(matches!(fetched::settle(&host, &pic.input(), &save_id, &item, &steps.see()).unwrap(), Captured::Placed { .. }));
    assert_eq!(steps.take(), [RowsSaved, PartRemoved]);
    let row = host.row(&pic.fid());
    assert_eq!((row.state.as_str(), row.item_id.as_deref(), row.rev), ("registered", Some(item.as_str()), 2));
    assert_eq!(host.sb_hash(&item).as_deref(), Some(pic.scrape.as_str()));
    assert_eq!(host.kinds(), [EntryKind::FetchCapture, EntryKind::ItemHash], "S4 then S7; the state changes write no line");
    assert!(host.parts().is_empty());
    assert_eq!(host.store_files(), [format!("{}/{}.jpg", &pic.scrape[..3], pic.scrape)]);
    assert_eq!(host.plans_handed.load(Ordering::SeqCst), 2, "one save each for S4 and S7");
}

#[test]
fn wp0367_second_link_same_bytes_two_rows_one_file() {
    let host = Host::new("second_link");
    let (a, b) = (Pic::new(jpeg(2), &link(1)), Pic::new(jpeg(2), &link(2)));
    let item = capture_all(&host, &a);
    let steps = Steps::default();
    assert_eq!(fetched::place(&host, &b.input(), &steps.see()).unwrap(), Captured::SecondFind { item_id: item.clone() });
    assert_eq!(steps.take(), [PartHalfWritten, PartWritten, SecondFindSaved, PartRemoved]);
    let rows = host.rows();
    assert_eq!(rows.len(), 2, "two links, two rows");
    assert_ne!(a.fid(), b.fid());
    assert_eq!((rows[&a.fid()].state.as_str(), rows[&b.fid()].state.as_str(), rows[&b.fid()].how.as_str()), ("registered", "second_find", "second_find"));
    assert_eq!(rows[&b.fid()].item_id.as_deref(), Some(item.as_str()));
    assert_eq!(rows[&b.fid()].field_save.keys().collect::<Vec<_>>(), ["fetch_second"]);
    assert_eq!(host.kinds(), [EntryKind::FetchCapture, EntryKind::ItemHash, EntryKind::FetchSecond]);
    let second = host.journal.lock().unwrap()[2].clone();
    assert_eq!(second.after["item_id"], json!(item));
    assert_eq!(host.store_files().len(), 1, "one file");
    assert!(host.parts().is_empty());
    assert_eq!(host.port.table("library_item").len(), 1, "one library item");
}

#[test]
fn wp0378_second_find_and_repair_follow_the_filed_home() {
    let host = Host::new("filed");
    let (a, b) = (Pic::new(jpeg(52), &link(1)), Pic::new(jpeg(52), &link(2)));
    let item = capture_all(&host, &a);
    let old = host.row(&a.fid()).store_path;
    let new = format!("{}/{}.jpg", "a".repeat(32), a.scrape);
    voxvulgi_handoff::filing::relocate(&host.root, &a.scrape, "jpg", &old, &new).unwrap();
    host.port.put("sb_home", &a.scrape, json!({"store_path": new, "pending": null}));
    assert_eq!(fetched::place(&host, &b.input(), &|_| {}).unwrap(), Captured::SecondFind { item_id: item });
    assert_eq!(host.row(&b.fid()).store_path, new);
    assert_eq!(store_media_path(&host.root, &a.scrape, "jpg").unwrap(), fs::canonicalize(host.root.join(&new)).unwrap().to_string_lossy());
    capture::write_part(&host.root, &a.scrape, &a.bytes, &|| {}).unwrap();
    let (report, _) = host.repair();
    assert_eq!((report.parts_removed, report.replaced_lost_names), (1, 0));
    assert!(!host.root.join(&old).exists());
    assert_eq!(fs::read(host.root.join(&new)).unwrap(), a.bytes);
    host.port.put("sb_home", &a.scrape, json!({"store_path": new, "pending": "move-in-progress"}));
    let c = Pic::new(jpeg(52), &link(3));
    assert!(matches!(fetched::place(&host, &c.input(), &|_| {}).unwrap(), Captured::Stopped(_)));
    assert!(!host.rows().contains_key(&c.fid()));
    assert!(!host.root.join(old).exists());
}

#[test]
fn wp0367_same_link_twice_one_row() {
    let host = Host::new("same_link");
    let a = Pic::new(jpeg(3), &link(1));
    let item = capture_all(&host, &a);
    let before = (host.rows(), host.kinds(), host.store_files());
    for _ in 0..2 {
        assert_eq!(fetched::place(&host, &a.input(), &|_| {}).unwrap(), Captured::SecondFind { item_id: item.clone() });
    }
    assert_eq!((host.rows(), host.kinds(), host.store_files()), before, "no row, line or file added");
    assert!(host.parts().is_empty());
}

#[test]
fn wp0367_known_removed_item_is_skipped() {
    for case in ["operator_deleted", "delete_pending", "marked removed"] {
        let host = Host::new("removed");
        let pic = Pic::new(jpeg(4), &link(1));
        let item = "00000000-0000-4000-8000-000000000044";
        if case == "marked removed" {
            host.port.put("sb_item", item, json!({"item_id": item, "hash": pic.scrape, "removed": true, "rev": 3}));
        } else {
            host.item(item, "D:/elsewhere/p.jpg", case, Some(&pic.scrape));
        }
        let steps = Steps::default();
        let answer = fetched::place(&host, &pic.input(), &steps.see()).unwrap();
        assert!(matches!(answer, Captured::Skipped { reason: SkipReason::RemovedByOperator, .. }), "{case}: {answer:?}");
        assert_eq!(steps.take(), [PartHalfWritten, PartWritten, PartRemoved]);
        assert!(host.rows().is_empty() && host.kinds().is_empty() && host.parts().is_empty() && host.store_files().is_empty(), "{case}");
    }
}

#[test]
fn wp0367_disk_stop_before_part() {
    let floors = [(Some(25_000_000_000 - 1), Some(u64::MAX)), (Some(u64::MAX), Some(20_000_000_000 - 1)), (None, Some(u64::MAX)), (Some(u64::MAX), None)];
    for free in floors {
        let host = Host::new("disk");
        *host.free.lock().unwrap() = free;
        let pic = Pic::new(jpeg(5), &link(1));
        let Captured::Stopped(stop) = fetched::place(&host, &pic.input(), &|s| panic!("no step before the disk check: {s:?}")).unwrap() else { panic!("stopped") };
        assert_eq!(stop.reason, StopReason::DiskLow, "{free:?}");
        assert_eq!(stop.reason.word(), "disk low");
        assert!(!host.root.join(".staging").exists() || host.parts().is_empty(), "no part written: {free:?}");
        assert_eq!(fetched::ready(&host).unwrap_err().reason, StopReason::DiskLow);
    }
    let host = Host::new("disk_ok");
    *host.free.lock().unwrap() = (Some(25_000_000_000), Some(20_000_000_000));
    assert!(fetched::ready(&host).is_ok());
    assert!(matches!(fetched::place(&host, &Pic::new(jpeg(5), &link(1)).input(), &|_| {}).unwrap(), Captured::Placed { .. }), "exactly the floor is enough");
}

#[test]
fn wp0367_failed_save_stops_not_saved() {
    let not_saved = |answer: Captured| match answer {
        Captured::Stopped(stop) => {
            assert_eq!(stop.reason, StopReason::NotSaved);
            assert!(stop.sentence.starts_with("Sourcebook could not record a fetched picture (") && stop.sentence.ends_with("); the picture is kept for the next start's check."), "{}", stop.sentence);
        }
        other => panic!("not saved: {other:?}"),
    };
    // S4: the line is appended, the commit fails; the part is left, nothing placed
    let host = Host::new("fail_s4");
    let pic = Pic::new(jpeg(6), &link(1));
    host.fail_saves.lock().unwrap().insert(1);
    not_saved(fetched::place(&host, &pic.input(), &|s| assert!(s != Placed && s != LineSaved)).unwrap());
    assert_eq!((host.parts(), host.store_files().len(), host.rows().len()), (vec![pic.scrape.clone()], 0, 0));
    // S3: the second find's save fails
    let host = Host::new("fail_s3");
    host.item("00000000-0000-4000-8000-000000000066", "D:/elsewhere/p.jpg", "available", Some(&pic.scrape));
    host.fail_saves.lock().unwrap().insert(1);
    not_saved(fetched::place(&host, &pic.input(), &|s| assert!(s != SecondFindSaved)).unwrap());
    assert_eq!(host.parts(), vec![pic.scrape.clone()]);
    // S7: "S6 committed, S7 save failed": a library item, a pending row, the part left; C7 settles it
    let host = Host::new("fail_s7");
    let Captured::Placed { save_id, .. } = fetched::place(&host, &pic.input(), &|_| {}).unwrap() else { panic!("placed") };
    let item = host.engine_commit(&pic, "jpg");
    host.fail_saves.lock().unwrap().insert(2);
    not_saved(fetched::settle(&host, &pic.input(), &save_id, &item, &|s| assert!(s != RowsSaved)).unwrap());
    assert_eq!((host.row(&pic.fid()).state.as_str(), host.parts()), ("pending", vec![pic.scrape.clone()]));
    let (report, voids) = host.repair();
    assert_eq!((report.registered, report.parts_removed, voids.len()), (1, 1, 0));
    assert_eq!(host.row(&pic.fid()).item_id.as_deref(), Some(item.as_str()));
    assert_eq!(host.sb_hash(&item).as_deref(), Some(pic.scrape.as_str()));
    // BUSY three times is retried; a fourth BUSY is "not saved"
    let host = Host::new("busy");
    host.busy.store(3, Ordering::SeqCst);
    assert!(matches!(fetched::place(&host, &pic.input(), &|_| {}).unwrap(), Captured::Placed { .. }));
    let host = Host::new("busy4");
    host.busy.store(4, Ordering::SeqCst);
    not_saved(fetched::place(&host, &pic.input(), &|_| {}).unwrap());
    assert_eq!(host.parts(), vec![pic.scrape.clone()]);
    assert_eq!(fetched::SAVE_BUSY_RETRIES, 3);
    // refused(): a failing save keeps the part
    let host = Host::new("fail_refused");
    let Captured::Placed { save_id, .. } = fetched::place(&host, &pic.input(), &|_| {}).unwrap() else { panic!("placed") };
    host.fail_saves.lock().unwrap().insert(2);
    not_saved(fetched::refused(&host, &pic.input(), &save_id, "engine said no", false).unwrap());
    assert_eq!(host.parts(), vec![pic.scrape.clone()]);
}

#[test]
fn wp0367_refused_keeps_the_file_stored() {
    let host = Host::new("refused");
    let pic = Pic::new(jpeg(7), &link(1));
    let Captured::Placed { save_id, .. } = fetched::place(&host, &pic.input(), &|_| {}).unwrap() else { panic!("placed") };
    let answer = fetched::refused(&host, &pic.input(), &save_id, "the job folder check failed", false).unwrap();
    assert_eq!(answer, Captured::Skipped { reason: SkipReason::NotRegistered, sentence: "not registered: the job folder check failed".into() });
    let row = host.row(&pic.fid());
    assert_eq!((row.state.as_str(), row.reason.as_deref()), ("stored", Some("the job folder check failed")));
    assert!(host.parts().is_empty());
    assert_eq!(host.store_files().len(), 1, "the bytes stay stored");
    let other = Pic::new(jpeg(8), &link(2));
    let Captured::Placed { save_id, .. } = fetched::place(&host, &other.input(), &|_| {}).unwrap() else { panic!("placed") };
    assert!(matches!(fetched::refused(&host, &other.input(), &save_id, "removed by the operator", true).unwrap(), Captured::Skipped { reason: SkipReason::RemovedByOperator, .. }));
    assert_eq!(host.row(&other.fid()).state, "dropped");
    assert_eq!(host.store_files().len(), 2, "a store file is never removed");
}

#[test]
fn wp0367_unknown_bytes_and_heic_by_bytes() {
    let host = Host::new("types");
    for (bytes, name) in [(b"plain bytes, not a picture at all".to_vec(), "x.heic"), (b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(), "x.svg")] {
        let pic = Pic::new(bytes, &format!("http://127.0.0.1:9/{name}"));
        let answer = fetched::place(&host, &pic.input(), &|s| panic!("nothing written: {s:?}")).unwrap();
        assert!(matches!(answer, Captured::Skipped { reason: SkipReason::NotAPicture, .. }), "{name}");
    }
    assert!(host.rows().is_empty() && !host.root.join(".staging").exists());
    let mut heif = vec![0, 0, 0, 24];
    heif.extend_from_slice(b"ftypmif1\0\0\0\0mif1heic");
    heif.extend_from_slice(&[0x11; 500]);
    let pic = Pic::new(heif, "http://127.0.0.1:9/x.jpg");
    let Captured::Placed { path, .. } = fetched::place(&host, &pic.input(), &|_| {}).unwrap() else { panic!("placed") };
    assert_eq!(path.extension().unwrap(), "heic", "the type comes from the bytes, never the link");
}

/// The real files, every hard link failing with `code`.
struct NoLinks(i32);

impl Files for NoLinks {
    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        StdFiles.create_dir_all(path)
    }
    fn create_new(&self, path: &Path) -> io::Result<File> {
        StdFiles.create_new(path)
    }
    fn open(&self, path: &Path) -> io::Result<File> {
        StdFiles.open(path)
    }
    fn hard_link(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(self.0))
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        StdFiles.remove_file(path)
    }
    fn sleep(&self, _: Duration) {}
}

#[test]
fn wp0367_conflict_and_not_linkable_stop() {
    let host = Host::new("conflict");
    let pic = Pic::new(jpeg(9), &link(1));
    let target = store_path(&host.root, &pic.scrape, "jpg");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, b"damaged").unwrap();
    let Captured::Stopped(stop) = fetched::place(&host, &pic.input(), &|s| assert!(s != Placed)).unwrap() else { panic!("stopped") };
    assert_eq!((stop.reason, stop.sentence.as_str()), (StopReason::StoreConflict, "A stored picture's bytes differ from its name; the store may be damaged. Nothing was overwritten."));
    assert_eq!(fs::read(&target).unwrap(), b"damaged");
    assert_eq!(host.parts(), vec![pic.scrape.clone()]);
    for code in LINK_UNSUPPORTED_CODES {
        let host = Host::new("not_linkable");
        let Captured::Stopped(stop) = fetched::place_with(&NoLinks(code), &host, &pic.input(), &|s| assert!(s != Placed)).unwrap() else { panic!("stopped") };
        assert_eq!(stop.reason, StopReason::Failed);
        assert_eq!(stop.sentence, format!("The Sourcebook data folder's disk cannot hard-link this picture (OS error {code}); move the data folder to an NTFS disk."));
        assert!(host.store_files().is_empty(), "no copy fallback");
        assert_eq!(host.parts(), vec![pic.scrape.clone()]);
    }
}

#[test]
fn wp0367_ready_writes_no_probe_file() {
    let host = Host::new("ready");
    assert!(fetched::ready(&host).is_ok());
    let staging = host.root.join(".staging");
    assert!(staging.is_dir());
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0, "no probe file is left");
    assert_eq!(fs::read_dir(&host.root).unwrap().count(), 1, "only .staging");
    let source = include_str!("../src/fetched.rs");
    let ready = &source[source.find("pub fn ready(").unwrap()..source.find("/// The first bytes of a part").unwrap()];
    for call in ["File::create", "fs::write", "OpenOptions", "remove_file", "create_new"] {
        assert!(!ready.contains(call), "ready calls {call}");
    }
    *host.ready_error.lock().unwrap() = Some("The capture check of the last start did not finish; restart VoxVulgi to finish it.".into());
    let stop = fetched::ready(&host).unwrap_err();
    assert_eq!((stop.reason, stop.sentence.as_str()), (StopReason::NotSaved, "The capture check of the last start did not finish; restart VoxVulgi to finish it."));
    *host.ready_error.lock().unwrap() = None;
    let mut permissions = fs::metadata(&staging).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&staging, permissions.clone()).unwrap();
    assert_eq!(fetched::ready(&host).unwrap_err().reason, StopReason::NotSaved, "a read-only .staging");
    // edit back: the folder is writable again
    permissions.set_readonly(false);
    fs::set_permissions(&staging, permissions).unwrap();
}

#[test]
fn wp0367_store_media_path_is_canonical() {
    let host = Host::new("media_path");
    let pic = Pic::new(jpeg(10), &link(1));
    let roundabout = host.root.join("x").join("..");
    fs::create_dir_all(host.root.join("x")).unwrap();
    let before = store_media_path(&roundabout, &pic.scrape, "jpg").unwrap();
    assert_eq!(before, fs::canonicalize(&host.root).unwrap().join(&pic.scrape[..3]).join(format!("{}.jpg", pic.scrape)).to_string_lossy(), "also when the name is missing");
    fetched::place(&host, &pic.input(), &|_| {}).unwrap();
    let file = fs::canonicalize(store_path(&host.root, &pic.scrape, "jpg")).unwrap();
    assert_eq!(store_media_path(&roundabout, &pic.scrape, "jpg").unwrap(), file.to_string_lossy());
    assert_eq!(before, file.to_string_lossy());
    assert_eq!(fetch_id("http://a/b.jpg", &pic.scrape), sha(format!("http://a/b.jpg\n{}", pic.scrape).as_bytes()));
    assert_eq!(FETCH_SCHEMA.len(), 6);
    for statement in FETCH_SCHEMA {
        assert!(voxvulgi_kernel::schema::is_additive(statement) && statement.contains("IF NOT EXISTS"), "{statement}");
    }
}

#[test]
fn wp0367_save_closures_hold_no_io() {
    let fetched_src = include_str!("../src/fetched.rs");
    let repair_src = include_str!("../src/fetched_repair.rs");
    // one call of the host's save, whose closure only hands the prepared plan over
    assert_eq!(fetched_src.matches(".save(").count(), 1);
    assert!(fetched_src.contains("host.save(COMMAND, &ctx.op_id, items, &CancelFlag::new(), &mut || Ok(prepared.clone()))"));
    assert!(!repair_src.contains("host.save(") && !repair_src.contains(".host.save("), "the repair saves through save_prepared");
    // the plan is built before save_prepared is called: every caller passes a finished plan
    let body = &fetched_src[fetched_src.find("pub(crate) fn save_prepared").unwrap()..fetched_src.find("/// The row a capture writes").unwrap()];
    for io_call in ["fs::", "capture::", "Sha256", "read(", "port()"] {
        assert!(!body.contains(io_call), "save_prepared holds {io_call}");
    }
}

#[test]
fn wp0367_capture_sources_never_rename_or_remove_other_paths() {
    for (name, source) in [("fetched.rs", include_str!("../src/fetched.rs")), ("fetched_repair.rs", include_str!("../src/fetched_repair.rs")), ("capture.rs", include_str!("../../voxvulgi_handoff/src/capture.rs"))] {
        assert!(!source.contains("rename("), "{name} renames");
        assert!(!source.contains("remove_dir"), "{name} removes a folder");
        assert!(!source.contains("desktop_import_local_file"), "{name}");
        if name != "capture.rs" {
            assert!(!source.contains("remove_file"), "{name} removes files only through capture::remove_part");
            assert!(!source.contains("read_dir"), "{name} lists no folder (no store scan)");
            assert!(!source.contains("hard_link") && !source.contains("fs::write") && !source.contains("fs::copy"), "{name} writes no store file itself");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The repair cases (interface.repair.cases)

fn fetch_line(host: &Host, n: usize) -> FetchLine {
    host.lines()[n].clone()
}

#[test]
fn wp0367_repair_case_c1() {
    // a torn part next to a stored file: the part is removed, the file stays
    let host = Host::new("c1");
    let pic = Pic::new(jpeg(11), &link(1));
    capture_all(&host, &pic);
    fs::create_dir_all(host.root.join(".staging")).unwrap();
    fs::write(part_path(&host.root, &pic.scrape), &pic.bytes[..100]).unwrap();
    let (report, voids) = host.repair();
    assert_eq!((report.torn_removed, report.parts_removed, report.parts_seen, report.finished), (1, 1, 1, true));
    assert!(voids.is_empty() && host.parts().is_empty());
    assert_eq!(host.store_files().len(), 1);
    // the next capture of those bytes is a second find, never a store conflict
    assert!(matches!(fetched::place(&host, &pic.input(), &|_| {}).unwrap(), Captured::SecondFind { .. }));
}

#[test]
fn wp0367_repair_case_c2() {
    let host = Host::new("c2");
    let pic = Pic::new(jpeg(12), &link(1));
    let item = capture_all(&host, &pic);
    capture::write_part(&host.root, &pic.scrape, &pic.bytes, &|| {}).unwrap();
    let (report, _) = host.repair();
    assert_eq!((report.parts_removed, report.torn_removed, report.conflicts), (1, 0, 0));
    assert!(host.parts().is_empty());
    assert_eq!(host.row(&pic.fid()).item_id.as_deref(), Some(item.as_str()));
}

#[test]
fn wp0367_repair_case_c3() {
    // a fetch.second line whose row never committed: the row is written from the line
    let host = Host::new("c3");
    let (a, b) = (Pic::new(jpeg(13), &link(1)), Pic::new(jpeg(13), &link(2)));
    let item = capture_all(&host, &a);
    host.fail_saves.lock().unwrap().insert(3);
    assert!(matches!(fetched::place(&host, &b.input(), &|_| {}).unwrap(), Captured::Stopped(_)));
    assert!(!host.rows().contains_key(&b.fid()));
    let (report, voids) = host.repair();
    assert_eq!((report.second_finds, report.parts_removed, voids.len()), (1, 1, 0));
    let row = host.row(&b.fid());
    assert_eq!((row.state.as_str(), row.item_id.as_deref()), ("second_find", Some(item.as_str())));
    assert_eq!(row.field_save.get("fetch_second"), Some(&fetch_line(&host, 1).save_id));
    assert!(host.parts().is_empty());
}

#[test]
fn wp0367_repair_case_c4() {
    // inside the S4 save (line appended, row not committed), the part matching: pending row, then
    // placed, then stored ("stored, not registered")
    let host = Host::new("c4");
    let pic = Pic::new(jpeg(14), &link(1));
    host.fail_saves.lock().unwrap().insert(1);
    assert!(matches!(fetched::place(&host, &pic.input(), &|_| {}).unwrap(), Captured::Stopped(_)));
    let (report, voids) = host.repair();
    assert_eq!((report.placed, report.stored, report.parts_removed, voids.len()), (1, 1, 1, 0));
    let row = host.row(&pic.fid());
    assert_eq!((row.state.as_str(), row.reason.as_deref()), ("stored", Some("stored, not registered")));
    assert_eq!(row.field_save.get("fetch_capture"), Some(&fetch_line(&host, 0).save_id));
    assert_eq!(host.store_files().len(), 1);
    // the same with a torn part: the line voided, the torn part removed, the row dropped
    let host = Host::new("c4_torn");
    host.fail_saves.lock().unwrap().insert(1);
    fetched::place(&host, &pic.input(), &|_| {}).unwrap();
    fs::write(part_path(&host.root, &pic.scrape), &pic.bytes[..10]).unwrap();
    let (report, voids) = host.repair();
    assert_eq!((report.voided, report.torn_removed, report.dropped), (1, 1, 1));
    assert_eq!(voids, vec![1]);
    assert_eq!(host.row(&pic.fid()).state, "dropped");
    assert!(host.parts().is_empty() && host.store_files().is_empty());
}

#[test]
fn wp0367_repair_case_c5() {
    // a pending row, no final file, a matching part: placed by hard link, then as C6
    let host = Host::new("c5");
    let pic = Pic::new(jpeg(15), &link(1));
    let crashed = catch_unwind(AssertUnwindSafe(|| fetched::place(&host, &pic.input(), &|s| assert!(s != LineSaved, "crash"))));
    assert!(crashed.is_err());
    assert!(host.store_files().is_empty());
    let (report, _) = host.repair();
    assert_eq!((report.placed, report.stored), (1, 1));
    assert_eq!(host.store_files().len(), 1);
    // the part gone: the S4 line voided, the row dropped
    let host = Host::new("c5_gone");
    assert!(catch_unwind(AssertUnwindSafe(|| fetched::place(&host, &pic.input(), &|s| assert!(s != LineSaved, "crash")))).is_err());
    capture::remove_part(&host.root, &pic.scrape).unwrap();
    let (report, voids) = host.repair();
    assert_eq!((report.dropped, report.voided, voids), (1, 1, vec![1]));
    assert_eq!(host.row(&pic.fid()).state, "dropped");
    assert!(host.store_files().is_empty());
}

#[test]
fn wp0367_repair_case_c6() {
    let host = Host::new("c6");
    let pic = Pic::new(jpeg(16), &link(1));
    assert!(matches!(fetched::place(&host, &pic.input(), &|_| {}).unwrap(), Captured::Placed { .. }));
    let (report, _) = host.repair();
    assert_eq!((report.stored, report.parts_removed, report.registered), (1, 1, 0));
    assert_eq!(host.row(&pic.fid()).reason.as_deref(), Some("stored, not registered"));
    assert_eq!(host.store_files().len(), 1);
}

#[test]
fn wp0367_repair_case_c7() {
    let host = Host::new("c7");
    let pic = Pic::new(jpeg(17), &link(1));
    let other = Pic::new(jpeg(17), &link(2));
    // a stored row of the same scrape id (an earlier refused registration)
    let Captured::Placed { save_id, .. } = fetched::place(&host, &other.input(), &|_| {}).unwrap() else { panic!() };
    fetched::refused(&host, &other.input(), &save_id, "the engine refused", false).unwrap();
    assert!(matches!(fetched::place(&host, &pic.input(), &|_| {}).unwrap(), Captured::Placed { .. }));
    let item = host.engine_commit(&pic, "jpg");
    let (report, _) = host.repair();
    assert_eq!((report.registered, report.parts_removed), (1, 1));
    for fid in [pic.fid(), other.fid()] {
        let row = host.row(&fid);
        assert_eq!((row.state.as_str(), row.item_id.as_deref()), ("registered", Some(item.as_str())), "every stored row of the scrape id");
    }
    assert_eq!(host.sb_hash(&item).as_deref(), Some(pic.scrape.as_str()));
    assert_eq!(host.kinds().iter().filter(|k| **k == EntryKind::ItemHash).count(), 1);
}

#[test]
fn wp0367_repair_case_c8() {
    let host = Host::new("c8");
    let pic = Pic::new(jpeg(18), &link(1));
    assert!(catch_unwind(AssertUnwindSafe(|| fetched::place(&host, &pic.input(), &|s| assert!(s != LineSaved, "crash")))).is_err());
    let target = store_path(&host.root, &pic.scrape, "jpg");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, b"another picture").unwrap();
    let rows = host.rows();
    for _ in 0..2 {
        let (report, voids) = host.repair();
        assert_eq!((report.conflicts, report.parts_removed, voids.len(), report.finished), (1, 0, 0, true));
    }
    assert_eq!(fs::read(&target).unwrap(), b"another picture", "a damaged store is never overwritten");
    assert_eq!((host.rows(), host.parts()), (rows, vec![pic.scrape.clone()]));
    assert!(host.traces.lock().unwrap().iter().any(|t| t["level"] == "warn" && t["case"] == "C8"));
}

#[test]
fn wp0367_repair_case_c9() {
    // a matching part, no final file, nothing names it: removed (fetched again)
    let host = Host::new("c9");
    let pic = Pic::new(jpeg(19), &link(1));
    capture::write_part(&host.root, &pic.scrape, &pic.bytes, &|| {}).unwrap();
    let (report, _) = host.repair();
    assert_eq!((report.parts_removed, report.replaced_lost_names), (1, 0));
    assert!(host.parts().is_empty() && host.store_files().is_empty());
    // a library item at the computed store media path names it: placed again, then removed
    let host = Host::new("c9_item");
    capture::write_part(&host.root, &pic.scrape, &pic.bytes, &|| {}).unwrap();
    host.item("00000000-0000-4000-8000-000000000099", &store_media_path(&host.root, &pic.scrape, "jpg").unwrap(), "available", None);
    let (report, _) = host.repair();
    assert_eq!((report.replaced_lost_names, report.parts_removed), (1, 1));
    assert_eq!(host.store_files(), [format!("{}/{}.jpg", &pic.scrape[..3], pic.scrape)]);
    assert!(host.parts().is_empty());
}

#[test]
fn wp0367_repair_lost_name_replaced() {
    // power loss after the link: a registered row, a matching part, the final name lost
    let host = Host::new("lost_name");
    let pic = Pic::new(jpeg(20), &link(1));
    let Captured::Placed { save_id, .. } = fetched::place(&host, &pic.input(), &|_| {}).unwrap() else { panic!() };
    let item = host.engine_commit(&pic, "jpg");
    assert!(catch_unwind(AssertUnwindSafe(|| fetched::settle(&host, &pic.input(), &save_id, &item, &|s| assert!(s != RowsSaved, "crash")))).is_err());
    fs::remove_file(store_path(&host.root, &pic.scrape, "jpg")).unwrap();
    let (report, _) = host.repair();
    assert_eq!((report.replaced_lost_names, report.parts_removed), (1, 1));
    assert_eq!(fs::read(store_path(&host.root, &pic.scrape, "jpg")).unwrap(), pic.bytes, "the picture is not lost");
    assert!(host.parts().is_empty());
}

#[test]
fn wp0367_c9_ignores_sb_item_hash_alone() {
    // recheck N5: a matching part whose scrape id only an sb_item hash of a "Linked" item (a library
    // file outside the store) names: removed, not placed
    let host = Host::new("c9_hash");
    let pic = Pic::new(jpeg(21), &link(1));
    capture::write_part(&host.root, &pic.scrape, &pic.bytes, &|| {}).unwrap();
    host.item("00000000-0000-4000-8000-000000000021", "D:/library/elsewhere.jpg", "available", Some(&pic.scrape));
    let (report, _) = host.repair();
    assert_eq!((report.parts_removed, report.replaced_lost_names), (1, 0));
    assert!(host.store_files().is_empty(), "no unreferenced store file");
}

#[test]
fn wp0367_c9_ignores_second_find_row_alone() {
    // lead ruling R5: a second_find row names an item that may live outside the store; with no
    // capture row and no library item at the store path, the matching part is removed, not placed
    let host = Host::new("c9_second");
    let pic = Pic::new(jpeg(22), &link(2));
    let item = "00000000-0000-4000-8000-000000000022";
    host.item(item, "D:/library/elsewhere.jpg", "available", Some(&pic.scrape));
    assert_eq!(fetched::place(&host, &pic.input(), &|_| {}).unwrap(), Captured::SecondFind { item_id: item.into() });
    assert_eq!(host.row(&pic.fid()).state, "second_find");
    capture::write_part(&host.root, &pic.scrape, &pic.bytes, &|| {}).unwrap();
    let (report, _) = host.repair();
    assert_eq!((report.parts_removed, report.replaced_lost_names), (1, 0));
    assert!(host.store_files().is_empty() && host.parts().is_empty(), "no unreferenced store file");
}

#[test]
fn wp0367_repair_is_idempotent() {
    let host = Host::new("idempotent");
    let pics: Vec<Pic> = (0..6).map(|i| Pic::new(jpeg(30 + i), &link(30 + i))).collect();
    capture_all(&host, &pics[0]);
    capture::write_part(&host.root, &pics[0].scrape, &pics[0].bytes, &|| {}).unwrap(); // C2
    host.fail_saves.lock().unwrap().insert(3);
    fetched::place(&host, &pics[1].input(), &|_| {}).unwrap(); // C4
    fetched::place(&host, &pics[2].input(), &|_| {}).unwrap(); // C6
    let Captured::Placed { .. } = fetched::place(&host, &pics[3].input(), &|_| {}).unwrap() else { panic!() };
    host.engine_commit(&pics[3], "jpg"); // C7
    capture::write_part(&host.root, &pics[4].scrape, &pics[4].bytes, &|| {}).unwrap(); // C9
    fs::write(part_path(&host.root, &pics[5].scrape), b"torn").unwrap(); // C1
    let (first, _) = host.repair();
    assert!(first.finished && first.stored == 2 && first.registered == 1, "{first:?}");
    let state = (host.rows(), host.port.table("sb_item"), host.store_files(), host.parts(), host.kinds());
    let (second, voids) = host.repair();
    assert_eq!(second, FetchRepairReport { finished: true, elapsed_ms: second.elapsed_ms, ..FetchRepairReport::default() }, "nothing to do the second time");
    assert!(voids.is_empty());
    assert_eq!((host.rows(), host.port.table("sb_item"), host.store_files(), host.parts(), host.kinds()), state);
}

#[test]
fn wp0367_repair_budget_check() {
    let host = Host::new("budget");
    let pic = Pic::new(jpeg(40), &link(1));
    fetched::place(&host, &pic.input(), &|_| {}).unwrap();
    let (report, voids) = host.repair_until(Instant::now());
    assert_eq!((report.finished, report.pending_left, report.stored, voids.len()), (false, 1, 0, 0), "{report:?}");
    assert_eq!(host.parts(), vec![pic.scrape.clone()], "nothing done past the budget");
    // 101 ms covers a small part: the case runs
    let (report, _) = host.repair_until(Instant::now() + Duration::from_millis(400));
    assert_eq!((report.finished, report.stored), (true, 1));
    // the budget is per case: hashing 400 MiB needs about 4 s, more than 2,000 ms
    assert_eq!((fetched_repair::HASH_BYTES_PER_SEC, fetched_repair::CASE_MARGIN_MS), (100 * 1024 * 1024, 100));
}

#[test]
fn wp0367_repair_reads_only_its_inputs() {
    let host = Host::new("reads");
    let pic = Pic::new(jpeg(41), &link(1));
    fetched::place(&host, &pic.input(), &|_| {}).unwrap();
    host.port.reads.lock().unwrap().clear();
    host.repair();
    let reads = host.port.reads.lock().unwrap().clone();
    assert!(reads.iter().all(|sql| [ROWS_SQL, SCRAPE_ROWS_SQL, PENDING_SQL, PATH_SQL, READ_ITEMS_SQL].contains(&sql.as_str())), "{reads:?}");
    assert_eq!(reads.iter().filter(|s| s.as_str() == PENDING_SQL).count(), 1, "one read of at most 65 pending rows");
    assert_eq!(fetched_repair::PENDING_PER_START, 64);
}

// ---------------------------------------------------------------------------------------------
// Every crash point of interface.capture.crash_points, then the startup repair (and the rerun)

#[test]
fn wp0367_crash_points_recover() {
    let crash = |step: CaptureStep| move |s: CaptureStep| assert!(s != step, "crash at {step:?}");
    for point in [PartHalfWritten, PartWritten, LineSaved, Placed, EngineRefused, EngineCommitted, RowsSaved] {
        let host = Host::new("crash");
        let pic = Pic::new(jpeg(50), &link(1));
        let item = match point {
            EngineRefused => {
                fetched::place(&host, &pic.input(), &|_| {}).unwrap();
                None
            }
            EngineCommitted => {
                fetched::place(&host, &pic.input(), &|_| {}).unwrap();
                Some(host.engine_commit(&pic, "jpg"))
            }
            RowsSaved => {
                let Captured::Placed { save_id, .. } = fetched::place(&host, &pic.input(), &|_| {}).unwrap() else { panic!() };
                let item = host.engine_commit(&pic, "jpg");
                assert!(catch_unwind(AssertUnwindSafe(|| fetched::settle(&host, &pic.input(), &save_id, &item, &crash(point)))).is_err());
                Some(item)
            }
            _ => {
                assert!(catch_unwind(AssertUnwindSafe(|| fetched::place(&host, &pic.input(), &crash(point)))).is_err());
                None
            }
        };
        let (report, _) = host.repair();
        assert!(report.finished, "{point:?}: {report:?}");
        assert!(host.parts().is_empty(), "{point:?}: no part left");
        let rows = host.rows();
        let row = rows.get(&pic.fid());
        match point {
            PartHalfWritten | PartWritten => {
                assert!(row.is_none() && host.store_files().is_empty(), "{point:?}: fetched again");
                assert_eq!(report.parts_removed, 1);
            }
            LineSaved | Placed | EngineRefused => {
                assert_eq!(row.unwrap().state, "stored", "{point:?}: stored, not registered");
                assert_eq!(host.store_files().len(), 1);
            }
            EngineCommitted | RowsSaved => {
                assert_eq!((row.unwrap().state.as_str(), row.unwrap().item_id.as_deref()), ("registered", item.as_deref()), "{point:?}");
                assert_eq!(host.store_files().len(), 1);
            }
            _ => unreachable!(),
        }
        if point == EngineRefused {
            // never retried: the row stays stored
            continue;
        }
        // the job's retry (or the next run) fetches the same link: nothing new is placed
        let steps = Steps::default();
        match fetched::place(&host, &pic.input(), &steps.see()).unwrap() {
            Captured::Placed { save_id, .. } => {
                let item = host.engine_commit(&pic, "jpg");
                fetched::settle(&host, &pic.input(), &save_id, &item, &|_| {}).unwrap();
                assert_eq!(host.row(&pic.fid()).state, "registered", "{point:?}");
            }
            Captured::SecondFind { item_id } => assert_eq!(Some(item_id), item, "{point:?}"),
            other => panic!("{point:?}: {other:?}"),
        }
        assert_eq!(host.store_files().len(), 1, "{point:?}: one file");
        assert!(host.parts().is_empty());
    }
    // SecondFindSaved: the line and row saved, the part present, the final Equal: C2 removes it
    let host = Host::new("crash_second");
    let (a, b) = (Pic::new(jpeg(51), &link(1)), Pic::new(jpeg(51), &link(2)));
    capture_all(&host, &a);
    assert!(catch_unwind(AssertUnwindSafe(|| fetched::place(&host, &b.input(), &crash(SecondFindSaved)))).is_err());
    assert_eq!(host.parts(), vec![b.scrape.clone()]);
    let (report, _) = host.repair();
    assert_eq!((report.parts_removed, host.row(&b.fid()).state.as_str()), (1, "second_find"));
}

// ---------------------------------------------------------------------------------------------
// The statements on the pinned SurrealDB server

#[test]
fn wp0367_fetched_sql_on_pinned_server() {
    let host = Host::with_port("pinned", store::Store::start());
    host.port.define(FETCH_SCHEMA).unwrap();
    let pic = Pic::new(jpeg(60), "http://127.0.0.1:9/a:b");
    let Captured::Placed { save_id, .. } = fetched::place(&host, &pic.input(), &|_| {}).unwrap() else { panic!("placed") };
    let read = |fid: &str| -> FetchedRow { voxvulgi_kernel::store_ext::read_at::<Vec<FetchedRow>>(&host.port, ROWS_SQL, json!({"ids": [fid]}), 0).unwrap().remove(0) };
    let row = read(&pic.fid());
    assert_eq!((row.state.as_str(), row.job_id.as_str(), row.source_id.as_str(), row.page_link.as_str(), row.picture_link.as_str()), ("pending", JOB, SOURCE_ID, PAGE, pic.link.as_str()));
    // the engine's item at the exact canonical media path, keyed by its uuid
    let item = "00000000-0000-4000-8000-000000000600";
    host.port.lib(item, 5, &store_media_path(&host.root, &pic.scrape, "jpg").unwrap(), true);
    fetched::settle(&host, &pic.input(), &save_id, item, &|_| {}).unwrap();
    let row = read(&pic.fid());
    assert_eq!((row.state.as_str(), row.item_id.as_deref()), ("registered", Some(item)));
    // the known check finds it: a second link is a second find of that item
    let b = Pic::new(jpeg(60), "http://127.0.0.1:9/b.jpg");
    assert_eq!(fetched::place(&host, &b.input(), &|_| {}).unwrap(), Captured::SecondFind { item_id: item.into() });
    let scrape_rows: Vec<FetchedRow> = voxvulgi_kernel::store_ext::read_at(&host.port, SCRAPE_ROWS_SQL, json!({"ids": [pic.scrape]}), 0).unwrap();
    assert_eq!(scrape_rows.len(), 2);
    // a refused registration keeps its reason as text; the repair stores and registers by path
    let c = Pic::new(jpeg(61), "http://127.0.0.1:9/c.jpg");
    let Captured::Placed { save_id, .. } = fetched::place(&host, &c.input(), &|_| {}).unwrap() else { panic!() };
    fetched::refused(&host, &c.input(), &save_id, "2026-08-15T08:46:44Z", false).unwrap();
    assert_eq!(read(&c.fid()).reason.as_deref(), Some("2026-08-15T08:46:44Z"));
    let d = Pic::new(jpeg(62), "http://127.0.0.1:9/d.jpg");
    fetched::place(&host, &d.input(), &|_| {}).unwrap();
    let pending = fetched::pending_rows(&host.port, 10).unwrap();
    assert_eq!(pending.iter().map(|r| r.fetch_id.clone()).collect::<Vec<_>>(), [d.fid()]);
    host.port.lib("00000000-0000-4000-8000-000000000601", 5, &store_media_path(&host.root, &d.scrape, "jpg").unwrap(), true);
    let (report, _) = host.repair();
    assert_eq!((report.registered, report.finished), (1, true), "{report:?}");
    assert_eq!(read(&d.fid()).item_id.as_deref(), Some("00000000-0000-4000-8000-000000000601"));
}
