//! Test fakes of the WP-0361 run tests (moved from src/test_support.rs): an in-memory store that
//! answers exactly the statements voxvulgi_subjects sends (by their text, with the semantics of
//! the real statements, including the uuid-typed archiver ids of spike 2 and 8), and a sync host
//! whose save sequence plans outside any lock and commits through the fake's conditional commit,
//! recording every save's journal lines.
#![allow(dead_code)]

use voxvulgi_subjects::archiver::{self, metadata_key};
use voxvulgi_subjects::book_plans;
use voxvulgi_subjects::names::normalise_names;
use voxvulgi_subjects::reads;
use voxvulgi_subjects::rows::{self, BookBasis, BookDates, BookRow, SourceRow, SubjectRow};
use voxvulgi_subjects::schema::SubjectKind;
use voxvulgi_subjects::sync::{SavedChunk, SubscriptionRef, SyncHost};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_kernel::{CancelFlag, EntryDraft, ErrorCode, SbError, StoreError, StorePort};

pub const OP: &str = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";
pub const OTHER: &str = "11111111-2222-4333-8444-555555555555";

/// A subject id for tests: `s(1)` = `00000000-0000-4000-8000-000000000001`.
pub fn s(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

pub fn ctx(op: &str) -> SaveContext {
    SaveContext { save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(), op_id: op.into(), op_hash: "a".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000 }
}

pub fn identity(id: &str) -> ItemIdentity {
    ItemIdentity { item_id: id.into(), media_path: Some(format!("D_media/{id}.mp4")), service: Some("youtube".into()), media_id: Some(format!("v{id}")), hash: None, created_at_ms: 1_700_000_000_000 }
}

pub fn subject_fixture(id: &str, kind: SubjectKind, names: &[&str], rev: u64) -> SubjectRow {
    let names = normalise_names(&names.iter().map(|n| (n.to_string(), true)).collect::<Vec<_>>()).unwrap();
    SubjectRow {
        subject_id: id.into(), kind, name: names[0].name.clone(), name_fold: names[0].fold.clone(), names, begin_date: None, sb_state: "active".into(),
        merged_into: None, rev, field_save: Default::default(), last_op_id: Some(OTHER.into()), last_op_hash: Some("b".repeat(64)),
    }
}

pub fn source_row(service: &str, link: &str, rev: u64) -> SourceRow {
    SourceRow {
        source_key: voxvulgi_subjects::profile::source_key(link), service: service.into(), profile_link: link.into(), profile_id: None, label: link.into(),
        via: "subscription".into(), state: "listed".into(), added_by: None, added_at_ms: None, added_verified: None, rev, field_save: Default::default(), last_op_id: Some(OTHER.into()), last_op_hash: None,
    }
}

pub fn book_row(subject: &str, item: &str, basis: BookBasis, hidden: bool, dates: BookDates) -> BookRow {
    let (when, when_basis) = dates.when();
    BookRow {
        subject_id: subject.into(), item_id: item.into(), in_book: basis.in_book(), basis, hidden_in_book: hidden, book_when_ms: when,
        when_basis: when_basis.into(), upload_at_ms: dates.upload_at_ms, item_created_at_ms: dates.item_created_at_ms, rev: 1,
        field_save: Default::default(), last_op_id: Some(OTHER.into()), last_op_hash: None,
    }
}

/// The archiver's records and the Sourcebook tables of one fake profile.
#[derive(Default)]
pub struct Tables {
    pub sb_subject: BTreeMap<String, Value>,
    pub sb_member: BTreeMap<String, Value>,
    pub sb_source: BTreeMap<String, Value>,
    pub sb_source_link: BTreeMap<String, Value>,
    pub sb_book_item: BTreeMap<String, Value>,
    pub sb_note: BTreeMap<String, Value>,
    /// (subscription id, stored as a uuid value, service, media id)
    pub membership: Vec<(String, bool, String, String)>,
    /// (service, media id) -> library item id
    pub identity: BTreeMap<(String, String), String>,
    /// (service, media id) -> published_at_ms (None: a metadata row without a date)
    pub metadata: BTreeMap<(String, String), Option<i64>>,
    /// (service, subscription id, stored as uuid, media id, published_at_ms)
    pub provider_items: Vec<(String, String, bool, String, Option<i64>)>,
    /// library item id -> (created_at_ms, file_status)
    pub library: BTreeMap<String, (i64, String)>,
}

#[derive(Clone, Default)]
pub struct FakeStore(pub Arc<Mutex<Tables>>);

fn list(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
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

fn pick(table: &BTreeMap<String, Value>, keys: &[String], present: &str) -> Value {
    json!(keys.iter().filter_map(|k| table.get(k)).filter(|r| !r[present].is_null()).cloned().collect::<Vec<_>>())
}

fn by(table: &BTreeMap<String, Value>, field: &str, value: &Value) -> Vec<Value> {
    table.values().filter(|r| &r[field] == value).cloned().collect()
}

fn count(n: usize) -> Value {
    if n == 0 { json!([]) } else { json!([{"count": n}]) }
}

impl FakeStore {
    pub fn tables(&self) -> std::sync::MutexGuard<'_, Tables> {
        self.0.lock().unwrap()
    }

    /// A library item downloaded at `created`.
    pub fn lib(&self, id: &str, created: i64) {
        self.tables().library.insert(id.into(), (created, "available".into()));
    }

    /// A member of subscription `sid` (stored as a uuid value when `uuid`), downloaded as `item`
    /// (None: not downloaded yet), with an upload date in the provider metadata.
    pub fn member(&self, sid: &str, uuid: bool, service: &str, media_id: &str, item: Option<&str>, published: Option<i64>) {
        let mut t = self.tables();
        t.membership.push((sid.into(), uuid, service.into(), media_id.into()));
        if let Some(item) = item {
            t.identity.insert((service.into(), media_id.into()), item.into());
        }
        t.metadata.entry((service.into(), media_id.into())).or_insert(published);
    }

    fn book_walk(t: &Tables, subject: &Value, hidden: bool, params: &Value, sql: &str) -> Vec<Value> {
        let mut rows: Vec<(i64, String)> = t
            .sb_book_item
            .values()
            .filter(|r| &r["subject_id"] == subject && r["in_book"] == true && r["hidden_in_book"] == hidden)
            .map(|r| (r["book_when_ms"].as_i64().unwrap(), text(&r["item_id"])))
            .collect();
        rows.sort_by(|a, b| b.cmp(a));
        let limit = book_plans::BOOK_CHUNK;
        let take = |f: &dyn Fn(&(i64, String)) -> bool| json!(rows.iter().filter(|r| f(r)).take(limit).map(|(w, i)| json!([i, w])).collect::<Vec<_>>());
        if sql.lines().count() == 2 {
            let (w, id) = (params["w"].as_i64().unwrap(), text(&params["id"]));
            vec![take(&|r| r.0 == w && r.1 < id), take(&|r| r.0 < w)]
        } else {
            vec![take(&|_| true)]
        }
    }
}

impl StorePort for FakeStore {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let t = self.0.lock().unwrap();
        let keys = list(&params["keys"]);
        Ok(match sql {
            s if s == rows::READ_SUBJECTS_SQL => vec![pick(&t.sb_subject, &keys, "subject_id")],
            s if s == rows::READ_MEMBERS_SQL => vec![pick(&t.sb_member, &keys, "group_id")],
            s if s == rows::READ_SOURCES_SQL => vec![pick(&t.sb_source, &keys, "source_key")],
            s if s == rows::READ_LINKS_SQL => vec![pick(&t.sb_source_link, &keys, "subject_id")],
            s if s == rows::READ_BOOK_SQL => vec![pick(&t.sb_book_item, &keys, "subject_id")],
            s if s == rows::READ_SUBJECT_NOTES_SQL => vec![json!(keys.iter().filter_map(|k| t.sb_note.get(k)).filter(|r| r["target_kind"] == "subject").cloned().collect::<Vec<_>>())],
            s if s == reads::all_subjects_sql() => vec![json!(t.sb_subject.values().cloned().collect::<Vec<_>>())],
            s if s == reads::LINKED_MEMBERS_SQL => vec![json!(t.sb_member.values().filter(|r| r["linked"] == true).map(|r| json!([r["group_id"], r["person_id"]])).collect::<Vec<_>>())],
            s if s == reads::LINKED_LINKS_SQL => vec![json!(t.sb_source_link.values().filter(|r| r["linked"] == true && r["listing"] != true).map(|r| json!([r["subject_id"], r["source_key"]])).collect::<Vec<_>>())],
            s if s == reads::LISTING_LINKS_SQL => vec![json!(t.sb_source_link.values().filter(|r| r["linked"] == true && r["listing"] == true).map(|r| json!([r["subject_id"], r["source_key"]])).collect::<Vec<_>>())],
            s if s == reads::members_of_sql() => vec![json!(by(&t.sb_member, "group_id", &params["g"]))],
            s if s == reads::groups_of_sql() => vec![json!(by(&t.sb_member, "person_id", &params["p"]))],
            s if s == reads::links_of_sql() => vec![json!(by(&t.sb_source_link, "subject_id", &params["s"]))],
            s if s == reads::links_of_source_sql() => vec![json!(by(&t.sb_source_link, "source_key", &params["k"]))],
            s if s == reads::similar_sql() => vec![json!(by(&t.sb_subject, "name_fold", &params["fold"]))],
            s if s == reads::item_books_sql() => vec![json!(by(&t.sb_book_item, "item_id", &params["i"]))],
            s if s == reads::BOOK_COUNTS_SQL => {
                let rows: Vec<&Value> = t.sb_book_item.values().filter(|r| r["subject_id"] == params["s"] && r["in_book"] == true).collect();
                vec![
                    count(rows.iter().filter(|r| r["hidden_in_book"] == false).count()),
                    count(rows.iter().filter(|r| r["hidden_in_book"] == true).count()),
                    count(rows.iter().filter(|r| r["hidden_in_book"] == false && r["when_basis"] == "download").count()),
                ]
            }
            s if s.starts_with("SELECT count() FROM sb_book_item WHERE subject_id = $s0") => {
                let n = s.lines().count();
                assert_eq!(s, reads::items_count_sql(n));
                (0..n).map(|i| count(t.sb_book_item.values().filter(|r| r["subject_id"] == params[format!("s{i}")] && r["in_book"] == true && r["hidden_in_book"] == false).count())).collect()
            }
            s if s.starts_with("SELECT VALUE [item_id, subject_id] FROM sb_book_item WHERE item_id IN $b0") => {
                let n = s.lines().count();
                assert_eq!(s, reads::who_sql(n));
                (0..n)
                    .map(|i| {
                        let batch = list(&params[format!("b{i}")]);
                        assert!(batch.len() <= voxvulgi_subjects::schema::IN_BATCH, "IN lists of at most 32 ids");
                        json!(t.sb_book_item.values().filter(|r| batch.contains(&text(&r["item_id"])) && r["in_book"] == true && r["hidden_in_book"] == false).map(|r| json!([r["item_id"], r["subject_id"]])).collect::<Vec<_>>())
                    })
                    .collect()
            }
            s if s.starts_with("SELECT subject_id, item_id, basis, in_book, hidden_in_book, book_when_ms, when_basis, upload_at_ms, item_created_at_ms, rev, field_save, last_op_id, last_op_hash FROM sb_book_item WHERE subject_id = $s") => {
                let limit: usize = s.rsplit("LIMIT ").next().unwrap().trim_end_matches(';').parse().unwrap();
                let after = params.get("after").map(text);
                let mut rows: Vec<&Value> = t.sb_book_item.values().filter(|r| r["subject_id"] == params["s"] && after.as_ref().is_none_or(|a| text(&r["item_id"]) > *a)).collect();
                rows.sort_by_key(|r| text(&r["item_id"]));
                vec![json!(rows.into_iter().take(limit).cloned().collect::<Vec<_>>())]
            }
            s if s == book_plans::book_when_sql(false) || s == book_plans::book_when_sql(true) => FakeStore::book_walk(&t, &params["s"], false, &params, s),
            s if s == book_plans::book_hidden_sql(false) || s == book_plans::book_hidden_sql(true) => FakeStore::book_walk(&t, &params["s"], true, &params, s),
            s if s.ends_with(archiver::MEMBERS_SQL) => {
                let sid = text(&params["sid"]);
                let as_uuid = s.starts_with("LET $sid_uuid = <uuid>$sid;");
                let mut out: Vec<Value> = t
                    .membership
                    .iter()
                    .filter(|(id, uuid, _, _)| id == &sid && (!uuid || as_uuid))
                    .map(|(_, _, service, media)| json!([service, media, t.identity.get(&(service.clone(), media.clone()))]))
                    .collect();
                // a membership row per subscription: the same item twice only through two rows
                out.dedup();
                if as_uuid { vec![Value::Null, json!(out)] } else { vec![json!(out)] }
            }
            s if s == archiver::METADATA_BY_KEY_SQL => {
                assert!(keys.len() <= voxvulgi_subjects::schema::READ_CHUNK);
                vec![json!(t.metadata.iter().filter(|((sv, m), _)| keys.contains(&metadata_key(sv, m))).map(|((sv, m), at)| json!([sv, m, at])).collect::<Vec<_>>())]
            }
            s if s == archiver::PROVIDER_ITEMS_SQL || s == archiver::PROVIDER_ITEMS_TEXT_SQL => {
                let (sid, svc) = (text(&params["sid"]), text(&params["svc"]));
                let rows = |uuid: bool| json!(t.provider_items.iter().filter(|(sv, id, u, _, _)| sv == &svc && id == &sid && *u == uuid).map(|(_, _, _, m, at)| json!([m, at])).collect::<Vec<_>>());
                if s == archiver::PROVIDER_ITEMS_SQL { vec![Value::Null, rows(true), rows(false)] } else { vec![rows(false)] }
            }
            s if s == archiver::LIBRARY_ROWS_SQL => {
                let found = |ids: Vec<String>| json!(ids.iter().filter_map(|id| t.library.get(id).filter(|(_, st)| st == "available").map(|(c, _)| json!([id, c]))).collect::<Vec<_>>());
                assert!(list(&params["u"]).iter().all(|id| is_uuid_shape(id)));
                vec![found(list(&params["u"])), found(list(&params["t"]))]
            }
            other => panic!("the fake store does not know: {other}"),
        })
    }

    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let mut t = self.0.lock().unwrap();
        let table = sql.split("type::record('").nth(1).and_then(|r| r.split('\'').next()).unwrap_or_default().to_owned();
        let rows = params["rows"].as_array().cloned().unwrap_or_default();
        let store = match table.as_str() {
            "sb_subject" => &mut t.sb_subject,
            "sb_member" => &mut t.sb_member,
            "sb_source" => &mut t.sb_source,
            "sb_source_link" => &mut t.sb_source_link,
            "sb_book_item" => &mut t.sb_book_item,
            "sb_note" => &mut t.sb_note,
            other => panic!("unknown commit table {other}"),
        };
        let current: Vec<u64> = rows.iter().map(|r| store.get(r["key"].as_str().unwrap()).and_then(|row| row["rev"].as_u64()).unwrap_or(0)).collect();
        let expected: Vec<u64> = rows.iter().map(|r| r["expected_rev"].as_u64().unwrap()).collect();
        if current == expected {
            for row in &rows {
                let slot = store.entry(row["key"].as_str().unwrap().to_owned()).or_insert_with(|| json!({}));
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
    pub lines: Vec<EntryDraft>,
}

/// The host side of a run: the save sequence in small, subscriptions and titles as set, identities
/// from the fake library.
#[derive(Default)]
pub struct FakeHost {
    pub store: FakeStore,
    pub subs: Mutex<Vec<SubscriptionRef>>,
    pub titles: Mutex<HashMap<String, Vec<String>>>,
    pub saves: Mutex<Vec<SaveRecord>>,
    counter: AtomicUsize,
}

impl FakeHost {
    pub fn new(store: &FakeStore) -> FakeHost {
        FakeHost { store: store.clone(), ..FakeHost::default() }
    }

    pub fn subscribe(&self, service: &str, sid: &str, url: &str, title: &str) {
        self.subs.lock().unwrap().push(SubscriptionRef {
            service: service.into(), subscription_id: sid.into(), title: title.into(), source_url: url.into(), canonical_profile_id: None, active: true, last_checked_at_ms: None,
        });
    }

    pub fn title(&self, item: &str, title: &str) {
        self.titles.lock().unwrap().insert(item.into(), vec![title.into()]);
    }

    /// Journal lines written so far.
    pub fn lines(&self) -> usize {
        self.saves.lock().unwrap().iter().map(|s| s.lines.len()).sum()
    }

    pub fn saves_count(&self) -> usize {
        self.saves.lock().unwrap().len()
    }
}

impl SyncHost for FakeHost {
    fn subscriptions(&self) -> Result<Vec<SubscriptionRef>, SbError> {
        Ok(self.subs.lock().unwrap().clone())
    }

    fn titles(&self, item_ids: &[String]) -> Result<HashMap<String, Vec<String>>, SbError> {
        let titles = self.titles.lock().unwrap();
        Ok(item_ids.iter().filter_map(|id| titles.get(id).map(|t| (id.clone(), t.clone()))).collect())
    }

    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        let t = self.store.tables();
        Ok(ids.iter().filter_map(|id| t.library.get(id).map(|(created, _)| ItemIdentity { created_at_ms: *created, ..identity(id) })).collect())
    }

    fn save(&self, _command: &'static str, _items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError> {
        for _ in 0..4 {
            let plan = match plan()? {
                PlanOutcome::Planned(plan) => plan,
                _ => return Ok(SavedChunk::default()),
            };
            let results = self.store.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            if commit_outcome(&plan, &results)? == CommitOutcome::Applied {
                self.saves.lock().unwrap().push(SaveRecord { lines: plan.entries.clone() });
                return Ok(SavedChunk { applied: true, seqs: (1..=plan.entries.len() as u64).collect() });
            }
        }
        Err(SbError::new(ErrorCode::StoreConflict, "Other changes kept reaching these items at the same time; try again."))
    }

    fn new_ids(&self, n: usize) -> Vec<String> {
        (0..n).map(|_| format!("{:08x}-0000-4000-8000-000000000000", self.counter.fetch_add(1, Ordering::SeqCst))).collect()
    }
}

/// Runs one planner through the host's save (as the host's commands do).
pub fn save_now(host: &FakeHost, plan: &mut dyn FnMut(&SaveContext) -> Result<PlanOutcome, SbError>) -> SavedChunk {
    let mut wrapped = || plan(&voxvulgi_subjects::sync::save_context(host, 1_764_000_000_000));
    host.save("test", 1, &CancelFlag::default(), &mut wrapped).unwrap()
}

/// Makes a subject through its planner and the host's save.
pub fn make_subject(host: &FakeHost, id: &str, kind: SubjectKind, names: &[(&str, bool)]) {
    let input: Vec<(String, bool)> = names.iter().map(|(n, m)| (n.to_string(), *m)).collect();
    let saved = save_now(host, &mut |ctx| voxvulgi_subjects::plan::plan_subject_define(id, None, &input, kind, None, 0, None, true, ctx));
    assert!(saved.applied, "subject {id} made");
}

/// A person into a group (or out).
pub fn set_member(host: &FakeHost, group: &str, person: &str, linked: bool) {
    let port: &dyn StorePort = &host.store;
    save_now(host, &mut |ctx| {
        let g = reads::subject_row(port, group)?.unwrap();
        let p = reads::subject_row(port, person)?.unwrap();
        voxvulgi_subjects::plan::plan_member(&g, &p, reads::member_row(port, group, person)?.as_ref(), linked, ctx)
    });
}

/// The ids in a subject's book (in_book true, read straight from the fake table).
pub fn in_book(store: &FakeStore, subject: &str) -> std::collections::BTreeSet<String> {
    store.tables().sb_book_item.values().filter(|r| r["subject_id"] == subject && r["in_book"] == true).map(|r| text(&r["item_id"])).collect()
}

/// Every book row of a subject (any state).
pub fn rows_of(store: &FakeStore, subject: &str) -> Vec<Value> {
    store.tables().sb_book_item.values().filter(|r| r["subject_id"] == subject).cloned().collect()
}

pub fn no_progress() -> impl Fn(voxvulgi_subjects::sync::Progress) {
    |_| {}
}

/// The hyphenated 8-4-4-4-12 hex form, any case.
pub fn is_uuid_shape(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36 && bytes.iter().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => *b == b'-',
        _ => b.is_ascii_hexdigit(),
    })
}
