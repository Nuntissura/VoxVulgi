//! Tests of the toolbox commands over an in-memory store that answers exactly the statements this
//! crate sends (by their text) and applies the conditional commit, and a host whose save plans
//! outside any lock, commits and records the journal lines. Every call names its time; no test
//! reads the wall clock. The same commands run against the pinned server in
//! `voxvulgi_sourcebook_host/tests/store_toolbox.rs`. The page commands are tested in
//! `voxvulgi_pages` (pinned server: `store_page.rs`); here only that this crate lists them and
//! passes them on.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::{json, Value};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_kernel::{CancelFlag, EntryDraft, EntryKind, ErrorCode, SbError, StoreError, StorePort};
use voxvulgi_subjects::plan::{plan_source_link, SOURCE_LINK_COMMIT_SQL};
use voxvulgi_subjects::rows::{READ_LINKS_SQL, READ_SOURCES_SQL, READ_SUBJECTS_SQL};
use voxvulgi_subjects::sync::{SavedChunk, SubscriptionRef};
use voxvulgi_subjects::profile::SERVICES;
use voxvulgi_subjects::{link_key_of, reads, source_key, SyncHost, MAX_LISTINGS};

use crate::add::{parse_link, BAD_AGENT_NAME, HINT_KNOWN, HINT_REMOVED, READ_SITE_SQL, TOOLBOX_COMMIT_SQL};
use crate::budget::{day_key, READ_DAY_SQL, SOURCES_ADDED_A_DAY};
use crate::list::{all_sources_sql, ALL_SITES_SQL, READ_HOSTS_SQL};
use crate::{dispatch_at, site_record_key, DESCRIPTORS, FETCH_PAUSE, FETCH_STATE, PAGE_READ, SITES_LIST, SOURCES_LIST, SOURCE_ADD};

/// 2026-12-14T10:00:00Z.
const NOW: i64 = 1_797_242_400_000;
const DAY_MS: i64 = 86_400_000;

fn s(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

#[derive(Default)]
struct Store {
    tables: Mutex<BTreeMap<String, BTreeMap<String, Value>>>,
    commits: Mutex<Vec<Value>>,
}

impl Store {
    fn put(&self, table: &str, key: &str, row: Value) {
        self.tables.lock().unwrap().entry(table.to_owned()).or_default().insert(key.to_owned(), row);
    }

    fn row(&self, table: &str, key: &str) -> Option<Value> {
        self.tables.lock().unwrap().get(table).and_then(|t| t.get(key)).cloned()
    }

    fn count(&self, table: &str) -> usize {
        self.tables.lock().unwrap().get(table).map_or(0, BTreeMap::len)
    }

    fn commits(&self) -> usize {
        self.commits.lock().unwrap().len()
    }

    fn all(&self, table: &str) -> Vec<Value> {
        self.tables.lock().unwrap().get(table).map(|t| t.values().cloned().collect()).unwrap_or_default()
    }

    fn at(&self, table: &str, params: &Value) -> Vec<Value> {
        let keys: Vec<String> = serde_json::from_value(params["keys"].clone()).unwrap();
        keys.iter().filter_map(|k| self.row(table, k)).collect()
    }

    fn subject(&self, id: &str, kind: &str, name: &str, state: &str) {
        self.put("sb_subject", id, json!({"subject_id": id, "kind": kind, "names": [{"name": name, "fold": name.to_lowercase(), "match": true}], "name": name,
            "name_fold": name.to_lowercase(), "begin_date": null, "sb_state": state, "merged_into": null, "rev": 1, "field_save": {}}));
    }

    fn member(&self, group: &str, person: &str) {
        self.put("sb_member", &format!("{group}.{person}"), json!({"group_id": group, "person_id": person, "linked": true, "rev": 1}));
    }

    /// A source from a subscription or an old job, linked by the operator to `subjects`.
    fn source(&self, service: &str, link: &str, label: &str, via: &str, state: &str, subjects: &[&str]) -> String {
        let key = source_key(link);
        self.put("sb_source", &key, json!({"source_key": key, "service": service, "profile_link": link, "profile_id": null, "label": label, "via": via, "state": state, "rev": 1}));
        for subject in subjects {
            self.put("sb_source_link", &link_key_of(subject, &key), json!({"subject_id": subject, "source_key": key, "linked": true, "synced_at_ms": null, "sync": {}, "rev": 1}));
        }
        key
    }

    /// The operator's `sourcebook.source.link` of one source to one subject (the subjects crate's
    /// own planner and commit); true when it wrote. Linking follows the rule of the real
    /// `link_sources`: an account or image service, or an old job's out-of-reach account; a site,
    /// a page or a video is never linked that way (it stays a listing). Unlinking takes any.
    fn operator_link(&self, subject_id: &str, key: &str, linked: bool) -> bool {
        let subject = reads::subject_row(self, subject_id).unwrap().unwrap();
        let source = reads::sources(self, &[key.to_owned()]).unwrap().remove(0);
        if linked {
            let old_job = source.state == "out_of_reach" && !source.listed_only();
            assert!(SERVICES.contains(&source.service.as_str()) || old_job, "sourcebook.source.link does not link a {} source", source.service);
        }
        let row = reads::link_row(self, subject_id, key).unwrap();
        let ctx = SaveContext { save_id: s(900), op_id: s(901 + self.commits() as u32), op_hash: "a".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: NOW };
        match plan_source_link(&subject, &source, row.as_ref(), linked, &ctx).unwrap() {
            PlanOutcome::Planned(plan) => {
                let results = self.commit(plan.commit_sql, plan.params.clone()).unwrap();
                assert_eq!(commit_outcome(&plan, &results).unwrap(), CommitOutcome::Applied);
                true
            }
            _ => false,
        }
    }

    fn link(&self, subject_id: &str, key: &str) -> Value {
        self.row("sb_source_link", &link_key_of(subject_id, key)).unwrap_or(Value::Null)
    }

    fn statement(&self, sql: &str, params: &Value) -> Value {
        let by = |table: &str, field: &str, value: &Value| self.all(table).into_iter().filter(|r| &r[field] == value).collect::<Vec<_>>();
        let pairs = |listing: bool| json!(self.all("sb_source_link").iter().filter(|r| r["linked"] == true && (r["listing"] == true) == listing).map(|r| json!([r["subject_id"], r["source_key"]])).collect::<Vec<_>>());
        if sql == crate::dig::ACCEPTED {
            json!(by("sb_picture_review","job_id",&params["job"]).iter().filter(|v| v["decision"]=="accepted").map(|v| &v["book_key"]).collect::<Vec<_>>())
        } else if sql == crate::dig::PLACED {
            json!(by("sb_placement","event_id",&params["event"]).iter().filter(|v| v["state"]=="confirmed" && params["ids"].as_array().unwrap().contains(&v["item_id"])).map(|v| &v["item_id"]).collect::<Vec<_>>())
        } else if sql == crate::dig::ACTIVE {
            json!(self.at("sb_book_item",params).iter().filter(|v| v["in_book"]==true).map(|v| &v["item_id"]).collect::<Vec<_>>())
        } else if sql == crate::dig::BRANCHES {
            json!(by("sb_branch","job_id",&params["job"]))
        } else if sql == crate::dig::VISITS {
            json!(by("sb_visit","subject_id",&params["subject"]).into_iter().filter(|v| v["event_id"] == params["event"]).collect::<Vec<_>>())
        } else if sql == crate::dig::ONE || sql == crate::dig::WAIT {
            let table = if sql == crate::dig::ONE { "sb_branch" } else { "sb_host" };
            json!(self.row(table,params["key"].as_str().unwrap()).into_iter().collect::<Vec<_>>())
        } else if sql == voxvulgi_pages::page::READ_EVENT_SQL {
            json!(self.at("sb_event",params).iter().map(|r| &r["event_id"]).collect::<Vec<_>>())
        } else if sql == voxvulgi_pages::page::EVENT_SUBJECTS_SQL {
            json!(by("sb_event","event_id",&params["e"]).iter().map(|r| &r["subject_id"]).collect::<Vec<_>>())
        } else if sql == reads::all_subjects_sql() {
            json!(self.all("sb_subject"))
        } else if sql == reads::LINKED_LINKS_SQL {
            pairs(false)
        } else if sql == reads::LISTING_LINKS_SQL {
            pairs(true)
        } else if sql == reads::LINKED_MEMBERS_SQL {
            json!(self.all("sb_member").iter().filter(|r| r["linked"] == true).map(|r| json!([r["group_id"], r["person_id"]])).collect::<Vec<_>>())
        } else if sql == READ_SUBJECTS_SQL {
            json!(self.at("sb_subject", params))
        } else if sql == READ_SOURCES_SQL {
            json!(self.at("sb_source", params))
        } else if sql == READ_LINKS_SQL {
            json!(self.at("sb_source_link", params))
        } else if sql == reads::links_of_sql() {
            json!(by("sb_source_link", "subject_id", &params["s"]))
        } else if sql == reads::groups_of_sql() {
            json!(by("sb_member", "person_id", &params["p"]))
        } else if sql == all_sources_sql() {
            json!(self.all("sb_source"))
        } else if sql == ALL_SITES_SQL {
            json!(self.all("sb_site"))
        } else if sql == READ_HOSTS_SQL {
            json!(self.at("sb_host", params))
        } else if sql == crate::list::READ_NOTICES_SQL {
            json!(self.at("sb_notice", params))
        } else if sql == READ_DAY_SQL {
            json!(self.at("sb_meta", params))
        } else if sql == READ_SITE_SQL {
            json!(self.at("sb_site", params))
        } else if sql.contains("type::record('sb_walk', $k)") {
            json!(self.at("sb_walk", params))
        } else if sql == voxvulgi_pages::page::READ_PAGE_SQL {
            json!(self.at("sb_page", params))
        } else if sql == voxvulgi_kernel::fetch::PAUSE_READ_SQL {
            json!(self.row("sb_meta", params["key"].as_str().unwrap()).into_iter().collect::<Vec<_>>())
        } else {
            panic!("the fake does not know: {sql}")
        }
    }
}

impl StorePort for Store {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        Ok(sql.split('\n').map(|statement| self.statement(statement, &params)).collect())
    }

    /// The conditional commit (this crate's, and the subjects crate's link commit for the
    /// operator's link): all revs as expected, or nothing. Nothing is deleted.
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        if sql == voxvulgi_pages::pause::PAUSE_WRITE_SQL {
            let mut row = params["fields"].clone();
            row.as_object_mut().unwrap().extend(voxvulgi_kernel::text::unguarded(&params["text"]));
            self.put("sb_meta", params["key"].as_str().unwrap(), row);
            return Ok(vec![Value::Null]);
        }
        assert!(sql == TOOLBOX_COMMIT_SQL || sql == SOURCE_LINK_COMMIT_SQL, "{sql}");
        self.commits.lock().unwrap().push(params.clone());
        let rows = params["rows"].as_array().unwrap();
        let table_of = |r: &Value| r["table"].as_str().unwrap_or("sb_source_link").to_owned();
        let current: Vec<u64> = rows.iter().map(|r| self.row(&table_of(r), r["key"].as_str().unwrap()).map_or(0, |row| row["rev"].as_u64().unwrap_or(0))).collect();
        if current.iter().zip(rows).all(|(now, r)| Some(*now) == r["expected_rev"].as_u64()) {
            for r in rows {
                let (table, key) = (table_of(r), r["key"].as_str().unwrap());
                let mut row = self.row(&table, key).unwrap_or_else(|| json!({}));
                let fields = r["fields"].as_object().unwrap().clone().into_iter().chain(voxvulgi_kernel::text::unguarded(&r["text"]));
                row.as_object_mut().unwrap().extend(fields);
                self.put(&table, key, row);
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

/// Who calls: a verified seat, a bridge-token caller under a declared name, or the window.
#[derive(Clone, Copy)]
struct Who<'a> {
    actor: &'a str,
    verified: bool,
    window: bool,
}

fn seat(name: &str) -> Who<'_> {
    Who { actor: name, verified: true, window: false }
}

fn token(name: &str) -> Who<'_> {
    Who { actor: name, verified: false, window: false }
}

