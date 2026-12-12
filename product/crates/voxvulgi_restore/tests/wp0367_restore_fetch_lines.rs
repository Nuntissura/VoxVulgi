//! WP-0367 (decision restore, A19; lead ruling R2 (b)): restore skips the two fetch kinds. Profile A
//! holds every value kind (the WP-0365 bring-in rig's 18 and the WP-0362 calendar rig's 8, on the
//! pinned SurrealDB 4.0.1 server); its safety copy is written twice, once as it is and once with
//! `fetch.capture` and `fetch.second` lines and voids of some of them among its lines; each copy is
//! restored into a fresh profile B. The reports (but the copy's own line counts) and every row
//! restore writes are equal. And the binding rule of `voxvulgi_journal::binding::has_value_lines`:
//! fetch lines count as value lines, so an unbound copy holding only checkpoints, voids and fetch
//! lines over an empty store decides "foreign".

#[path = "../../voxvulgi_sourcebook/tests/support/store.rs"]
mod store;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Map, Value};
use store::Store;
use voxvulgi_adopt::rows::{batch_id_of, capture_id, BatchRow, CaptureRow};
use voxvulgi_adopt::{plan_batch, plan_captures, ADOPT_SCHEMA};
use voxvulgi_annotations::tags::{TagKind, TagRow, READ_TAGS_SQL};
use voxvulgi_annotations::{commit_outcome, plan_hash_set, plan_hidden_set, plan_note_set, plan_removed_set, CommitOutcome, ItemIdentity, NoteTarget, PlanOutcome, SaveContext};
use voxvulgi_calendar::plans::{empty_event, new_placement, plan_attachment, plan_event_confirm, plan_event_define, plan_event_origin, plan_event_state, plan_import_record, plan_placements, plan_vault_links, PlacementWant};
use voxvulgi_calendar::rows::{attachment_id_of, event_id_of, import_id_of};
use voxvulgi_calendar::{AttachmentRow, EventRow, ImportRow, OriginRow, VaultLinkRow, CALENDAR_SCHEMA};
use voxvulgi_journal::binding::decide;
use voxvulgi_journal::{Journal, JournalConfig};
use voxvulgi_kernel::when::{Precision, When};
use voxvulgi_kernel::{CancelFlag, EntryDraft, EntryKind, ErrorCode, SbError, StorePort};
use voxvulgi_restore::ladder::read_item_rows;
use voxvulgi_restore::{run_restore, Env, PictureSource, Registrar, RestoreInput, RestoreReport, SaveSummary, Saver};
use voxvulgi_subjects::plan::{plan_book, plan_member, plan_source_def, plan_source_defs, plan_source_link, plan_subject_define, SourceDefInput};
use voxvulgi_subjects::rows::{source_rows, subject_rows_by_key};
use voxvulgi_subjects::{profile_link, source_key, BookBasis, BookDates, SubjectKind, SubjectRow};

fn id(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn ctx(n: u32) -> SaveContext {
    SaveContext { save_id: id(5_000 + n), op_id: id(6_000 + n), op_hash: format!("{n:064x}"), actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000 }
}

fn test_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wp0367_restore").join(format!("{name}_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn store() -> Store {
    let store = Store::start();
    store.define(ADOPT_SCHEMA).unwrap();
    store.define(CALENDAR_SCHEMA).unwrap();
    store
}

fn save(store: &Store, outcome: PlanOutcome, drafts: &mut Vec<EntryDraft>) {
    let PlanOutcome::Planned(plan) = outcome else { panic!("nothing planned") };
    let results = store.commit(plan.commit_sql, plan.params.clone()).unwrap();
    assert_eq!(commit_outcome(&plan, &results).unwrap(), CommitOutcome::Applied);
    drafts.extend(plan.entries);
}

fn identity(item: &str, path: &str) -> ItemIdentity {
    ItemIdentity { item_id: item.into(), media_path: Some(path.into()), service: None, media_id: None, hash: None, created_at_ms: 3 }
}

fn subject(store: &Store, sid: &str) -> SubjectRow {
    subject_rows_by_key(store, &[sid.to_owned()]).unwrap().remove(0)
}

/// Register-by-hash on profile B with the test's own ids (in order, so both restores match).
struct RegisterB<'a> {
    store: &'a Store,
    made: Mutex<u32>,
}

