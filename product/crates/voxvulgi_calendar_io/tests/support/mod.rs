//! Test support for voxvulgi_calendar: an in-memory store that understands exactly the statement
//! shapes the calendar (and the readers it calls) send, a host that runs runs inline and keeps the
//! journal drafts, recording job and notes file doors, and fixture folders under the cargo target
//! folder (left in place: tests delete nothing).
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde_json::{json, Map, Value};
use voxvulgi_adopt::{FileEntry, JobFs};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome};
use voxvulgi_calendar_io::vault::VaultFs;
use voxvulgi_calendar::{CalendarHost, Gate, RunCtx, RunWork, SaveResult};
use voxvulgi_kernel::{CancelFlag, EntryDraft, SbError, StoreError, StorePort};

/// Tables of records by key.
#[derive(Default)]
pub struct FakePort {
    pub tables: Mutex<BTreeMap<String, BTreeMap<String, Value>>>,
    pub reads: AtomicU64,
    pub commits: AtomicU64,
    pub statements: Mutex<Vec<String>>,
    /// Reads in flight now, the most at once since last reset, and a pause each read takes (ms).
    pub in_flight: AtomicU64,
    pub peak_in_flight: AtomicU64,
    pub read_pause_ms: AtomicU64,
}

/// Counts one read out of `in_flight` when it ends.
struct InFlight<'a>(&'a AtomicU64);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn cmp(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64().unwrap_or(0.0).partial_cmp(&y.as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal),
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Null, Value::Null) => std::cmp::Ordering::Equal,
        (Value::Null, _) => std::cmp::Ordering::Less,
        (_, Value::Null) => std::cmp::Ordering::Greater,
        _ => a.to_string().cmp(&b.to_string()),
    }
}

impl FakePort {
    pub fn put(&self, table: &str, key: &str, row: Value) {
        self.tables.lock().unwrap().entry(table.into()).or_default().insert(key.into(), row);
    }

    pub fn get(&self, table: &str, key: &str) -> Option<Value> {
        self.tables.lock().unwrap().get(table).and_then(|t| t.get(key)).cloned()
    }

    pub fn rows(&self, table: &str) -> Vec<Value> {
        self.tables.lock().unwrap().get(table).map(|t| t.values().cloned().collect()).unwrap_or_default()
    }

    pub fn count(&self, table: &str) -> usize {
        self.tables.lock().unwrap().get(table).map_or(0, |t| t.len())
    }

    pub fn requests(&self) -> u64 {
        self.reads.load(Ordering::SeqCst) + self.commits.load(Ordering::SeqCst)
    }

