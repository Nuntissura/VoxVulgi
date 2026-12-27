//! Test fakes for voxvulgi_adopt (WP-0365 MT-02): a recording JobFs over the real files, an
//! in-memory store port answering exactly the statements the crate sends, a fake AdoptHost with
//! register-by-hash and the save sequence, and a J1-shaped job written under the cargo target
//! folder. Folders are new per test and left in place (tests delete nothing).

#![allow(dead_code)]

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use voxvulgi_adopt::fs::{FileEntry, JobFs, RealFs};
use voxvulgi_adopt::plans::ADOPT_COMMIT_SQL;
use voxvulgi_adopt::run::{AdoptHost, RegisterAdopt, RegisterAnswer, SaveResult};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome};
use voxvulgi_kernel::{CancelFlag, EntryDraft, EntryKind, SbError, StoreError, StorePort};

pub fn fresh(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0365_adopt_{name}_{}_{nanos}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

// ---------------------------------------------------------------------------------------------
// Recording JobFs

/// The real file system, recording every listed folder and every opened file.
#[derive(Default)]
pub struct RecordingFs {
    pub listed: Mutex<Vec<PathBuf>>,
    pub opened: Mutex<Vec<PathBuf>>,
}

impl JobFs for RecordingFs {
    fn list_files(&self, dir: &Path) -> io::Result<(Vec<FileEntry>, usize)> {
        self.listed.lock().unwrap().push(dir.to_path_buf());
        RealFs.list_files(dir)
    }
    fn open(&self, path: &Path) -> io::Result<Box<dyn Read>> {
        self.opened.lock().unwrap().push(path.to_path_buf());
        RealFs.open(path)
    }
    fn list_dirs(&self, dir: &Path) -> io::Result<Vec<String>> {
        self.listed.lock().unwrap().push(dir.to_path_buf());
        RealFs.list_dirs(dir)
    }
}

// ---------------------------------------------------------------------------------------------
// In-memory store port

type Tables = BTreeMap<String, BTreeMap<String, Value>>;

#[derive(Default)]
pub struct FakePort {
    pub tables: Mutex<Tables>,
    pub reads: AtomicUsize,
    pub commits: AtomicUsize,
    /// The next commit fails (as a store that answered too slowly) without applying.
    pub fail_next_commit: AtomicBool,
}

fn merge(into: &mut Value, from: &Value) {
    match (into, from) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                match a.get_mut(k) {
                    Some(slot) if slot.is_object() && v.is_object() => merge(slot, v),
                    _ => {
                        a.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (slot, v) => *slot = v.clone(),
    }
}

fn texts(params: &Value, name: &str) -> Vec<String> {
    params[name].as_array().cloned().unwrap_or_default().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
}

fn ordered_walk(rows: Vec<Value>) -> Vec<Value> {
    let mut rows = rows;
    rows.sort_by(|a, b| {
        let key = |r: &Value| (r["claim_day"].as_u64().unwrap_or(0), r["item_id"].as_str().unwrap_or_default().to_owned());
        key(b).cmp(&key(a))
    });
    rows.truncate(400);
    rows
}

impl FakePort {
    pub fn table(&self, name: &str) -> BTreeMap<String, Value> {
        self.tables.lock().unwrap().get(name).cloned().unwrap_or_default()
    }

    pub fn put(&self, table: &str, key: &str, row: Value) {
        self.tables.lock().unwrap().entry(table.into()).or_default().insert(key.into(), row);
    }

    fn rows_by_key(&self, table: &str, keys: &[String], field: &str) -> Value {
        let t = self.table(table);
        json!(keys.iter().filter_map(|k| t.get(k)).filter(|r| !r[field].is_null()).cloned().collect::<Vec<_>>())
    }

    fn walk(&self, statement: &str, params: &Value) -> Value {
        let rows: Vec<Value> = self.table("sb_capture").into_values().filter(|r| {
            let day = r["claim_day"].as_u64().unwrap_or(0);
            let item = r["item_id"].as_str().unwrap_or_default();
            r["batch_id"] == params["b"]
                && (!statement.contains("lane = $l") || r["lane"] == params["l"])
                && (!statement.contains("claim_day = $d") || json!(day) == params["d"])
                && (!statement.contains("claim_day = $cd") || json!(day) == params["cd"])
                && (!statement.contains("claim_day < $cd") || day < params["cd"].as_u64().unwrap_or(0))
                && (!statement.contains("item_id < $id") || item < params["id"].as_str().unwrap_or_default())
        }).collect();
        json!(ordered_walk(rows))
    }
}

impl StorePort for FakePort {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if sql.contains("WHERE hash IN $hashes") {
            let hashes = texts(&params, "hashes");
            let items = self.table("sb_item");
            let library = self.table("library_item");
            let rows: Vec<Value> = items.values().filter(|r| r["hash"].as_str().is_some_and(|h| hashes.iter().any(|x| x == h))).cloned().collect();
            let present: Vec<Value> = rows.iter().filter_map(|r| library.get(r["item_id"].as_str()?)).map(|l| l["vv_id"].clone()).collect();
            return Ok(vec![json!(rows), Value::Null, json!(present)]);
        }
        if sql.contains("type::record('sb_capture', $i)") {
            return Ok(vec![self.rows_by_key("sb_capture", &texts(&params, "ids"), "capture_id")]);
        }
        if sql.contains("type::record('sb_adopt_batch', $i)") {
            return Ok(vec![self.rows_by_key("sb_adopt_batch", &texts(&params, "ids"), "batch_id")]);
        }
        if sql.contains("FROM sb_adopt_batch WHERE batch_id != NONE") {
            let mut rows: Vec<Value> = self.table("sb_adopt_batch").into_values().collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r["started_at_ms"].as_i64().unwrap_or(0)));
            return Ok(vec![json!(rows)]);
        }
        if sql.contains("WHERE scrape_id IN $ids AND batch_id = $batch") {
            let ids = texts(&params, "ids");
            let n = self.table("sb_capture").values().filter(|r| r["batch_id"] == params["batch"] && r["scrape_id"].as_str().is_some_and(|s| ids.iter().any(|i| i == s))).count();
            return Ok(vec![if n == 0 { json!([]) } else { json!([{"count": n}]) }]);
        }
        if sql.contains("FROM $item_ids.map(|$i| type::record('sb_item', $i))") {
            return Ok(vec![self.rows_by_key("sb_item", &texts(&params, "item_ids"), "item_id")]);
        }
        if sql.contains("SELECT item_id, hidden_everywhere, removed FROM $ids") {
            let ids = texts(&params, "ids");
            let mut out = vec![self.rows_by_key("sb_item", &ids, "item_id")];
            if sql.contains("FROM sb_placement WHERE item_id IN $ids") {
                let placed: Vec<Value> = self.table("sb_placement").into_values()
                    .filter(|r| r["item_id"].as_str().is_some_and(|i| ids.iter().any(|x| x == i)) && matches!(r["state"].as_str(), Some("confirmed" | "by_date"))).collect();
                out.push(json!(placed));
            }
            return Ok(out);
        }
        if sql.contains("type::record('sb_event', $k)) WHERE state = 'active'") {
            let events = self.table("sb_event");
            let active: Vec<Value> = texts(&params, "keys").iter().filter(|k| events.get(k.as_str()).is_some_and(|e| e["state"] == "active")).map(|k| json!(k)).collect();
            return Ok(vec![json!(active)]);
        }
        if sql.contains("type::record('sb_source', $k)") {
            return Ok(vec![self.rows_by_key("sb_source", &texts(&params, "keys"), "source_key")]);
        }
        if sql.contains("type::record('sb_subject', $k)") {
            return Ok(vec![self.rows_by_key("sb_subject", &texts(&params, "keys"), "subject_id")]);
        }
        if sql.contains("GROUP BY lane, how") {
            let mut groups: BTreeMap<(String, String), u64> = BTreeMap::new();
            for r in self.table("sb_capture").values().filter(|r| r["batch_id"] == params["b"]) {
                *groups.entry((r["lane"].as_str().unwrap_or_default().into(), r["how"].as_str().unwrap_or_default().into())).or_default() += 1;
            }
            return Ok(vec![json!(groups.into_iter().map(|((lane, how), n)| json!({"lane": lane, "how": how, "n": n})).collect::<Vec<_>>())]);
        }
        if sql.starts_with("SELECT item_id, scrape_id, claim_day, claim_day_basis, lane FROM sb_capture") {
            return Ok(sql.lines().map(|statement| self.walk(statement, &params)).collect());
        }
        if sql.starts_with("SELECT item_id, claim_day, lane FROM sb_capture WHERE batch_id = $b") {
            let by_lane = sql.contains("lane = $l");
            let rows: Vec<Value> = self.table("sb_capture").into_values().filter(|r| r["batch_id"] == params["b"] && (!by_lane || r["lane"] == params["l"])).collect();
            return Ok(vec![json!(rows)]);
        }
        if sql.contains("FROM sb_capture WHERE item_id = $item_id") {
            let rows: Vec<Value> = self.table("sb_capture").into_values().filter(|r| r["item_id"] == params["item_id"]).take(4).collect();
            return Ok(vec![json!(rows)]);
        }
        panic!("the fake store does not know this statement: {sql}");
    }

    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.commits.fetch_add(1, Ordering::SeqCst);
        assert_eq!(sql, ADOPT_COMMIT_SQL, "every bring-in commit uses the combined commit");
        if self.fail_next_commit.swap(false, Ordering::SeqCst) {
            return Err(StoreError::Slow("storage is slow".into()));
        }
        let rows = params["rows"].as_array().cloned().unwrap_or_default();
        let mut tables = self.tables.lock().unwrap();
        let current: Vec<u64> = rows.iter().map(|r| {
            tables.get(r["table"].as_str().unwrap()).and_then(|t| t.get(r["key"].as_str().unwrap())).and_then(|row| row["rev"].as_u64()).unwrap_or(0)
        }).collect();
        if current.iter().zip(&rows).all(|(c, r)| Some(*c) == r["expected_rev"].as_u64()) {
            for r in &rows {
                let table = tables.entry(r["table"].as_str().unwrap().into()).or_default();
                let row = table.entry(r["key"].as_str().unwrap().into()).or_insert_with(|| json!({}));
                merge(row, &r["fields"]);
                merge(row, &Value::Object(voxvulgi_kernel::text::unguarded(&r["text"])));
                if r["table"] == "sb_adopt_batch" && r["text"].is_object() {
                    for field in ["label", "root_display", "store_root"] {
                        let text = r["text"][field].as_str().unwrap();
                        assert!(text.starts_with('~'), "free text goes through the ~ guard");
                        row[field] = json!(&text[1..]);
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
// Fake host

pub struct FakeHost {
    pub port: FakePort,
    pub data_root: PathBuf,
    pub app_data: PathBuf,
    pub same_volume: bool,
    pub free: Mutex<Option<u64>>,
    pub journal: Mutex<Vec<EntryDraft>>,
    pub traces: Mutex<Vec<Value>>,
    pub now: AtomicU64,
    pub registers: AtomicUsize,
    pub next_item: AtomicU64,
    /// Called at every register (tests cancel a run from here).
    pub on_register: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// The saves with these numbers (1 = the first save of the host) append their lines and then
    /// fail their commit.
    pub fail_saves: Mutex<std::collections::BTreeSet<usize>>,
    /// Saves planned so far (applied or not).
    pub saves: AtomicUsize,
    /// Each applied save's lines in order: (kind, the scrape id an `item.hash` line writes or a
    /// `capture.def` line names, else empty).
    pub applied: Mutex<Vec<Vec<(EntryKind, String)>>>,
}

impl FakeHost {
    pub fn new(root: &Path) -> FakeHost {
        let data_root = root.join("profile").join("sourcebook_data");
        let app_data = root.join("profile");
        fs::create_dir_all(&data_root).unwrap();
        FakeHost {
            port: FakePort::default(), data_root, app_data, same_volume: true, free: Mutex::new(Some(u64::MAX / 2)), journal: Mutex::default(),
            traces: Mutex::default(), now: AtomicU64::new(1_796_000_000_000), registers: AtomicUsize::new(0), next_item: AtomicU64::new(1),
            on_register: Mutex::new(None), fail_saves: Mutex::default(), saves: AtomicUsize::new(0), applied: Mutex::default(),
        }
    }

    pub fn lines_of(&self, kind: EntryKind) -> usize {
        self.journal.lock().unwrap().iter().filter(|e| e.kind == kind).count()
    }

    pub fn line_count(&self) -> usize {
        self.journal.lock().unwrap().len()
    }

    /// Every file of the store as `<3 hex>/<name>`.
    pub fn store_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        for folder in fs::read_dir(&self.data_root).unwrap().flatten() {
            for file in fs::read_dir(folder.path()).unwrap().flatten() {
                out.push(format!("{}/{}", folder.file_name().to_string_lossy(), file.file_name().to_string_lossy()));
            }
        }
        out.sort();
        out
    }
}

impl AdoptHost for FakeHost {
    fn port(&self) -> &dyn StorePort {
        &self.port
    }
    fn data_root(&self) -> PathBuf {
        self.data_root.clone()
    }
    fn app_data(&self) -> PathBuf {
        self.app_data.clone()
    }
    fn register(&self, file: &RegisterAdopt) -> Result<RegisterAnswer, SbError> {
        self.registers.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = self.on_register.lock().unwrap().as_ref() {
            hook();
        }
        assert!(file.path.is_file(), "registered at its store name");
        assert_eq!(fs::metadata(&file.path).unwrap().len(), file.size);
        let items = self.port.table("sb_item");
        let library = self.port.table("library_item");
        if let Some(known) = items.values().find(|r| r["hash"] == json!(file.scrape_id) && library.contains_key(r["item_id"].as_str().unwrap())) {
            return Ok(RegisterAnswer::Known(known["item_id"].as_str().unwrap().to_owned()));
        }
        let path = file.path.to_string_lossy().into_owned();
        let answer = match library.values().find(|r| r["media_path"] == json!(path)) {
            Some(row) => RegisterAnswer::Linked(row["vv_id"].as_str().unwrap().to_owned()),
            None => {
                let id = format!("00000000-0000-4000-8000-{:012x}", self.next_item.fetch_add(1, Ordering::SeqCst));
                let title = file.path.file_stem().unwrap().to_string_lossy().into_owned();
                self.port.put("library_item", &id, json!({"vv_id": id, "media_path": path, "title": title, "created_at_ms": self.now.load(Ordering::SeqCst)}));
                RegisterAnswer::Registered(id)
            }
        };
        // VV-0365-TD-050: the bring-in's register writes no item.hash; the run does, once per chunk
        Ok(answer)
    }
    fn save(&self, _command: &str, _op_id: &str, _items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        for _ in 0..4 {
            let plan = match plan()? {
                PlanOutcome::Planned(plan) => plan,
                _ => return Ok(SaveResult::default()),
            };
            let first = self.journal.lock().unwrap().len() as u64 + 1;
            self.journal.lock().unwrap().extend(plan.entries.iter().cloned());
            let seqs: Vec<u64> = (first..first + plan.entries.len() as u64).collect();
            let number = self.saves.fetch_add(1, Ordering::SeqCst) + 1;
            if self.fail_saves.lock().unwrap().contains(&number) {
                self.port.fail_next_commit.store(true, Ordering::SeqCst);
            }
            let results = self.port.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            match commit_outcome(&plan, &results)? {
                CommitOutcome::Applied => {
                    let picture = |e: &EntryDraft| match e.kind {
                        EntryKind::ItemHash => e.after.as_str().unwrap_or_default().to_owned(),
                        EntryKind::CaptureDef => e.key["scrape_id"].as_str().unwrap_or_default().to_owned(),
                        _ => String::new(),
                    };
                    self.applied.lock().unwrap().push(plan.entries.iter().map(|e| (e.kind, picture(e))).collect());
                    return Ok(SaveResult { applied: true, seqs, hold_ms: 3 });
                }
                CommitOutcome::Stale { .. } => continue,
            }
        }
        Err(SbError::new(voxvulgi_kernel::ErrorCode::StoreConflict, "stale four times"))
    }
    fn trace(&self, row: Value) {
        self.traces.lock().unwrap().push(row);
    }
    fn free_bytes(&self, _path: &Path) -> Option<u64> {
        *self.free.lock().unwrap()
    }
    fn same_volume(&self, _a: &Path, _b: &Path) -> bool {
        self.same_volume
    }
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst) as i64
    }
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        let library = self.port.table("library_item");
        Ok(ids.iter().filter_map(|id| library.get(id)).map(|r| ItemIdentity {
            item_id: r["vv_id"].as_str().unwrap().into(), media_path: r["media_path"].as_str().map(str::to_owned), service: None, media_id: None, hash: None,
            created_at_ms: r["created_at_ms"].as_i64().unwrap_or(0),
        }).collect())
    }
}