const WINDOW: Who<'static> = Who { actor: "operator", verified: true, window: true };

struct Host<'a> {
    store: &'a Store,
    who: Who<'a>,
    lines: Mutex<Vec<EntryDraft>>,
}

impl SyncHost for Host<'_> {
    fn subscriptions(&self) -> Result<Vec<SubscriptionRef>, SbError> {
        Ok(Vec::new())
    }
    fn titles(&self, _: &[String]) -> Result<std::collections::HashMap<String, Vec<String>>, SbError> {
        Ok(Default::default())
    }
    fn identities(&self, _: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        Ok(Vec::new())
    }
    fn save(&self, command: &'static str, _: usize, _: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError> {
        assert_eq!(command, SOURCE_ADD);
        for _ in 0..3 {
            let PlanOutcome::Planned(plan) = plan()? else { return Ok(SavedChunk::default()) };
            let results = self.store.commit(plan.commit_sql, plan.params.clone())?;
            if commit_outcome(&plan, &results)? == CommitOutcome::Applied {
                self.lines.lock().unwrap().extend(plan.entries);
                return Ok(SavedChunk { applied: true, seqs: Vec::new() });
            }
        }
        Err(SbError::new(ErrorCode::StoreConflict, "stale"))
    }
    fn actor(&self) -> (String, bool) {
        (self.who.actor.to_owned(), self.who.verified)
    }
}

/// One call by `who` at `now`: the answer and the journal lines it wrote.
fn call_at(store: &Store, who: Who<'_>, command: &str, input: Value, now: i64) -> (Result<Value, SbError>, Vec<EntryDraft>) {
    let host = Host { store, who, lines: Mutex::default() };
    let result = dispatch_at(store, &host, command, &input, who.window, &CancelFlag::new(), now, &crate::Tools::NONE);
    let lines = host.lines.into_inner().unwrap();
    (result, lines)
}

fn add(store: &Store, who: Who<'_>, subject: &str, kind: &str, link: &str, note: Option<&str>) -> Result<Value, SbError> {
    call_at(store, who, SOURCE_ADD, json!({"subject_id": subject, "kind": kind, "link": link, "note": note}), NOW).0
}

fn list(store: &Store, command: &str, input: Value) -> Value {
    call_at(store, seat("seat-1"), command, input, NOW).0.unwrap()
}

fn code(result: Result<Value, SbError>) -> (ErrorCode, String) {
    let error = result.unwrap_err();
    (error.code, error.message)
}

#[test]
fn wp0373_descriptors() {
    let names: Vec<(&str, bool)> = DESCRIPTORS.iter().map(|d| (d.name, d.effect.mutates())).collect();
    assert_eq!(names, [("sourcebook.sources.list", false), ("sourcebook.sites.list", false), ("sourcebook.source.add", true), ("sourcebook.page.read", true), ("sourcebook.fetch.pause", true), ("sourcebook.fetch.state", false), ("sourcebook.fetch.live", true), ("sourcebook.site.pace", true),
        ("sourcebook.search.pictures", true), ("sourcebook.search.videos", true), ("sourcebook.video.queue", true), ("sourcebook.dig.open", false), ("sourcebook.dig.report", false), ("sourcebook.branch.save", true), ("sourcebook.branch.close", true), ("sourcebook.site.finding", true),
        ("sourcebook.task.next", true), ("sourcebook.task.answer", true)]);
    // the one table lists every command of the crates behind this one, and only those
    for name in ["sourcebook.page.read", "sourcebook.fetch.pause", "sourcebook.fetch.state", "sourcebook.fetch.live"] {
        assert!(voxvulgi_pages::serves(name) && crate::serves(name), "{name}");
    }
    assert_eq!(DESCRIPTORS.iter().filter(|d| voxvulgi_pages::serves(d.name)).count(), 4);
    assert!(DESCRIPTORS.iter().all(|d| crate::serves(d.name) && d.summary.ends_with('.')));
    assert!(!crate::serves("sourcebook.source.link") && !crate::serves("sourcebook.sources"));
    assert!(TOOLBOX_COMMIT_SQL.contains("type::record($r.table, $r.key)") && TOOLBOX_COMMIT_SQL.contains("string::slice("));
    // the commit deletes nothing (WP-0360 A07): its last statements are the upserts and the read of the revs
    assert!(!TOOLBOX_COMMIT_SQL.contains("DELETE") && !TOOLBOX_COMMIT_SQL.contains("REMOVE") && TOOLBOX_COMMIT_SQL.ends_with(" RETURN NONE; }; }; RETURN $current;"));
}

#[test]
fn wp0373_page_commands_are_passed_on_with_who_asks() {
    // the facade hands the page commands to voxvulgi_pages with the caller's name, whether it is
    // verified and whether it is the window: the window pauses as the operator, a seat may not,
    // and the full key reads the switch's state under the name it declared
    let store = Store::default();
    let call = |who: Who<'_>, command: &str, input: Value| call_at(&store, who, command, input, NOW).0;
    assert_eq!(call(token("codex.agent-1"), FETCH_STATE, json!({})).unwrap(), json!({"paused": false, "actor": null, "verified": null, "updated_at_ms": null}));
    assert_eq!(code(call(seat("seat-1"), FETCH_PAUSE, json!({"paused": true}))), (ErrorCode::NotPermitted, "Only the operator pauses Sourcebook fetching.".to_owned()));
    assert_eq!(code(call(seat("seat-1"), FETCH_STATE, json!({}))), (ErrorCode::NotPermitted, "Only the operator reads the Sourcebook fetch switch.".to_owned()));
    assert_eq!(call(WINDOW, FETCH_PAUSE, json!({"paused": true})).unwrap(), json!({"paused": true}));
    assert_eq!(call(WINDOW, FETCH_STATE, json!({})).unwrap(), json!({"paused": true, "actor": "operator", "verified": true, "updated_at_ms": NOW}));
    // a page read reaches the page crate too: paused, and without a fetch port, it asks for nothing
    assert_eq!(code(call(seat("seat-1"), PAGE_READ, json!({"url": "https://fan.example.com/g/1"}))), (ErrorCode::NotReady, "Sourcebook fetching is paused.".to_owned()));
    assert_eq!(call(token("codex.agent-1"), FETCH_PAUSE, json!({"paused": false})).unwrap(), json!({"paused": false}));
    assert_eq!(call(token("codex.agent-1"), FETCH_STATE, json!({})).unwrap(), json!({"paused": false, "actor": "codex.agent-1", "verified": false, "updated_at_ms": NOW}));
    assert_eq!(code(call(seat("seat-1"), PAGE_READ, json!({"url": "https://fan.example.com/g/1"}))), (ErrorCode::NotPermitted, "Reading real sites is not switched on yet.".to_owned()));
}

#[test]
fn wp0373_a_seat_named_operator_adds_nothing() {
    let store = Store::default();
    store.subject(&s(1), "person", "Summer", "active");
    for name in ["operator", "Operator", " OPERATOR "] {
        let (answer, lines) = call_at(&store, seat(name), SOURCE_ADD, json!({"subject_id": s(1), "kind": "page", "link": "https://fan.example.com/g/1"}), NOW);
        assert_eq!(code(answer), (ErrorCode::InvalidInput, BAD_AGENT_NAME.to_owned()), "{name:?}");
        assert!(lines.is_empty());
    }
    assert_eq!((store.commits(), store.count("sb_source"), store.count("sb_source_link"), store.count("sb_meta")), (0, 0, 0, 0));
    // the lists still answer for such a seat; the window and a token caller add as before
    assert!(call_at(&store, seat("operator"), SOURCES_LIST, json!({}), NOW).0.is_ok());
    assert_eq!(add(&store, WINDOW, &s(1), "page", "https://fan.example.com/g/1", None).unwrap()["linked"], json!(true));
    assert_eq!(add(&store, token("Operator"), &s(1), "page", "https://fan.example.com/g/2", None).unwrap()["linked"], json!(true));
    assert_eq!(store.row("sb_source", &source_key("page:https://fan.example.com/g/2")).unwrap()["added_by"], json!("unnamed"));
}