    fn select(&self, sql: &str, params: &Value) -> Result<Value, StoreError> {
        let refuse = |why: &str| StoreError::Refused(format!("{why}: {sql}"));
        let body = sql.trim().trim_end_matches(';');
        let from_at = body.find(" FROM ").ok_or_else(|| refuse("no FROM"))?;
        let rest = &body[from_at + 6..];
        let (source, tail) = if rest.starts_with('$') || rest.starts_with("array::concat(") {
            let end = rest.find(" WHERE ").unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        } else {
            let end = rest.find(' ').unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        };
        let tables = self.tables.lock().unwrap();
        let mut rows: Vec<Value> = if source.starts_with('$') || source.starts_with("array::concat(") {
            let param = source.trim_start_matches("array::concat(").trim_start_matches('$');
            let param: String = param.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let table = source.split("type::record('").nth(1).and_then(|t| t.split('\'').next()).ok_or_else(|| refuse("no table"))?;
            let keys: Vec<String> = params[param.as_str()].as_array().cloned().unwrap_or_default().iter().filter_map(|k| k.as_str().map(str::to_owned)).collect();
            let t = tables.get(table);
            keys.iter().filter_map(|k| t.and_then(|t| t.get(k)).cloned()).collect()
        } else {
            tables.get(source).map(|t| t.values().cloned().collect()).unwrap_or_default()
        };
        drop(tables);
        let group_at = tail.find(" GROUP BY ");
        let group = group_at.map(|g| tail[g + 10..].trim().to_owned());
        let tail = &tail[..group_at.unwrap_or(tail.len())];
        let (where_part, order_part, limit) = {
            let order_at = tail.find(" ORDER BY ");
            let limit_at = tail.find(" LIMIT ");
            let where_end = order_at.or(limit_at).unwrap_or(tail.len());
            let where_part = tail[..where_end].trim().strip_prefix("WHERE ").unwrap_or("").to_owned();
            let order = order_at.map(|o| tail[o + 10..limit_at.unwrap_or(tail.len())].to_owned());
            let limit = limit_at.and_then(|l| tail[l + 7..].trim().parse::<usize>().ok());
            (where_part, order, limit)
        };
        for cond in where_part.split(" AND ").map(str::trim).filter(|c| !c.is_empty()) {
            let parts: Vec<&str> = cond.splitn(3, ' ').collect();
            let (field, op, operand) = (parts[0], parts.get(1).copied().unwrap_or(""), parts.get(2).copied().unwrap_or(""));
            let wanted = if operand == "NONE" {
                Value::Null
            } else if let Some(p) = operand.strip_prefix('$') {
                params[p].clone()
            } else if operand.starts_with('\'') {
                json!(operand.trim_matches('\''))
            } else if operand.starts_with('[') {
                serde_json::from_str(&operand.replace('\'', "\"")).map_err(|_| refuse("operand"))?
            } else {
                serde_json::from_str(operand).map_err(|_| refuse("operand"))?
            };
            rows.retain(|r| {
                let v = r.get(field).cloned().unwrap_or(Value::Null);
                match op {
                    "=" => v == wanted,
                    "!=" => if operand == "NONE" { !v.is_null() } else { v != wanted },
                    "IN" => wanted.as_array().is_some_and(|a| a.contains(&v)),
                    ">" => !v.is_null() && cmp(&v, &wanted).is_gt(),
                    "<" => !v.is_null() && cmp(&v, &wanted).is_lt(),
                    ">=" => !v.is_null() && cmp(&v, &wanted).is_ge(),
                    "<=" => !v.is_null() && cmp(&v, &wanted).is_le(),
                    _ => false,
                }
            });
        }
        if let Some(order) = order_part {
            let keys: Vec<(String, bool)> = order.split(',').map(|p| {
                let mut w = p.split_whitespace();
                (w.next().unwrap_or_default().to_owned(), w.next() == Some("DESC"))
            }).collect();
            rows.sort_by(|a, b| {
                for (k, desc) in &keys {
                    let o = cmp(&a[k.as_str()], &b[k.as_str()]);
                    let o = if *desc { o.reverse() } else { o };
                    if o.is_ne() {
                        return o;
                    }
                }
                std::cmp::Ordering::Equal
            });
        }
        if let Some(n) = limit {
            rows.truncate(n);
        }
        if let Some(field) = group {
            // `SELECT <field>, count() AS n ... GROUP BY <field>` only.
            if !body.contains("count() AS n") {
                return Err(refuse("group shape"));
            }
            let mut counts: BTreeMap<String, u64> = BTreeMap::new();
            for r in &rows {
                *counts.entry(r[field.as_str()].as_str().unwrap_or_default().to_owned()).or_default() += 1;
            }
            return Ok(Value::Array(counts.into_iter().map(|(k, n)| json!({field.as_str(): k, "n": n})).collect()));
        }
        if let Some(field) = body.strip_prefix("SELECT VALUE ").and_then(|s| s.split(' ').next()) {
            rows = rows.iter().map(|r| r.get(field).cloned().unwrap_or(Value::Null)).collect();
        }
        Ok(Value::Array(rows))
    }

