//! WP-0365 (lead decision restore, VV-0365-TD-029, TD-030; A22 at crate level): restore of the
//! bring-in records from a safety copy into another profile, on the pinned SurrealDB 4.0.1 server.
//! Profile A brought in four pictures of one old job (one also in the rejects folder, hidden; the
//! roster's two X accounts out of reach) and holds every other kind; its safety copy is restored
//! into a fresh profile B whose pictures folder is a copy of A's store laid out
//! `<3 hex>/<scrape id>.<type>` holding three of the four pictures. Checked: pictures registered by
//! hash, batch rows then capture rows with `item_id` mapped by scrape id to B's own items, the
//! capture of the missing picture counted `item_not_found` and never written, the reject's hide
//! and the X sources restored, a preview that writes nothing with the run's counts, every one of
//! the 18 journaled kinds counted with `restored + already + kept + not_matched = in_copy`, a
//! second restore that writes no row and no line, and the rebuild case: B without the pictures,
//! then the same job brought in again gives the same capture and batch rows, after which a restore
//! writes nothing; and a capture whose scrape id no source item names maps through this profile's
//! own `sb_item.hash`.

#[path = "../../voxvulgi_sourcebook/tests/support/store.rs"]
mod store;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Value};
use store::Store;
use voxvulgi_adopt::rows::{batch_id_of, capture_id, read_batches, read_captures, BatchRow, CaptureRow};
use voxvulgi_adopt::{plan_batch, plan_captures, ADOPT_SCHEMA};
use voxvulgi_annotations::tags::{TagKind, TagRow, READ_TAGS_SQL};
use voxvulgi_annotations::{commit_outcome, plan_hash_set, plan_hidden_set, plan_note_set, plan_removed_set, CommitOutcome, ItemIdentity, NoteTarget, PlanOutcome, SaveContext};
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
    let dir = std::env::current_exe().unwrap().parent().unwrap().join("wp0365_restore_test_dirs").join(format!("{name}_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn adopt_store() -> Store {
    let store = Store::start();
    store.define(ADOPT_SCHEMA).unwrap();
    store
}

/// Commits a plan in `store` and keeps its lines for the safety copy.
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

/// Register-by-hash on profile B: a new library item at the picture's path with its `sb_item.hash`
/// (the host's register_one; here the test's own ids).
struct RegisterB<'a> {
    store: &'a Store,
    made: Mutex<Vec<(String, String)>>,
}

impl Registrar for RegisterB<'_> {
    fn register(&self, path: &Path, sha256: &str, _size: u64) -> Result<String, SbError> {
        let mut made = self.made.lock().unwrap();
        let item = id(900 + made.len() as u32);
        let path = path.to_string_lossy().into_owned();
        self.store.lib(&item, 5, &path, true);
        let PlanOutcome::Planned(plan) = plan_hash_set(&identity(&item, &path), sha256, None, &ctx(800 + made.len() as u32))? else { panic!("a new hash") };
        let results = self.store.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
        assert_eq!(commit_outcome(&plan, &results)?, CommitOutcome::Applied);
        made.push((sha256.to_owned(), item.clone()));
        Ok(item)
    }
}

impl RegisterB<'_> {
    fn item_of(&self, hash: &str) -> Option<String> {
        self.made.lock().unwrap().iter().find(|(h, _)| h == hash).map(|(_, i)| i.clone())
    }
}

/// Profile B's save sequence: plan, commit, check; the kinds of each save in order.
struct SaveB<'a> {
    store: &'a Store,
    saves: Mutex<Vec<Vec<&'static str>>>,
}