#[test]
fn wp0373_links_by_kind() {
    let read = |kind: &str, link: &str| parse_link(kind, link).map(|p| (p.link.service, p.link.link, p.label, p.state, p.site_key, p.makes_site));
    let ok = |kind: &str, link: &str, service: &str, normal: &str, label: &str, state: &str, site: Option<&str>, makes: bool| {
        assert_eq!(read(kind, link).unwrap(), (service.to_owned(), normal.to_owned(), label.to_owned(), state, site.map(str::to_owned), makes), "{kind} {link}");
    };
    ok("site", "https://Fan.Example.com/gallery?page=2", "site", "site:https://fan.example.com", "fan.example.com", "listed", Some("fan.example.com"), true);
    ok("site", "http://localhost:8080/x", "site", "site:http://localhost:8080", "localhost:8080", "listed", Some("localhost:8080"), true);
    ok("page", "https://fan.example.com/g/1?utm_source=a&p=2#top", "page", "page:https://fan.example.com/g/1?p=2", "fan.example.com/g/1?p=2", "listed", Some("fan.example.com"), true);
    // a video's site key is its host's, also on a host VoxVulgi never fetches; it makes no site row
    ok("video", "https://www.youtube.com/watch?v=abc", "video", "video:https://www.youtube.com/watch?v=abc", "www.youtube.com/watch?v=abc", "listed", Some("www.youtube.com"), false);
    for (kind, link) in [("site", "https://Fan.Example.com:8443/a"), ("page", "https://fan.example.com/g/1"), ("video", "https://www.youtube.com/watch?v=abc"), ("video", "https://tv.example.com/v/9"),
        ("account", "https://www.youtube.com/@odd_youth"), ("account", "https://www.instagram.com/odd.youth/"), ("account", "https://www.tiktok.com/@odd.youth"), ("account", "https://x.com/summer_fan")] {
        let parsed = parse_link(kind, link).unwrap();
        assert_eq!(parsed.site_key, voxvulgi_subjects::site_key_of(&parsed.link.service, &parsed.link.link), "{kind} {link}: the add answer and the list row agree");
        assert_eq!(parsed.site_key.is_some(), kind != "account", "{kind} {link}");
    }
    ok("video", "https://tv.example.com/v/9", "video", "video:https://tv.example.com/v/9", "tv.example.com/v/9", "listed", Some("tv.example.com"), false);
    ok("account", "https://www.youtube.com/@ODD_YOUTH/videos", "youtube", "youtube:@odd_youth/videos", "youtube:@odd_youth/videos", "listed", None, false);
    ok("account", "https://www.instagram.com/Odd.Youth/", "instagram", "instagram:odd.youth", "instagram:odd.youth", "listed", None, false);
    ok("account", "https://www.tiktok.com/@Odd.Youth?lang=en", "tiktok", "tiktok:@odd.youth", "tiktok:@odd.youth", "listed", None, false);
    ok("account", "https://x.com/Summer_Fan/media", "x", "x:@summer_fan", "@summer_fan", "out_of_reach", None, false);
    ok("account", "https://twitter.com/@Summer_Fan", "x", "x:@summer_fan", "@summer_fan", "out_of_reach", None, false);
    ok("account", "https://mobile.twitter.com/Summer_Fan", "x", "x:@summer_fan", "@summer_fan", "out_of_reach", None, false);
    ok("account", "https://m.twitter.com/Summer_Fan", "x", "x:@summer_fan", "@summer_fan", "out_of_reach", None, false);
    ok("account", "https://m.x.com/Summer_Fan/media", "x", "x:@summer_fan", "@summer_fan", "out_of_reach", None, false);
    ok("account", "https://mobile.x.com/Summer_Fan", "x", "x:@summer_fan", "@summer_fan", "out_of_reach", None, false);
    ok("account", "https://www.x.com/Summer_Fan", "x", "x:@summer_fan", "@summer_fan", "out_of_reach", None, false);
    ok("account", "https://weibo.com/u/1234567890", "x", "x:weibo/u/1234567890", "weibo/u/1234567890", "out_of_reach", None, false);
    ok("account", "https://m.weibo.cn/SummerFan", "x", "x:weibo/summerfan", "weibo/summerfan", "out_of_reach", None, false);
    // refused hosts keep their pointer sentences for a site or a page
    for (kind, link, sentence) in [
        ("site", "https://www.youtube.com/", "Sourcebook does not fetch www.youtube.com: add the account as a subscription."),
        ("page", "https://www.instagram.com/p/Cabc/", "Sourcebook does not fetch www.instagram.com: add the account as a subscription."),
        ("page", "https://x.com/summer_fan/status/1", "Sourcebook does not fetch x.com: out of reach in this version."),
        ("site", "https://weibo.com/", "Sourcebook does not fetch weibo.com: out of reach in this version."),
        ("page", "https://pbs.twimg.com/media/a.jpg", "Sourcebook does not fetch pbs.twimg.com: out of reach in this version."),
        ("page", "https://help.x.com/en", "Sourcebook does not fetch help.x.com: out of reach in this version."),
    ] {
        assert_eq!(code(read(kind, link).map(|_| Value::Null)), (ErrorCode::InvalidInput, sentence.to_owned()), "{kind} {link}");
    }
    // what is not a link of its kind
    let long = format!("https://fan.example.com/{}", "a".repeat(2_048));
    for (kind, link, sentence) in [
        ("page", "ftp://fan.example.com/a", crate::add::BAD_LINK), ("site", "fan.example.com", crate::add::BAD_LINK), ("page", "https://u:p@fan.example.com/", crate::add::BAD_LINK),
        ("video", "javascript:alert(1)", crate::add::BAD_LINK), ("feed", "https://fan.example.com/", crate::add::BAD_KIND), ("page", long.as_str(), crate::add::LONG_LINK),
        ("account", "https://fan.example.com/summer", crate::add::BAD_ACCOUNT),
        ("account", "https://www.youtube.com/watch?v=abc", "This is not a YouTube channel or playlist account link; add one video or post with kind video."),
        ("account", "https://www.instagram.com/p/Cabc/", "This is not an Instagram account link; add one video or post with kind video."),
        ("account", "https://x.com/home", "This is not an X account link; give a link like https://x.com/<name>."),
        ("account", "https://weibo.com/", "This is not a Weibo account link; give a link like https://weibo.com/u/<number>."),
        // X's other hosts and look-alike hosts are no account: help.x.com/en is not the account @en
        ("account", "https://help.x.com/en", crate::add::BAD_ACCOUNT), ("account", "https://business.twitter.com/en", crate::add::BAD_ACCOUNT),
        ("account", "https://s.weibo.com/weibo", crate::add::BAD_ACCOUNT), ("account", "https://x.com.evil.example/summer_fan", crate::add::BAD_ACCOUNT),
        ("account", "https://notx.com/summer_fan", crate::add::BAD_ACCOUNT), ("account", "https://x.com.co/summer_fan", crate::add::BAD_ACCOUNT),
        ("account", "https://twitter.com.example.org/summer_fan", crate::add::BAD_ACCOUNT),
        // a host with an empty label, or a dot left after the one trailing dot
        ("site", "https://fan..example.com/", crate::add::BAD_LINK), ("page", "https://fan.example.com../a", crate::add::BAD_LINK), ("account", "https://x..com/summer_fan", crate::add::BAD_LINK),
        ("video", "https://.tv.example.com/v/9", crate::add::BAD_LINK), ("account", "https://x.com../summer_fan", crate::add::BAD_LINK),
    ] {
        assert_eq!(code(read(kind, link).map(|_| Value::Null)), (ErrorCode::InvalidInput, sentence.to_owned()), "{kind} {link}");
    }
    // a look-alike of a refused host is an ordinary site; one trailing dot is the host itself
    ok("site", "https://notyoutube.com/", "site", "site:https://notyoutube.com", "notyoutube.com", "listed", Some("notyoutube.com"), true);
    ok("account", "https://x.com./Summer_Fan", "x", "x:@summer_fan", "@summer_fan", "out_of_reach", None, false);
    assert!(parse_link("page", &format!("https://fan.example.com/{}", "a".repeat(2_048 - 24))).is_ok(), "2,048 characters fit");
}