    /// `voxvulgi_calendar::reads::counts_sql` computed here (the fake parses no closures): the
    /// held-back groups, the view's events by import and the import records; or `first_coming_sql`:
    /// the first coming day.
    fn page_counts(&self, sql: &str, params: &Value) -> Result<Vec<Value>, StoreError> {
        let lines: Vec<&str> = sql.lines().collect();
        let keys = self.select(lines[0].trim_start_matches("LET $v = "), params)?;
        let today = params["today"].as_u64().unwrap_or(0);
        let events: Vec<Value> = keys.as_array().unwrap().iter().filter_map(|k| self.get("sb_event", k.as_str()?)).filter(|e| e["state"] == "active").collect();
        let past: Vec<&Value> = events.iter().filter(|e| e["latest_day"].as_u64().unwrap_or(0) < today).collect();
        let lit: Vec<String> = past.iter().filter(|e| e["confirm_state"] == "confirmed").filter_map(|e| e["event_id"].as_str().map(str::to_owned))
            .filter(|id| self.rows("sb_placement").iter().any(|p| p["event_id"] == id.as_str() && matches!(p["state"].as_str(), Some("confirmed" | "by_date")))).collect();
        let first = events.iter().filter(|e| e["latest_day"].as_u64().unwrap_or(0) >= today).filter_map(|e| e["sort_day"].as_u64()).min();
        if sql.contains("RETURN math::min") {
            return Ok(vec![Value::Null, Value::Null, json!(first)]);
        }
        let group = |rows: Vec<&Value>, fields: &[&str]| -> Value {
            let mut counts: BTreeMap<String, (Value, u64)> = BTreeMap::new();
            for r in rows {
                let key: Map<String, Value> = fields.iter().map(|f| (f.to_string(), r.get(*f).cloned().unwrap_or(Value::Null))).collect();
                counts.entry(Value::Object(key.clone()).to_string()).or_insert((Value::Object(key), 0)).1 += 1;
            }
            Value::Array(counts.into_values().map(|(mut k, n)| { k["n"] = json!(n); k }).collect())
        };
        let held = group(past.into_iter().filter(|e| !lit.iter().any(|l| e["event_id"] == l.as_str())).collect(), &["folded", "origin", "confirm_state"]);
        let by_import = group(events.iter().filter(|e| !e["import_id"].is_null()).collect(), &["import_id", "confirm_state", "label_basis"]);
        let imports = self.select(lines.last().unwrap(), params)?;
        Ok(vec![Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, held, by_import, imports])
    }

    fn apply_commit(&self, params: &Value) -> Result<Vec<Value>, StoreError> {
        let rows = params["rows"].as_array().cloned().unwrap_or_default();
        let mut tables = self.tables.lock().unwrap();
        let current: Vec<u64> = rows.iter().map(|r| {
            tables.get(r["table"].as_str().unwrap_or_default()).and_then(|t| t.get(r["key"].as_str().unwrap_or_default())).and_then(|row| row["rev"].as_u64()).unwrap_or(0)
        }).collect();
        if current.iter().zip(&rows).all(|(c, r)| Some(*c) == r["expected_rev"].as_u64()) {
            for r in &rows {
                let table = r["table"].as_str().unwrap_or_default().to_owned();
                let record = tables.entry(table.clone()).or_default().entry(r["key"].as_str().unwrap_or_default().to_owned()).or_insert_with(|| json!({}));
                for (k, v) in r["fields"].as_object().cloned().unwrap_or_default() {
                    record[k.as_str()] = v;
                }
                let text = &r["text"];
                let slice = |v: &Value| v.as_str().map(|s| json!(s.chars().skip(1).collect::<String>()));
                let fields: &[(&str, bool)] = match table.as_str() {
                    "sb_event" if text.get("name").is_some() => &[("name", false), ("zone", true), ("venue", true), ("city", true), ("career_phase", true), ("evidence_url", true), ("published_on", true)],
                    "sb_event_origin" if text.get("source_label").is_some() => &[("source_label", false), ("origin_key", false)],
                    "sb_attachment" if text.get("link").is_some() => &[("link", false)],
                    "sb_cal_import" if text.get("label").is_some() => &[("label", false), ("task_id", false)],
                    "sb_vault_link" if text.get("vault_id").is_some() => &[("vault_id", false)],
                    _ => &[],
                };
                for (f, nullable) in fields {
                    match text.get(*f).and_then(slice) {
                        Some(v) => record[*f] = v,
                        None if *nullable => record[*f] = Value::Null,
                        None => {}
                    }
                }
            }
        }
        Ok(vec![Value::Null, Value::Null, json!(current)])
    }
}

