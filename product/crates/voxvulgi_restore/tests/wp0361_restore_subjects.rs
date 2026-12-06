//! WP-0361 (lead decision restore, VV-0361-TD-027): restore of subjects, members, sources, source
//! links, book rows and subject notes from a safety copy into another profile, on the pinned
//! SurrealDB 4.0.1 server: mapping by id, by kind and unique name, made with the source id
//! (ambiguous counted); the fill rule; definitions before links before books; a preview that
//! writes nothing with the run's counts; the after-run book sync request; a second restore that
//! changes nothing; no subscription row touched.

#[path = "../../voxvulgi_sourcebook/tests/support/store.rs"]
mod store;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Value};
use store::Store;
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, NoteTarget, PlanOutcome, SaveContext};
use voxvulgi_kernel::{CancelFlag, EntryDraft, ErrorCode, SbError, StorePort};
use voxvulgi_restore::{run_restore, Env, PictureSource, Registrar, RestoreInput, RestoreReport, SaveSummary, Saver};
use voxvulgi_subjects::plan::{plan_book, plan_member, plan_source_def, plan_source_link, plan_subject_define, plan_subject_state};
use voxvulgi_subjects::rows::{source_rows, subject_rows_by_key};
use voxvulgi_subjects::{profile_link, BookBasis, BookDates, SubjectKind, SubjectRow};