#[test]
fn wp0373_add_each_kind_once() {
    let store = Store::default();
    store.subject(&s(1), "person", "Summer", "active");
    store.subject(&s(2), "person", "Winter", "active");
    store.subject(&s(9), "person", "Gone", "deleted");
    // a site by a seat whose name has the shape of a record id, with a note that has the shape of a date
    let agent = seat("codex:agent1");
    let (answer, lines) = call_at(&store, agent, SOURCE_ADD, json!({"subject_id": s(1), "kind": "site", "link": "http://Localhost:8080/gallery", "note": "2004-02-29"}), NOW);
    let key = source_key("site:http://localhost:8080");
    assert_eq!(answer.unwrap(), json!({"source_key": key, "service": "site", "created": true, "linked": true, "state": "listed", "site_key": "localhost:8080", "hint": null}));
    let source = store.row("sb_source", &key).unwrap();
    assert_eq!((source["service"].clone(), source["profile_link"].clone(), source["label"].clone(), source["via"].clone(), source["state"].clone()),
        (json!("site"), json!("site:http://localhost:8080"), json!("localhost:8080"), json!("agent"), json!("listed")));
    assert_eq!((source["added_by"].clone(), source["added_at_ms"].clone(), source["added_verified"].clone(), source["actor"].clone(), source["rev"].clone()),
        (json!("codex:agent1"), json!(NOW), json!(true), json!("codex:agent1"), json!(1)));
    let link = store.link(&s(1), &key);
    assert_eq!((link["linked"].clone(), link["listing"].clone(), link["added_by"].clone(), link["added_at_ms"].clone(), link["added_verified"].clone(), link["added_via"].clone(), link["note"].clone(), link["sync"].clone()),
        (json!(true), json!(true), json!("codex:agent1"), json!(NOW), json!(true), json!("agent"), json!("2004-02-29"), json!({})));
    let site = store.row("sb_site", &site_record_key("localhost:8080")).unwrap();
    assert_eq!(site, json!({"revision":1,"findings":[],"historical_hint":null,"site_key": "localhost:8080", "state": "not_tried", "first_visit_ms": null, "last_visit_ms": null, "pages": 0, "pictures_new": 0,
        "pictures_known": 0, "added_by": "codex:agent1", "created_at_ms": NOW, "updated_at_ms": NOW, "rev": 1}));
    let day = store.row("sb_meta", &day_key("codex:agent1", true, 20261214)).unwrap();
    assert_eq!((day["sources_added"].clone(), day["rev"].clone(), day["day"].clone(), day["actor"].clone(), day["verified"].clone()), (json!(1), json!(1), json!(20261214), json!("codex:agent1"), json!(true)));
    // the two journal lines: the definition, and the link whose after carries who added it, the note and the listing mark
    assert_eq!(lines.iter().map(|l| (l.kind, l.rev, l.actor.as_str())).collect::<Vec<_>>(), [(EntryKind::SourceDef, 1, "codex:agent1"), (EntryKind::SourceLink, 1, "codex:agent1")]);
    assert_eq!(Value::Object(lines[0].key.clone()), json!({"source_key": key, "service": "site", "profile_link": "site:http://localhost:8080"}));
    assert_eq!(lines[0].after, json!({"profile_id": null, "label": "localhost:8080", "via": "agent", "state": "listed", "added_by": "codex:agent1", "added_at_ms": NOW, "added_verified": true}));
    assert_eq!(Value::Object(lines[1].key.clone()), json!({"source_key": key, "service": "site", "profile_link": "site:http://localhost:8080", "subject_id": s(1)}));
    assert_eq!(lines[1].after, json!({"linked": true, "added_by": "codex:agent1", "added_at_ms": NOW, "added_verified": true, "via": "agent", "note": "2004-02-29", "listing": true}));
    // every free text of the commit is guarded, none rides in fields
    let commit = store.commits.lock().unwrap()[0].clone();
    let rows = commit["rows"].as_array().unwrap();
    assert_eq!(rows.iter().map(|r| r["table"].as_str().unwrap()).collect::<Vec<_>>(), ["sb_source", "sb_source_link", "sb_site", "sb_meta"]);
    assert_eq!((rows[0]["text"]["label"].clone(), rows[0]["text"]["added_by"].clone(), rows[0]["text"]["profile_link"].clone()), (json!("~localhost:8080"), json!("~codex:agent1"), json!("~site:http://localhost:8080")));
    assert_eq!((rows[1]["text"]["note"].clone(), rows[1]["text"]["added_by"].clone(), rows[1]["text"]["actor"].clone()), (json!("~2004-02-29"), json!("~codex:agent1"), json!("~codex:agent1")));
    assert_eq!((rows[2]["text"]["site_key"].clone(), rows[2]["text"]["added_by"].clone(), rows[3]["text"]["actor"].clone()), (json!("~localhost:8080"), json!("~codex:agent1"), json!("~codex:agent1")));
    for row in rows {
        for field in ["label", "added_by", "note", "site_key", "actor", "profile_link"] {
            assert!(row["fields"].get(field).is_none(), "{field} of {} rides guarded", row["table"]);
        }
    }

    // the same link again, written another way: one row, nothing written, no budget used
    let commits = store.commits();
    let (again, lines) = call_at(&store, agent, SOURCE_ADD, json!({"subject_id": s(1), "kind": "site", "link": "http://localhost:8080/other#x", "note": "another"}), NOW);
    assert_eq!(again.unwrap(), json!({"source_key": key, "service": "site", "created": false, "linked": true, "state": "listed", "site_key": "localhost:8080", "hint": null}));
    assert!(lines.is_empty());
    assert_eq!((store.commits(), store.count("sb_source"), store.count("sb_source_link"), store.count("sb_site")), (commits, 1, 1, 1));
    assert_eq!(store.link(&s(1), &key)["note"], json!("2004-02-29"), "the first note stays");
    // the same source for another subject: the source stays, one link line, the site row stays, the day counts it
    let (second, lines) = call_at(&store, agent, SOURCE_ADD, json!({"subject_id": s(2), "kind": "site", "link": "http://localhost:8080"}), NOW);
    assert_eq!((second.unwrap()["created"].clone(), lines.iter().map(|l| l.kind).collect::<Vec<_>>()), (json!(false), vec![EntryKind::SourceLink]));
    assert_eq!((lines[0].after["note"].clone(), lines[0].after["listing"].clone()), (Value::Null, json!(true)));
    assert_eq!((store.count("sb_source"), store.count("sb_source_link"), store.count("sb_site")), (1, 2, 1));
    assert_eq!(store.row("sb_meta", &day_key("codex:agent1", true, 20261214)).unwrap()["sources_added"], json!(2));

    // a page, a video and accounts
    let page = add(&store, seat("seat-1"), &s(1), "page", "https://fan.example.com/g/1?utm_source=x", Some("a:b")).unwrap();
    assert_eq!((page["service"].clone(), page["site_key"].clone(), page["created"].clone()), (json!("page"), json!("fan.example.com"), json!(true)));
    assert!(store.row("sb_site", &site_record_key("fan.example.com")).is_some());
    let video = add(&store, seat("seat-1"), &s(1), "video", "https://www.youtube.com/watch?v=abc", Some("0f8fad5b-d9cb-469f-a165-70867728950e")).unwrap();
    assert_eq!((video["service"].clone(), video["site_key"].clone(), video["state"].clone()), (json!("video"), json!("www.youtube.com"), json!("listed")));
    assert!(store.row("sb_site", &site_record_key("www.youtube.com")).is_none(), "a video makes no site row, also on a host VoxVulgi never fetches");
    let other_video = add(&store, seat("seat-1"), &s(1), "video", "https://tv.example.com/v/9", None).unwrap();
    assert_eq!(other_video["site_key"], json!("tv.example.com"));
    assert!(store.row("sb_site", &site_record_key("tv.example.com")).is_none(), "a video makes no site row");
    let account = add(&store, seat("seat-1"), &s(1), "account", "https://www.youtube.com/@ODD_YOUTH", None).unwrap();
    assert_eq!((account["service"].clone(), account["state"].clone(), account["site_key"].clone()), (json!("youtube"), json!("listed"), Value::Null));
    let x = add(&store, seat("seat-1"), &s(1), "account", "https://x.com/Summer_Fan", None).unwrap();
    assert_eq!((x["service"].clone(), x["state"].clone(), x["source_key"].clone()), (json!("x"), json!("out_of_reach"), json!(source_key("x:@summer_fan"))));
    let x_row = store.row("sb_source", &source_key("x:@summer_fan")).unwrap();
    assert_eq!((x_row["via"].clone(), x_row["state"].clone(), x_row["label"].clone()), (json!("agent"), json!("out_of_reach"), json!("@summer_fan")));
    assert_eq!(store.count("sb_site"), 2, "only site and page links make a site row");
    let notes: Vec<Value> = store.all("sb_source_link").into_iter().filter(|l| l["subject_id"] == json!(s(1))).map(|l| l["note"].clone()).filter(|n| !n.is_null()).collect();
    assert!(notes.contains(&json!("a:b")) && notes.contains(&json!("0f8fad5b-d9cb-469f-a165-70867728950e")) && notes.contains(&json!("2004-02-29")));
    assert!(store.all("sb_source_link").iter().all(|l| l["listing"] == true), "every link of sourcebook.source.add is a listing");

    // the operator's own window: via operator, added by the operator, verified, not metered
    let (typed, _) = call_at(&store, WINDOW, SOURCE_ADD, json!({"subject_id": s(1), "kind": "page", "link": "https://blog.example.net/post/1"}), NOW);
    let typed = typed.unwrap();
    let typed_key = typed["source_key"].as_str().unwrap();
    let row = store.row("sb_source", typed_key).unwrap();
    assert_eq!((row["via"].clone(), row["added_by"].clone(), row["added_verified"].clone()), (json!("operator"), json!("operator"), json!(true)));
    assert_eq!((store.link(&s(1), typed_key)["added_via"].clone(), store.link(&s(1), typed_key)["listing"].clone()), (json!("operator"), json!(true)));
    assert!(!store.all("sb_meta").iter().any(|r| r["actor"] == "operator"));

    // a source from a subscription or an old job is left as it is and is not linked here; the answer says why
    let sub = store.source("youtube", "youtube:@winter_official", "Winter official", "subscription", "listed", &[]);
    let old = store.source("x", "x:@old_fansite", "old_fansite", "old_job", "out_of_reach", &[]);
    let commits = store.commits();
    for who in [seat("seat-1"), WINDOW] {
        assert_eq!(add(&store, who, &s(1), "account", "https://www.youtube.com/@Winter_Official", None).unwrap(),
            json!({"source_key": sub, "service": "youtube", "created": false, "linked": false, "state": "listed", "site_key": null, "hint": HINT_KNOWN}));
    }
    assert_eq!(HINT_KNOWN, "VoxVulgi already knows this account from a subscription or an old job. The operator links it on the subject's page.");
    let known = add(&store, seat("seat-1"), &s(1), "account", "https://x.com/old_fansite", None).unwrap();
    assert_eq!((known["linked"].clone(), known["source_key"].clone(), known["hint"].clone(), known["state"].clone()), (json!(false), json!(old), json!(HINT_KNOWN), json!("out_of_reach")));
    assert_eq!(store.commits(), commits);
    assert!(store.link(&s(1), &sub).is_null());
    // once the operator linked it to her, the add answers linked without a hint
    assert!(store.operator_link(&s(1), &sub, true));
    assert_eq!(add(&store, seat("seat-1"), &s(1), "account", "https://www.youtube.com/@Winter_Official", None).unwrap()["hint"], Value::Null);

    // refusals: an unknown subject, a removed one, a bad id, a bad note, a refused host
    assert_eq!(code(add(&store, seat("seat-1"), &s(404), "site", "https://a.example", None)), (ErrorCode::NotFound, "No such subject exists; reload the list.".to_owned()));
    assert_eq!(code(add(&store, seat("seat-1"), &s(9), "site", "https://a.example", None)).1, "Gone was removed; bring it back with Undo before adding a source.");
    assert_eq!(code(add(&store, seat("seat-1"), "not-an-id", "site", "https://a.example", None)).0, ErrorCode::InvalidInput);
    assert_eq!(code(add(&store, seat("seat-1"), &s(1), "site", "https://a.example", Some(&"n".repeat(501)))), (ErrorCode::InvalidInput, crate::add::BAD_NOTE.to_owned()));
    assert!(add(&store, seat("seat-1"), &s(1), "site", "https://b.example", Some(&"\u{D55C}".repeat(500))).is_ok(), "500 characters fit");
    assert_eq!(code(add(&store, seat("seat-1"), &s(1), "page", "https://www.tiktok.com/@a/video/1", None)).1, "Sourcebook does not fetch www.tiktok.com: add the account as a subscription.");
    assert_eq!(code(call_at(&store, seat("seat-1"), SOURCE_ADD, json!({"subject_id": s(1), "link": "https://a.example"}), NOW).0).1, crate::add::BAD_KIND);
    assert_eq!(code(call_at(&store, seat("seat-1"), SOURCE_ADD, json!({"subject_id": s(1), "kind": "site", "note": 7, "link": "https://a.example"}), NOW).0).1, crate::add::BAD_NOTE);
}