impl StorePort for FakePort {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.statements.lock().unwrap().push(sql.to_owned());
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        let _in_flight = InFlight(&self.in_flight);
        self.peak_in_flight.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(self.read_pause_ms.load(Ordering::SeqCst)));
        if sql.starts_with("LET $v = ") {
            return self.page_counts(sql, &params);
        }
        // Statements joined by ";\n"; `LET $name = SELECT ...;` binds a parameter and answers null.
        let mut params = params;
        let mut out = Vec::new();
        for statement in sql.split(";\n") {
            match statement.strip_prefix("LET $").and_then(|s| s.split_once(" = ")) {
                Some((name, inner)) => {
                    params[name] = self.select(inner, &params)?;
                    out.push(Value::Null);
                }
                None => out.push(self.select(statement, &params)?),
            }
        }
        Ok(out)
    }
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.commits.fetch_add(1, Ordering::SeqCst);
        if sql != voxvulgi_calendar::plans::CALENDAR_COMMIT_SQL {
            return Err(StoreError::Refused("only the calendar commit".into()));
        }
        self.apply_commit(&params)
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Ok(())
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

/// One journal line the fake host kept.
#[derive(Debug, Clone)]
pub struct Kept {
    pub seq: u64,
    pub draft: EntryDraft,
}

pub struct FakeHost {
    pub port: FakePort,
    pub journal: Mutex<Vec<Kept>>,
    pub traces: Mutex<Vec<Value>>,
    pub runs: Mutex<BTreeMap<String, Result<Value, SbError>>>,
    pub gate: Mutex<Gate>,
    pub data_root: PathBuf,
    pub app_data: PathBuf,
    pub saves: AtomicU64,
    ids: AtomicU64,
}