impl Registrar for RegisterB<'_> {
    fn register(&self, path: &Path, sha256: &str, _size: u64) -> Result<String, SbError> {
        let mut made = self.made.lock().unwrap();
        let item = id(900 + *made);
        let path = path.to_string_lossy().into_owned();
        self.store.lib(&item, 5, &path, true);
        let PlanOutcome::Planned(plan) = plan_hash_set(&identity(&item, &path), sha256, None, &ctx(800 + *made))? else { panic!("a new hash") };
        let results = self.store.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
        assert_eq!(commit_outcome(&plan, &results)?, CommitOutcome::Applied);
        *made += 1;
        Ok(item)
    }
}

struct SaveB<'a> {
    store: &'a Store,
}

impl Saver for SaveB<'_> {
    fn save(&self, _command: &'static str, _items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveSummary, SbError> {
        for _ in 0..4 {
            let PlanOutcome::Planned(plan) = plan()? else { return Ok(SaveSummary::default()) };
            let results = self.store.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            if commit_outcome(&plan, &results)? == CommitOutcome::Applied {
                return Ok(SaveSummary { applied: true, seqs: Vec::new(), retries: 0 });
            }
        }
        Err(SbError::new(ErrorCode::StoreConflict, "conflict"))
    }
}

struct NoPictures;

impl PictureSource for NoPictures {
    fn pictures_without_hash(&self, _: Option<&str>, _: usize) -> Result<Vec<(String, String)>, SbError> {
        Ok(Vec::new())
    }
}