#[test]
fn wp0373_a_listing_the_operator_unlinked() {
    let store = Store::default();
    store.subject(&s(1), "person", "Summer", "active");
    let added = add(&store, seat("seat-1"), &s(1), "page", "https://fan.example.com/g/1", Some("found on a forum")).unwrap();
    let key = added["source_key"].as_str().unwrap().to_owned();
    // the operator unlinks it (sourcebook.source.link linked false): the row keeps its facts
    assert!(store.operator_link(&s(1), &key, false));
    let unlinked = store.link(&s(1), &key);
    assert_eq!((unlinked["linked"].clone(), unlinked["listing"].clone(), unlinked["added_by"].clone(), unlinked["note"].clone(), unlinked["rev"].clone()), (json!(false), json!(true), json!("seat-1"), json!("found on a forum"), json!(2)));
    // a seat or a token caller adding it again does not put it back, uses no budget and is told why
    let (commits, day) = (store.commits(), store.row("sb_meta", &day_key("seat-1", true, 20261214)).unwrap());
    for who in [seat("seat-1"), seat("seat-2"), token("someone")] {
        let (answer, lines) = call_at(&store, who, SOURCE_ADD, json!({"subject_id": s(1), "kind": "page", "link": "https://fan.example.com/g/1", "note": "again"}), NOW);
        assert_eq!(answer.unwrap(), json!({"source_key": key, "service": "page", "created": false, "linked": false, "state": "listed", "site_key": "fan.example.com", "hint": HINT_REMOVED}));
        assert!(lines.is_empty());
    }
    assert_eq!(HINT_REMOVED, "This source was removed from this subject. The operator can put it back on the subject's page.");
    assert_eq!((store.commits(), store.row("sb_meta", &day_key("seat-1", true, 20261214)).unwrap(), store.link(&s(1), &key)), (commits, day, unlinked));
    assert_eq!(store.count("sb_meta"), 1, "no day row for the callers that were told no");
    // the operator's window adds it again (Undo of the unlink): linked, a listing, with the agent's facts and note
    let (back, lines) = call_at(&store, WINDOW, SOURCE_ADD, json!({"subject_id": s(1), "kind": "page", "link": "https://fan.example.com/g/1"}), NOW + 60_000);
    assert_eq!(back.unwrap(), json!({"source_key": key, "service": "page", "created": false, "linked": true, "state": "listed", "site_key": "fan.example.com", "hint": null}));
    let facts = json!({"linked": true, "added_by": "seat-1", "added_at_ms": NOW, "added_verified": true, "via": "agent", "note": "found on a forum", "listing": true});
    assert_eq!(lines.iter().map(|l| (l.kind, l.rev, l.after.clone())).collect::<Vec<_>>(), [(EntryKind::SourceLink, 3, facts)]);
    let relinked = store.link(&s(1), &key);
    assert_eq!((relinked["linked"].clone(), relinked["listing"].clone(), relinked["added_by"].clone(), relinked["added_at_ms"].clone(), relinked["added_verified"].clone(), relinked["added_via"].clone(), relinked["note"].clone(), relinked["rev"].clone()),
        (json!(true), json!(true), json!("seat-1"), json!(NOW), json!(true), json!("agent"), json!("found on a forum"), json!(3)));
    assert_eq!(store.count("sb_meta"), 1, "the window is not metered");
    // a note sent with the operator's add replaces the note; who added it stays
    assert!(store.operator_link(&s(1), &key, false));
    let (_, lines) = call_at(&store, WINDOW, SOURCE_ADD, json!({"subject_id": s(1), "kind": "page", "link": "https://fan.example.com/g/1", "note": "checked by me"}), NOW + 120_000);
    assert_eq!((lines[0].after["note"].clone(), lines[0].after["added_by"].clone(), lines[0].after["added_at_ms"].clone()), (json!("checked by me"), json!("seat-1"), json!(NOW)));
    assert_eq!(store.link(&s(1), &key)["note"], json!("checked by me"));
    // a listed account: the operator's own link of that subject (the link list) makes it count:
    // the mark is cleared, the facts stay, and the list row says so
    let account = add(&store, seat("seat-1"), &s(1), "account", "https://www.tiktok.com/@summer.clips", Some("her clips")).unwrap();
    let account = account["source_key"].as_str().unwrap().to_owned();
    assert_eq!(store.link(&s(1), &account)["listing"], json!(true));
    assert!(store.operator_link(&s(1), &account, true));
    let counting = store.link(&s(1), &account);
    assert_eq!((counting["linked"].clone(), counting["listing"].clone(), counting["added_by"].clone(), counting["note"].clone()), (json!(true), json!(false), json!("seat-1"), json!("her clips")));
    assert!(!store.operator_link(&s(1), &account, true), "linked and counting already: nothing to do");
    let listed = list(&store, SOURCES_LIST, json!({"subject_id": s(1)}));
    let rows = listed["rows"].as_array().unwrap();
    let row = rows.iter().find(|r| r["source_key"] == account.as_str()).unwrap();
    assert_eq!((row["listing"].clone(), row["added_by"].clone(), row["note"].clone(), row["via"].clone()), (json!(false), json!("seat-1"), json!("her clips"), json!("agent")));
    assert_eq!(rows.iter().find(|r| r["source_key"] == key.as_str()).unwrap()["listing"], json!(true), "the page stays a listing");
}

#[test]
fn wp0373_day_budget() {
    let store = Store::default();
    for n in 1..=2 {
        store.subject(&s(n), "person", &format!("Subject {n}"), "active");
    }
    let page = |n: u64| format!("https://fan.example.com/page/{n}");
    let add_at = |who: Who<'_>, subject: &str, link: &str, now: i64| call_at(&store, who, SOURCE_ADD, json!({"subject_id": subject, "kind": "page", "link": link}), now).0;
    for n in 0..SOURCES_ADDED_A_DAY {
        assert_eq!(add_at(seat("seat-1"), &s(1 + (n % 2) as u32), &page(n), NOW).unwrap()["created"], json!(true), "{n}");
    }
    assert_eq!(store.row("sb_meta", &day_key("seat-1", true, 20261214)).unwrap()["sources_added"], json!(50));
    // the fifty-first: TOO_MANY with the budget's name and the reset time; nothing is written
    let before = (store.count("sb_source"), store.count("sb_source_link"), store.commits());
    let error = add_at(seat("seat-1"), &s(1), &page(50), NOW).unwrap_err();
    assert_eq!((error.code, error.message.as_str(), error.retry_after_ms), (ErrorCode::TooMany, "The day budget sources_added (50 a day) is used up; it resets at 2026-12-15T00:00:00Z.", Some(14 * 3_600_000)));
    assert_eq!((store.count("sb_source"), store.count("sb_source_link"), store.commits()), before);
    // a link already added costs nothing and still answers
    assert_eq!(add_at(seat("seat-1"), &s(1), &page(0), NOW).unwrap()["linked"], json!(true));
    // another seat and the operator's own window are not held by this seat's day
    assert!(add_at(seat("seat-2"), &s(1), &page(50), NOW).is_ok());
    assert!(add_at(WINDOW, &s(1), &page(51), NOW).is_ok());
    // a bridge-token caller that declares the seat's name has its own day: the seat's is neither used nor used up for it
    let declared = add_at(token("seat-1"), &s(1), &page(60), NOW).unwrap();
    assert_eq!(declared["created"], json!(true));
    let forged = store.row("sb_source", declared["source_key"].as_str().unwrap()).unwrap();
    assert_eq!((forged["added_by"].clone(), forged["added_verified"].clone(), forged["via"].clone()), (json!("seat-1"), json!(false), json!("agent")));
    assert_eq!(store.link(&s(1), declared["source_key"].as_str().unwrap())["added_verified"], json!(false));
    assert_eq!(store.row("sb_meta", &day_key("seat-1", true, 20261214)).unwrap()["sources_added"], json!(50), "the seat's day is untouched");
    let token_day = store.row("sb_meta", &day_key("seat-1", false, 20261214)).unwrap();
    assert_eq!((token_day["sources_added"].clone(), token_day["verified"].clone()), (json!(1), json!(false)));
    // a declared operator (or no name) is "unnamed", never the operator
    let unnamed = add_at(token("operator"), &s(2), &page(61), NOW).unwrap();
    let row = store.row("sb_source", unnamed["source_key"].as_str().unwrap()).unwrap();
    assert_eq!((row["added_by"].clone(), row["added_verified"].clone(), row["via"].clone()), (json!("unnamed"), json!(false), json!("agent")));
    assert!(store.row("sb_meta", &day_key("unnamed", false, 20261214)).is_some() && !store.all("sb_meta").iter().any(|r| r["actor"] == "operator"));
    // the last instant of the day is still used up; the next UTC day starts at none
    assert_eq!(add_at(seat("seat-1"), &s(2), &page(52), NOW + 14 * 3_600_000 - 1).unwrap_err().code, ErrorCode::TooMany);
    assert_eq!(add_at(seat("seat-1"), &s(2), &page(52), NOW + 14 * 3_600_000).unwrap()["created"], json!(true));
    assert_eq!(store.row("sb_meta", &day_key("seat-1", true, 20261215)).unwrap()["sources_added"], json!(1));
    assert_eq!(store.row("sb_meta", &day_key("seat-1", true, 20261214)).unwrap()["sources_added"], json!(50), "yesterday's row stays");
    // nothing deletes a day row: the rows of earlier days stay, also weeks later
    let days = |store: &Store| { let mut d: Vec<u64> = store.all("sb_meta").iter().filter(|r| r["kind"] == "toolbox_day").map(|r| r["day"].as_u64().unwrap()).collect(); d.sort(); d.dedup(); d };
    let rows = store.count("sb_meta");
    assert!(add_at(seat("seat-3"), &s(2), &page(72), NOW + 8 * DAY_MS).is_ok());
    assert!(add_at(seat("seat-3"), &s(2), &page(73), NOW + 40 * DAY_MS).is_ok());
    assert_eq!((days(&store), store.count("sb_meta")), (vec![20261214, 20261215, 20261222, 20270123], rows + 2));
    assert!(store.commits.lock().unwrap().iter().all(|c| c.as_object().unwrap().keys().eq(["rows"])), "the commit takes its rows and nothing else");
}