// ---------------------------------------------------------------------------------------------
// The J1-shaped job

pub struct Job {
    pub root: PathBuf,
    pub task: PathBuf,
    /// name -> bytes of every picture written into a folder
    pub bytes: BTreeMap<String, Vec<u8>>,
}

/// JPEG bytes made distinct by a comment segment holding `n`.
pub fn jpeg(n: u32) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xFE, 0x00, 0x0A];
    b.extend_from_slice(format!("c{n:07}").as_bytes());
    b.extend((0..2_000u32).map(|i| (i.wrapping_mul(n + 7) % 251) as u8));
    b.extend_from_slice(&[0xFF, 0xD9]);
    b
}

pub fn png(n: u32) -> Vec<u8> {
    let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    b.extend((0..1_500u32).map(|i| (i.wrapping_mul(n + 3) % 241) as u8));
    b
}

pub const KEPT: &str = "intake/accepted";
pub const REJECTS: &str = "intake/accepted/operator_rejects";
pub const SMALL: &str = "intake/supplemental_sub1080_unique_images";

/// The J1 shape in small: 8 kept, 3 rejects (r01 holds the bytes of k08), 3 small (one png), a
/// file no list names, a 0-byte file, a text file named .jpg, .gitkeep files, a deeper folder,
/// cookie decoys, a media_events list, two quarantine folders; media_items rows for every kept and
/// reject picture (k07's sha256 wrong, k02's hash named by a second row, two rows naming missing
/// files, an unreadable line), sub1080 rows for the small pictures, and a roster of 3 accounts.
pub fn j1(name: &str, task_name: &str) -> Job {
    let root = fresh(name);
    let task = root.join(task_name);
    for dir in [KEPT, REJECTS, SMALL, "logs", "assistant_workspace/notes", "intake/accepted/deeper", "intake/supplemental_sub1080_unique_images/quarantine_a", "intake/supplemental_sub1080_unique_images/quarantine_b"] {
        fs::create_dir_all(task.join(dir)).unwrap();
    }
    let mut bytes = BTreeMap::new();
    let mut write = |dir: &str, file: &str, data: Vec<u8>| {
        fs::write(task.join(dir).join(file), &data).unwrap();
        bytes.insert(file.to_owned(), data);
    };
    for i in 1..=8 {
        write(KEPT, &format!("k{i:02}.jpg"), jpeg(i));
    }
    write(REJECTS, "r01.jpg", jpeg(8));
    write(REJECTS, "r02.jpg", jpeg(102));
    write(REJECTS, "r03.webp.jpg", jpeg(103));
    write(SMALL, "s01.jpg", jpeg(201));
    write(SMALL, "s02.png", png(202));
    write(SMALL, "s03.jpg", jpeg(203));
    write(KEPT, "unlisted.jpg", jpeg(300));
    fs::write(task.join(KEPT).join("zero.jpg"), b"").unwrap();
    fs::write(task.join(KEPT).join("fake.jpg"), b"this is a text file, not a picture").unwrap();
    for dir in [KEPT, REJECTS, SMALL] {
        fs::write(task.join(dir).join(".gitkeep"), b"").unwrap();
    }
    fs::write(task.join("intake/accepted/deeper/z.jpg"), jpeg(400)).unwrap();
    fs::write(task.join("intake/supplemental_sub1080_unique_images/quarantine_a/q.jpg"), jpeg(401)).unwrap();
    fs::write(task.join(KEPT).join("cookie_jar.jpg"), jpeg(402)).unwrap();
    for decoy in ["cookie.json", "x_cookies.txt"] {
        fs::write(task.join(decoy), b"{\"secret\": 1}").unwrap();
        fs::write(task.join("assistant_workspace/notes").join(decoy), b"{\"secret\": 1}").unwrap();
    }
    fs::write(task.join("logs").join(format!("{task_name}.media_events.jsonl")), b"{\"event\": 1}\n").unwrap();
    let h = |name: &str| sha(&bytes[name]);
    let row = |name: &str, dir: &str, sha256: &str, source: Value| json!({
        "item_id": format!("item_{name}"), "canonical_filename": name, "current_path": format!("{task_name}/{dir}/{name}"), "current_lane": "accepted",
        "sha256": sha256, "width": 1080, "height": 1350, "review_status": "approved", "source": source, "correction": "agent prose that is not kept",
    });
    let mut media = vec![
        row("k01.jpg", KEPT, &h("k01.jpg"), json!({"event_date": "2025-09-23", "direct_url": "https://example.invalid/a.jpg", "target_subject": "a:b"})),
        row("k02.jpg", KEPT, &h("k02.jpg"), json!({"event_date_token": "250426"})),
        row("k03.jpg", KEPT, &h("k03.jpg"), json!({"event_label": "Music Core 260404 stage", "accepted_at": "2026-05-24T16:30:21Z"})),
        row("k04.jpg", KEPT, &h("k04.jpg"), json!({"event_id": "evt_20260102_fanmeeting"})),
        row("k05.jpg", KEPT, &h("k05.jpg"), json!({"seed_id": "01_seed_kpopping_260404_music_core_daily_fanmeeting"})),
        row("k06.jpg", KEPT, &h("k06.jpg"), json!({})),
        row("k07.jpg", KEPT, &"0".repeat(64), json!({"event_label": "invalid 261340 day"})),
        row("k08.jpg", KEPT, &h("k08.jpg"), json!({"source_account": "x:@summer"})),
        row("r01.jpg", REJECTS, &h("r01.jpg"), json!({})),
        row("r02.jpg", REJECTS, &h("r02.jpg"), json!({})),
        row("r03.webp.jpg", REJECTS, &h("r03.webp.jpg"), json!({})),
        row("k02_dup.jpg", KEPT, &h("k02.jpg"), json!({})),
        row("missing1.jpg", KEPT, &"1".repeat(64), json!({})),
        row("missing2.jpg", REJECTS, &"2".repeat(64), json!({})),
    ];
    media[5]["original_filename"] = json!("IMG_240115_x.jpg");
    media[0]["accepted_at"] = json!("2026-08-15T08:46:44Z");
    let mut text: String = media.iter().map(|r| format!("{r}\n")).collect();
    text.insert_str(text.find('\n').unwrap() + 1, "{this line does not parse\n");
    fs::write(task.join("logs").join(format!("{task_name}.media_items.jsonl")), text).unwrap();
    let sub: String = [("s01.jpg", "2024-02-29"), ("s02.png", "2004-02-29"), ("s03.jpg", "")].iter().map(|(name, date)| format!("{}\n", json!({
        "sub1080_item_id": format!("sub_{name}"), "canonical_filename": name, "current_path": format!("{task_name}/{SMALL}/{name}"),
        "sha256": h(name), "short_side": 720, "accepted_at": "2026-05-24T16:30:21Z", "quality_checks": {"blur": 0.1},
        "source": {"event_date": date, "event_label": "D:\\x", "source_page_title": "250426"},
    }))).collect();
    fs::write(task.join("logs").join(format!("{task_name}.supplemental_sub1080_unique_images.jsonl")), sub).unwrap();
    let roster = json!({"accounts": [
        {"handle": "Summer_Fansite", "uid": "1001", "type": "fansite"},
        {"handle": "@odd_youth_fan", "uid": "1002", "type": "fansite"},
        {"handle": "2004-02-29", "uid": "1003", "type": "fan-site"},
    ]});
    fs::write(task.join("assistant_workspace/notes").join("summer_fansite_registry.json"), roster.to_string()).unwrap();
    Job { root, task, bytes }
}

