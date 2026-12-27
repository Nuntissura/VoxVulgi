//! WP-0362 (lead decision restore, VV-0362-TD-038; A30 at crate level): restore of the calendar
//! records from a safety copy into another profile, on the pinned SurrealDB 4.0.1 server. Profile
//! A holds an import record, three events (one from the old job with its origin and two subjects,
//! one typed, one merged into the first), a notes match, three placements (one of an item profile
//! B lacks, one of an item the copy names only through its placement) and three attachments (a
//! link; a picture whose file B's pictures folder holds under `attachments/`; a picture whose file
//! is nowhere), plus a hidden mark on a placed item. The copy leaves out the second subject's
//! lines. Checked: rows written in the decided order with the after values of A's rows, subjects
//! and items mapped, `events_subject_not_found`, `placements_item_not_found`,
//! `attachments_file_missing` and `attachments_copied`, per-kind counts that add up, a preview
//! that writes nothing with the run's counts, a second restore that writes no row and no line,
//! and (lead decision mt02-stubs (3)) an item with a placement line restores no placement field
//! into `sb_item` and the item kinds count as a copy without placement lines counts them.

#[path = "../../voxvulgi_sourcebook/tests/support/store.rs"]
mod store;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Value};
use store::Store;
use voxvulgi_annotations::{commit_outcome, plan_hidden_set, CommitOutcome, ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_calendar::attach::attachment_path;
use voxvulgi_calendar::plans::{
    empty_event, new_placement, plan_attachment, plan_event_confirm, plan_event_define, plan_event_origin, plan_event_state, plan_import_record,
    plan_placements, plan_vault_links, PlacementWant,
};
use voxvulgi_calendar::rows::{
    attachment_id_of, attachment_rows, event_id_of, event_rows, event_subject_key, event_subject_rows, import_id_of, import_rows, origin_rows,
    placement_key, placement_rows, vault_link_rows,
};
use voxvulgi_calendar::{AttachmentRow, EventRow, ImportRow, OriginRow, VaultLinkRow, CALENDAR_SCHEMA};
use voxvulgi_kernel::when::{Precision, When};
use voxvulgi_kernel::{CancelFlag, EntryDraft, EntryKind, ErrorCode, SbError, StorePort};
use voxvulgi_restore::ladder::read_item_rows;
use voxvulgi_restore::{run_restore, Env, PictureSource, Registrar, RestoreInput, RestoreReport, SaveSummary, Saver};
use voxvulgi_subjects::plan::plan_subject_define;
use voxvulgi_subjects::SubjectKind;

fn id(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn ctx(n: u32) -> SaveContext {
    SaveContext { save_id: id(5_000 + n), op_id: id(6_000 + n), op_hash: format!("{n:064x}"), actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000 }
}

fn test_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::current_exe().unwrap().parent().unwrap().join("wp0362_restore_test_dirs").join(format!("{name}_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn calendar_store() -> Store {
    let store = Store::start();
    store.define(CALENDAR_SCHEMA).unwrap();
    store
}

/// Commits a plan in `store` and keeps its lines for the safety copy.
fn save(store: &Store, outcome: PlanOutcome, drafts: &mut Vec<EntryDraft>) {
    let PlanOutcome::Planned(plan) = outcome else { panic!("nothing planned") };
    let results = store.commit(plan.commit_sql, plan.params.clone()).unwrap();
    assert_eq!(commit_outcome(&plan, &results).unwrap(), CommitOutcome::Applied);
    drafts.extend(plan.entries);
}

fn identity(item: &str) -> ItemIdentity {
    ItemIdentity { item_id: item.into(), media_path: Some(format!("m/{item}.jpg")), service: None, media_id: None, hash: None, created_at_ms: 3 }
}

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

/// No picture is registered (every item of the copy is a library item both profiles may hold).
struct NoFiles;

impl Registrar for NoFiles {
    fn register(&self, _: &Path, _: &str, _: u64) -> Result<String, SbError> {
        panic!("no picture is registered in this test")
    }
}

impl PictureSource for NoFiles {
    fn pictures_without_hash(&self, _: Option<&str>, _: usize) -> Result<Vec<(String, String)>, SbError> {
        Ok(Vec::new())
    }
}

/// A's records and copies: the copy with every line but the second subject's, and the same copy
/// without the `event.place` lines.
struct Rig {
    a: Store,
    full: PathBuf,
    no_placements: PathBuf,
    pictures: PathBuf,
    events: Vec<String>,
    placements: Vec<String>,
    attachments: Vec<String>,
    import_id: String,
    vault_id: String,
    pasted: [(String, Vec<u8>); 2],
    subjects: (String, String),
    items: [String; 3],
}

fn copy(name: &str, drafts: &[EntryDraft]) -> PathBuf {
    let dir = test_dir(name);
    let primary = dir.join("primary");
    let journal = voxvulgi_journal::Journal::open(voxvulgi_journal::JournalConfig::new(primary.clone(), dir.join("mirror"))).unwrap();
    for chunk in drafts.chunks(50) {
        journal.append(chunk).unwrap();
    }
    primary
}

fn when(day: &str) -> String {
    serde_json::to_string(&json!({"start": When::new(day, Precision::Date), "end": null})).unwrap()
}

fn rig() -> Rig {
    let a = calendar_store();
    let mut drafts = Vec::new();
    let items = [id(101), id(102), id(103)];
    for item in &items {
        a.lib(item, 3, &format!("m/{item}.jpg"), true);
    }
    let row = read_item_rows(&a, &[items[0].clone()]).unwrap().remove(&items[0]);
    save(&a, plan_hidden_set(&[(identity(&items[0]), row)], true, &ctx(1)).unwrap(), &mut drafts);
    let (s, x) = (id(301), id(302));
    save(&a, plan_subject_define(&s, None, &[("Summer".to_owned(), true)], SubjectKind::Person, None, 0, None, true, &ctx(2)).unwrap(), &mut drafts);
    let mut x_lines = Vec::new();
    save(&a, plan_subject_define(&x, None, &[("Other".to_owned(), true)], SubjectKind::Person, None, 0, None, true, &ctx(3)).unwrap(), &mut x_lines);
    let task = "task_cwb_isrc_0007_fixture_j1";
    let import_id = import_id_of(task);
    let import = ImportRow {
        import_id: import_id.clone(), label: "job 0007".into(), task_id: task.into(), files_json: r#"[{"name":"event_registry.jsonl","rows":2}]"#.into(),
        subject_id: Some(s.clone()), counts_json: r#"{"events":1}"#.into(), state: "active".into(), rows_without_event_json: "[]".into(), runs: 1,
        started_at_ms: 1, finished_at_ms: Some(2), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    };
    save(&a, plan_import_record(&a, &[import], &ctx(4)).unwrap(), &mut drafts);
    let event = |origin_key: &str, origin: &str, name: &str, date: &str, day: u32, subjects: &[&String]| EventRow {
        event_id: event_id_of(origin_key), origin: origin.into(), name: name.into(), kind: "fansign".into(), when_json: when(date),
        precision: "date".into(), earliest_day: day, latest_day: day, sort_day: day, zone: Some("Asia/Seoul".into()), venue: Some("mailto:x".into()), city: Some("Seoul".into()),
        subjects_json: serde_json::to_string(subjects).unwrap(), ..empty_event()
    };
    let e1 = EventRow { import_id: Some(import_id.clone()), label_basis: Some("authority".into()), ..event(&format!("job\n{task}\nold-1"), "job", "SUMMER fansign", "2024-11-30", 20241130, &[&s, &x]) };
    let e2 = EventRow { kind: "brand_event".into(), career_phase: Some("era:debut".into()), evidence_url: Some("https://example.org/post".into()),
        published_on: Some("2025-06-22".into()), timeline_state: Some("verified".into()), confirm_state: "confirmed".into(), venue: None, ..event(&format!("quick\n{}", id(401)), "quick", "2004-02-29", "2025-06-21", 20250621, &[&s]) };
    let e3 = event(&format!("quick\n{}", id(402)), "quick", "fansign again", "2024-11-30", 20241130, &[&s]);
    save(&a, plan_event_define(&a, &[e1.clone(), e2.clone(), e3.clone()], &ctx(5)).unwrap(), &mut drafts);
    let origin = OriginRow {
        event_id: e1.event_id.clone(), origin_key: format!("job\n{task}\nold-1"), import_id: Some(import_id.clone()), label_basis: Some("authority".into()), folded: false,
        raw_json: r#"[{"event_label":"x:@summer","event_date":"2024-11-30"}]"#.into(), source_label: "event_registry.jsonl line 1".into(), rows: 1, truncated: false,
        rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    };
    save(&a, plan_event_origin(&a, &[origin], &ctx(6)).unwrap(), &mut drafts);
    save(&a, plan_event_confirm(&a, &[EventRow { confirm_state: "confirmed".into(), ..e1.clone() }], &ctx(7)).unwrap(), &mut drafts);
    save(&a, plan_event_state(&a, &[EventRow { state: "merged".into(), merged_into: Some(e1.event_id.clone()), ..e3.clone() }], &ctx(8)).unwrap(), &mut drafts);
    let vault_id = "summer.2025-06-21.fansign".to_owned();
    let link = VaultLinkRow { vault_id: vault_id.clone(), subject_id: Some(s.clone()), by: "operator".into(), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None };
    save(&a, plan_vault_links(&a, &[link], &ctx(9)).unwrap(), &mut drafts);
    let want = |event: &EventRow, item: &String| PlacementWant { row: new_placement(&event.event_id, item, "confirmed", "operator", event.sort_day), identity: identity(item) };
    let wants = [want(&e1, &items[0]), want(&e1, &items[1]), want(&e2, &items[2])];
    save(&a, plan_placements(&a, &wants, &ctx(10)).unwrap(), &mut drafts);
    // A's attachment files under its data root; B's pictures folder (a copy of A's store) holds the first.
    let (data_a, pictures) = (test_dir("data_a"), test_dir("pictures_b"));
    let mut pasted = Vec::new();
    for (n, bytes) in [b"pasted picture one".to_vec(), b"pasted picture two".to_vec()].into_iter().enumerate() {
        let scratch = data_a.join(format!("pasted_{n}.bin"));
        std::fs::write(&scratch, &bytes).unwrap();
        let scrape = voxvulgi_handoff::sha256_file(&scratch, &|| false).unwrap().0;
        for root in if n == 0 { vec![&data_a, &pictures] } else { vec![&data_a] } {
            let file = attachment_path(root, &scrape, "png");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, &bytes).unwrap();
        }
        pasted.push((scrape, bytes));
    }
    let attachment = |kind: &str, link: Option<&str>, scrape: Option<&str>, size: Option<u64>| AttachmentRow {
        attachment_id: attachment_id_of(&e1.event_id, link.or(scrape).unwrap()), event_id: e1.event_id.clone(), kind: kind.into(), link: link.map(str::to_owned),
        scrape_id: scrape.map(str::to_owned), file_type: scrape.map(|_| "png".to_owned()), size, state: "active".into(), added_at_ms: 1, rev: 0,
        field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, actor: None, created_at_ms: 0, updated_at_ms: 0,
    };
    let attachments = [
        attachment("link", Some("https://example.com/summer?x=1"), None, None),
        attachment("picture", None, Some(&pasted[0].0), Some(pasted[0].1.len() as u64)),
        attachment("picture", None, Some(&pasted[1].0), Some(pasted[1].1.len() as u64)),
    ];
    save(&a, plan_attachment(&a, &attachments, &ctx(11)).unwrap(), &mut drafts);
    let mut wire: Vec<&str> = drafts.iter().map(|d| d.kind.as_str()).collect();
    wire.sort_unstable();
    wire.dedup();
    assert!(EntryKind::CALENDAR_KINDS.iter().all(|k| wire.contains(&k.as_str())), "the copy holds every calendar kind: {wire:?}");
    let without: Vec<EntryDraft> = drafts.iter().filter(|d| d.kind != EntryKind::EventPlace).cloned().collect();
    let pasted: [(String, Vec<u8>); 2] = pasted.try_into().unwrap();
    Rig {
        full: copy("copy_a", &drafts), no_placements: copy("copy_a_no_place", &without), pictures,
        events: [&e1, &e2, &e3].iter().map(|e| e.event_id.clone()).collect(), placements: wants.iter().map(|w| w.row.key()).collect(),
        attachments: attachments.iter().map(|r| r.attachment_id.clone()).collect(), import_id, vault_id, pasted, subjects: (s, x), items, a,
    }
}

/// A fresh profile B with library items 1 and 3 of A (item 2 is A's only).
fn profile_b(rig: &Rig) -> (Store, PathBuf) {
    let b = calendar_store();
    for item in [&rig.items[0], &rig.items[2]] {
        b.lib(item, 3, &format!("m/{item}.jpg"), true);
    }
    (b, test_dir("data_b"))
}

fn restore(b: &Store, data_root: &Path, source: &Path, pictures: Option<&Path>, dry_run: bool) -> (RestoreReport, Vec<Vec<&'static str>>) {
    let saver = SaveB { store: b, saves: Mutex::default() };
    let env = Env {
        port: b, saver: &saver, registrar: &NoFiles, pictures: &NoFiles, isolated_root: None, data_root: Some(data_root.to_path_buf()),
        now_ms: &voxvulgi_kernel::now_ms, after_run: &|_: &[String]| {},
    };
    let input = RestoreInput {
        source_dir: source.to_string_lossy().into_owned(), pictures_dir: pictures.map(|p| p.to_string_lossy().into_owned()), path_prefixes: vec![], allow_partial: false,
    };
    let report = run_restore(&env, &input, dry_run, &|_| {}, &CancelFlag::new()).unwrap();
    (report, saver.saves.into_inner().unwrap())
}

fn counts(report: &RestoreReport, kind: EntryKind) -> (u64, u64, u64, u64, u64) {
    let k = report.per_kind[kind.as_str()];
    (k.in_copy, k.restored, k.already, k.kept, k.not_matched)
}

fn snapshot(store: &Store) -> Value {
    let tables = ["sb_event", "sb_event_origin", "sb_event_subject", "sb_placement", "sb_attachment", "sb_cal_import", "sb_vault_link", "sb_item", "sb_subject", "library_item"];
    json!(tables.iter().map(|t| store.sql(&format!("SELECT * FROM {t} ORDER BY id;"), json!({})).remove(0)).collect::<Vec<_>>())
}

#[test]
fn wp0362_restore_calendar_records() {
    let rig = rig();
    let (b, data_b) = profile_b(&rig);
    let before = snapshot(&b);
    let (preview, saves) = restore(&b, &data_b, &rig.full, Some(&rig.pictures), true);
    assert!(saves.is_empty(), "a preview saves nothing");
    assert_eq!(snapshot(&b), before, "a preview writes nothing");
    assert!(!attachment_path(&data_b, &rig.pasted[0].0, "png").exists(), "a preview copies no file");
    let (run, saves) = restore(&b, &data_b, &rig.full, Some(&rig.pictures), false);
    assert_eq!(run.per_kind, preview.per_kind, "the preview's counts are the run's");
    assert_eq!(run.calendar, preview.calendar);
    let c = run.calendar;
    assert_eq!((c.imports.written, c.events.written, c.vault_links.written, c.placements.written, c.attachments.written), (1, 3, 1, 2, 3));
    assert_eq!((c.events_subject_not_found, c.placements_item_not_found, c.attachments_file_missing, c.attachments_copied), (1, 1, 1, 1));
    assert_eq!(c.subject_links.written, 3, "e1, e2 and e3 with Summer; e1's other subject is not in the copy");
    for (kind, want) in [
        (EntryKind::EventDef, (3, 3, 0, 0, 0)), (EntryKind::EventOrigin, (1, 1, 0, 0, 0)), (EntryKind::EventConfirm, (3, 3, 0, 0, 0)),
        (EntryKind::EventState, (3, 3, 0, 0, 0)), (EntryKind::EventPlace, (3, 2, 0, 0, 1)), (EntryKind::EventAttach, (3, 3, 0, 0, 0)),
        (EntryKind::CalendarImport, (1, 1, 0, 0, 0)), (EntryKind::VaultLink, (1, 1, 0, 0, 0)),
    ] {
        assert_eq!(counts(&run, kind), want, "{}", kind.as_str());
    }
    for report in [&preview, &run] {
        for (kind, k) in &report.per_kind {
            assert_eq!(k.restored + k.already + k.kept + k.not_matched, k.in_copy, "{kind}: {k:?}");
        }
    }
    // Order: subjects before events; imports, events, notes matches, placements, attachments.
    let save_of = |kind: &str| saves.iter().position(|s| s.contains(&kind)).unwrap_or_else(|| panic!("a save of {kind}: {saves:?}"));
    let order = ["subject.names", "calendar.import", "event.def", "vault.link", "event.place", "event.attach"].map(save_of);
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{saves:?}");
    assert!(saves.iter().all(|s| s.len() <= 200));
    // Rows: A's after values; Summer linked, the other subject not.
    let events = |store: &Store| { let mut rows = event_rows(store, &rig.events).unwrap(); rows.sort_by(|p, q| p.event_id.cmp(&q.event_id)); rows };
    let (ea, eb) = (events(&rig.a), events(&b));
    assert_eq!(eb.len(), 3);
    for (x, y) in ea.iter().zip(&eb) {
        let def = |r: &EventRow| { let mut d = r.def_after(); d["subject_ids"] = Value::Null; d };
        assert_eq!((def(x), x.confirm_after(), x.state_after()), (def(y), y.confirm_after(), y.state_after()), "{}", x.event_id);
    }
    let (s, x) = &rig.subjects;
    let links = event_subject_rows(&b, &[event_subject_key(&rig.events[0], s), event_subject_key(&rig.events[0], x)]).unwrap();
    assert_eq!(links.iter().map(|l| (l.subject_id.as_str(), l.linked)).collect::<Vec<_>>(), [(s.as_str(), true)]);
    let origin = |store: &Store| origin_rows(store, &rig.events).unwrap().iter().map(OriginRow::after).collect::<Vec<_>>();
    assert_eq!(origin(&b), origin(&rig.a));
    let placed = |store: &Store| { let mut rows: Vec<_> = placement_rows(store, &rig.placements).unwrap().iter().map(|p| (p.key(), p.after())).collect(); rows.sort_by(|p, q| p.0.cmp(&q.0)); rows };
    let mut want = placed(&rig.a);
    want.retain(|(key, _)| *key != placement_key(&rig.events[0], &rig.items[1]));
    assert_eq!(placed(&b), want, "item 2 is not in B");
    let attached = |store: &Store| attachment_rows(store, &rig.attachments).unwrap().iter().map(|r| (r.attachment_id.clone(), r.after())).collect::<BTreeMap<_, _>>();
    assert_eq!(attached(&b), attached(&rig.a));
    assert_eq!(import_rows(&b, &[rig.import_id.clone()]).unwrap()[0].after(), import_rows(&rig.a, &[rig.import_id.clone()]).unwrap()[0].after());
    assert_eq!(vault_link_rows(&b, &[rig.vault_id.clone()]).unwrap()[0].after(), vault_link_rows(&rig.a, &[rig.vault_id.clone()]).unwrap()[0].after());
    // Files: the first picture copied from the pictures folder, the second missing.
    assert_eq!(std::fs::read(attachment_path(&data_b, &rig.pasted[0].0, "png")).unwrap(), rig.pasted[0].1);
    assert!(!attachment_path(&data_b, &rig.pasted[1].0, "png").exists());
    // A second restore writes no row and no line.
    let rows = snapshot(&b);
    let (again, saves) = restore(&b, &data_b, &rig.full, Some(&rig.pictures), false);
    assert!(saves.is_empty(), "{saves:?}");
    assert_eq!(snapshot(&b), rows);
    let c = again.calendar;
    assert_eq!((c.imports.written, c.events.written, c.vault_links.written, c.placements.written, c.attachments.written, c.attachments_copied), (0, 0, 0, 0, 0, 0));
    assert_eq!((c.imports.existing, c.events.existing, c.vault_links.existing, c.placements.existing, c.attachments.existing), (1, 3, 1, 2, 3));
    assert!(again.per_kind.values().all(|k| k.restored == 0));
}

#[test]
fn wp0362_placement_lines_leave_the_item_path_alone() {
    // Lead decision mt02-stubs (3): ItemFolder folds event.place lines with the item facts; the item
    // path writes no placement field into sb_item and counts the item kinds as a copy without
    // placement lines does. The placement-only item 3 gets no sb_item row.
    let rig = rig();
    let (b, data_b) = profile_b(&rig);
    let (b2, data_b2) = profile_b(&rig);
    let (with, _) = restore(&b, &data_b, &rig.full, None, false);
    let (without, _) = restore(&b2, &data_b2, &rig.no_placements, None, false);
    for kind in ["note.text", "item.hidden_everywhere", "item.hash", "item.removed"] {
        assert_eq!(with.per_kind[kind], without.per_kind[kind], "{kind}");
    }
    assert_eq!(counts(&with, EntryKind::ItemHidden), (1, 1, 0, 0, 0));
    assert_eq!(counts(&without, EntryKind::EventPlace), (0, 0, 0, 0, 0));
    // Each sb_item row's item, marks, rev and field names (save ids and times differ by run).
    let items = |store: &Store| -> Vec<(Value, Value, Value, Value, Value, Vec<String>)> {
        let rows = store.sql("SELECT * FROM sb_item ORDER BY item_id;", json!({})).remove(0);
        rows.as_array().unwrap().iter().map(|r| (r["item_id"].clone(), r["hidden_everywhere"].clone(), r["hash"].clone(), r["removed"].clone(), r["rev"].clone(),
            r.as_object().unwrap().keys().cloned().collect())).collect()
    };
    let rows = items(&b);
    assert_eq!(rows, items(&b2));
    assert_eq!(rows.len(), 1, "only the hidden item has an sb_item row: {rows:?}");
    assert_eq!(rows[0].1, json!(true));
    assert!(!rows[0].5.iter().any(|k| k.contains("place")), "{rows:?}");
    assert_eq!(placement_rows(&b, &[placement_key(&rig.events[1], &rig.items[2])]).unwrap().len(), 1, "item 3's placement comes from the calendar fold");
}
