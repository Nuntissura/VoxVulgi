//! WP-0361 books filled from linked subscriptions on the pinned server, with engine-shaped archiver
//! seeds (decision fixtures): F1 (12 fixture items give 12 rows; the duplicate subscription adds
//! nothing; a 13th member gives 13; relink adds nothing), unlink and relink, a subscription no
//! longer found, upload dates and the download-date fallback, G1 (member only when named) and
//! Hide from this book (A10, A11, A12, A14).

mod archiver_fixture;
mod store_harness;

use std::sync::Arc;

use archiver_fixture::*;
use serde_json::{json, Value};
use store_harness::Rig;
use voxvulgi_sourcebook_host::Host;

const DAY: i64 = 86_400_000;

struct F1 {
    rig: Rig,
    host: Arc<Host>,
    a: Sub,
    b: Sub,
    list: Vec<Member>,
    summer: String,
    link: (String, String),
}

/// F1: a playlist subscription with 13 members (12 downloaded: 7 dated by provider metadata, 2 by
/// the provider item only, 3 undated; 1 not downloaded) and the same URL subscribed again in http
/// form holding the same members.
fn f1(name: &str) -> F1 {
    let rig = Rig::memory(name);
    let (host, _) = rig.host();
    let mut list = member_list("f1", 13, |i| format!("F1 clip {i}"), |i| (i < 7).then_some(T0 - i as i64 * DAY), &[12]);
    list[7].item_published_at_ms = Some(T0 - 20 * DAY);
    list[8].item_published_at_ms = Some(T0 - 21 * DAY);
    library(rig.port(), &downloaded(&list), T0 + 100 * DAY);
    let a = Sub::new("youtube", "https://www.youtube.com/playlist?list=PLf1Fixture", "F1 playlist");
    let b = Sub::new("youtube", "http://www.youtube.com/playlist?list=PLf1Fixture", "F1 playlist again");
    for sub in [&a, &b] {
        subscription(rig.port(), sub);
        members(rig.port(), sub, &list);
    }
    let summer = subject(&host, "person", &[("Summer", true)]);
    let link = source_of(&host, &a.id);
    F1 { rig, host, a, b, list, summer, link }
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

fn page_ids(host: &Host, request: Value) -> Vec<String> {
    store_harness::walk_pages(host, request, 7)
}

#[test]
fn wp0361_f1_twelve_rows_and_thirteenth() {
    let _serial = serial();
    let f = f1("f1_twelve");
    let (service, profile) = (&f.link.0, &f.link.1);
    assert_eq!(source_of(&f.host, &f.b.id), f.link, "the http and https rows are one source");
    let answer = link(&f.host, &f.summer, &[(service, profile)], true);
    assert_eq!(answer["changed"].as_array().unwrap().len(), 1, "{answer}");
    assert!(answer["sync_run_id"].is_string(), "linking starts a book sync: {answer}");
    // The plan's "12 fixture items give 12 rows", read independently; the one not downloaded is
    // counted on the source and not shown.
    let twelve = sorted(downloaded(&f.list));
    assert_eq!(book(f.rig.port(), &f.summer), twelve);
    assert_eq!(book_rows(f.rig.port(), &f.summer).len(), 12);
    let got = cmd(&f.host, "sourcebook.subject.get", json!({"subject_id": f.summer}), None).unwrap();
    assert_eq!((got["sources"][0]["found"].clone(), got["book"]["in_book"].clone()), (json!(true), json!(12)), "{got}");
    assert!(got["sources"][0]["not_downloaded"].as_u64().unwrap_or(0) >= 1, "{got}");
    assert_eq!(got["sources"][0]["subscriptions"].as_array().unwrap().len(), 2);
    // A sync that finds nothing new writes nothing.
    let seq = last_seq(&f.host);
    let report = sync(&f.host, Some(&f.summer));
    assert_eq!((report["changed"].clone(), last_seq(&f.host)), (json!(0), seq), "{report}");
    // One more member after a refresh gives exactly one more row (13).
    let extra = member_list("f1x", 1, |_| "F1 late clip".into(), |_| Some(T0 + DAY), &[]);
    library(f.rig.port(), &downloaded(&extra), T0 + 200 * DAY);
    members(f.rig.port(), &f.a, &extra);
    sync(&f.host, Some(&f.summer));
    assert_eq!(book(f.rig.port(), &f.summer).len(), 13);
    // Relinking and a second sync add 0 rows and 0 journal lines.
    let seq = last_seq(&f.host);
    let again = link(&f.host, &f.summer, &[(service, profile)], true);
    assert_eq!((again["changed"].as_array().unwrap().len(), again["unchanged"].as_array().unwrap().len()), (0, 1), "{again}");
    sync(&f.host, Some(&f.summer));
    assert_eq!((last_seq(&f.host), book_rows(f.rig.port(), &f.summer).len()), (seq, 13));
}

#[test]
fn wp0361_duplicate_subscription_once() {
    let _serial = serial();
    let f = f1("f1_duplicate");
    let seq = last_seq(&f.host);
    link(&f.host, &f.summer, &[(&f.link.0, &f.link.1)], true);
    // Two subscription rows, one source, each item once in the book: 12 book.member lines.
    let kinds = kinds_after(&f.host, seq);
    assert_eq!(kinds.iter().filter(|k| *k == "book.member").count(), 12, "{kinds:?}");
    assert_eq!(kinds.iter().filter(|k| *k == "source.def").count(), 1);
    assert_eq!(kinds.iter().filter(|k| *k == "source.link").count(), 1);
    // The gallery's book view and its count agree with the rows.
    let request = json!({"view": "all", "subject_id": f.summer});
    assert_eq!(sorted(page_ids(&f.host, request.clone())), sorted(downloaded(&f.list)));
    assert_eq!(cmd(&f.host, "sourcebook.gallery.count", request, None).unwrap()["total"], 12);
}

#[test]
fn wp0361_unlink_and_relink() {
    let _serial = serial();
    let f = f1("f1_unlink");
    let profile = [(f.link.0.as_str(), f.link.1.as_str())];
    link(&f.host, &f.summer, &profile, true);
    let items = sorted(downloaded(&f.list));
    // An item added by hand (not from the source) and a member hidden from this book.
    let outside = "f1-outside-0".to_owned();
    library(f.rig.port(), std::slice::from_ref(&outside), T0);
    let added = cmd(&f.host, "sourcebook.book.set", json!({"subject_id": f.summer, "item_ids": [outside], "action": "add"}), Some(&new_op())).unwrap();
    assert_eq!(added["changed"], json!([outside]), "{added}");
    let hidden = &items[0];
    cmd(&f.host, "sourcebook.book.set", json!({"subject_id": f.summer, "item_ids": [hidden], "action": "hide"}), Some(&new_op())).unwrap();
    // Unlink: the rows stay; only the added item is still in the book; the hide stays.
    let answer = link(&f.host, &f.summer, &profile, false);
    assert_eq!(answer["changed"].as_array().unwrap().len(), 1, "{answer}");
    let rows = book_rows(f.rig.port(), &f.summer);
    assert_eq!(rows.len(), 13);
    let in_book: Vec<&str> = rows.iter().filter(|r| r["in_book"] == true).map(|r| r["item_id"].as_str().unwrap()).collect();
    assert_eq!(in_book, [outside.as_str()]);
    assert!(rows.iter().any(|r| r["item_id"] == hidden.as_str() && r["hidden_in_book"] == true && r["in_book"] == false));
    // Relink: the source's items come back; the hide is kept.
    link(&f.host, &f.summer, &profile, true);
    let mut expected: Vec<String> = items[1..].to_vec();
    expected.push(outside.clone());
    assert_eq!(book(f.rig.port(), &f.summer), sorted(expected));
    assert!(book_rows(f.rig.port(), &f.summer).iter().any(|r| r["item_id"] == hidden.as_str() && r["hidden_in_book"] == true && r["in_book"] == true));
    // remove_added: the item leaves; a source item stays and is counted.
    let removed = cmd(&f.host, "sourcebook.book.set", json!({"subject_id": f.summer, "item_ids": [outside, items[1]], "action": "remove_added"}), Some(&new_op())).unwrap();
    assert_eq!(removed["still_from_source"], json!([items[1]]), "{removed}");
    assert!(!book(f.rig.port(), &f.summer).contains(&outside));
}

#[test]
fn wp0361_missing_subscription_keeps_rows() {
    let _serial = serial();
    let f = f1("f1_missing");
    link(&f.host, &f.summer, &[(&f.link.0, &f.link.1)], true);
    // The operator removes the subscriptions (here: their URL changes on the test server): the
    // source is "Not found in your subscriptions" and its book rows stay as they are.
    f.rig.write("UPDATE youtube_subscription SET source_url = 'https://www.youtube.com/playlist?list=PLelsewhere';", json!({}));
    let seq = last_seq(&f.host);
    sync(&f.host, Some(&f.summer));
    assert_eq!((book(f.rig.port(), &f.summer).len(), last_seq(&f.host)), (12, seq));
    let got = cmd(&f.host, "sourcebook.subject.get", json!({"subject_id": f.summer}), None).unwrap();
    assert_eq!((got["sources"][0]["found"].clone(), got["sources"][0]["subscriptions"].clone()), (json!(false), json!([])), "{got}");
}

#[test]
fn wp0361_upload_dates_order_and_fallback() {
    let _serial = serial();
    let f = f1("f1_dates");
    link(&f.host, &f.summer, &[(&f.link.0, &f.link.1)], true);
    let rows = book_rows(f.rig.port(), &f.summer);
    let by_item = |item: &str| rows.iter().find(|r| r["item_id"] == item).cloned().unwrap();
    for (i, member) in f.list.iter().enumerate().take(12) {
        let row = by_item(member.library_item.as_deref().unwrap());
        let upload = member.metadata_published_at_ms.or(member.item_published_at_ms);
        assert_eq!(row["upload_at_ms"], json!(upload), "member {i}: {row}");
        assert_eq!(row["when_basis"], if upload.is_some() { "upload" } else { "download" }, "member {i}");
        let when = upload.unwrap_or_else(|| row["item_created_at_ms"].as_i64().unwrap());
        assert_eq!(row["book_when_ms"], json!(when), "member {i}");
    }
    // The book view: newest book_when_ms first, each tile with its sb_book facts.
    let mut expected: Vec<(i64, String)> = rows.iter().map(|r| (r["book_when_ms"].as_i64().unwrap(), r["item_id"].as_str().unwrap().to_owned())).collect();
    expected.sort_by(|a, b| b.0.cmp(&a.0));
    let page = cmd(&f.host, "sourcebook.gallery.page", json!({"view": "all", "subject_id": f.summer, "limit": 200}), None).unwrap();
    let got: Vec<&str> = page["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(got, expected.iter().map(|e| e.1.as_str()).collect::<Vec<_>>());
    let first = &page["rows"][0];
    assert_eq!((first["sb_book"]["when_ms"].clone(), first["sb_who"].clone()), (json!(expected[0].0), json!([f.summer])), "{first}");
    // An upload date that arrives later moves the item at the next sync.
    let late = &f.list[10];
    f.rig.write("UPDATE media_provider_metadata SET published_at_ms = $at WHERE service = 'youtube' AND media_id = $m;",
        json!({"at": T0 + 50 * DAY, "m": late.media_id}));
    let report = sync(&f.host, Some(&f.summer));
    assert_eq!(report["changed"], 1, "{report}");
    let row = book_rows(f.rig.port(), &f.summer).into_iter().find(|r| r["item_id"] == late.library_item.as_deref().unwrap()).unwrap();
    assert_eq!((row["when_basis"].clone(), row["book_when_ms"].clone()), (json!("upload"), json!(T0 + 50 * DAY)));
}

/// G1: a group channel with 20 items whose titles name the members or not.
const G1_TITLES: [&str; 20] = [
    "ODD YOUTH Summer fancam", "[4K] summer focus", "SUMMER birthday live", "\u{c368}\u{be38}\u{ac00} \u{c6c3}\u{b294}\u{b2e4}",
    "Summer's dance practice", "summertime vibes", "Summerfest stage", "Summer and Yuna duet", "ODD YOUTH stage 8", "ODD YOUTH stage 9",
    "ODD YOUTH stage 10", "ODD YOUTH stage 11", "ODD YOUTH stage 12", "ODD YOUTH stage 13", "ODD YOUTH stage 14", "ODD YOUTH stage 15",
    "ODD YOUTH stage 16", "ODD YOUTH stage 17", "ODD YOUTH stage 18", "ODD YOUTH stage 19",
];

#[test]
fn wp0361_g1_member_only_when_named() {
    let _serial = serial();
    let rig = Rig::memory("g1");
    let (host, _) = rig.host();
    let list = member_list("g1", 20, |i| G1_TITLES[i].to_owned(), |_| None, &[]);
    library(rig.port(), &downloaded(&list), T0);
    let channel = Sub::new("youtube", "https://www.youtube.com/@ODD_YOUTH/videos", "ODD YOUTH");
    subscription(rig.port(), &channel);
    members(rig.port(), &channel, &list);
    let item = |i: usize| list[i].library_item.clone().unwrap();
    let items = |idx: &[usize]| sorted(idx.iter().map(|&i| item(i)).collect());
    let group = subject(&host, "group", &[("ODD YOUTH", true)]);
    let summer = subject(&host, "person", &[("Summer", true), ("\u{c368}\u{be38}", true)]);
    let yuna = subject(&host, "person", &[("Yuna", true)]);
    let (service, profile) = source_of(&host, &channel.id);
    link(&host, &group, &[(&service, &profile)], true);
    member(&host, &group, &summer, true);
    member(&host, &group, &yuna, true);
    // An item added to her book by hand stays through everything below.
    cmd(&host, "sourcebook.book.set", json!({"subject_id": summer, "item_ids": [item(12)], "action": "add"}), Some(&new_op())).unwrap();
    assert_eq!(book(rig.port(), &group), items(&(0..20).collect::<Vec<_>>()));
    assert_eq!(book(rig.port(), &summer), items(&[0, 1, 2, 3, 4, 7, 12]), "summertime and Summerfest stay out");
    assert_eq!(book(rig.port(), &yuna), items(&[7]), "the duet is in both members' books");
    // Matching switched off for "Summer": its items leave at the next sync; the Hangul name stays.
    let row = cmd(&host, "sourcebook.subject.get", json!({"subject_id": summer}), None).unwrap();
    let rev = row["subject"]["rev"].as_u64().unwrap();
    let names = json!([{"name": "Summer", "match": false}, {"name": "\u{c368}\u{be38}", "match": true}]);
    let changed = cmd(&host, "sourcebook.subject.define", json!({"subject_id": summer, "kind": "person", "names": names, "begin_date": null, "expected_rev": rev}), Some(&new_op())).unwrap();
    wait_run(&host, &changed["sync_run_id"]);
    assert_eq!(book(rig.port(), &summer), items(&[3, 12]));
    // Removing her from the group takes the named items out; the group's book is unchanged.
    member(&host, &group, &summer, false);
    assert_eq!(book(rig.port(), &summer), items(&[12]));
    assert_eq!(book(rig.port(), &group).len(), 20);
    assert_eq!(book_rows(rig.port(), &summer).len(), 7, "rows leave with in_book false, never deleted");
}

#[test]
fn wp0361_hide_from_this_book_views() {
    let _serial = serial();
    let f = f1("f1_hide");
    let group = subject(&f.host, "group", &[("F1 group", true)]);
    link(&f.host, &f.summer, &[(&f.link.0, &f.link.1)], true);
    link(&f.host, &group, &[(&f.link.0, &f.link.1)], true);
    let items = sorted(downloaded(&f.list));
    let (only_here, everywhere) = (items[0].clone(), items[1].clone());
    let seq = last_seq(&f.host);
    let hide = cmd(&f.host, "sourcebook.book.set", json!({"subject_id": f.summer, "item_ids": [only_here], "action": "hide"}), Some(&new_op())).unwrap();
    assert_eq!(hide["changed"], json!([only_here]), "{hide}");
    assert_eq!(kinds_after(&f.host, seq), ["book.hidden"]);
    cmd(&f.host, "sourcebook.item.hidden.set", json!({"item_ids": [everywhere], "hidden": true}), Some(&new_op())).unwrap();
    // Her book hides both; the group's book hides only the item hidden everywhere; All shows the
    // item hidden from her book.
    let view = |subject: &str, view: &str| sorted(page_ids(&f.host, json!({"view": view, "subject_id": subject})));
    assert_eq!(view(&f.summer, "all"), items[2..].to_vec());
    assert_eq!(view(&group, "all"), [&items[..1], &items[2..]].concat());
    assert!(page_ids(&f.host, json!({"view": "all"})).contains(&only_here));
    // The Hidden view with a Subject filter shows both reasons; without it, Hide everywhere only.
    let hidden = cmd(&f.host, "sourcebook.gallery.page", json!({"view": "hidden", "subject_id": f.summer}), None).unwrap();
    let mut reasons: Vec<(String, Value, Value)> = hidden["rows"].as_array().unwrap().iter()
        .map(|r| (r["id"].as_str().unwrap().to_owned(), r["sb_book"]["hidden_in_book"].clone(), r["sb_hidden"].clone())).collect();
    reasons.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(reasons, [(only_here.clone(), json!(true), json!(false)), (everywhere.clone(), json!(false), json!(true))]);
    assert_eq!(page_ids(&f.host, json!({"view": "hidden"})), [everywhere.clone()]);
    // A sync leaves the hide as it is; Show in this book again brings it back.
    sync(&f.host, Some(&f.summer));
    assert!(!book(f.rig.port(), &f.summer).contains(&only_here));
    cmd(&f.host, "sourcebook.book.set", json!({"subject_id": f.summer, "item_ids": [only_here], "action": "show"}), Some(&new_op())).unwrap();
    assert!(book(f.rig.port(), &f.summer).contains(&only_here));
    // Hide and show need the item in the book.
    let outside = cmd(&f.host, "sourcebook.book.set", json!({"subject_id": group, "item_ids": [f.list[12].media_id], "action": "hide"}), Some(&new_op()));
    assert!(outside.is_err() || outside.unwrap()["changed"] == json!([]));
}
