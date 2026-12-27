//! Test fakes: a small in-memory store that answers exactly the statements this crate sends, a
//! save sequence that plans outside the gate and commits under it, a registrar and the picture
//! source. Test folders go next to the test executable (the cargo target cache) and are left in
//! place (standing rule: tests delete nothing).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Map, Value};
use voxvulgi_annotations::tags::{LINK_COMMIT_SQL, READ_LINKS_SQL, READ_TAGS_SQL, TAG_COMMIT_SQL};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, PlanOutcome, ITEM_COMMIT_SQL, NOTE_COMMIT_SQL, READ_ITEMS_SQL};
use voxvulgi_kernel::lock_order;
use voxvulgi_kernel::{CancelFlag, ErrorCode, SaveGate, SbError, StoreError, StorePort};

use crate::{Env, PictureSource, Registrar, SaveSummary, Saver};

pub fn test_dir(name: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let exe = std::env::current_exe().expect("test executable path");
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = exe.parent().expect("deps folder").join("wp0364_restore_test_dirs")
        .join(format!("{name}_{}_{nanos}_{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&dir).expect("create test dir");
    dir
}

#[derive(Default)]
pub struct Tables {
    /// vv_id -> {vv_id, file_status, created_at_ms, media_path}
    pub library: BTreeMap<String, Value>,
    pub sb_item: BTreeMap<String, Value>,
    pub sb_note: BTreeMap<String, Value>,
    /// (library_item_id, service, media_id)
    pub sources: Vec<(String, String, String)>,
    pub upkeep: Map<String, Value>,
    /// WP-0360: `tag` records by tag id and `library_item_tag` records by `<tag_id>.<item_id>`.
    pub tag: BTreeMap<String, Value>,
    pub links: BTreeMap<String, Value>,
}

/// A tag row as `vv_id AS tag_id, ...` reads it.
fn tag_view(row: &Value) -> Value {
    let mut out = row.clone();
    out["tag_id"] = row["vv_id"].clone();
    out
}

#[derive(Debug, Clone)]
pub struct SaveRecord {
    pub command: &'static str,
    pub kinds: Vec<&'static str>,
    pub lines: usize,
    pub bytes: usize,
    pub keys: Vec<Map<String, Value>>,
    pub actor: String,
}

#[derive(Clone, Default)]
pub struct FakePort(pub Arc<Mutex<Tables>>);

fn list(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn merge(target: &mut Value, fields: &Value) {
    if let (Value::Object(target), Value::Object(fields)) = (target, fields) {
        for (key, value) in fields {
            match (target.get_mut(key), value) {
                (Some(existing @ Value::Object(_)), Value::Object(_)) => merge(existing, value),
                _ => {
                    target.insert(key.clone(), value.clone());
                }
            }
        }
    }
}

impl StorePort for FakePort {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let t = self.0.lock().unwrap();
        let ids = list(&params["ids"]);
        let row_of = |id: &str| t.library.get(id);
        Ok(match sql {
            s if s == crate::ladder::LIBRARY_ROWS_SQL => {
                vec![json!(ids.iter().filter_map(|id| row_of(id)).map(|r| json!([r["vv_id"], r["file_status"], r["created_at_ms"]])).collect::<Vec<_>>())]
            }
            s if s == crate::ladder::HASH_ROWS_SQL => {
                let hashes = list(&params["hashes"]);
                vec![json!(t.sb_item.values().filter(|r| r["hash"].as_str().is_some_and(|h| hashes.iter().any(|w| w == h))).map(|r| json!([r["item_id"], r["hash"]])).collect::<Vec<_>>())]
            }
            s if s == crate::ladder::SOURCE_ROWS_SQL => {
                let keys = list(&params["keys"]);
                vec![json!(t.sources.iter().filter(|(_, s, m)| keys.contains(&format!("~{s}__{m}"))).map(|(i, s, m)| json!([s, m, i])).collect::<Vec<_>>())]
            }
            s if s == crate::ladder::PATH_ROWS_SQL => {
                let bound: Vec<String> = list(&params["bound"]).into_iter().map(|b| b[1..].to_owned()).collect();
                vec![Value::Null, json!(t.library.values().filter(|r| r["media_path"].as_str().is_some_and(|p| bound.contains(&p.to_lowercase())))
                    .map(|r| json!([r["vv_id"], r["media_path"], r["file_status"], r["created_at_ms"]])).collect::<Vec<_>>())]
            }
            s if s.starts_with(crate::ladder::IDENTITY_HEAD) || s.starts_with("LET $o0 = $c0") => {
                // WP-0361: the head (library facts, lineage), then per chunk of 32 the LET of the other form and its two reads.
                let head = s.starts_with(crate::ladder::IDENTITY_HEAD);
                let facts: Vec<Value> = ids.iter().filter_map(|id| row_of(id)).map(|r| json!({"vv_id": r["vv_id"], "created_at_ms": r["created_at_ms"], "media_path": r["media_path"]})).collect();
                let chunks = (s.lines().count() - if head { 2 } else { 0 }) / 3;
                assert_eq!(s, format!("{}{}", if head { crate::ladder::IDENTITY_HEAD } else { "" }, crate::ladder::sources_sql(chunks)));
                let mut out = if head { vec![json!(facts), json!([])] } else { Vec::new() };
                for c in 0..chunks {
                    let chunk = list(&params[format!("c{c}")]);
                    assert!(chunk.len() <= 32);
                    out.push(Value::Null);
                    out.push(json!(t.sources.iter().filter(|(i, _, _)| chunk.contains(i)).map(|(i, s, m)| json!([i, s, m])).collect::<Vec<_>>()));
                    out.push(json!([]));
                }
                out
            }
            s if s == READ_ITEMS_SQL => {
                let ids = list(&params["item_ids"]);
                vec![json!(ids.iter().filter_map(|id| t.sb_item.get(id)).cloned().collect::<Vec<_>>())]
            }
            s if s == crate::run::NOTE_ROWS_SQL => {
                let keys = list(&params["keys"]);
                vec![json!(keys.iter().filter_map(|k| t.sb_note.get(k)).cloned().collect::<Vec<_>>())]
            }
            s if s == crate::removed::UPKEEP_READ_SQL => vec![if t.upkeep.is_empty() { Value::Null } else { Value::Object(t.upkeep.clone()) }],
            s if s == crate::removed::WALK_SQL => {
                let after = params["after"].as_str().unwrap_or_default().to_owned();
                let limit = params["limit"].as_u64().unwrap() as usize;
                let items: Vec<String> = t.sb_item.keys().filter(|k| **k > after).take(limit).cloned().collect();
                let notes: Vec<String> = t.sb_note.values().filter_map(|n| n["target_id"].as_str().map(str::to_owned)).filter(|k| *k > after).take(limit).collect();
                vec![json!(items), json!(notes)]
            }
            s if s == crate::removed::STATUS_SQL => {
                vec![json!(ids.iter().filter_map(|id| row_of(id)).map(|r| json!([r["vv_id"], r["file_status"]])).collect::<Vec<_>>())]
            }
            s if s == crate::removed::SHUTDOWN_SQL => {
                vec![json!(t.library.values().filter(|r| r["file_status"] == "operator_deleted").map(|r| r["vv_id"].clone()).collect::<Vec<_>>())]
            }
            s if s == crate::removed::KEYED_SQL => {
                let keys = list(&params["keys"]);
                vec![json!(ids.iter().filter(|id| t.sb_item.contains_key(*id)).cloned().collect::<Vec<_>>()),
                     json!(keys.iter().filter_map(|k| t.sb_note.get(k)).map(|n| n["target_id"].clone()).collect::<Vec<_>>())]
            }
            s if s == READ_TAGS_SQL => {
                let ids = list(&params["tag_ids"]);
                vec![json!(ids.iter().filter_map(|id| t.tag.get(id)).filter(|r| r.get("sb_state").is_some_and(|v| !v.is_null())).map(tag_view).collect::<Vec<_>>())]
            }
            s if s == READ_LINKS_SQL => {
                let keys = list(&params["keys"]);
                vec![json!(keys.iter().filter_map(|k| t.links.get(k)).filter(|r| r.get("sb_tag_id").is_some_and(|v| !v.is_null())).cloned().collect::<Vec<_>>())]
            }
            s if s.contains("FROM tag WHERE kind = $k0 AND (name_fold = string::slice($g0, 1) OR name_fold = $f0)") => {
                (0..s.lines().count()).map(|i| {
                    let (kind, fold) = (&params[format!("k{i}")], &params[format!("f{i}")]);
                    json!(t.tag.values().filter(|r| r["kind"] == *kind && r["name_fold"] == *fold && r["sb_state"] == "active").take(1).map(tag_view).collect::<Vec<_>>())
                }).collect()
            }
            other => panic!("the fake store does not know: {other}"),
        })
    }

    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let mut t = self.0.lock().unwrap();
        if sql == crate::hashing::UPKEEP_MERGE_SQL {
            let mut upkeep = Value::Object(t.upkeep.clone());
            merge(&mut upkeep, &params["fields"]);
            t.upkeep = upkeep.as_object().cloned().unwrap_or_default();
            return Ok(vec![Value::Null]);
        }
        let rows = params["rows"].as_array().cloned().unwrap_or_default();
        // TAG_COMMIT_SQL: a row taking an active fold another active tag of the kind holds answers
        // the held-fold rev, so nothing is applied.
        let held: Vec<bool> = rows.iter().map(|r| {
            let f = &r["fields"];
            sql == TAG_COMMIT_SQL && f["sb_state"] == "active" && !r["fold_raw"].is_null()
                && t.tag.iter().any(|(key, row)| key != r["key"].as_str().unwrap() && row["kind"] == f["kind"] && row["name_fold"] == r["fold_raw"] && row["sb_state"] == "active")
        }).collect();
        let table = if sql == ITEM_COMMIT_SQL { &mut t.sb_item } else if sql == NOTE_COMMIT_SQL { &mut t.sb_note }
            else if sql == TAG_COMMIT_SQL { &mut t.tag } else if sql == LINK_COMMIT_SQL { &mut t.links } else { panic!("unknown commit {sql}") };
        let current: Vec<u64> = rows.iter().zip(&held).map(|(r, held)| if *held { voxvulgi_annotations::tags::FOLD_HELD_REV } else {
            table.get(r["key"].as_str().unwrap()).and_then(|row| row["rev"].as_u64()).unwrap_or(0)
        }).collect();
        let expected: Vec<u64> = rows.iter().map(|r| r["expected_rev"].as_u64().unwrap()).collect();
        if current == expected {
            for row in &rows {
                let slot = table.entry(row["key"].as_str().unwrap().to_owned()).or_insert_with(|| json!({}));
                merge(slot, &row["fields"]);
                merge(slot, &Value::Object(voxvulgi_kernel::text::unguarded(&row["text"])));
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

/// The save sequence of the host, in small: plan without any lock, then commit under the gate;
/// a stale commit plans again at most 3 times, then STORE_CONFLICT.
#[derive(Default)]
pub struct FakeSaver {
    pub port: FakePort,
    pub records: Mutex<Vec<SaveRecord>>,
    pub gate: Mutex<Option<&'static SaveGate>>,
    pub plan_under_lock: AtomicUsize,
    /// Cancel this flag after this many applied saves.
    pub cancel_after: Mutex<Option<(usize, CancelFlag)>>,
    /// Make the next N commits stale (a concurrent change).
    pub stale_next: AtomicUsize,
}

impl Saver for FakeSaver {
    fn save(&self, command: &'static str, _items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveSummary, SbError> {
        for retries in 0..4u32 {
            if !lock_order::held().is_empty() {
                self.plan_under_lock.fetch_add(1, Ordering::SeqCst);
            }
            let plan = match plan()? {
                PlanOutcome::Planned(plan) => plan,
                PlanOutcome::AlreadyApplied(_) | PlanOutcome::NothingToDo(_) => return Ok(SaveSummary { applied: false, seqs: vec![], retries }),
            };
            let guard = self.gate.lock().unwrap().map(|gate| gate.enter(cancel, Duration::from_secs(5))).transpose()?;
            if self.stale_next.load(Ordering::SeqCst) > 0 {
                self.stale_next.fetch_sub(1, Ordering::SeqCst);
                drop(guard);
                continue;
            }
            let results = self.port.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            drop(guard);
            if commit_outcome(&plan, &results)? == CommitOutcome::Applied {
                let mut records = self.records.lock().unwrap();
                records.push(SaveRecord {
                    command,
                    kinds: plan.entries.iter().map(|e| e.kind.as_str()).collect(),
                    lines: plan.entries.len(),
                    bytes: plan.entries.iter().map(|e| serde_json::to_vec(e).unwrap().len() + 128).sum(),
                    keys: plan.entries.iter().map(|e| e.key.clone()).collect(),
                    actor: plan.entries.first().map(|e| e.actor.clone()).unwrap_or_default(),
                });
                let n = records.len();
                drop(records);
                if let Some((after, flag)) = self.cancel_after.lock().unwrap().as_ref() {
                    if n >= *after {
                        flag.cancel();
                    }
                }
                return Ok(SaveSummary { applied: true, seqs: (1..=plan.entries.len() as u64).collect(), retries });
            }
        }
        Err(SbError::new(ErrorCode::StoreConflict, "Other changes kept reaching these items at the same time; try again."))
    }
}

#[derive(Default)]
pub struct FakeRegistrar {
    pub port: FakePort,
    pub calls: Mutex<Vec<(PathBuf, String, u64)>>,
}

impl Registrar for FakeRegistrar {
    fn register(&self, path: &Path, sha256: &str, size: u64) -> Result<String, SbError> {
        let mut calls = self.calls.lock().unwrap();
        calls.push((path.to_path_buf(), sha256.to_owned(), size));
        let id = format!("reg-{}", calls.len());
        let mut t = self.port.0.lock().unwrap();
        t.library.insert(id.clone(), json!({"vv_id": id, "file_status": "available", "created_at_ms": 9_000, "media_path": path.to_string_lossy()}));
        t.sb_item.insert(id.clone(), json!({"item_id": id, "hash": sha256, "rev": 1, "hidden_everywhere": false, "removed": false,
            "field_save": {"hash": "00000000-0000-4000-8000-000000000000"}, "last_op_id": null, "last_op_hash": null}));
        Ok(id)
    }
}

pub struct FakePictures(pub FakePort);

impl PictureSource for FakePictures {
    fn pictures_without_hash(&self, after: Option<&str>, limit: usize) -> Result<Vec<(String, String)>, SbError> {
        let t = self.0.0.lock().unwrap();
        Ok(t.library.values()
            .filter(|r| r["file_status"] == "available")
            .filter(|r| r["media_path"].as_str().is_some_and(|p| p.to_lowercase().ends_with(".jpg") || p.to_lowercase().ends_with(".png")))
            .filter(|r| after.is_none_or(|a| r["vv_id"].as_str().unwrap() > a))
            .filter(|r| t.sb_item.get(r["vv_id"].as_str().unwrap()).is_none_or(|i| i["hash"].is_null()))
            .take(limit)
            .map(|r| (r["vv_id"].as_str().unwrap().to_owned(), r["media_path"].as_str().unwrap().to_owned()))
            .collect())
    }
}

/// One fake profile: store, save sequence, registrar, pictures.
pub struct Fake {
    pub port: FakePort,
    pub saver: FakeSaver,
    pub registrar: FakeRegistrar,
    pub pictures: FakePictures,
    /// WP-0361: the subject ids of each after-run book sync request.
    pub synced: Arc<Mutex<Vec<Vec<String>>>>,
    after: Box<dyn Fn(&[String]) + Send + Sync>,
}

impl Default for Fake {
    fn default() -> Self {
        let port = FakePort::default();
        let mut fake = Fake {
            saver: FakeSaver { port: port.clone(), ..FakeSaver::default() },
            registrar: FakeRegistrar { port: port.clone(), calls: Mutex::default() },
            pictures: FakePictures(port.clone()),
            port,
            synced: Arc::default(),
            after: Box::new(|_| {}),
        };
        let synced = Arc::clone(&fake.synced);
        fake.after = Box::new(move |ids: &[String]| synced.lock().unwrap().push(ids.to_vec()));
        fake
    }
}

impl Fake {
    pub fn env(&self, isolated_root: Option<PathBuf>) -> Env<'_> {
        Env { port: &self.port, saver: &self.saver, registrar: &self.registrar, pictures: &self.pictures, isolated_root, data_root: None, now_ms: &voxvulgi_kernel::now_ms, after_run: &*self.after }
    }

    pub fn library_item(&self, id: &str, status: &str, created_at_ms: i64, path: &str) {
        self.port.0.lock().unwrap().library.insert(id.into(), json!({"vv_id": id, "file_status": status, "created_at_ms": created_at_ms, "media_path": path}));
    }

    pub fn set_status(&self, id: &str, status: &str) {
        self.port.0.lock().unwrap().library.get_mut(id).unwrap()["file_status"] = json!(status);
    }

    pub fn sb_item(&self, id: &str, hash: Option<&str>, hidden: bool) {
        self.port.0.lock().unwrap().sb_item.insert(id.into(), json!({
            "item_id": id, "hash": hash, "hidden_everywhere": hidden, "removed": false, "rev": 1,
            "field_save": {"hidden_everywhere": "00000000-0000-4000-8000-000000000001"}, "last_op_id": null, "last_op_hash": null,
        }));
    }

    pub fn sb_note(&self, id: &str, text: &str) {
        self.port.0.lock().unwrap().sb_note.insert(format!("item.{id}"), json!({
            "target_kind": "item", "target_id": id, "text": text, "rev": 1, "last_op_id": null, "last_op_hash": null, "updated_at_ms": 1,
            "field_save": {"text": "00000000-0000-4000-8000-000000000002"},
        }));
    }

    /// A Sourcebook tag of this profile.
    pub fn tag(&self, id: &str, kind: &str, name: &str, state: &str, merged_into: Option<&str>) {
        self.port.0.lock().unwrap().tag.insert(id.into(), json!({
            "vv_id": id, "name": name, "name_fold": voxvulgi_annotations::tags::fold_tag_name(name), "kind": kind,
            "sb_state": state, "merged_into": merged_into, "rev": 1, "last_op_id": null, "last_op_hash": null,
            "field_save": {"tag_name": "00000000-0000-4000-8000-000000000003", "tag_state": "00000000-0000-4000-8000-000000000003"},
        }));
    }

    /// A link row of this profile.
    pub fn link(&self, tag: &str, item: &str, linked: bool, pos: Option<&str>) {
        self.port.0.lock().unwrap().links.insert(format!("{tag}.{item}"), json!({
            "item_id": item, "sb_tag_id": tag, "tag_id": if linked { json!(tag) } else { Value::Null }, "linked": linked, "pos": pos,
            "item_created_at_ms": 1, "rev": 1, "last_op_id": null, "last_op_hash": null,
            "field_save": {"linked": "00000000-0000-4000-8000-000000000004"},
        }));
    }

    pub fn source(&self, item: &str, service: &str, media_id: &str) {
        self.port.0.lock().unwrap().sources.push((item.into(), service.into(), media_id.into()));
    }

    pub fn set_gate(&self, gate: &'static SaveGate) {
        *self.saver.gate.lock().unwrap() = Some(gate);
    }

    pub fn saves(&self) -> Vec<SaveRecord> {
        self.saver.records.lock().unwrap().clone()
    }

    pub fn lock_violations_during_save(&self) -> usize {
        self.saver.plan_under_lock.load(Ordering::SeqCst)
    }

    pub fn removed_ids(&self) -> Vec<String> {
        self.port.0.lock().unwrap().sb_item.values().filter(|r| r["removed"] == true).map(|r| r["item_id"].as_str().unwrap().to_owned()).collect()
    }

    pub fn line_keys(&self, kind: &str) -> Vec<Map<String, Value>> {
        self.saves().into_iter().flat_map(|s| s.kinds.into_iter().zip(s.keys)).filter(|(k, _)| *k == kind).map(|(_, key)| key).collect()
    }

    pub fn tables(&self) -> std::sync::MutexGuard<'_, Tables> {
        self.port.0.lock().unwrap()
    }
}

/// A port whose reads answer from a closure (ladder unit tests).
pub struct ScriptPort {
    answer: Box<dyn Fn(&str, &Value) -> Vec<Value> + Send + Sync>,
}

impl ScriptPort {
    pub fn new(answer: impl Fn(&str, &Value) -> Vec<Value> + Send + Sync + 'static) -> ScriptPort {
        ScriptPort { answer: Box::new(answer) }
    }
}

impl StorePort for ScriptPort {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        Ok((self.answer)(sql, &params))
    }
    fn commit(&self, sql: &str, _: Value) -> Result<Vec<Value>, StoreError> {
        panic!("the ladder never commits: {sql}")
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Ok(())
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

/// A source safety copy written through the journal crate: `<dir>/primary` holds the segments.
pub fn source_copy(name: &str, drafts: &[voxvulgi_kernel::EntryDraft]) -> PathBuf {
    let dir = test_dir(name);
    let primary = dir.join("primary");
    let journal = voxvulgi_journal::Journal::open(voxvulgi_journal::JournalConfig::new(primary.clone(), dir.join("mirror"))).unwrap();
    for chunk in drafts.chunks(50) {
        journal.append(chunk).unwrap();
    }
    primary
}

/// A value line of `kind` for a source item.
pub fn draft(kind: voxvulgi_kernel::EntryKind, item: &str, path: Option<&str>, hash: Option<&str>, after: Value) -> voxvulgi_kernel::EntryDraft {
    let mut key = Map::new();
    for (k, v) in [("item_id", json!(item)), ("media_path", json!(path)), ("service", Value::Null), ("media_id", Value::Null), ("hash", json!(hash))] {
        key.insert(k.into(), v);
    }
    voxvulgi_kernel::EntryDraft {
        kind, key, field: kind.field().unwrap().into(), rev: 1, after,
        save_id: crate::new_uuid_v4(), op_id: Some(crate::new_uuid_v4()), actor: "operator".into(), actor_verified: true,
        at_ms: 1_764_000_000_000,
    }
}

/// Folded definition facts of one source tag (seq 1 for both lines).
pub fn tag_facts(id: &str, kind: &str, name: Option<&str>, state: Option<&str>) -> voxvulgi_journal::TagFacts {
    let value = |after: Value| voxvulgi_journal::FoldValue { seq: 1, rev: 1, save_id: crate::new_uuid_v4(), after };
    voxvulgi_journal::TagFacts { tag_id: id.into(), kind: kind.into(), name: name.map(|n| value(json!(n))), state: state.map(|s| value(json!(s))) }
}

/// A `tag.name` or `tag.state` line of a source tag.
pub fn tag_draft(kind: voxvulgi_kernel::EntryKind, tag: &str, tag_kind: &str, after: Value) -> voxvulgi_kernel::EntryDraft {
    let key = Map::from_iter([("tag_id".to_string(), json!(tag)), ("tag_kind".to_string(), json!(tag_kind))]);
    voxvulgi_kernel::EntryDraft {
        kind, key, field: kind.field().unwrap().into(), rev: 1, after,
        save_id: crate::new_uuid_v4(), op_id: Some(crate::new_uuid_v4()), actor: "operator".into(), actor_verified: true,
        at_ms: 1_764_000_000_000,
    }
}

/// A `tag.link` or `tag.pos` line of a source item.
pub fn link_draft(kind: voxvulgi_kernel::EntryKind, item: &str, tag: &str, tag_kind: &str, after: Value) -> voxvulgi_kernel::EntryDraft {
    let mut d = draft(kind, item, None, None, after);
    d.key.insert("tag_id".into(), json!(tag));
    d.key.insert("tag_kind".into(), json!(tag_kind));
    d
}
