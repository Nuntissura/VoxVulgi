//! WP-0363 MT-03 (decision out-of-reach; A20, A21, A45 at crate level): an old job's account
//! (service x, via old_job, state out_of_reach) is linked and unlinked through `link_sources` and
//! `run_unlink` with one journaled `source.link` line each and no `source.def` line; a call with an
//! unknown service is refused whole; the 64-source limit counts it; the book sync never reads it;
//! `sources_in_state` lists one state by key; restore's planners bring the link back from its line;
//! SUBJECT_SCHEMA has 14 additive statements.

mod fake;

use fake::*;
use serde_json::{json, Value};
use voxvulgi_kernel::{CancelFlag, EntryDraft, EntryKind, ErrorCode, StoreError, StorePort};
use voxvulgi_subjects::plan::{plan_source_defs, SourceDefInput};
use voxvulgi_subjects::profile::{profile_link, source_key, ProfileLink};
use voxvulgi_subjects::reads::{link_row, sources, sources_in_state, SOURCES_IN_STATE_SQL};
use voxvulgi_subjects::restore::{plan_restore_links, plan_restore_sources, RestoreSourceFields};
use voxvulgi_subjects::rows::SOURCE_COLS;
use voxvulgi_subjects::schema::{SubjectKind, OUT_OF_REACH, SUBJECT_SCHEMA};
use voxvulgi_subjects::sync::{link_sources, run_sync, run_unlink};

const SENTENCE: &str = "Only accounts named in a brought-in old job can be linked as out of reach.";
const URL: &str = "https://www.youtube.com/playlist?list=PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP";
const SUB: &str = "a0000000-0000-4000-8000-00000000000a";

/// Defines the old job's accounts as the adopt run does (one `source.def` line each).
fn old_job_accounts(host: &FakeHost, handles: &[&str]) -> Vec<String> {
    let defs: Vec<SourceDefInput> = handles.iter().map(|h| SourceDefInput {
        service: "x".into(), profile_link: format!("x:@{h}"), profile_id: None, label: (*h).into(), via: "old_job".into(), state: OUT_OF_REACH.into(),
    }).collect();
    let port: &dyn StorePort = &host.store;
    assert!(save_now(host, &mut |ctx| plan_source_defs(port, &defs, ctx)).applied);
    handles.iter().map(|h| source_key(&format!("x:@{h}"))).collect()
}

fn x(handle: &str) -> (ProfileLink, String) {
    (ProfileLink { service: "x".into(), link: format!("x:@{handle}"), profile_id: None }, format!("x:@{handle}"))
}

fn youtube(n: usize) -> (ProfileLink, String) {
    (ProfileLink { service: "youtube".into(), link: format!("youtube:@channel{n}"), profile_id: None }, format!("channel {n}"))
}

/// The journal lines written since `from` saves.
fn lines_since(host: &FakeHost, from: usize) -> Vec<EntryDraft> {
    host.saves.lock().unwrap()[from..].iter().flat_map(|s| s.lines.clone()).collect()
}

fn kinds(lines: &[EntryDraft]) -> Vec<EntryKind> {
    lines.iter().map(|l| l.kind).collect()
}

#[test]
fn wp0363_out_of_reach_link_and_unlink_one_line_each() {
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
    let key = old_job_accounts(&host, &["summer_fansite"]).remove(0);
    let before = store.tables().sb_source.clone();
    let saves = host.saves_count();
    let out = link_sources(&store, &host, &s(1), &[x("summer_fansite")], &CancelFlag::default()).unwrap();
    assert_eq!((out.changed, out.unchanged), (vec![key.clone()], Vec::<String>::new()));
    let linked = lines_since(&host, saves);
    assert_eq!(kinds(&linked), [EntryKind::SourceLink], "one source.link line, no source.def line");
    assert_eq!((linked[0].key["service"].clone(), linked[0].key["profile_link"].clone(), linked[0].after.clone()), (json!("x"), json!("x:@summer_fansite"), json!(true)));
    assert_eq!(store.tables().sb_source, before, "no source row is defined or changed");
    assert!(link_row(&store, &s(1), &key).unwrap().unwrap().linked);
    // linking again writes nothing
    let saves = host.saves_count();
    let again = link_sources(&store, &host, &s(1), &[x("summer_fansite")], &CancelFlag::default()).unwrap();
    assert_eq!((again.changed.len(), again.unchanged), (0, vec![key.clone()]));
    assert_eq!(host.saves_count(), saves);
    // unlinking writes one source.link line (after false); the row is kept
    run_unlink(&store, &host, &s(1), std::slice::from_ref(&key), &no_progress(), &CancelFlag::default()).unwrap();
    let unlinked = lines_since(&host, saves);
    assert_eq!(kinds(&unlinked), [EntryKind::SourceLink]);
    assert_eq!(unlinked[0].after, json!(false));
    assert!(!link_row(&store, &s(1), &key).unwrap().unwrap().linked);
    assert_eq!(store.tables().sb_source, before);
}