fn id(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn ctx(n: u32) -> SaveContext {
    SaveContext { save_id: id(5_000 + n), op_id: id(6_000 + n), op_hash: format!("{n:064x}"), actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000 }
}

fn test_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::current_exe().unwrap().parent().unwrap().join("wp0361_restore_test_dirs").join(format!("{name}_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Commits a plan in `store` and keeps its lines for the safety copy.
fn save(store: &Store, outcome: PlanOutcome, drafts: &mut Vec<EntryDraft>) {
    let PlanOutcome::Planned(plan) = outcome else { panic!("nothing planned") };
    let results = store.commit(plan.commit_sql, plan.params.clone()).unwrap();
    assert_eq!(commit_outcome(&plan, &results).unwrap(), CommitOutcome::Applied);
    drafts.extend(plan.entries);
}

fn subject(store: &Store, sid: &str) -> SubjectRow {
    subject_rows_by_key(store, &[sid.to_owned()]).unwrap().remove(0)
}

fn define(store: &Store, sid: &str, kind: SubjectKind, name: &str, n: u32, drafts: &mut Vec<EntryDraft>) {
    save(store, plan_subject_define(sid, None, &[(name.to_owned(), true)], kind, None, 0, None, true, &ctx(n)).unwrap(), drafts);
}

fn identity(item: &str) -> ItemIdentity {
    ItemIdentity { item_id: item.into(), media_path: Some(format!("m/{item}.jpg")), service: None, media_id: None, hash: None, created_at_ms: 3 }
}

/// The save sequence of profile B: plan, commit, check; the kinds of each save in order.
#[derive(Default)]
struct B<'a> {
    store: Option<&'a Store>,
    saves: Mutex<Vec<Vec<&'static str>>>,
}

impl Saver for B<'_> {
    fn save(&self, _command: &'static str, _items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveSummary, SbError> {
        let store = self.store.unwrap();
        for _ in 0..4 {
            let PlanOutcome::Planned(plan) = plan()? else { return Ok(SaveSummary::default()) };
            let results = store.commit(plan.commit_sql, plan.params.clone()).map_err(SbError::from)?;
            if commit_outcome(&plan, &results)? == CommitOutcome::Applied {
                self.saves.lock().unwrap().push(plan.entries.iter().map(|e| e.kind.as_str()).collect());
                return Ok(SaveSummary { applied: true, seqs: Vec::new(), retries: 0 });
            }
        }
        Err(SbError::new(ErrorCode::StoreConflict, "conflict"))
    }
}

struct NoFiles;

impl Registrar for NoFiles {
    fn register(&self, _: &Path, _: &str, _: u64) -> Result<String, SbError> {
        Err(SbError::invalid_input("no pictures in this test"))
    }
}

impl PictureSource for NoFiles {
    fn pictures_without_hash(&self, _: Option<&str>, _: usize) -> Result<Vec<(String, String)>, SbError> {
        Ok(Vec::new())
    }
}

fn counts(report: &RestoreReport, kind: &str) -> (u64, u64, u64, u64, u64) {
    let k = report.per_kind[kind];
    (k.in_copy, k.restored, k.already, k.kept, k.not_matched)
}

/// Every row of the subject tables of B and the subscription rows, for before/after comparisons.
fn snapshot(store: &Store) -> Value {
    let tables = ["sb_subject", "sb_member", "sb_source", "sb_source_link", "sb_book_item", "sb_note", "media_source_membership", "library_item"];
    json!(tables.iter().map(|t| store.sql(&format!("SELECT * FROM {t} ORDER BY id;"), json!({})).remove(0)).collect::<Vec<_>>())
}

struct Ids {
    p: String,
    g: String,
    q: String,
    d: String,
    r: String,
    b_lee: String,
    source_key: String,
}

/// Profile A's safety copy (Summer, ODD YOUTH with Summer as member, Lee, Gone (deleted), Twin; one
/// source linked to Summer and the group; Summer's book i1 from the source, i2 added and hidden,
/// gone-item added; the group's book i1; a note on Summer) and profile B (the same items; the group
/// under the same id with another name; LEE; two Twins; the group's own row on i1; a subscription
/// membership row that must stay as it is).
fn rig() -> (Store, Store, PathBuf, Ids) {
    let a = Store::start();
    let (p, g, q, d, r) = (id(1), id(2), id(3), id(4), id(5));
    let mut drafts = Vec::new();
    define(&a, &p, SubjectKind::Person, "Summer", 1, &mut drafts);
    define(&a, &g, SubjectKind::Group, "ODD YOUTH", 2, &mut drafts);
    define(&a, &q, SubjectKind::Person, "Lee", 3, &mut drafts);
    define(&a, &d, SubjectKind::Person, "Gone", 4, &mut drafts);
    define(&a, &r, SubjectKind::Person, "Twin", 5, &mut drafts);
    save(&a, plan_subject_state(&subject(&a, &d), "deleted", &ctx(6)).unwrap(), &mut drafts);
    save(&a, plan_member(&subject(&a, &g), &subject(&a, &p), None, true, &ctx(7)).unwrap(), &mut drafts);
    let link = profile_link("youtube", "https://www.youtube.com/@ODD_YOUTH/shorts", None);
    save(&a, plan_source_def(None, &link, "ODD YOUTH shorts", &ctx(8)).unwrap(), &mut drafts);
    let source = source_rows(&a, &[voxvulgi_subjects::source_key(&link.link)]).unwrap().remove(0);
    save(&a, plan_source_link(&subject(&a, &p), &source, None, true, &ctx(9)).unwrap(), &mut drafts);
    save(&a, plan_source_link(&subject(&a, &g), &source, None, true, &ctx(10)).unwrap(), &mut drafts);
    let dates = BookDates { upload_at_ms: Some(9), item_created_at_ms: 3 };
    let from_source = || Some(BookBasis::new([source.source_key.clone()], [], false));
    save(&a, plan_book(&[(identity("i1"), None, from_source(), None, dates), (identity("i2"), None, Some(BookBasis::new([], [], true)), Some(true), dates),
        (identity("gone-item"), None, Some(BookBasis::new([], [], true)), None, dates)], &subject(&a, &p), &ctx(11)).unwrap(), &mut drafts);
    save(&a, plan_book(&[(identity("i1"), None, from_source(), None, dates)], &subject(&a, &g), &ctx(12)).unwrap(), &mut drafts);
    let none: Option<voxvulgi_annotations::NoteRow> = None;
    save(&a, voxvulgi_annotations::plan_note_set(NoteTarget::Subject(p.clone()), "her own channel", 0, none.as_ref(), &ctx(13)).unwrap(), &mut drafts);
    let dir = test_dir("subjects");
    let primary = dir.join("primary");
    let journal = voxvulgi_journal::Journal::open(voxvulgi_journal::JournalConfig::new(primary.clone(), dir.join("mirror"))).unwrap();
    journal.append(&drafts).unwrap();
    drop(journal);
    let b = Store::start();
    b.lib("i1", 3, "m/i1.jpg", false);
    b.lib("i2", 3, "m/i2.jpg", false);
    let (b_lee, twin1, twin2) = (id(31), id(32), id(33));
    let mut mine = Vec::new();
    define(&b, &g, SubjectKind::Group, "ODD YOUTH (mine)", 21, &mut mine);
    define(&b, &b_lee, SubjectKind::Person, "LEE", 22, &mut mine);
    define(&b, &twin1, SubjectKind::Person, "Twin", 23, &mut mine);
    define(&b, &twin2, SubjectKind::Person, "Twin", 24, &mut mine);
    save(&b, plan_book(&[(identity("i1"), None, Some(BookBasis::new([], [], true)), None, dates)], &subject(&b, &g), &ctx(25)).unwrap(), &mut mine);
    b.sql("CREATE media_source_membership:m1 CONTENT {source_subscription_id: 'x', service: 'youtube', media_id: 'v1'} RETURN NONE;", json!({}));
    (a, b, primary, Ids { p, g, q, d, r, b_lee, source_key: source.source_key })
}

/// A restore (or preview) of `primary` into `b`: its report, the kinds of each save in order and
/// the after-run sync requests.
fn restore(b: &Store, primary: &Path, dry_run: bool) -> (RestoreReport, Vec<Vec<&'static str>>, Vec<Vec<String>>) {
    let saver = B { store: Some(b), saves: Mutex::default() };
    let synced: Mutex<Vec<Vec<String>>> = Mutex::default();
    let after = |ids: &[String]| synced.lock().unwrap().push(ids.to_vec());
    let env = Env { port: b, saver: &saver, registrar: &NoFiles, pictures: &NoFiles, isolated_root: None, data_root: None, now_ms: &voxvulgi_kernel::now_ms, after_run: &after };
    let input = RestoreInput { source_dir: primary.to_string_lossy().into_owned(), pictures_dir: None, path_prefixes: vec![], allow_partial: false };
    let report = run_restore(&env, &input, dry_run, &|_| {}, &CancelFlag::new()).unwrap();
    let saves = saver.saves.into_inner().unwrap();
    (report, saves, synced.into_inner().unwrap())
}

#[test]
fn wp0361_map_subjects_by_id_name_create_ambiguous() {
    let (_a, b, primary, ids) = rig();
    let (run, _, _) = restore(&b, &primary, false);
    let by: Vec<(String, u64)> = run.subjects_mapped_by.iter().map(|(k, v)| (k.clone(), *v)).collect();
    assert_eq!(by, [("ambiguous".to_owned(), 1), ("created".to_owned(), 3), ("id".to_owned(), 1), ("name".to_owned(), 1)]);
    assert_eq!(counts(&run, "subject.names"), (5, 3, 0, 2, 0), "the group and LEE keep their names; Summer, Gone and Twin are made");
    assert_eq!(counts(&run, "subject.info"), (5, 3, 2, 0, 0));
    assert_eq!(counts(&run, "subject.state"), (5, 3, 2, 0, 0));
    assert_eq!(subject(&b, &ids.g).name, "ODD YOUTH (mine)");
    assert!(subject_rows_by_key(&b, &[ids.q.clone()]).unwrap().is_empty(), "Lee mapped onto LEE");
    assert_eq!(subject(&b, &ids.d).sb_state, "deleted");
    assert_eq!(subject(&b, &ids.r).name, "Twin", "two Twins here: the copy's Twin is made with its own id");
    assert_eq!(restore(&b, &primary, false).0.subjects_mapped_by["id"], 4, "a second restore maps by id");
}

#[test]
fn wp0361_sources_by_key() {
    let (_a, b, primary, ids) = rig();
    let (run, _, _) = restore(&b, &primary, false);
    assert_eq!(counts(&run, "source.def"), (1, 1, 0, 0, 0));
    let source = source_rows(&b, &[ids.source_key.clone()]).unwrap().remove(0);
    assert_eq!((source.service.as_str(), source.profile_link.as_str(), source.label.as_str()), ("youtube", "youtube:@odd_youth/shorts", "ODD YOUTH shorts"));
    assert_eq!(source.source_key, voxvulgi_subjects::source_key(&source.profile_link), "the key comes from the profile link, no mapping");
}

#[test]
fn wp0361_links_members_books_fill_rule() {
    let (_a, b, primary, ids) = rig();
    let (run, _, _) = restore(&b, &primary, false);
    assert_eq!(counts(&run, "subject.member"), (1, 1, 0, 0, 0));
    assert_eq!(counts(&run, "source.link"), (2, 2, 0, 0, 0));
    assert_eq!(counts(&run, "book.member"), (4, 2, 0, 1, 1), "the group's own row on i1 is kept; the gone item is not matched");
    assert_eq!(counts(&run, "book.hidden"), (1, 1, 0, 0, 0));
    assert_eq!(run.book_items_not_found, 1);
    let rows = voxvulgi_subjects::rows::book_rows_by_key(&b, &[format!("{}.i2", ids.p), format!("{}.i1", ids.g)]).unwrap();
    let summer = rows.iter().find(|r| r.subject_id == ids.p).unwrap();
    assert!(summer.basis.added && summer.hidden_in_book && summer.in_book);
    let group = rows.iter().find(|r| r.subject_id == ids.g).unwrap();
    assert!(group.basis.added && group.basis.sources.is_empty(), "this profile's row is kept, never overwritten");
    let member = voxvulgi_subjects::rows::member_rows(&b, &[voxvulgi_subjects::member_key(&ids.g, &ids.p)]).unwrap();
    assert!(member[0].linked);
}

#[test]
fn wp0361_subject_notes_restore() {
    let (_a, b, primary, ids) = rig();
    let (run, _, _) = restore(&b, &primary, false);
    assert_eq!(counts(&run, "note.text (subjects)"), (1, 1, 0, 0, 0));
    assert_eq!(counts(&run, "note.text"), (0, 0, 0, 0, 0), "subject notes are not item notes");
    assert_eq!(voxvulgi_subjects::reads::subject_note(&b, &ids.p).unwrap().unwrap().text, "her own channel");
    let again = restore(&b, &primary, false).0;
    assert_eq!(counts(&again, "note.text (subjects)"), (1, 0, 1, 0, 0));
}

#[test]
fn wp0361_order_definitions_links_books() {
    let (_a, b, primary, _ids) = rig();
    let (_, saves, _) = restore(&b, &primary, false);
    let order: Vec<&str> = saves.iter().map(|s| s[0]).collect();
    let rank = |kind: &str| match kind { "subject.names" => 0, "source.def" | "subject.member" | "source.link" => 1, _ => 2 };
    assert!(order.windows(2).all(|w| rank(w[0]) <= rank(w[1])), "{order:?}");
    assert!(order.iter().position(|k| *k == "source.def") < order.iter().position(|k| *k == "source.link"), "{order:?}");
    assert!(saves.iter().all(|s| s.len() <= 200));
}

#[test]
fn wp0361_after_run_sync_requested() {
    let (_a, b, primary, ids) = rig();
    assert!(restore(&b, &primary, true).2.is_empty(), "a preview asks for no sync");
    let (_, _, synced) = restore(&b, &primary, false);
    let mut wanted = vec![ids.p, ids.g, ids.b_lee, ids.d, ids.r];
    wanted.sort();
    assert_eq!(synced, vec![wanted], "every mapped subject once");
    assert!(restore(&b, &primary, false).2.is_empty(), "a restore that writes nothing asks for no sync");
}

#[test]
fn wp0361_preview_writes_nothing_with_subjects() {
    let (_a, b, primary, _ids) = rig();
    let before = snapshot(&b);
    let (preview, saves, _) = restore(&b, &primary, true);
    assert_eq!(snapshot(&b), before, "a preview writes nothing");
    assert!(saves.is_empty());
    let (run, _, _) = restore(&b, &primary, false);
    assert_eq!(run.per_kind, preview.per_kind, "the preview's counts are the run's");
    assert_eq!(run.subjects_mapped_by, preview.subjects_mapped_by);
    let rows = snapshot(&b);
    let (again, saves, _) = restore(&b, &primary, false);
    assert!(saves.is_empty(), "a second restore writes nothing");
    assert_eq!(snapshot(&b), rows);
    assert!(again.per_kind.iter().all(|(_, c)| c.restored == 0));
    assert_eq!(b.sql("SELECT * FROM media_source_membership;", json!({})).remove(0).as_array().unwrap().len(), 1, "subscriptions untouched");
}