/// A job of `kept` kept pictures and two rejects, every one named by a media items row; no
/// supplemental list and no roster (chunking and request counts).
pub fn jn(name: &str, task_name: &str, kept: u32) -> Job {
    let root = fresh(name);
    let task = root.join(task_name);
    for dir in [KEPT, REJECTS, "logs"] {
        fs::create_dir_all(task.join(dir)).unwrap();
    }
    let mut bytes = BTreeMap::new();
    let mut rows = String::new();
    for (dir, file, data) in (1..=kept).map(|i| (KEPT, format!("p{i:04}.jpg"), jpeg(1_000 + i))).chain((1..=2).map(|i| (REJECTS, format!("x{i}.jpg"), jpeg(5_000 + i)))) {
        fs::write(task.join(dir).join(&file), &data).unwrap();
        rows.push_str(&format!("{}\n", json!({"canonical_filename": file, "current_path": format!("{task_name}/{dir}/{file}"), "sha256": sha(&data), "source": {"seed_id": "s_250426"}})));
        bytes.insert(file, data);
    }
    fs::write(task.join("logs").join(format!("{task_name}.media_items.jsonl")), rows).unwrap();
    Job { root, task, bytes }
}

impl FakeHost {
    /// Applied saves so far (the start of a run's window for [`FakeHost::assert_hash_before_capture`]).
    pub fn applied_count(&self) -> usize {
        self.applied.lock().unwrap().len()
    }

    /// The line kinds of each applied save from `from` on.
    pub fn applied_kinds(&self, from: usize) -> Vec<Vec<EntryKind>> {
        self.applied.lock().unwrap()[from..].iter().map(|save| save.iter().map(|(k, _)| *k).collect()).collect()
    }

    /// In the order of applied saves from `from` on, every `capture.def`'s picture has an
    /// `item.hash` line in an earlier applied save of that window (VV-0365-TD-050). Answers the
    /// number of captures checked.
    pub fn assert_hash_before_capture(&self, from: usize) -> usize {
        let applied = self.applied.lock().unwrap();
        let mut hashed = std::collections::BTreeSet::new();
        let mut captures = 0;
        for (n, save) in applied[from..].iter().enumerate() {
            for (kind, picture) in save {
                if *kind == EntryKind::CaptureDef {
                    assert!(hashed.contains(picture), "applied save {n}: capture of {picture} before its item.hash");
                    captures += 1;
                }
            }
            hashed.extend(save.iter().filter(|(k, _)| *k == EntryKind::ItemHash).map(|(_, p)| p.clone()));
        }
        captures
    }
}