/// Profile A's lines of every value kind (the WP-0365 and WP-0362 rigs, condensed) and its store
/// folder of three pictures laid out `<3 hex>/<scrape id>.jpg`.
fn every_kind() -> (Vec<EntryDraft>, PathBuf) {
    let a = store();
    let mut drafts = Vec::new();
    let store_dir = test_dir("store_a");
    let mut pictures = Vec::new();
    for i in 1..=3u32 {
        let bytes = format!("picture {i} of the old job").into_bytes();
        let (item, scrape) = (id(100 + i), hex_sha(&bytes));
        let file = voxvulgi_handoff::capture::store_path(&store_dir, &scrape, "jpg");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        a.lib(&item, 3, &file.to_string_lossy(), true);
        save(&a, plan_hash_set(&identity(&item, &file.to_string_lossy()), &scrape, None, &ctx(i)).unwrap(), &mut drafts);
        pictures.push((item, scrape, file.to_string_lossy().into_owned()));
    }
    // the bring-in records, a hide and the roster's X sources
    let batch = BatchRow {
        batch_id: batch_id_of("task_cwb_isrc_0007_fixture_j1"), label: "task_cwb_isrc_0007_fixture_j1".into(), format: "scrape job lists v1".into(),
        root_display: "D:\\x".into(), store_root: store_dir.to_string_lossy().into_owned(), lists: json!({"media_items": {"sha256": "ab".repeat(32), "rows": 3}}),
        state: "done".into(), runs: 1, started_at_ms: 1_764_000_000_000, finished_at_ms: Some(1_764_000_100_000), planned: 3, failed: 0,
        rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, book_subject_id: None,
    };
    save(&a, plan_batch(&a, &batch, &ctx(10)).unwrap(), &mut drafts);
    let captures: Vec<CaptureRow> = pictures.iter().enumerate().map(|(i, (item, scrape, _))| CaptureRow {
        capture_id: capture_id(&batch.batch_id, scrape), batch_id: batch.batch_id.clone(), scrape_id: scrape.clone(), item_id: item.clone(),
        lane: if i == 1 { "rejects" } else { "kept" }.into(), lanes: vec![if i == 1 { "rejects" } else { "kept" }.into()], file_type: "jpg".into(), size: 25, how: "link".into(),
        claims_json: format!(r#"[{{"ledger":"media_items","line":{i}}}]"#), claims_dropped: 0, claim_day: 20250923, claim_day_basis: Some("event_date".into()),
        listed: true, ledger_hash_differs: false, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    }).collect();
    save(&a, plan_captures(&a, &batch, &captures, &ctx(11)).unwrap(), &mut drafts);
    let p2 = identity(&pictures[1].0, &pictures[1].2);
    let row = read_item_rows(&a, &[p2.item_id.clone()]).unwrap().remove(&p2.item_id);
    save(&a, plan_hidden_set(&[(p2, row)], true, &ctx(12)).unwrap(), &mut drafts);
    let accounts = [SourceDefInput { service: "x".into(), profile_link: "x:@summer_fansite".into(), profile_id: Some("123450".into()), label: "Summer_Fansite".into(), via: "old_job".into(), state: "out_of_reach".into() }];
    save(&a, plan_source_defs(&a, &accounts, &ctx(13)).unwrap(), &mut drafts);
    // notes, removal, tags, subjects, members, sources, links, books
    let p1 = identity(&pictures[0].0, &pictures[0].2);
    let none: Option<voxvulgi_annotations::NoteRow> = None;
    save(&a, plan_note_set(p1.clone(), "the first picture", 0, none.as_ref(), &ctx(20)).unwrap(), &mut drafts);
    a.lib(&id(105), 3, "m/p5.mkv", true);
    save(&a, plan_removed_set(&[(identity(&id(105), "m/p5.mkv"), None, true)], &ctx(21)).unwrap(), &mut drafts);
    let (tag, album) = (id(201), id(202));
    save(&a, voxvulgi_annotations::tags::plan_tag_define(&tag, TagKind::Tag, None, None, "stage", 0, &ctx(22)).unwrap(), &mut drafts);
    save(&a, voxvulgi_annotations::tags::plan_tag_define(&album, TagKind::Album, None, None, "best of", 0, &ctx(23)).unwrap(), &mut drafts);
    let tags: Vec<TagRow> = serde_json::from_value(a.sql(READ_TAGS_SQL, json!({"tag_ids": [tag.clone(), album.clone()]})).remove(0)).unwrap();
    let row_of = |t: &str| tags.iter().find(|r| r.tag_id == t).unwrap().clone();
    save(&a, voxvulgi_annotations::tags::plan_tag_links(&[(p1.clone(), None, None)], &row_of(&tag), true, &ctx(24)).unwrap(), &mut drafts);
    let key = voxvulgi_annotations::order_key::key_between(None, None).unwrap();
    save(&a, voxvulgi_annotations::tags::plan_tag_links(&[(p1.clone(), None, Some(key))], &row_of(&album), true, &ctx(25)).unwrap(), &mut drafts);
    let (s, g) = (id(301), id(302));
    save(&a, plan_subject_define(&s, None, &[("Summer".to_owned(), true)], SubjectKind::Person, Some("2004-02-29"), 0, None, true, &ctx(26)).unwrap(), &mut drafts);
    save(&a, plan_subject_define(&g, None, &[("ODD YOUTH".to_owned(), true)], SubjectKind::Group, None, 0, None, true, &ctx(27)).unwrap(), &mut drafts);
    save(&a, plan_member(&subject(&a, &g), &subject(&a, &s), None, true, &ctx(28)).unwrap(), &mut drafts);
    let link = profile_link("youtube", "https://www.youtube.com/@ODD_YOUTH/shorts", None);
    save(&a, plan_source_def(None, &link, "ODD YOUTH shorts", &ctx(29)).unwrap(), &mut drafts);
    let source = source_rows(&a, &[source_key(&link.link)]).unwrap().remove(0);
    save(&a, plan_source_link(&subject(&a, &s), &source, None, true, &ctx(30)).unwrap(), &mut drafts);
    let dates = BookDates { upload_at_ms: None, item_created_at_ms: 3 };
    save(&a, plan_book(&[(p1.clone(), None, Some(BookBasis::new([], [], true)), Some(true), dates)], &subject(&a, &s), &ctx(31)).unwrap(), &mut drafts);
    save(&a, plan_note_set(NoteTarget::Subject(s.clone()), "from the old job", 0, none.as_ref(), &ctx(32)).unwrap(), &mut drafts);
    // the calendar kinds: an import, two events, an origin, a confirm, a merge, a vault link, a
    // placement and a link attachment
    let task = "task_cwb_isrc_0007_fixture_j1";
    let import_id = import_id_of(task);
    let import = ImportRow {
        import_id: import_id.clone(), label: "job 0007".into(), task_id: task.into(), files_json: r#"[{"name":"event_registry.jsonl","rows":2}]"#.into(),
        subject_id: Some(s.clone()), counts_json: r#"{"events":1}"#.into(), state: "active".into(), rows_without_event_json: "[]".into(), runs: 1,
        started_at_ms: 1, finished_at_ms: Some(2), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    };
    save(&a, plan_import_record(&a, &[import], &ctx(40)).unwrap(), &mut drafts);
    let when = serde_json::to_string(&json!({"start": When::new("2024-11-30", Precision::Date), "end": null})).unwrap();
    let event = |origin_key: &str, origin: &str, name: &str| EventRow {
        event_id: event_id_of(origin_key), origin: origin.into(), name: name.into(), kind: "fansign".into(), when_json: when.clone(), precision: "date".into(),
        earliest_day: 20241130, latest_day: 20241130, sort_day: 20241130, zone: Some("Asia/Seoul".into()), venue: None, city: Some("Seoul".into()),
        subjects_json: serde_json::to_string(&[&s]).unwrap(), ..empty_event()
    };
    let e1 = EventRow { import_id: Some(import_id.clone()), label_basis: Some("authority".into()), ..event(&format!("job\n{task}\nold-1"), "job", "SUMMER fansign") };
    let e2 = event(&format!("quick\n{}", id(402)), "quick", "fansign again");
    save(&a, plan_event_define(&a, &[e1.clone(), e2.clone()], &ctx(41)).unwrap(), &mut drafts);
    let origin = OriginRow {
        event_id: e1.event_id.clone(), origin_key: format!("job\n{task}\nold-1"), import_id: Some(import_id.clone()), label_basis: Some("authority".into()), folded: false,
        raw_json: r#"[{"event_label":"x:@summer"}]"#.into(), source_label: "event_registry.jsonl line 1".into(), rows: 1, truncated: false,
        rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    };
    save(&a, plan_event_origin(&a, &[origin], &ctx(42)).unwrap(), &mut drafts);
    save(&a, plan_event_confirm(&a, &[EventRow { confirm_state: "confirmed".into(), ..e1.clone() }], &ctx(43)).unwrap(), &mut drafts);
    save(&a, plan_event_state(&a, &[EventRow { state: "merged".into(), merged_into: Some(e1.event_id.clone()), ..e2.clone() }], &ctx(44)).unwrap(), &mut drafts);
    let vault = VaultLinkRow { vault_id: "summer.2024-11-30.fansign".into(), subject_id: Some(s.clone()), by: "operator".into(), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None };
    save(&a, plan_vault_links(&a, &[vault], &ctx(45)).unwrap(), &mut drafts);
    let want = PlacementWant { row: new_placement(&e1.event_id, &pictures[2].0, "confirmed", "operator", e1.sort_day), identity: identity(&pictures[2].0, &pictures[2].2) };
    save(&a, plan_placements(&a, &[want], &ctx(46)).unwrap(), &mut drafts);
    let attachment = AttachmentRow {
        attachment_id: attachment_id_of(&e1.event_id, "https://example.com/summer?x=1"), event_id: e1.event_id.clone(), kind: "link".into(),
        link: Some("https://example.com/summer?x=1".into()), scrape_id: None, file_type: None, size: None, state: "active".into(), added_at_ms: 1, rev: 0,
        field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, actor: None, created_at_ms: 0, updated_at_ms: 0,
    };
    save(&a, plan_attachment(&a, &[attachment], &ctx(47)).unwrap(), &mut drafts);
    let mut kinds: Vec<EntryKind> = drafts.iter().map(|d| d.kind).collect();
    kinds.sort();
    kinds.dedup();
    assert_eq!(kinds, { let mut all = EntryKind::VALUE_KINDS.to_vec(); all.sort(); all }, "the copy holds every value kind");
    (drafts, store_dir)
}

/// The SHA-256 of `bytes` (this crate has no hashing dependency of its own: through a scratch file
/// and the hand-off crate's streamed hash).
fn hex_sha(bytes: &[u8]) -> String {
    let scratch = test_dir("hash").join("bytes.bin");
    std::fs::write(&scratch, bytes).unwrap();
    voxvulgi_handoff::sha256_file(&scratch, &|| false).unwrap().0
}

/// A fetch line of `kind` for the picture `n` (interface.kernel.journal_kinds; 64-hex ids).
fn fetch_draft(kind: EntryKind, n: u32) -> EntryDraft {
    let scrape = format!("{:064x}", 0xfe7c_0000u64 + u64::from(n));
    let link = format!("http://127.0.0.1:9/{n}.jpg");
    let mut key = Map::new();
    key.insert("fetch_id".into(), json!(format!("{:064x}", 0xf1d0_0000u64 + u64::from(n))));
    key.insert("scrape_id".into(), json!(scrape));
    let mut after = json!({"type": "jpg", "size": 25, "picture_link": link, "page_link": "http://127.0.0.1:9/", "source_id": "s1", "source_url": "http://127.0.0.1:9/", "job_id": id(77), "event_id": null, "reason": null});
    if kind == EntryKind::FetchSecond {
        after["item_id"] = json!(id(101));
    } else {
        after["store_path"] = json!(format!("{}/{scrape}.jpg", &scrape[..3]));
    }
    EntryDraft { kind, key, field: kind.field().unwrap().into(), rev: 1, after, save_id: id(7_000 + n), op_id: Some(id(7_500 + n)), actor: "voxvulgi".into(), actor_verified: true, at_ms: 1_764_000_000_000 }
}

/// The safety copy of `drafts`; with `fetch`, fetch lines after the first third and at the end,
/// and voids of two of them.
fn copy(name: &str, drafts: &[EntryDraft], fetch: bool) -> PathBuf {
    let dir = test_dir(name);
    let primary = dir.join("primary");
    let journal = Journal::open(JournalConfig::new(primary.clone(), dir.join("mirror"))).unwrap();
    let third = drafts.len() / 3;
    journal.append(&drafts[..third]).unwrap();
    if fetch {
        let seqs = journal.append(&[fetch_draft(EntryKind::FetchCapture, 1), fetch_draft(EntryKind::FetchSecond, 2), fetch_draft(EntryKind::FetchCapture, 3)]).unwrap();
        journal.append_void(&[seqs[2].seq], "voxvulgi", 1_764_000_000_000).unwrap();
    }
    journal.append(&drafts[third..]).unwrap();
    if fetch {
        let seqs = journal.append(&[fetch_draft(EntryKind::FetchSecond, 4), fetch_draft(EntryKind::FetchCapture, 5)]).unwrap();
        journal.append_void(&[seqs[0].seq], "voxvulgi", 1_764_000_000_000).unwrap();
    }
    primary
}

/// A restore of `copy` into a fresh profile B (p5's library item, the pictures folder): the
/// report as JSON and every row restore writes.
fn restore_into_fresh_b(copy: &Path, pictures: &Path) -> (Value, Value) {
    let b = store();
    // B's schema step defines both tables (WP-0367; sb_image_source by the gates crate)
    b.define(voxvulgi_adopt::FETCH_SCHEMA).unwrap();
    b.define(&["DEFINE TABLE IF NOT EXISTS sb_image_source TYPE NORMAL SCHEMALESS PERMISSIONS NONE;"]).unwrap();
    b.lib(&id(105), 3, "m/p5.mkv", true);
    let registrar = RegisterB { store: &b, made: Mutex::new(0) };
    let saver = SaveB { store: &b };
    let data_root = test_dir("data_b");
    let env = Env {
        port: &b, saver: &saver, registrar: &registrar, pictures: &NoPictures, isolated_root: None, data_root: Some(data_root),
        now_ms: &|| 1_764_000_500_000, after_run: &|_: &[String]| {},
    };
    let input = RestoreInput { source_dir: copy.to_string_lossy().into_owned(), pictures_dir: Some(pictures.to_string_lossy().into_owned()), path_prefixes: vec![], allow_partial: false };
    let report: RestoreReport = run_restore(&env, &input, false, &|_| {}, &CancelFlag::new()).unwrap();
    let tables = ["sb_capture", "sb_adopt_batch", "sb_item", "sb_note", "tag", "library_item_tag", "sb_subject", "sb_member", "sb_source", "sb_source_link", "sb_book_item",
        "library_item", "sb_event", "sb_event_origin", "sb_event_subject", "sb_placement", "sb_attachment", "sb_cal_import", "sb_vault_link", "sb_fetched", "sb_image_source"];
    // the per-save ids and times restore writes are its own each run; `added_at_ms` of a restored
    // attachment is its line's seq in the copy (voxvulgi_calendar restore.rs:337), which moves by
    // the lines inserted before it whatever their kind; everything else must match
    let volatile = ["field_save", "last_op_id", "last_op_hash", "updated_at_ms", "actor", "save_id", "op_id", "added_at_ms"];
    let rows: Vec<Value> = tables.iter().map(|t| {
        let mut rows = b.sql(&format!("SELECT * FROM {t} ORDER BY id;"), json!({})).remove(0);
        for row in rows.as_array_mut().into_iter().flatten() {
            if let Some(map) = row.as_object_mut() {
                for key in volatile {
                    map.remove(key);
                }
            }
        }
        json!({"table": t, "rows": rows})
    }).collect();
    let mut report = serde_json::to_value(&report).unwrap();
    for key in ["source", "last_seq_used", "elapsed_ms"] {
        report.as_object_mut().unwrap().remove(key);
    }
    (report, json!(rows))
}

#[test]
fn wp0367_restore_skips_fetch_lines() {
    let (drafts, pictures) = every_kind();
    let plain = copy("copy_plain", &drafts, false);
    let with_fetch = copy("copy_fetch", &drafts, true);
    let (report_plain, rows_plain) = restore_into_fresh_b(&plain, &pictures);
    let (report_fetch, rows_fetch) = restore_into_fresh_b(&with_fetch, &pictures);
    assert_eq!(report_fetch, report_plain, "the same report");
    assert_eq!(rows_fetch, rows_plain, "the same rows");
    assert!(report_plain["per_kind"].get("fetch.capture").is_none() && report_plain["per_kind"].get("fetch.second").is_none());
    assert_eq!(report_plain["unknown_kind_lines"], json!(0), "the fetch kinds are known kinds, skipped");
    let fetched = rows_fetch.as_array().unwrap().iter().filter(|t| ["sb_fetched", "sb_image_source"].contains(&t["table"].as_str().unwrap()));
    assert!(fetched.into_iter().all(|t| t["rows"].as_array().is_none_or(|r| r.is_empty())), "no sb_fetched or sb_image_source row");
    assert_eq!(report_plain["registered"], json!(3), "the pictures come back by hash");
}

#[test]
fn wp0367_fetch_lines_count_as_value_lines_for_binding() {
    // Lead ruling R2 (b): voxvulgi_journal binding.rs:36 counts a line whose kind has a field as a
    // value line, so fetch lines count. An unbound copy (no store id: written before WP-0364)
    // holding only checkpoints, voids and fetch lines over an empty store is "foreign", as a copy
    // holding any other saved line is; the same copy without the fetch lines is "adopted".
    let open = |name: &str| {
        let dir = test_dir(name);
        Journal::open(JournalConfig::new(dir.join("primary"), dir.join("mirror"))).unwrap()
    };
    let fetch_only = open("bind_fetch");
    fetch_only.checkpoint(Default::default(), 1).unwrap();
    let seqs = fetch_only.append(&[fetch_draft(EntryKind::FetchCapture, 1), fetch_draft(EntryKind::FetchSecond, 2)]).unwrap();
    fetch_only.append_void(&[seqs[0].seq], "voxvulgi", 2).unwrap();
    fetch_only.checkpoint(Default::default(), 3).unwrap();
    assert!(fetch_only.bound_store_id().is_none());
    assert!(voxvulgi_journal::binding::has_value_lines(&fetch_only));
    assert_eq!(decide(&fetch_only, "store-a", || false), ("foreign", false));
    assert_eq!(decide(&fetch_only, "store-a", || true), ("adopted", true), "a store with rows adopts it");
    let without = open("bind_plain");
    without.checkpoint(Default::default(), 1).unwrap();
    without.append_void(&[1], "voxvulgi", 2).unwrap();
    without.checkpoint(Default::default(), 3).unwrap();
    assert!(!voxvulgi_journal::binding::has_value_lines(&without));
    assert_eq!(decide(&without, "store-a", || false), ("adopted", true));
    // a bound copy (every WP-0367 build binds its copy before any fetch line) is decided by its id
    let bound = open("bind_bound");
    bound.set_store_id("store-a");
    bound.checkpoint(Default::default(), 1).unwrap();
    bound.append(&[fetch_draft(EntryKind::FetchCapture, 1)]).unwrap();
    assert_eq!(decide(&bound, "store-a", || false), ("bound", false));
}