#[test]
fn wp0363_out_of_reach_unknown_service_refuses_the_whole_call() {
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
    old_job_accounts(&host, &["summer_fansite"]);
    let (saves, sources_before) = (host.saves_count(), store.tables().sb_source.clone());
    // two good entries (one of them the old job's account) and one x account no old job names
    for call in [vec![youtube(1), x("summer_fansite"), x("nobody")], vec![x("nobody"), youtube(1), youtube(2)]] {
        let error = link_sources(&store, &host, &s(1), &call, &CancelFlag::default()).unwrap_err();
        assert_eq!((error.code, error.message.as_str()), (ErrorCode::InvalidInput, SENTENCE));
    }
    let other = (ProfileLink { service: "tumblr".into(), link: "tumblr:@summer".into(), profile_id: None }, "summer".to_owned());
    assert_eq!(link_sources(&store, &host, &s(1), &[other], &CancelFlag::default()).unwrap_err().message, SENTENCE);
    assert_eq!(host.saves_count(), saves, "nothing written, not even the good entries");
    assert_eq!(store.tables().sb_source, sources_before);
    assert!(store.tables().sb_source_link.is_empty());
}

#[test]
fn wp0363_out_of_reach_counts_in_the_64_limit() {
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
    let key = old_job_accounts(&host, &["summer_fansite"]).remove(0);
    let many: Vec<(ProfileLink, String)> = (0..63).map(youtube).collect();
    assert_eq!(link_sources(&store, &host, &s(1), &many, &CancelFlag::default()).unwrap().changed.len(), 63);
    assert_eq!(link_sources(&store, &host, &s(1), &[x("summer_fansite")], &CancelFlag::default()).unwrap().changed, vec![key]);
    let saves = host.saves_count();
    let error = link_sources(&store, &host, &s(1), &[youtube(63)], &CancelFlag::default()).unwrap_err();
    assert_eq!(error.code, ErrorCode::TooLarge);
    assert!(error.message.contains("(64 are linked)"), "{}", error.message);
    assert_eq!(host.saves_count(), saves);
}

#[test]
fn wp0363_out_of_reach_is_never_read_by_the_book_sync() {
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    host.subscribe("youtube", SUB, URL, "Summer fancams");
    for i in 0..3 {
        let item = format!("i{i:02}");
        store.lib(&item, 1_750_000_000_000 + i);
        store.member(SUB, true, "youtube", &format!("v{i}"), Some(&item), Some(1_700_000_000_000 + i));
    }
    make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
    make_subject(&host, &s(2), SubjectKind::Group, &[("ODD YOUTH", true)]);
    set_member(&host, &s(2), &s(1), true);
    link_sources(&store, &host, &s(1), &[(profile_link("youtube", URL, None), "Summer fancams".into())], &CancelFlag::default()).unwrap();
    let first = run_sync(&store, &host, &[s(1), s(2)], &no_progress(), &CancelFlag::default()).unwrap();
    assert_eq!((first.sources, first.subscriptions, first.added_to_book), (1, 1, 3));
    let books = store.tables().sb_book_item.clone();
    // the account linked to the person and to her group
    let key = old_job_accounts(&host, &["summer_fansite"]).remove(0);
    for subject in [s(1), s(2)] {
        link_sources(&store, &host, &subject, &[x("summer_fansite")], &CancelFlag::default()).unwrap();
    }
    let (lines, saves) = (host.lines(), host.saves_count());
    let second = run_sync(&store, &host, &[s(1), s(2)], &no_progress(), &CancelFlag::default()).unwrap();
    assert_eq!((second.sources, second.subscriptions, second.members_read), (1, 1, first.members_read), "the account is not a source the sync reads");
    assert_eq!((second.changed, second.unchanged), (0, 3));
    assert_eq!(store.tables().sb_book_item, books, "every book as it was");
    assert_eq!((host.lines(), host.saves_count()), (lines, saves), "no statistics row and no line written for it");
    for subject in [s(1), s(2)] {
        let row = link_row(&store, &subject, &key).unwrap().unwrap();
        assert!(row.linked && row.sync == json!({}), "{subject}: {:?}", row.sync);
    }
}

/// The fake store with the state index statement answered from its source table.
struct StateIndex<'a>(&'a FakeStore);

impl StorePort for StateIndex<'_> {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        if sql != SOURCES_IN_STATE_SQL {
            return self.0.read(sql, params);
        }
        let t = self.0.tables();
        let rows: Vec<Value> = t.sb_source.values().filter(|r| r["state"] == params["st"]).take(params["n"].as_u64().unwrap() as usize).cloned().collect();
        Ok(vec![json!(rows)])
    }
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.0.commit(sql, params)
    }
    fn define(&self, statements: &[&str]) -> Result<(), StoreError> {
        self.0.define(statements)
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.0.with_engine_write_lock(work)
    }
}