impl Saver for SaveB<'_> {
    fn save(&self, _command: &'static str, _items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveSummary, SbError> {
        for _ in 0..4 {
            let PlanOutcome::Planned(plan) = plan()? else { return Ok(SaveSummary::default()) };
            let results = self.store.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            if commit_outcome(&plan, &results)? == CommitOutcome::Applied {
                self.saves.lock().unwrap().push(plan.entries.iter().map(|e| e.kind.as_str()).collect());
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

/// One brought-in picture of profile A.
struct Picture {
    item: String,
    hash: String,
    file: PathBuf,
}

/// Profile A: four pictures brought in from one job (p2 also a reject, hidden; p4 later missing
/// from B's pictures folder), the roster's two X accounts, and every other kind: an item note,
/// a removed mark (p5, a library item both profiles hold), a tag and an album with a position,
/// two subjects with a member, a YouTube source linked to Summer, Summer's book of p1 (hidden
/// there) and a note on Summer. Answers A's safety copy, the pictures, and A's batch and captures.
struct Rig {
    primary: PathBuf,
    pictures: Vec<Picture>,
    batch: BatchRow,
    captures: Vec<CaptureRow>,
}

fn rig() -> Rig {
    rig_with(None)
}

/// The rig; with `no_hash_line` the copy leaves out that picture's `item.hash` line, so no source
/// item names its scrape id.
fn rig_with(no_hash_line: Option<usize>) -> Rig {
    let a = adopt_store();
    let mut drafts = Vec::new();
    let store_dir = test_dir("store_a");
    let mut pictures = Vec::new();
    for i in 1..=4u32 {
        let scratch = store_dir.join(format!("p{i}.bin"));
        std::fs::write(&scratch, format!("picture {i} of the old job").as_bytes()).unwrap();
        let (hash, _) = voxvulgi_handoff::sha256_file(&scratch, &|| false).unwrap();
        let file = store_dir.join(&hash[..3]).join(format!("{hash}.jpg"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::copy(&scratch, &file).unwrap();
        let item = id(100 + i);
        a.lib(&item, 3, &file.to_string_lossy(), true);
        save(&a, plan_hash_set(&identity(&item, &file.to_string_lossy()), &hash, None, &ctx(i)).unwrap(), &mut drafts);
        pictures.push(Picture { item, hash, file });
    }
    let running = |state: &str| BatchRow {
        batch_id: batch_id_of("task_cwb_isrc_0007_fixture_j1"), label: "task_cwb_isrc_0007_fixture_j1".into(), format: "scrape job lists v1".into(),
        root_display: "D:\\x".into(), store_root: store_dir.to_string_lossy().into_owned(),
        lists: json!({"media_items": {"sha256": "ab".repeat(32), "rows": 4}, "sub1080": null, "roster": {"sha256": "cd".repeat(32), "accounts": 2}}),
        state: state.into(), runs: 1, started_at_ms: 1_764_000_000_000, finished_at_ms: (state == "done").then_some(1_764_000_100_000), planned: 4, failed: 0,
        rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, book_subject_id: None,
    };
    save(&a, plan_batch(&a, &running("running"), &ctx(10)).unwrap(), &mut drafts);
    let lanes = [vec!["kept"], vec!["kept", "rejects"], vec!["small"], vec!["kept"]];
    let batch = running("running");
    let captures: Vec<CaptureRow> = pictures.iter().zip(lanes).enumerate().map(|(i, (p, lanes))| CaptureRow {
        capture_id: capture_id(&batch.batch_id, &p.hash), batch_id: batch.batch_id.clone(), scrape_id: p.hash.clone(), item_id: p.item.clone(),
        lane: if lanes.contains(&"rejects") { "rejects".into() } else { lanes[0].into() }, lanes: lanes.iter().map(|l| (*l).to_owned()).collect(),
        file_type: "jpg".into(), size: 25, how: "link".into(),
        claims_json: format!(r#"[{{"ledger":"media_items","line":{},"source":{{"event_date":"2025-09-23","seed_id":"01_seed_kpopping_260404"}}}}]"#, i + 1),
        claims_dropped: 0, claim_day: 20250923, claim_day_basis: Some("event_date".into()), listed: true, ledger_hash_differs: false,
        rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    }).collect();
    save(&a, plan_captures(&a, &batch, &captures, &ctx(11)).unwrap(), &mut drafts);
    let p2 = &pictures[1];
    let row = read_item_rows(&a, &[p2.item.clone()]).unwrap().remove(&p2.item);
    save(&a, plan_hidden_set(&[(identity(&p2.item, &p2.file.to_string_lossy()), row)], true, &ctx(12)).unwrap(), &mut drafts);
    let accounts: Vec<SourceDefInput> = ["Summer_Fansite", "odd.youth.pics"].iter().enumerate().map(|(i, handle)| SourceDefInput {
        service: "x".into(), profile_link: format!("x:@{}", handle.to_ascii_lowercase()), profile_id: Some(format!("12345{i}")), label: (*handle).into(),
        via: "old_job".into(), state: "out_of_reach".into(),
    }).collect();
    save(&a, plan_source_defs(&a, &accounts, &ctx(13)).unwrap(), &mut drafts);
    let done = running("done");
    save(&a, plan_batch(&a, &done, &ctx(14)).unwrap(), &mut drafts);
    // Every other kind.
    let p1 = identity(&pictures[0].item, &pictures[0].file.to_string_lossy());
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
    save(&a, plan_book(&[(p1, None, Some(BookBasis::new([], [], true)), Some(true), dates)], &subject(&a, &s), &ctx(31)).unwrap(), &mut drafts);
    save(&a, plan_note_set(NoteTarget::Subject(s.clone()), "from the old job", 0, none.as_ref(), &ctx(32)).unwrap(), &mut drafts);
    let dir = test_dir("copy_a");
    let primary = dir.join("primary");
    if let Some(i) = no_hash_line {
        drafts.retain(|d| !(d.kind == EntryKind::ItemHash && d.key.get("item_id").and_then(Value::as_str) == Some(pictures[i].item.as_str())));
    }
    let journal = voxvulgi_journal::Journal::open(voxvulgi_journal::JournalConfig::new(primary.clone(), dir.join("mirror"))).unwrap();
    journal.append(&drafts).unwrap();
    drop(journal);
    let mut wire: Vec<&str> = drafts.iter().map(|d| d.kind.as_str()).collect();
    wire.sort_unstable();
    wire.dedup();
    assert_eq!(wire.len(), 18, "the copy holds every journaled kind: {wire:?}");
    let batch = read_batches(&a, &[done.batch_id.clone()]).unwrap().remove(0);
    let captures = read_captures(&a, &captures.iter().map(|c| c.capture_id.clone()).collect::<Vec<_>>()).unwrap();
    Rig { primary, pictures, batch, captures }
}

/// A fresh profile B with p5's library item; the pictures folder copy holds `held` of A's pictures.
fn profile_b(rig: &Rig, held: &[usize]) -> (Store, Option<PathBuf>) {
    let b = adopt_store();
    b.lib(&id(105), 3, "m/p5.mkv", true);
    if held.is_empty() {
        return (b, None);
    }
    let folder = test_dir("pictures_b");
    for &i in held {
        let p = &rig.pictures[i];
        let to = folder.join(&p.hash[..3]).join(format!("{}.jpg", p.hash));
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(&p.file, &to).unwrap();
    }
    (b, Some(folder))
}

/// A restore (or preview) of A's copy into `b`: the report and the kinds of each save in order.
fn restore(b: &Store, registrar: &RegisterB, primary: &Path, pictures: Option<&Path>, dry_run: bool) -> (RestoreReport, Vec<Vec<&'static str>>) {
    let saver = SaveB { store: b, saves: Mutex::default() };
    let env = Env { port: b, saver: &saver, registrar, pictures: &NoPictures, isolated_root: None, data_root: None, now_ms: &voxvulgi_kernel::now_ms, after_run: &|_: &[String]| {} };
    let input = RestoreInput {
        source_dir: primary.to_string_lossy().into_owned(), pictures_dir: pictures.map(|p| p.to_string_lossy().into_owned()), path_prefixes: vec![], allow_partial: false,
    };
    let report = run_restore(&env, &input, dry_run, &|_| {}, &CancelFlag::new()).unwrap();
    (report, saver.saves.into_inner().unwrap())
}

fn counts(report: &RestoreReport, kind: &str) -> (u64, u64, u64, u64, u64) {
    let k = report.per_kind[kind];
    (k.in_copy, k.restored, k.already, k.kept, k.not_matched)
}

/// Every row of the tables a restore writes, for before/after comparisons.
fn snapshot(store: &Store) -> Value {
    let tables = ["sb_capture", "sb_adopt_batch", "sb_item", "sb_note", "tag", "library_item_tag", "sb_subject", "sb_member", "sb_source", "sb_source_link", "sb_book_item", "library_item"];
    json!(tables.iter().map(|t| store.sql(&format!("SELECT * FROM {t} ORDER BY id;"), json!({})).remove(0)).collect::<Vec<_>>())
}

#[test]
fn wp0365_restore_captures_by_scrape_id_hidden_and_x_sources() {
    let rig = rig();
    let (b, pictures) = profile_b(&rig, &[0, 1, 2]);
    let registrar = RegisterB { store: &b, made: Mutex::default() };
    let (run, saves) = restore(&b, &registrar, &rig.primary, pictures.as_deref(), false);
    assert_eq!((run.registered, run.file_missing), (3, 1), "p4 is not in B's pictures folder");
    assert_eq!(counts(&run, "batch.def"), (1, 1, 0, 0, 0));
    assert_eq!(counts(&run, "capture.def"), (4, 3, 0, 0, 1));
    assert_eq!((run.batches.written, run.batches.existing), (1, 0));
    assert_eq!((run.captures.written, run.captures.existing, run.captures.item_not_found), (3, 0, 1));
    assert_eq!(counts(&run, "item.hidden_everywhere"), (1, 1, 0, 0, 0));
    assert_eq!(counts(&run, "source.def"), (3, 3, 0, 0, 0), "the two X accounts and the YouTube source");
    // Batch rows, then capture rows, before the item facts and the sources.
    let first: Vec<&str> = saves.iter().map(|s| s[0]).collect();
    assert_eq!(&first[..2], ["batch.def", "capture.def"], "{first:?}");
    let save_of = |kind: &str| saves.iter().position(|s| s.contains(&kind)).unwrap_or_else(|| panic!("a save of {kind}: {saves:?}"));
    assert!(save_of("batch.def") < save_of("capture.def") && save_of("capture.def") < save_of("item.hidden_everywhere"), "{saves:?}");
    assert!(save_of("item.hidden_everywhere") < save_of("source.def"), "{saves:?}");
    assert!(saves.iter().all(|s| s.len() <= 200));
    // The batch row equals A's; each capture equals A's with B's own item by scrape id.
    let batch = read_batches(&b, &[rig.batch.batch_id.clone()]).unwrap().remove(0);
    assert_eq!(batch.after(), rig.batch.after());
    assert_eq!(batch.label, "task_cwb_isrc_0007_fixture_j1");
    let ids: Vec<String> = rig.captures.iter().map(|c| c.capture_id.clone()).collect();
    let restored = read_captures(&b, &ids).unwrap();
    assert_eq!(restored.len(), 3, "the capture of the missing picture is not written");
    for capture in &restored {
        let theirs = rig.captures.iter().find(|c| c.capture_id == capture.capture_id).unwrap();
        assert_eq!((capture.after(), &capture.scrape_id, &capture.batch_id), (theirs.after(), &theirs.scrape_id, &theirs.batch_id));
        assert_eq!(Some(&capture.item_id), registrar.item_of(&capture.scrape_id).as_ref(), "item mapped by scrape id");
        assert_ne!(capture.item_id, theirs.item_id, "B's own item, not A's id");
    }
    assert!(restored.iter().all(|c| c.scrape_id != rig.pictures[3].hash));
    // The reject's hide sits on B's item; the X accounts are sources out of reach, linked to nothing.
    let reject = registrar.item_of(&rig.pictures[1].hash).unwrap();
    assert!(read_item_rows(&b, &[reject.clone()]).unwrap()[&reject].hidden_everywhere);
    let x = source_rows(&b, &[source_key("x:@summer_fansite")]).unwrap();
    assert_eq!(x.len(), 1);
    assert_eq!((x[0].service.as_str(), x[0].via.as_str(), x[0].state.as_str(), x[0].label.as_str()), ("x", "old_job", "out_of_reach", "Summer_Fansite"));
    assert!(b.sql("SELECT * FROM sb_source_link WHERE source_key = $k;", json!({"k": x[0].source_key})).remove(0).as_array().unwrap().is_empty());
    // A second restore writes no row and no line.
    let rows = snapshot(&b);
    let (again, saves) = restore(&b, &registrar, &rig.primary, pictures.as_deref(), false);
    assert!(saves.is_empty(), "{saves:?}");
    assert_eq!(snapshot(&b), rows);
    assert_eq!(registrar.made.lock().unwrap().len(), 3, "nothing registered twice");
    assert_eq!(counts(&again, "capture.def"), (4, 0, 3, 0, 1));
    assert_eq!(counts(&again, "batch.def"), (1, 0, 1, 0, 0));
    assert_eq!((again.captures.existing, again.batches.existing), (3, 1));
}

#[test]
fn wp0365_g3_every_kind_adds_up_and_preview_matches() {
    let rig = rig();
    let (b, pictures) = profile_b(&rig, &[0, 1, 2]);
    let registrar = RegisterB { store: &b, made: Mutex::default() };
    let before = snapshot(&b);
    let (preview, saves) = restore(&b, &registrar, &rig.primary, pictures.as_deref(), true);
    assert!(saves.is_empty() && registrar.made.lock().unwrap().is_empty(), "a preview saves and registers nothing");
    assert_eq!(snapshot(&b), before, "a preview writes nothing");
    let (run, _) = restore(&b, &registrar, &rig.primary, pictures.as_deref(), false);
    assert_eq!(run.per_kind, preview.per_kind, "the preview's counts are the run's");
    assert_eq!((preview.captures, preview.batches), (run.captures, run.batches));
    for kind in EntryKind::VALUE_KINDS.iter().filter(|k| !EntryKind::CALENDAR_KINDS.contains(k)) {
        let k = run.per_kind.get(kind.as_str()).unwrap_or_else(|| panic!("{} has a report row", kind.as_str()));
        assert!(k.in_copy > 0, "{} is in the copy", kind.as_str());
    }
    assert_eq!(EntryKind::VALUE_KINDS.len(), 26);
    for report in [&preview, &run] {
        for (kind, k) in &report.per_kind {
            assert_eq!(k.restored + k.already + k.kept + k.not_matched, k.in_copy, "{kind}: {k:?}");
        }
    }
    assert!(run.per_kind.iter().filter(|(k, _)| !["item.hash", "capture.def"].contains(&k.as_str())).all(|(_, c)| c.not_matched == 0), "{:?}", run.per_kind);
    let (again, saves) = restore(&b, &registrar, &rig.primary, pictures.as_deref(), false);
    assert!(saves.is_empty(), "a second restore writes no line: {saves:?}");
    assert!(again.per_kind.values().all(|c| c.restored == 0));
}

#[test]
fn wp0365_rebuild_from_the_job_equals_and_restore_then_writes_nothing() {
    let rig = rig();
    // B without the store: the batch comes back, no capture finds its picture.
    let (b, _) = profile_b(&rig, &[]);
    let registrar = RegisterB { store: &b, made: Mutex::default() };
    let (run, _) = restore(&b, &registrar, &rig.primary, None, false);
    assert_eq!(counts(&run, "capture.def"), (4, 0, 0, 0, 4));
    assert_eq!((run.captures.written, run.captures.item_not_found, run.batches.written), (0, 4, 1));
    // The same job brought in again (the job remains): its pictures registered by hash and the same
    // capture rows planned, with B's items; the restored batch already equals the job's.
    let mut again = Vec::new();
    for p in &rig.pictures {
        let item = registrar.register(&p.file, &p.hash, 25).unwrap();
        let mut row = rig.captures.iter().find(|c| c.scrape_id == p.hash).unwrap().clone();
        row.item_id = item;
        (row.rev, row.field_save, row.last_op_id, row.last_op_hash) = (0, BTreeMap::new(), None, None);
        again.push(row);
    }
    let mut drafts = Vec::new();
    save(&b, plan_captures(&b, &rig.batch, &again, &ctx(40)).unwrap(), &mut drafts);
    assert_eq!(drafts.len(), 4, "one capture.def line per picture");
    // The restored batch already holds the job's journaled value: no batch.def line (only the row
    // fields planned and failed, which no line carries, would be written by the run).
    assert_eq!(read_batches(&b, &[rig.batch.batch_id.clone()]).unwrap()[0].after(), rig.batch.after());
    if let PlanOutcome::Planned(plan) = plan_batch(&b, &rig.batch, &ctx(41)).unwrap() {
        assert!(plan.entries.is_empty(), "the restored batch equals the job's: {:?}", plan.entries);
    }
    let rebuilt = read_captures(&b, &rig.captures.iter().map(|c| c.capture_id.clone()).collect::<Vec<_>>()).unwrap();
    assert_eq!(rebuilt.len(), 4);
    for capture in &rebuilt {
        let theirs = rig.captures.iter().find(|c| c.capture_id == capture.capture_id).unwrap();
        assert_eq!(capture.after(), theirs.after(), "the rebuilt capture equals A's");
    }
    // A restore after the rebuild maps the captures by hash and writes none of them.
    let (after, saves) = restore(&b, &registrar, &rig.primary, None, false);
    assert_eq!(counts(&after, "capture.def"), (4, 0, 4, 0, 0));
    assert_eq!(counts(&after, "batch.def"), (1, 0, 1, 0, 0));
    assert!(saves.iter().all(|s| !s.contains(&"capture.def") && !s.contains(&"batch.def")), "{saves:?}");
}

#[test]
fn wp0365_capture_named_by_no_source_item_maps_by_this_profiles_hash() {
    // The copy has no item.hash line for p3: its capture finds a picture only through B's own hash.
    let rig = rig_with(Some(2));
    let (b, pictures) = profile_b(&rig, &[0, 1, 2]);
    let registrar = RegisterB { store: &b, made: Mutex::default() };
    let (first, _) = restore(&b, &registrar, &rig.primary, pictures.as_deref(), false);
    assert_eq!(first.registered, 2, "only pictures a source item names are registered from the pictures folder");
    assert_eq!(counts(&first, "capture.def"), (4, 2, 0, 0, 2), "p3 and p4 find no picture here");
    // p3 registered here by hash (a hashing run or a bring-in of the job): the next restore maps it.
    let p3 = &rig.pictures[2];
    let item = registrar.register(&p3.file, &p3.hash, 25).unwrap();
    let (second, _) = restore(&b, &registrar, &rig.primary, pictures.as_deref(), false);
    assert_eq!(counts(&second, "capture.def"), (4, 1, 2, 0, 1));
    let capture = read_captures(&b, &[capture_id(&rig.batch.batch_id, &p3.hash)]).unwrap().remove(0);
    assert_eq!(capture.item_id, item);
    assert_eq!(capture.after(), rig.captures.iter().find(|c| c.scrape_id == p3.hash).unwrap().after());
}