#[test]
fn wp0373_listings_have_their_own_room() {
    let store = Store::default();
    store.subject(&s(1), "person", "Summer", "active");
    // 64 sources the operator linked: the subject is full for the operator's links, not for listings
    for n in 0..64 {
        store.source("youtube", &format!("youtube:@channel{n}"), &format!("channel {n}"), "subscription", "listed", &[&s(1)]);
    }
    assert_eq!(reads::check_source_room(&store, &s(1), 1).unwrap_err().message, "A subject has at most 64 sources (64 are linked); unlink one before linking more.");
    assert!(add(&store, seat("seat-1"), &s(1), "site", "https://a.example", None).is_ok(), "a listing does not need room among the 64");
    // and listings never take room from the operator's links
    store.subject(&s(2), "person", "Winter", "active");
    for n in 0..70 {
        assert_eq!(add(&store, WINDOW, &s(2), "page", &format!("https://fan.example.com/p/{n}"), None).unwrap()["linked"], json!(true), "{n}");
    }
    assert!(reads::check_source_room(&store, &s(2), 64).is_ok(), "70 listings leave all 64 places");
    assert!(reads::check_source_room(&store, &s(2), 65).is_err());
    let entry = |id: &str| reads::list_subjects(&store, false, false).unwrap().into_iter().find(|e| e.subject_id == id).unwrap();
    assert_eq!((entry(&s(1)).sources, entry(&s(1)).sources_listed, entry(&s(2)).sources, entry(&s(2)).sources_listed), (64, 1, 0, 70));
    // the listings' own limit: 1,000 a subject, refused in plain words, nothing written
    for n in 70..MAX_LISTINGS {
        assert!(add(&store, WINDOW, &s(2), "page", &format!("https://fan.example.com/p/{n}"), None).is_ok(), "{n}");
    }
    let before = (store.count("sb_source"), store.count("sb_source_link"), store.commits());
    assert_eq!(code(add(&store, WINDOW, &s(2), "page", "https://fan.example.com/p/one-more", None)), (ErrorCode::TooLarge, "A subject has at most 1000 added sources (1000 are listed); unlink some before adding more.".to_owned()));
    assert_eq!(code(add(&store, seat("seat-1"), &s(2), "page", "https://fan.example.com/p/one-more", None)).0, ErrorCode::TooLarge);
    assert_eq!((store.count("sb_source"), store.count("sb_source_link"), store.commits()), before);
    assert!(store.row("sb_meta", &day_key("seat-1", true, 20261214)).is_some_and(|d| d["sources_added"] == 1), "a refused add uses no budget");
    // one already listed still answers; unlinking one makes room again
    assert_eq!(add(&store, WINDOW, &s(2), "page", "https://fan.example.com/p/5", None).unwrap()["linked"], json!(true));
    assert!(store.operator_link(&s(2), &source_key("page:https://fan.example.com/p/5"), false));
    assert!(add(&store, WINDOW, &s(2), "page", "https://fan.example.com/p/one-more", None).is_ok());
}

#[test]
fn wp0373_sources_list_by_subject_and_all() {
    let store = Store::default();
    store.subject(&s(1), "person", "Summer", "active");
    store.subject(&s(2), "group", "ODD YOUTH", "active");
    store.subject(&s(3), "group", "Old Group", "deleted");
    store.subject(&s(4), "person", "Winter", "active");
    store.subject(&s(5), "group", "Unit", "active");
    store.member(&s(2), &s(1));
    store.member(&s(3), &s(1));
    store.member(&s(5), &s(1));
    let own = store.source("youtube", "youtube:@summer", "Summer channel", "subscription", "listed", &[&s(1)]);
    let group = store.source("youtube", "youtube:@odd_youth", "ODD YOUTH official", "subscription", "listed", &[&s(5), &s(2)]);
    let both = store.source("instagram", "instagram:odd.youth", "odd.youth", "subscription", "listed", &[&s(1), &s(2)]);
    let gone = store.source("youtube", "youtube:@old_group", "Old Group", "subscription", "listed", &[&s(3)]);
    let old = store.source("x", "x:@summer_fansite", "summer_fansite", "old_job", "out_of_reach", &[&s(4)]);
    let site = add(&store, seat("seat-1"), &s(1), "site", "https://fan.example.com", Some("found on a forum")).unwrap()["source_key"].as_str().unwrap().to_owned();
    let group_page = add(&store, token("codex.agent-2"), &s(2), "page", "https://fan.example.com/odd-youth", Some("group gallery")).unwrap()["source_key"].as_str().unwrap().to_owned();

    // a person: her own sources, then those of her active groups (the removed group's are left out)
    let listed = list(&store, SOURCES_LIST, json!({"subject_id": s(1)}));
    let rows = listed["rows"].as_array().unwrap();
    let keys: Vec<(&str, Value)> = rows.iter().map(|r| (r["source_key"].as_str().unwrap(), r["through_group"].clone())).collect();
    // the channel two of her groups link comes through the group with the lowest id
    assert_eq!(keys, [(both.as_str(), Value::Null), (site.as_str(), Value::Null), (own.as_str(), Value::Null), (group_page.as_str(), json!(s(2))), (group.as_str(), json!(s(2)))]);
    assert!(!keys.iter().any(|(k, _)| *k == gone || *k == old));
    assert_eq!(listed["next_cursor"], Value::Null);
    assert_eq!(rows[1], json!({
        "source_key": site, "service": "site", "link": "site:https://fan.example.com", "label": "fan.example.com", "state": "listed", "via": "agent",
        "added_by": "seat-1", "added_at_ms": NOW, "added_verified": true, "note": "found on a forum", "listing": true, "subjects": [{"subject_id": s(1), "name": "Summer"}],
        "through_group": null, "site_key": "fan.example.com", "read": {"state": "not_measured", "reason": null, "as_of_ms": null},
    }));
    assert_eq!((rows[0]["via"].clone(), rows[0]["added_by"].clone(), rows[0]["added_verified"].clone(), rows[0]["note"].clone(), rows[0]["listing"].clone(), rows[0]["site_key"].clone()),
        (json!("subscription"), Value::Null, Value::Null, Value::Null, json!(false), Value::Null));
    assert_eq!(rows[0]["subjects"], json!([{"subject_id": s(2), "name": "ODD YOUTH"}, {"subject_id": s(1), "name": "Summer"}]));
    assert_eq!((rows[3]["note"].clone(), rows[3]["added_by"].clone(), rows[3]["added_verified"].clone(), rows[3]["listing"].clone(), rows[3]["subjects"].clone()),
        (json!("group gallery"), json!("codex.agent-2"), json!(false), json!(true), json!([{"subject_id": s(2), "name": "ODD YOUTH"}])));
    assert_eq!(rows[4]["subjects"], json!([{"subject_id": s(2), "name": "ODD YOUTH"}, {"subject_id": s(5), "name": "Unit"}]));
    // a group lists its own; an out-of-reach account reads as out of reach
    let of_group = list(&store, SOURCES_LIST, json!({"subject_id": s(2)}));
    assert_eq!(of_group["rows"].as_array().unwrap().iter().map(|r| r["source_key"].as_str().unwrap()).collect::<Vec<_>>(), [both.as_str(), group_page.as_str(), group.as_str()]);
    let of_winter = list(&store, SOURCES_LIST, json!({"subject_id": s(4)}));
    assert_eq!(of_winter["rows"][0]["read"], json!({"state": "out_of_reach", "reason": null, "as_of_ms": null}));
    assert_eq!(code(call_at(&store, seat("seat-1"), SOURCES_LIST, json!({"subject_id": s(404)}), NOW).0).0, ErrorCode::NotFound);

    // every source, by service, label and key, two a page; no note and no listing mark without a subject
    let mut seen = Vec::new();
    let mut request = json!({"limit": 2});
    let mut pages = 0;
    loop {
        let page = list(&store, SOURCES_LIST, request.clone());
        let rows = page["rows"].as_array().unwrap();
        assert!(rows.len() <= 2 && rows.iter().all(|r| r.get("note").is_none() && r.get("listing").is_none() && r["through_group"].is_null()));
        seen.extend(rows.iter().map(|r| (r["service"].as_str().unwrap().to_owned(), r["label"].as_str().unwrap().to_owned(), r["added_verified"].clone())));
        pages += 1;
        if page["next_cursor"].is_null() {
            break;
        }
        request["cursor"] = page["next_cursor"].clone();
    }
    assert_eq!(pages, 4);
    let labels: Vec<(&str, &str, Value)> = seen.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), c.clone())).collect();
    assert_eq!(labels, [("instagram", "odd.youth", Value::Null), ("page", "fan.example.com/odd-youth", json!(false)), ("site", "fan.example.com", json!(true)), ("x", "summer_fansite", Value::Null),
        ("youtube", "ODD YOUTH official", Value::Null), ("youtube", "Old Group", Value::Null), ("youtube", "Summer channel", Value::Null)]);
    // a cursor belongs to its request; limits are 1 to 200
    let first = list(&store, SOURCES_LIST, json!({"limit": 2}));
    for bad in [json!({"limit": 3, "cursor": first["next_cursor"]}), json!({"limit": 2, "cursor": "c1.zz"}), json!({"limit": 2, "cursor": 5})] {
        assert_eq!(code(call_at(&store, seat("seat-1"), SOURCES_LIST, bad, NOW).0), (ErrorCode::InvalidInput, crate::BAD_CURSOR.to_owned()));
    }
    for bad in [json!({"limit": 0}), json!({"limit": 201}), json!({"limit": "2"})] {
        assert_eq!(code(call_at(&store, seat("seat-1"), SOURCES_LIST, bad, NOW).0), (ErrorCode::InvalidInput, crate::BAD_LIMIT.to_owned()));
    }
    assert_eq!(list(&store, SOURCES_LIST, json!({"limit": 200}))["rows"].as_array().unwrap().len(), 7);
    assert!(store.commits() == 2, "the lists write nothing");
}

