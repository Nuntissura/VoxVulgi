//! Test fakes: an in-memory store that answers exactly the statements this crate sends (by their
//! text, with the planner semantics of the real statements), and a bulk host whose save sequence
//! plans outside the gate and commits through the fake's conditional commit.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use voxvulgi_annotations::tags::{FOLD_HELD_REV, LINK_COMMIT_SQL, TAG_COMMIT_SQL};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StoreError, StorePort};

use crate::bulk::{BulkHost, SavedChunk, ViewIds};
use crate::gallery_plans::{self as gp, COLS};
use crate::{find, repair, tags};

#[derive(Default)]
pub struct Tables {
    pub library: BTreeMap<String, Value>,
    pub sb_item: BTreeMap<String, Value>,
    pub sb_note: BTreeMap<String, Value>,
    pub tag: BTreeMap<String, Value>,
    pub links: BTreeMap<String, Value>,
}

#[derive(Clone, Default)]
pub struct FakeStore(pub Arc<Mutex<Tables>>);

fn list(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn merge(target: &mut Value, fields: &Value) {
    if let (Value::Object(target), Value::Object(fields)) = (target, fields) {
        for (key, value) in fields {
            target.insert(key.clone(), value.clone());
        }
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

fn tag_view(row: &Value) -> Value {
    let mut out = row.clone();
    out["tag_id"] = row["vv_id"].clone();
    out
}

/// Linked rows of a tag (tag_id = $t: a detached row holds null).
fn of_tag<'a>(t: &'a Tables, tag: &'a Value) -> impl Iterator<Item = (&'a String, &'a Value)> + 'a {
    t.links.iter().filter(move |(_, r)| !r["tag_id"].is_null() && r["tag_id"] == *tag)
}

impl FakeStore {
    pub fn lib(&self, id: &str, created_at_ms: i64, path: &str) {
        self.0.lock().unwrap().library.insert(id.into(), json!({
            "vv_id": id, "created_at_ms": created_at_ms, "media_path": path, "width": null, "height": null,
            "video_codec": null, "audio_codec": null, "title": id, "duration_ms": null, "source_type": null,
            "source_uri": null, "container": null, "thumbnail_path": null, "file_status": "available",
        }));
    }

    pub fn status(&self, id: &str, status: &str) {
        self.0.lock().unwrap().library.get_mut(id).unwrap()["file_status"] = json!(status);
    }

    pub fn hide(&self, id: &str) {
        self.0.lock().unwrap().sb_item.insert(id.into(), json!({"item_id": id, "hidden_everywhere": true, "rev": 1}));
    }

    pub fn note(&self, id: &str, text: &str) {
        self.0.lock().unwrap().sb_note.insert(format!("item.{id}"), json!({"target_kind": "item", "target_id": id, "text": text, "rev": 1}));
    }

    pub fn tag(&self, id: &str, kind: &str, name: &str) {
        self.0.lock().unwrap().tag.insert(id.into(), json!({
            "vv_id": id, "name": name, "name_fold": voxvulgi_annotations::tags::fold_tag_name(name), "kind": kind,
            "sb_state": "active", "merged_into": null, "rev": 1, "field_save": {"tag_name": "s0", "tag_state": "s0"},
            "last_op_id": null, "last_op_hash": null,
        }));
    }

    /// A linked (or detached) link row; `created` is the item's sort key copy.
    pub fn link(&self, tag: &str, item: &str, linked: bool, pos: Option<&str>, created: i64, at_ms: i64) {
        self.0.lock().unwrap().links.insert(format!("{tag}.{item}"), json!({
            "item_id": item, "sb_tag_id": tag, "tag_id": if linked { json!(tag) } else { Value::Null }, "linked": linked,
            "pos": pos, "item_created_at_ms": created, "at_ms": at_ms, "rev": 1, "field_save": {"linked": "s0"},
            "last_op_id": null, "last_op_hash": null,
        }));
    }

    pub fn tables(&self) -> std::sync::MutexGuard<'_, Tables> {
        self.0.lock().unwrap()
    }

    /// Linked item ids of a tag in album order (pos, item).
    pub fn album(&self, tag: &str) -> Vec<String> {
        let t = self.tables();
        let tag = json!(tag);
        let mut rows: Vec<(String, String)> = of_tag(&t, &tag).map(|(_, r)| (text(&r["pos"]), text(&r["item_id"]))).collect();
        rows.sort();
        rows.into_iter().map(|(_, id)| id).collect()
    }

    pub fn linked(&self, tag: &str) -> Vec<String> {
        let t = self.tables();
        let tag = json!(tag);
        of_tag(&t, &tag).map(|(_, r)| text(&r["item_id"])).collect()
    }

    fn lib_row(r: &Value) -> Value {
        let cols: Vec<&str> = COLS.trim_matches(|c| c == '[' || c == ']').split(", ").collect();
        json!(cols.iter().map(|c| r[*c].clone()).collect::<Vec<_>>())
    }
}

impl StorePort for FakeStore {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let t = self.0.lock().unwrap();
        let ids = list(&params["ids"]);
        let keys = list(&params["keys"]);
        let tag = &params["t"];
        let rows_by_ids = gp::ROWS_BY_IDS_SQL;
        Ok(match sql {
            s if s == rows_by_ids => vec![json!(ids.iter().filter_map(|id| t.library.get(id)).filter(|r| r["file_status"] == "available").map(Self::lib_row).collect::<Vec<_>>())],
            "SELECT VALUE item_id FROM $ids.map(|$i| type::record('sb_item', $i)) WHERE hidden_everywhere = true;" =>
                vec![json!(ids.iter().filter_map(|id| t.sb_item.get(id)).filter(|r| r["hidden_everywhere"] == true).map(|r| r["item_id"].clone()).collect::<Vec<_>>())],
            s if s == gp::LINKED_AMONG_SQL => vec![json!(keys.iter().filter_map(|k| t.links.get(k)).filter(|r| r["linked"] == true).map(|r| r["item_id"].clone()).collect::<Vec<_>>())],
            s if s.starts_with("SELECT VALUE [item_id, tag_id, at_ms] FROM library_item_tag WHERE item_id IN $b0") => {
                let batches = s.lines().count() - 1;
                assert_eq!(s, gp::marks_sql(batches));
                let mut out: Vec<Value> = (0..batches).map(|i| {
                    let batch = list(&params[format!("b{i}")]);
                    assert!(batch.len() <= gp::MARKS_BATCH);
                    json!(t.links.values().filter(|r| batch.contains(&text(&r["item_id"])) && r["linked"] == true)
                        .map(|r| json!([r["item_id"], r["tag_id"], r["at_ms"]])).collect::<Vec<_>>())
                }).collect();
                out.push(json!(t.tag.values().filter(|r| r["kind"] == "album").map(|r| r["vv_id"].clone()).collect::<Vec<_>>()));
                out
            }
            s if s == gp::tag_index_sql(false) || s == gp::tag_index_sql(true) => {
                let mut rows: Vec<(&String, &Value)> = of_tag(&t, tag).collect();
                rows.sort_by(|a, b| (b.1["item_created_at_ms"].as_i64(), b.0).cmp(&(a.1["item_created_at_ms"].as_i64(), a.0)));
                let pick = |f: &dyn Fn(&Value) -> bool| json!(rows.iter().filter(|(_, r)| f(r)).take(gp::WALK_CHUNK).map(|(_, r)| json!([r["item_id"], r["item_created_at_ms"]])).collect::<Vec<_>>());
                if params.get("c").is_some() {
                    let (c, id) = (params["c"].as_i64().unwrap(), text(&params["id"]));
                    vec![pick(&|r| r["item_created_at_ms"].as_i64() == Some(c) && text(&r["item_id"]) < id), pick(&|r| r["item_created_at_ms"].as_i64().unwrap() < c)]
                } else {
                    vec![pick(&|_| true)]
                }
            }
            s if s == gp::album_order_sql(false) || s == gp::album_order_sql(true) => {
                let mut rows: Vec<(&String, &Value)> = of_tag(&t, tag).collect();
                rows.sort_by(|a, b| (text(&a.1["pos"]), a.0).cmp(&(text(&b.1["pos"]), b.0)));
                let pick = |f: &dyn Fn(&Value) -> bool| json!(rows.iter().filter(|(_, r)| f(r)).take(gp::WALK_CHUNK).map(|(_, r)| json!([r["item_id"], r["pos"]])).collect::<Vec<_>>());
                if params.get("p").is_some() {
                    let (p, id) = (text(&params["p"]), text(&params["id"]));
                    vec![pick(&|r| text(&r["pos"]) == p && text(&r["item_id"]) > id), pick(&|r| text(&r["pos"]) > p)]
                } else {
                    vec![pick(&|_| true)]
                }
            }
            s if s == tags::LIST_TAGS_SQL => vec![json!(t.tag.values().filter(|r| !r["sb_state"].is_null()).map(tag_view).collect::<Vec<_>>())],
            s if s == tags::TAG_ROWS_SQL => vec![json!(ids.iter().filter_map(|id| t.tag.get(id)).filter(|r| !r["sb_state"].is_null()).map(tag_view).collect::<Vec<_>>())],
            s if s == tags::ACTIVE_BY_FOLD_SQL => vec![json!(t.tag.values().filter(|r| r["kind"] == params["kind"] && r["name_fold"] == params["fold"] && r["sb_state"] == "active").take(1).map(tag_view).collect::<Vec<_>>())],
            s if s == tags::LINK_ROWS_SQL || s == repair::LINK_ROWS_SQL => vec![json!(keys.iter().filter_map(|k| t.links.get(k)).filter(|r| !r["sb_tag_id"].is_null()).cloned().collect::<Vec<_>>())],
            s if s == tags::ITEM_LINKS_SQL => vec![json!(t.links.values().filter(|r| r["item_id"] == params["i"] && r["linked"] == true).cloned().collect::<Vec<_>>())],
            s if s == tags::ALBUM_LAST_POS_SQL => {
                let mut pos: Vec<String> = of_tag(&t, tag).map(|(_, r)| text(&r["pos"])).collect();
                pos.sort();
                vec![json!(pos.last().map(|p| vec![p.clone()]).unwrap_or_default())]
            }
            s if s == tags::ALBUM_NEIGHBOURS_SQL => {
                let (p, id) = (text(&params["p"]), text(&params["id"]));
                let mut rows: Vec<(String, String)> = of_tag(&t, tag).map(|(_, r)| (text(&r["pos"]), text(&r["item_id"]))).collect();
                rows.sort();
                let before: Vec<&(String, String)> = rows.iter().filter(|r| (&r.0, &r.1) < (&p, &id)).collect();
                let after: Vec<&(String, String)> = rows.iter().filter(|r| (&r.0, &r.1) > (&p, &id)).collect();
                let one = |r: Option<&&(String, String)>| json!(r.map(|r| vec![r.0.clone()]).unwrap_or_default());
                vec![json!([]), one(before.last()), json!([]), one(after.first())]
            }
            s if s == tags::LINKED_COUNT_SQL => vec![json!([{"count": of_tag(&t, tag).count()}])],
            s if s.starts_with("SELECT item_id, sb_tag_id, linked, pos, item_created_at_ms, rev, field_save, last_op_id, last_op_hash FROM library_item_tag WHERE tag_id = $t") => {
                let limit: usize = s.rsplit("LIMIT ").next().unwrap().trim_end_matches(';').parse().unwrap();
                let after = params.get("id").map(text);
                let mut rows: Vec<(&String, &Value)> = of_tag(&t, tag).filter(|(_, r)| after.as_ref().is_none_or(|a| text(&r["item_id"]) > *a)).collect();
                rows.sort_by(|a, b| text(&a.1["item_id"]).cmp(&text(&b.1["item_id"])));
                vec![json!(rows.into_iter().take(limit).map(|(_, r)| r.clone()).collect::<Vec<_>>())]
            }
            s if s.starts_with("LET $l0 = (SELECT VALUE item_id FROM library_item_tag WHERE tag_id = $t0)") => {
                let n = s.lines().count() / 2;
                (0..n).flat_map(|i| {
                    let tag = &params[format!("t{i}")];
                    let count = of_tag(&t, tag).filter(|(_, r)| t.library.get(&text(&r["item_id"])).is_some_and(|l| l["file_status"] == "available")).count();
                    [Value::Null, json!([{"count": count}])]
                }).collect()
            }
            s if s == find::NOTE_FIND_SQL => {
                let needle: String = text(&params["needle"]).chars().skip(1).collect();
                vec![json!(t.sb_note.values().filter(|n| n["target_kind"] == "item" && text(&n["text"]) != "" && text(&n["text"]).to_lowercase().contains(&needle))
                    .map(|n| n["target_id"].clone()).collect::<Vec<_>>())]
            }
            s if s == find::CREATED_SQL => vec![json!(ids.iter().filter_map(|id| t.library.get(id)).map(|r| json!([r["vv_id"], r["created_at_ms"]])).collect::<Vec<_>>())],
            s if s == repair::ITEMS_PRESENT_SQL => vec![json!(ids.iter().filter(|id| t.library.contains_key(*id)).collect::<Vec<_>>())],
            s if s == repair::TAG_ROWS_SQL => vec![json!(ids.iter().filter_map(|id| t.tag.get(id)).cloned().collect::<Vec<_>>())],
            s if s == repair::ITEM_ROWS_SQL => vec![json!(ids.iter().filter_map(|id| t.sb_item.get(id)).cloned().collect::<Vec<_>>())],
            s if s == repair::NOTE_ROWS_SQL => vec![json!(keys.iter().filter_map(|k| t.sb_note.get(k)).cloned().collect::<Vec<_>>())],
            other => panic!("the fake store does not know: {other}"),
        })
    }

    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let mut t = self.0.lock().unwrap();
        let rows = params["rows"].as_array().cloned().unwrap_or_default();
        let held: Vec<bool> = rows.iter().map(|r| {
            let f = &r["fields"];
            sql == TAG_COMMIT_SQL && f["sb_state"] == "active" && !r["fold_raw"].is_null()
                && t.tag.iter().any(|(key, row)| key != r["key"].as_str().unwrap() && row["kind"] == f["kind"] && row["name_fold"] == r["fold_raw"] && row["sb_state"] == "active")
        }).collect();
        let table = if sql == TAG_COMMIT_SQL { &mut t.tag } else if sql == LINK_COMMIT_SQL { &mut t.links } else { panic!("unknown commit {sql}") };
        let current: Vec<u64> = rows.iter().zip(&held).map(|(r, held)| if *held { FOLD_HELD_REV } else {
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

#[derive(Debug, Clone)]
pub struct SaveRecord {
    pub command: &'static str,
    pub lines: usize,
    pub bytes: usize,
    pub kinds: Vec<&'static str>,
}

/// The host side of a run: the save sequence in small (plan, then commit; stale: plan again at
/// most 3 times), identities from the fake library, a fixed view and counter ids.
#[derive(Default)]
pub struct FakeHost {
    pub store: FakeStore,
    pub saves: Mutex<Vec<SaveRecord>>,
    pub view: Mutex<Option<ViewIds>>,
    pub cancel_after: Mutex<Option<(usize, CancelFlag)>>,
    counter: AtomicUsize,
}

impl FakeHost {
    pub fn new(store: &FakeStore) -> FakeHost {
        FakeHost { store: store.clone(), ..FakeHost::default() }
    }

    pub fn saves(&self) -> Vec<SaveRecord> {
        self.saves.lock().unwrap().clone()
    }
}

impl BulkHost for FakeHost {
    fn save(&self, command: &'static str, _items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError> {
        for _ in 0..4 {
            let plan = match plan()? {
                PlanOutcome::Planned(plan) => plan,
                _ => return Ok(SavedChunk::default()),
            };
            let results = self.store.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            if commit_outcome(&plan, &results)? == CommitOutcome::Applied {
                let mut saves = self.saves.lock().unwrap();
                saves.push(SaveRecord {
                    command,
                    lines: plan.entries.len(),
                    bytes: plan.entries.iter().map(|e| serde_json::to_vec(e).unwrap().len() + 128).sum(),
                    kinds: plan.entries.iter().map(|e| e.kind.as_str()).collect(),
                });
                if let Some((after, flag)) = self.cancel_after.lock().unwrap().as_ref() {
                    if saves.len() >= *after {
                        flag.cancel();
                    }
                }
                let _ = cancel;
                return Ok(SavedChunk { applied: true, seqs: (1..=plan.entries.len() as u64).collect() });
            }
        }
        Err(SbError::new(ErrorCode::StoreConflict, "Other changes kept reaching these items at the same time; try again."))
    }

    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        let t = self.store.tables();
        Ok(ids.iter().filter_map(|id| t.library.get(id)).map(|r| ItemIdentity {
            item_id: text(&r["vv_id"]), media_path: r["media_path"].as_str().map(str::to_owned), service: None, media_id: None,
            hash: None, created_at_ms: r["created_at_ms"].as_i64().unwrap_or(0),
        }).collect())
    }

    fn view_ids(&self, _view: &Value, _cap: usize, _cancel: &CancelFlag) -> Result<ViewIds, SbError> {
        Ok(self.view.lock().unwrap().clone().unwrap_or_default())
    }

    fn new_ids(&self, n: usize) -> Vec<String> {
        (0..n).map(|_| format!("{:08x}-0000-4000-8000-000000000000", self.counter.fetch_add(1, Ordering::SeqCst))).collect()
    }
}

/// A tag id for tests: `t(1)` = `00000000-0000-4000-8000-000000000001`.
pub fn t(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}