/// A fresh folder in the cargo target folder.
pub fn temp_dir(name: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wp0362_calendar").join(format!("{name}_{}_{nanos}_{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub const NOW_MS: i64 = 1_796_400_000_000;

impl FakeHost {
    pub fn new() -> FakeHost {
        let root = temp_dir("host");
        let data_root = root.join("data");
        let app_data = root.join("app");
        std::fs::create_dir_all(&data_root).unwrap();
        std::fs::create_dir_all(&app_data).unwrap();
        FakeHost {
            port: FakePort::default(),
            journal: Mutex::new(Vec::new()),
            traces: Mutex::new(Vec::new()),
            runs: Mutex::new(BTreeMap::new()),
            gate: Mutex::new(Gate { safe_mode: false, installed: false, from_window: true, actor: "operator".into(), actor_verified: true, now_ms: NOW_MS }),
            data_root,
            app_data,
            saves: AtomicU64::new(0),
            ids: AtomicU64::new(1),
        }
    }

    pub fn lines(&self) -> Vec<Kept> {
        self.journal.lock().unwrap().clone()
    }

    pub fn lines_of(&self, kind: voxvulgi_kernel::EntryKind) -> Vec<Kept> {
        self.lines().into_iter().filter(|k| k.draft.kind == kind).collect()
    }

    pub fn run(&self, run_id: &str) -> Result<Value, SbError> {
        self.runs.lock().unwrap().get(run_id).cloned().unwrap_or_else(|| Err(SbError::invalid_input("no such run")))
    }

    /// A library item row (and its sb_item hash row when given).
    pub fn item(&self, id: &str, path: &str, title: &str, created_at_ms: i64, hash: Option<&str>) {
        self.port.put("library_item", id, json!({"vv_id": id, "created_at_ms": created_at_ms, "media_path": path, "title": title, "file_status": "available", "duration_ms": null}));
        if let Some(h) = hash {
            self.port.put("sb_item", id, json!({"item_id": id, "hash": h, "hidden_everywhere": false, "removed": false, "rev": 1}));
        }
    }

    /// A subject with names (the first is its display name).
    pub fn subject(&self, id: &str, kind: &str, names: &[&str]) {
        let list: Vec<Value> = names.iter().map(|n| json!({"name": n, "fold": voxvulgi_annotations::fold_tag_name(n), "match": true})).collect();
        self.port.put("sb_subject", id, json!({"subject_id": id, "kind": kind, "names": list, "name": names[0], "name_fold": voxvulgi_annotations::fold_tag_name(names[0]), "begin_date": null, "sb_state": "active", "merged_into": null, "rev": 1, "field_save": {}}));
    }

    /// A book row of a subject.
    pub fn book(&self, subject: &str, item: &str, sources: &[&str], upload_at_ms: Option<i64>, created_at_ms: i64) {
        self.port.put("sb_book_item", &format!("{subject}.{item}"), json!({
            "subject_id": subject, "item_id": item, "basis": {"sources": sources, "group_sources": [], "added": sources.is_empty()}, "in_book": true, "hidden_in_book": false,
            "book_when_ms": upload_at_ms.unwrap_or(created_at_ms), "when_basis": if upload_at_ms.is_some() { "upload" } else { "download" }, "upload_at_ms": upload_at_ms,
            "item_created_at_ms": created_at_ms, "rev": 1, "field_save": {},
        }));
    }

    pub fn set_gate(&self, change: impl FnOnce(&mut Gate)) {
        change(&mut self.gate.lock().unwrap());
    }
}

impl CalendarHost for FakeHost {
    fn port(&self) -> &dyn StorePort {
        &self.port
    }
    fn save(&self, _command: &str, _op: &str, _items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        for _ in 0..5 {
            match plan()? {
                PlanOutcome::Planned(p) => {
                    let results = self.port.commit(p.commit_sql, p.params.clone())?;
                    match commit_outcome(&p, &results)? {
                        CommitOutcome::Applied => {
                            let mut journal = self.journal.lock().unwrap();
                            let mut seqs = Vec::new();
                            for draft in p.entries {
                                let seq = journal.len() as u64 + 1;
                                seqs.push(seq);
                                journal.push(Kept { seq, draft });
                            }
                            return Ok(SaveResult { applied: true, seqs, hold_ms: 3 });
                        }
                        CommitOutcome::Stale { .. } => continue,
                    }
                }
                PlanOutcome::AlreadyApplied(_) | PlanOutcome::NothingToDo(_) => return Ok(SaveResult { applied: false, seqs: Vec::new(), hold_ms: 1 }),
            }
        }
        Err(SbError::invalid_input("stale five times"))
    }
    fn trace(&self, row: Value) {
        self.traces.lock().unwrap().push(row);
    }
    fn data_root(&self) -> PathBuf {
        self.data_root.clone()
    }
    fn app_data(&self) -> PathBuf {
        self.app_data.clone()
    }
    fn new_ids(&self, n: usize) -> Vec<String> {
        (0..n).map(|_| format!("00000000-0000-4000-8000-{:012}", self.ids.fetch_add(1, Ordering::SeqCst))).collect()
    }
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        Ok(ids.iter().filter_map(|id| {
            let row = self.port.get("library_item", id)?;
            let hash = self.port.get("sb_item", id).and_then(|r| r["hash"].as_str().map(str::to_owned));
            Some(ItemIdentity { item_id: id.clone(), media_path: row["media_path"].as_str().map(str::to_owned), service: None, media_id: None, hash, created_at_ms: row["created_at_ms"].as_i64().unwrap_or(0) })
        }).collect())
    }
    fn titles(&self, ids: &[String]) -> Result<HashMap<String, Vec<String>>, SbError> {
        Ok(ids.iter().filter_map(|id| Some((id.clone(), vec![self.port.get("library_item", id)?["title"].as_str()?.to_owned()]))).collect())
    }
    fn start_run(&self, _kind: &'static str, run_id: String, _input_hash: String, work: RunWork) -> Result<Value, SbError> {
        let progress = |_: &voxvulgi_calendar::Progress| {};
        let ctx = RunCtx { run_id: run_id.clone(), cancel: CancelFlag::new(), progress: &progress };
        let result = work(self, &ctx).map(|(report, _)| report).map_err(|(e, _)| e);
        self.runs.lock().unwrap().insert(run_id.clone(), result);
        Ok(json!({"run_id": run_id}))
    }
    fn gate(&self) -> Gate {
        self.gate.lock().unwrap().clone()
    }
}

/// A job door over a real fixture folder that records every opened path.
pub struct RecordingJobFs {
    pub opened: Mutex<Vec<PathBuf>>,
}

impl RecordingJobFs {
    pub fn new() -> RecordingJobFs {
        RecordingJobFs { opened: Mutex::new(Vec::new()) }
    }
}

impl JobFs for RecordingJobFs {
    fn list_files(&self, dir: &Path) -> io::Result<(Vec<FileEntry>, usize)> {
        voxvulgi_adopt::RealFs.list_files(dir)
    }
    fn open(&self, path: &Path) -> io::Result<Box<dyn Read>> {
        self.opened.lock().unwrap().push(path.to_path_buf());
        voxvulgi_adopt::RealFs.open(path)
    }
    fn list_dirs(&self, dir: &Path) -> io::Result<Vec<String>> {
        voxvulgi_adopt::RealFs.list_dirs(dir)
    }
}

/// A notes door over a real fixture folder that records every opened path.
pub struct RecordingVaultFs {
    pub opened: Mutex<Vec<PathBuf>>,
}

impl RecordingVaultFs {
    pub fn new() -> RecordingVaultFs {
        RecordingVaultFs { opened: Mutex::new(Vec::new()) }
    }
}

impl VaultFs for RecordingVaultFs {
    fn meta(&self, path: &Path) -> io::Result<(u64, i64)> {
        voxvulgi_calendar_io::vault::RealVaultFs.meta(path)
    }
    fn open(&self, path: &Path) -> io::Result<Box<dyn Read>> {
        self.opened.lock().unwrap().push(path.to_path_buf());
        voxvulgi_calendar_io::vault::RealVaultFs.open(path)
    }
    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

/// Writes `lines` (JSON values, one per line) to `path`, making its folder.
pub fn write_lines(path: &Path, lines: &[Value]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(path, text).unwrap();
}

/// A uuid-shaped subject id.
pub fn sid(n: u32) -> String {
    format!("7a4f2c1e-9b3d-4e5f-8a6b-{:012x}", n)
}

/// One operation id.
pub fn op(n: u32) -> String {
    format!("0b7c9d2e-1f3a-4c5b-8d6e-{:012x}", n)
}

/// A typed-in event through the command (confirmed when saved).
pub fn define(host: &FakeHost, n: u32, name: &str, day: &str, subjects: &[&str]) -> Value {
    voxvulgi_calendar_io::dispatch(host, "sourcebook.calendar.event.define", &json!({
        "event_id": null, "name": name, "other_names": [], "kind": "fansign", "when": {"start": {"value": day, "precision": "date"}, "end": null},
        "zone": "Asia/Seoul", "venue": null, "city": "Seoul", "subject_ids": subjects,
    }), Some(&op(n)), &CancelFlag::new()).unwrap()
}

pub fn map(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

/// Epoch ms of a day and time in Seoul.
pub fn seoul_ms(day: u32, hour: u32, minute: u32) -> i64 {
    voxvulgi_kernel::when::epoch_ms_of(day, hour * 60 + minute, 540)
}