#[test]
fn wp0363_sources_in_state_by_key_within_the_limit() {
    assert_eq!(SOURCES_IN_STATE_SQL, format!("SELECT {SOURCE_COLS} FROM sb_source WHERE state = $st ORDER BY source_key LIMIT $n;"));
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
    let mut keys = old_job_accounts(&host, &["a1", "b2", "c3"]);
    link_sources(&store, &host, &s(1), &[youtube(1), youtube(2)], &CancelFlag::default()).unwrap();
    keys.sort();
    let port = StateIndex(&store);
    let all = sources_in_state(&port, OUT_OF_REACH, 2_000).unwrap();
    assert_eq!(all.iter().map(|r| r.source_key.clone()).collect::<Vec<_>>(), keys);
    assert!(all.iter().all(|r| r.state == OUT_OF_REACH && r.service == "x" && r.via == "old_job"));
    let two = sources_in_state(&port, OUT_OF_REACH, 2).unwrap();
    assert_eq!(two.iter().map(|r| r.source_key.clone()).collect::<Vec<_>>(), keys[..2]);
    assert_eq!(sources_in_state(&port, "listed", 2_000).unwrap().len(), 2);
}

#[test]
fn wp0363_out_of_reach_link_restores_from_its_lines() {
    // profile A: the account defined by the old job and linked; its lines are the safety copy's
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
    let from = host.saves_count();
    let keys = old_job_accounts(&host, &["summer_fansite", "odd_youth_fan"]);
    link_sources(&store, &host, &s(1), &[x("summer_fansite"), x("odd_youth_fan")], &CancelFlag::default()).unwrap();
    let lines = lines_since(&host, from);
    assert_eq!(kinds(&lines), [EntryKind::SourceDef, EntryKind::SourceDef, EntryKind::SourceLink, EntryKind::SourceLink]);
    // profile B (fresh, the same subject id mapped): sources by profile link, then the links
    let fresh = FakeStore::default();
    let target = FakeHost::new(&fresh);
    make_subject(&target, &s(1), SubjectKind::Person, &[("Summer", true)]);
    let restore = |target: &FakeHost| -> (Value, Value) {
        let port: &dyn StorePort = &target.store;
        let defs: Vec<(Option<voxvulgi_subjects::SourceRow>, RestoreSourceFields)> = lines.iter().filter(|l| l.kind == EntryKind::SourceDef).map(|l| {
            let wanted = RestoreSourceFields { source_key: source_key(l.key["profile_link"].as_str().unwrap()), service: l.key["service"].as_str().unwrap().into(), profile_link: l.key["profile_link"].as_str().unwrap().into(), def: l.after.clone() };
            (sources(port, std::slice::from_ref(&wanted.source_key)).unwrap().into_iter().next(), wanted)
        }).collect();
        let mut tally_defs = json!(null);
        save_now(target, &mut |ctx| plan_restore_sources(&defs, ctx).map(|(plan, tally)| { tally_defs = json!(tally.written); plan }));
        let links: Vec<_> = lines.iter().filter(|l| l.kind == EntryKind::SourceLink).map(|l| {
            let key = source_key(l.key["profile_link"].as_str().unwrap());
            let source = sources(port, std::slice::from_ref(&key)).unwrap().remove(0);
            (link_row(port, &s(1), &key).unwrap(), s(1), source, l.after == json!(true), None)
        }).collect();
        let mut tally_links = json!(null);
        save_now(target, &mut |ctx| plan_restore_links(&links, ctx).map(|(plan, tally)| { tally_links = json!(tally.written); plan }));
        (tally_defs, tally_links)
    };
    assert_eq!(restore(&target), (json!({"source.def": 2}), json!({"source.link": 2})));
    let back = sources(&fresh, &keys).unwrap();
    assert!(back.iter().all(|r| r.state == OUT_OF_REACH && r.service == "x" && r.via == "old_job"), "{back:?}");
    for key in &keys {
        assert!(link_row(&fresh, &s(1), key).unwrap().unwrap().linked);
    }
    // a second restore writes 0 rows and 0 lines
    // one lock at a time: the fake's tables are one std Mutex
    let tables = |store: &FakeStore| -> (Value, Value) {
        let t = store.tables();
        (json!(t.sb_source), json!(t.sb_source_link))
    };
    let (lines_before, rows) = (target.lines(), tables(&fresh));
    assert_eq!(restore(&target), (json!({}), json!({})));
    assert_eq!(target.lines(), lines_before);
    assert_eq!(tables(&fresh), rows);
}

#[test]
fn wp0363_subject_schema_has_14_additive_statements() {
    assert_eq!(SUBJECT_SCHEMA.len(), 14);
    for statement in SUBJECT_SCHEMA {
        assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
    }
    assert_eq!(SUBJECT_SCHEMA[13], "DEFINE INDEX IF NOT EXISTS idx_sb_source_state ON sb_source FIELDS state, source_key;");
    assert_eq!(OUT_OF_REACH, "out_of_reach");
}