#[test]
fn wp0373_site_pace_and_latest_notice_are_scoped_to_the_requested_site() {
    let store = Store::default();
    let site = "pace.example.com";
    let key = site_record_key(site);
    let input = json!({"site_key": site, "page_gap_ms": 500, "picture_gap_ms": 250});
    let set = |input| code(call_at(&store, seat("pace-seat"), crate::SITE_PACE, input, NOW).0).0;
    assert_eq!(set(input.clone()), ErrorCode::NotFound);
    store.put("sb_site", &key, json!({"site_key": site}));
    store.put("sb_site", "other", json!({"site_key": "another.example.com"}));
    assert_eq!(set(json!({"site_key": site, "page_gap_ms": "500", "picture_gap_ms": 250})), ErrorCode::InvalidInput);
    assert_eq!(set(input), ErrorCode::NotReady);
    store.put("sb_host", &key, json!({"host":site, "gap_ms":{"page":500,"picture":250},
        "first_wait_ms":{"slow_down":600000,"blocked":3600000}, "set_by":"pace-seat", "set_at_ms":NOW, "slow_level":1, "pace_seq":2}));
    let notice = json!({"site_key":site, "pace_seq":2, "kind":"escalated", "sentence":"Slower now."});
    store.put("sb_notice", &format!("{key}_2"), notice.clone());
    let answer = list(&store, SITES_LIST, json!({"site_key": site, "limit": 1}));
    let row = &answer["rows"][0];
    assert!(answer["next_cursor"].is_null());
    assert_eq!(row["latest_notice"], notice);
    assert_eq!(row["pace"], json!({"page_gap_ms":500,"picture_gap_ms":250,"slow_down_ms":600000,
        "blocked_ms":3600000,"set_by":"pace-seat","set_at_ms":NOW,"slow_level":1,"pace_seq":2}));
}

#[test]
fn wp0373_sites_list() {
    let store = Store::default();
    store.subject(&s(1), "person", "Summer", "active");
    add(&store, seat("seat-1"), &s(1), "site", "https://fan.example.com", None).unwrap();
    add(&store, seat("seat-1"), &s(1), "page", "https://fan.example.com/g/1", None).unwrap();
    add(&store, seat("seat-1"), &s(1), "page", "https://fan.example.com/g/2", None).unwrap();
    add(&store, seat("seat-2"), &s(1), "page", "http://localhost:8080/p", None).unwrap();
    add(&store, seat("seat-2"), &s(1), "video", "https://tv.example.com/v/1", None).unwrap();
    // a video on a host VoxVulgi never fetches: its add answer and its list row name the host, the sites list does not
    let tube = add(&store, seat("seat-2"), &s(1), "video", "https://www.youtube.com/watch?v=abc", None).unwrap();
    let rows = list(&store, SOURCES_LIST, json!({"subject_id": s(1)}));
    let row = rows["rows"].as_array().unwrap().iter().find(|r| r["source_key"] == tube["source_key"]).unwrap().clone();
    assert_eq!((tube["site_key"].clone(), row["site_key"].clone()), (json!("www.youtube.com"), json!("www.youtube.com")));
    assert_eq!(store.count("sb_site"), 2, "the two sites of the site and page sources");
    store.source("image", "image:https://img.example.org/gallery", "img gallery", "subscription", "listed", &[&s(1)]);
    // a site whose row was not restored yet: listed from its source
    let lost = add(&store, seat("seat-3"), &s(1), "site", "https://zine.example.org", None).unwrap();
    store.tables.lock().unwrap().get_mut("sb_site").unwrap().remove(&site_record_key("zine.example.org"));
    // the host gate's rows: one wait ahead, one in the past
    store.put("sb_host", &site_record_key("fan.example.com"), json!({"host": "fan.example.com", "wait_until_ms": NOW + 3_600_000}));
    store.put("sb_host", &site_record_key("localhost:8080"), json!({"host": "localhost:8080", "wait_until_ms": NOW - 1}));
    let listed = list(&store, SITES_LIST, json!({}));
    assert_eq!(listed["rows"], json!([
        {"revision":1,"findings":[],"historical_hint":null,"site_key": "fan.example.com", "state": "not_tried", "wait_until_ms": NOW + 3_600_000, "first_visit_ms": null, "last_visit_ms": null, "pages": 0,
            "pictures_new": 0, "pictures_known": 0, "added_by": "seat-1", "sources": 3},
        {"revision":1,"findings":[],"historical_hint":null,"site_key": "localhost:8080", "state": "not_tried", "wait_until_ms": null, "first_visit_ms": null, "last_visit_ms": null, "pages": 0,
            "pictures_new": 0, "pictures_known": 0, "added_by": "seat-2", "sources": 1},
        {"revision":0,"findings":[],"historical_hint":null,"site_key": "zine.example.org", "state": "not_tried", "wait_until_ms": null, "first_visit_ms": null, "last_visit_ms": null, "pages": 0,
            "pictures_new": 0, "pictures_known": 0, "added_by": "seat-3", "sources": 1},
    ]));
    assert_eq!((listed["next_cursor"].clone(), lost["site_key"].clone()), (Value::Null, json!("zine.example.org")));
    // a row a later packet measured is shown as stored
    store.put("sb_site", &site_record_key("localhost:8080"), json!({"site_key": "localhost:8080", "state": "ok", "first_visit_ms": 5, "last_visit_ms": 9, "pages": 4, "pictures_new": 3, "pictures_known": 2, "added_by": "seat-2", "rev": 2}));
    let page = list(&store, SITES_LIST, json!({"limit": 1}));
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);
    let second = list(&store, SITES_LIST, json!({"limit": 1, "cursor": page["next_cursor"]}));
    assert_eq!(second["rows"][0], json!({"site_key": "localhost:8080", "state": "ok", "wait_until_ms": null, "first_visit_ms": 5, "last_visit_ms": 9, "pages": 4,
        "pictures_new": 3, "pictures_known": 2, "added_by": "seat-2", "sources": 1, "revision":2, "findings":[], "historical_hint":null}));
    let third = list(&store, SITES_LIST, json!({"limit": 1, "cursor": second["next_cursor"]}));
    assert_eq!((third["rows"][0]["site_key"].clone(), third["next_cursor"].clone()), (json!("zine.example.org"), Value::Null));
    assert_eq!(code(call_at(&store, seat("seat-1"), SITES_LIST, json!({"limit": 500}), NOW).0).1, crate::BAD_LIMIT);
}

#[test]
fn wp0373_sites_list_shows_a_wait_only_while_it_lies_ahead_and_a_read_site_gets_its_adder() {
    let store = Store::default();
    store.subject(&s(1), "person", "Summer", "active");
    // sites as page reads left them (no one added them): their stored state, and the host gate's wait
    let site = |key: &str, state: &str, pages: u64, wait: Option<i64>| {
        store.put("sb_site", &site_record_key(key), json!({"site_key": key, "state": state, "first_visit_ms": 5, "last_visit_ms": 9, "pages": pages, "pictures_new": 0, "pictures_known": 0, "rev": pages.max(1)}));
        store.put("sb_host", &site_record_key(key), json!({"host": key, "wait_until_ms": wait}));
    };
    site("a-waits.example.com", "waiting", 3, Some(NOW + 60_000));
    site("b-waited.example.com", "waiting", 3, Some(NOW - 1));
    site("c-refused.example.com", "refused", 1, Some(NOW + 3_600_000));
    site("d-was-refused.example.com", "refused", 2, Some(NOW));
    site("e-never-read.example.com", "refused", 0, None);
    site("f-fine.example.com", "ok", 7, Some(NOW + 5_000));
    let shown = |store: &Store| list(store, SITES_LIST, json!({}))["rows"].as_array().unwrap().iter().map(|r| json!([r["site_key"], r["state"], r["wait_until_ms"], r["added_by"]])).collect::<Vec<_>>();
    assert_eq!(shown(&store), [
        json!(["a-waits.example.com", "waiting", NOW + 60_000, null]), json!(["b-waited.example.com", "ok", null, null]),
        json!(["c-refused.example.com", "refused", NOW + 3_600_000, null]), json!(["d-was-refused.example.com", "ok", null, null]),
        json!(["e-never-read.example.com", "not_tried", null, null]), json!(["f-fine.example.com", "ok", NOW + 5_000, null]),
    ]);
    // a list rewrites nothing
    assert_eq!((store.row("sb_site", &site_record_key("b-waited.example.com")).unwrap()["state"].clone(), store.commits()), (json!("waiting"), 0));
    // a source added at a site a read touched first names who added it; the site's counters and state stay
    add(&store, seat("seat-9"), &s(1), "page", "https://b-waited.example.com/g/1", None).unwrap();
    let row = store.row("sb_site", &site_record_key("b-waited.example.com")).unwrap();
    assert_eq!((row["added_by"].clone(), row["state"].clone(), row["pages"].clone(), row["first_visit_ms"].clone(), row["rev"].clone()), (json!("seat-9"), json!("waiting"), json!(3), json!(5), json!(4)));
    // the next source there changes nothing of it
    add(&store, seat("seat-8"), &s(1), "page", "https://b-waited.example.com/g/2", None).unwrap();
    assert_eq!((store.row("sb_site", &site_record_key("b-waited.example.com")).unwrap()["added_by"].clone(), store.row("sb_site", &site_record_key("b-waited.example.com")).unwrap()["rev"].clone()), (json!("seat-9"), json!(4)));
    assert_eq!(shown(&store)[1], json!(["b-waited.example.com", "ok", null, "seat-9"]));
}

#[test]
fn wp0371_claim_return_expire_and_resume() {
    use crate::{BRANCH_SAVE, BRANCH_CLOSE, TASK_NEXT, TASK_ANSWER};
    let store = Store::default();
    let subject = s(1);
    let event = "a".repeat(64);
    store.subject(&subject, "person", "Summer", "active");
    store.put("sb_event", &event, json!({"subject_id":subject,"event_id":event}));
    let a = seat("agent-1");
    let b = seat("agent-2");
    let lead = json!({"subject_id":subject,"event_id":event,"query":"써머 팬사인회","market":"KR","locale":"ko",
        "site_key":"press.example.org","criterion":"fansign","alias":"써머","next_action":"Read page 2",
        "account":"fan","continuation":"page:2","evidence":"first page"});
    let call = |who, command, input: &Value, now| call_at(&store,who,command,input.clone(),now).0;
    let saved = call(a,BRANCH_SAVE,&lead,NOW).unwrap();
    let request = json!({"subject_id":subject,"event_id":event,"locale":"ko","account":"fan"});
    assert_eq!(code(call(token("agent-1"),TASK_NEXT,&request,NOW)).0,ErrorCode::NotPermitted);
    let claim = call(a,TASK_NEXT,&request,NOW).unwrap();
    assert_eq!(claim["branch"],saved["branch"]);
    assert_eq!(call(a,TASK_NEXT,&request,NOW+1).unwrap()["claim_id"],claim["claim_id"]);
    assert_eq!(call(b,TASK_NEXT,&request,NOW).unwrap()["status"],"NO_TASKS");
    assert_eq!(code(call(b,BRANCH_SAVE,&lead,NOW)).0,ErrorCode::RevConflict);
    let mut answer = json!({"subject_id":subject,"event_id":event,"branch":claim["branch"],"claim_id":claim["claim_id"],
        "revision":claim["revision"],"continuation":"page:3","next_action":"Read page 3","evidence":"second page"});
    assert_eq!(code(call(b,BRANCH_CLOSE,&answer,NOW)).0,ErrorCode::RevConflict);
    assert_eq!(code(call(b,TASK_ANSWER,&answer,NOW)).0,ErrorCode::RevConflict);
    answer["state"] = json!("nothing_new");
    assert_eq!(code(call(a,TASK_ANSWER,&answer,NOW)).0,ErrorCode::InvalidInput);
    answer["state"] = Value::Null;
    assert_eq!(call(a,TASK_ANSWER,&answer,NOW).unwrap()["closed"],false);
    assert_eq!(code(call(a,TASK_ANSWER,&answer,NOW)).0,ErrorCode::RevConflict);
    let next = call(b,TASK_NEXT,&request,NOW+1).unwrap();
    assert_eq!(next["task"]["continuation"],"page:3");
    assert_eq!(next["task"]["evidence"],"first page");
    assert_eq!(next["task"]["answer_evidence"][0]["evidence"],"second page");
    let expiry = NOW+1+1_800_000;
    answer["revision"] = next["revision"].clone();
    answer["claim_id"] = next["claim_id"].clone();
    assert_eq!(code(call(b,TASK_ANSWER,&answer,expiry)).0,ErrorCode::RevConflict);
    let renewed = call(a,TASK_NEXT,&request,expiry).unwrap();
    assert_ne!(renewed["claim_id"],next["claim_id"]);
}

#[test]
fn wp0373_dig_ledger_separates_markets_and_reopens_a_later_original() {
    use crate::{BRANCH_SAVE, BRANCH_CLOSE, DIG_OPEN, DIG_REPORT, dig::validate_branch};
    let store = Store::default();
    let subject = s(1);
    let event = "a".repeat(64);
    store.subject(&subject, "person", "Summer", "active");
    store.put("sb_event", &event, json!({"subject_id":subject,"event_id":event}));
    let job = json!({"subject_id":subject,"event_id":event});
    let save = |input| call_at(&store, seat("agent-1"), BRANCH_SAVE, input, NOW).0;
    let mut lead = json!({"subject_id":subject,"event_id":event,"query":"써머 오드유스","market":"KR","locale":"ko",
        "site_key":"press.example.org","criterion":"concert","alias":"써머","next_action":"Read the report","page":"https://press.example.org/p1"});
    let first = save(lead.clone()).unwrap();
    assert_eq!(first, save(lead.clone()).unwrap());
    lead["market"] = json!("JP");
    let other = save(lead.clone()).unwrap();
    assert_eq!(first["job_id"],other["job_id"]);
    assert_ne!(first["branch"],other["branch"]);
    lead["status"] = json!("provider_unavailable");
    lead["evidence"] = json!("Provider key missing");
    assert_eq!(code(save(lead.clone())).0,ErrorCode::RevConflict);
    lead["revision"] = json!(1);
    save(lead.clone()).unwrap();
    let mut request = job.clone();
    for invalid in [json!(""),json!(1),json!(false),Value::Null] {
        request["branch"] = invalid;
        assert!(validate_branch(&store,&request,None).is_err());
    }
    request["branch"] = first["branch"].clone();
    assert!(validate_branch(&store,&request,Some("https://other.example.org/p1")).is_err());
    validate_branch(&store,&request,Some("https://press.example.org/p1")).unwrap();
    let visit = |n, page, outcome, new| {
        store.put("sb_visit",&format!("visit-{n}"),json!({"subject_id":subject,"event_id":event,"branch":first["branch"],
            "site_key":"press.example.org","kind":if new == 0 {"page"} else {"picture"},"page_key":page,"outcome":outcome,
            "at_ms":NOW+n,"pictures_known":1,"pictures_new":new,"pictures_seen":1}));
    };
    let close = |state: &str| {
        let mut input = request.clone();
        input["state"] = json!(state);
        call_at(&store,seat("agent-2"),BRANCH_CLOSE,input,NOW+10).0
    };
    visit(1,"p1","ok",0);
    visit(2,"p1","ok",0);
    assert!(close("nothing_new").is_err());
    visit(3,"p2","ok",1);
    assert!(close("yielded").unwrap()["closed"] == true);
    assert_eq!(list(&store,DIG_OPEN,job.clone())["open"],1);
    visit(4,"p2","ok",1);
    assert_eq!(list(&store,DIG_OPEN,job.clone())["open"],2);
    visit(5,"p2","ok",0);
    assert!(close("duplicate_saturated").is_err());
    visit(6,"p3","ok",0);
    visit(7,"p4","failed",0);
    assert!(close("nothing_new").is_err());
    assert!(close("duplicate_saturated").is_err());
    visit(7,"p4","ok",0);
    assert_eq!(close("duplicate_saturated").unwrap()["closed"],true);
    for id in ["one","repeat","removed"] {
        let key = if id=="removed" { "removed" } else { "item" };
        store.put("sb_picture_review",id,json!({"job_id":first["job_id"],"decision":"accepted","book_key":key}));
        store.put("sb_book_item",key,json!({"in_book":key=="item","item_id":key}));
    }
    assert_eq!(list(&store,DIG_REPORT,job.clone())["accepted_originals"],0);
    store.put("sb_placement","p",json!({"event_id":event,"item_id":"item","state":"confirmed"}));
    let report = list(&store,DIG_REPORT,job.clone());
    assert_eq!(report["accepted_originals"],1);
    assert_eq!(report["total"],2);
    let gaps = list(&store,DIG_OPEN,job.clone());
    assert_eq!(gaps["rows"][0]["status"],"provider_unavailable");
    assert_eq!(gaps["rows"][0]["query"],"써머 오드유스");
    visit(8,"p5","ok",1);
    visit(9,"p6","blocked",0);
    assert!(close("blocked").is_err());
    store.put("sb_host",&site_record_key("press.example.org"),json!({"wait_status":200,"wait_class":"blocked","wait_until_ms":NOW+1000}));
    assert_eq!(close("blocked").unwrap()["closed"],true);
    add(&store,seat("seat-1"),&subject,"site","https://blog.example.org",None).unwrap();
    assert_eq!(list(&store,DIG_OPEN,job)["open"],3);
}
