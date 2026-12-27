//! WP-0361 read-only proofs (A15, A08, VV-0361-TD-013): row hashes of every archiver and library
//! table are equal before and after each Sourcebook write step (link, sync, member changes, book
//! actions, bulk book runs, unlink, delete, merge and their Undo); the host calls only the engine
//! functions of the contract's list; Sourcebook's profile link agrees with the engine's own
//! subscription identity (`desktop_find_known_youtube_subscription`) on 30 URL pairs.

mod archiver_fixture;
mod store_harness;

use std::collections::BTreeSet;

use archiver_fixture::*;
use serde_json::json;
use store_harness::{run_to_end, Rig};

/// The engine functions the host calls (interface.host.engine_calls): those of daa133e and the four
/// subscription read functions of WP-0361, and (WP-0365, lead decision mt04-points) the engine's
/// bounded free-space probe for copies, and (WP-0367, lead ruling R11) the fetch port install.
/// No engine write function is added.
const ENGINE_CALLS: [&str; 9] = [
    "desktop_import_local_file", "desktop_library_query_rows", "desktop_library_selection_snapshot",
    "desktop_youtube_subscriptions", "desktop_instagram_subscriptions", "desktop_tiktok_subscriptions", "desktop_image_subscriptions",
    "desktop_latest_subscription_index_status", "desktop_playlist_exclusion_page",
];
// WP-0373: `image_batch::page_pictures` reads the pictures and links of one HTML text (no request, no store, no file).
const ENGINE_PATHS: [&str; 7] = [
    "voxvulgi_engine::library::LibraryQueryOptions", "voxvulgi_engine::paths::AppPaths", "voxvulgi_engine::paths::free_space_available_bounded",
    "voxvulgi_engine::sourcebook_port::map_engine_error", "voxvulgi_engine::surreal_trial::SurrealTrial",
    "voxvulgi_engine::sourcebook_fetch_port", "voxvulgi_engine::image_batch::page_pictures",
];

fn host_sources() -> Vec<(String, String)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out: Vec<(String, String)> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap())).collect();
    out.sort();
    out
}

#[test]
fn wp0361_engine_calls_listed() {
    let _serial = serial();
    let mut calls = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for (file, text) in host_sources() {
        for line in text.lines().filter(|l| !l.trim_start().starts_with("//") && !l.contains("include_str!")) {
            let mut rest = line;
            while let Some(at) = rest.find("desktop_") {
                let name: String = rest[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                if rest[at + name.len()..].starts_with('(') {
                    calls.insert(name.clone());
                }
                rest = &rest[at + name.len()..];
            }
            let mut rest = line;
            while let Some(at) = rest.find("voxvulgi_engine::") {
                let path: String = rest[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == ':').collect();
                paths.insert(path.trim_end_matches(':').to_owned());
                rest = &rest[at + path.len()..];
            }
        }
        if file == "subjects.rs" {
            // No event, placement or "by date" field in this packet's code (A12; packet 6), and no
            // age computed from a begin date (O2).
            for word in ["sb_event", "placement", "by_date", "age_years", "birth"] {
                assert!(!text.contains(word), "{file}: {word}");
            }
        }
    }
    let allowed: BTreeSet<String> = ENGINE_CALLS.iter().map(|s| s.to_string()).collect();
    assert_eq!(calls, allowed, "the host calls exactly the listed engine functions");
    let allowed: BTreeSet<String> = ENGINE_PATHS.iter().map(|s| s.to_string()).collect();
    assert!(paths.is_subset(&allowed), "engine paths: {paths:?}");
    // The host writes no archiver or library table itself.
    for (file, text) in host_sources() {
        let upper = text.to_ascii_uppercase();
        for table in ARCHIVER_TABLES {
            let name = table.to_ascii_uppercase();
            let named = |l: &str| l.match_indices(&name).any(|(at, _)| !l[at + name.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
            for line in upper.lines().filter(|l| named(l)) {
                for verb in ["UPDATE ", "UPSERT ", "CREATE ", "INSERT ", "RELATE ", "DELETE ", "REMOVE "] {
                    assert!(!line.contains(verb), "{file}: {verb}with {table}: {line}");
                }
            }
        }
    }
}

/// Every write step of WP-0361 on a profile with subscriptions of all four services: the archiver
/// and library row hashes never change.
#[test]
fn wp0361_archiver_rows_untouched() {
    let _serial = serial();
    let rig = Rig::memory("archiver_untouched");
    let (host, _) = rig.host();
    let port = rig.port();
    let mut subs = Vec::new();
    for (i, (service, url)) in [("youtube", "https://www.youtube.com/@ODD_YOUTH/shorts"), ("youtube", "http://www.youtube.com/@ODD_YOUTH/shorts"),
        ("instagram", "https://www.instagram.com/Odd.Youth/"), ("tiktok", "https://www.tiktok.com/@Odd_Youth"), ("image", "https://Example.COM:443/gallery?page=1#top")]
        .into_iter().enumerate() {
        let mut sub = Sub::new(service, url, &format!("source {i}"));
        if service == "instagram" || service == "tiktok" {
            sub.profile_id = Some(format!("{service}-profile-{i}"));
        }
        let list = member_list(&format!("u{i}"), 15, |j| if j % 3 == 0 { format!("Summer clip {j}") } else { format!("stage {j}") }, |j| (j % 2 == 0).then_some(T0 - j as i64), &[14]);
        if i != 1 {
            library(port, &downloaded(&list), T0 - i as i64 * 100_000);
        }
        subscription(port, &sub);
        members(port, &sub, &list);
        subs.push(sub);
    }
    let before = row_hashes(port);
    assert_eq!(before.len(), ARCHIVER_TABLES.len());
    let check = |step: &str| assert_eq!(row_hashes(port), before, "archiver rows changed after {step}");
    let group = subject(&host, "group", &[("ODD YOUTH", true)]);
    let summer = subject(&host, "person", &[("Summer", true)]);
    let other = subject(&host, "person", &[("Other", true)]);
    check("subject.define");
    let links: Vec<(String, String)> = subs.iter().map(|s| source_of(&host, &s.id)).collect();
    let pairs: Vec<(&str, &str)> = links.iter().map(|(s, l)| (s.as_str(), l.as_str())).collect();
    cmd(&host, "sourcebook.subscriptions.list", json!({"service": "youtube", "query": "odd"}), None).unwrap();
    link(&host, &group, &pairs, true);
    check("source.link and its sync");
    member(&host, &group, &summer, true);
    member(&host, &group, &other, true);
    check("member.set and its syncs");
    sync(&host, None);
    check("book.sync of every subject");
    let items = book(port, &group);
    assert!(!items.is_empty());
    cmd(&host, "sourcebook.book.set", json!({"subject_id": summer, "item_ids": items[..3], "action": "add"}), Some(&new_op())).unwrap();
    cmd(&host, "sourcebook.book.set", json!({"subject_id": group, "item_ids": items[..2], "action": "hide"}), Some(&new_op())).unwrap();
    check("book.set");
    let run = run_to_end(&host, "sourcebook.bulk.apply", json!({"action": "book_add", "subject_id": other, "target": {"view": {"view": "all", "subject_id": group}}}), Some(&new_op()));
    assert_eq!(run["state"], "done", "{run}");
    let undo = run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": run["run_id"]}), Some(&new_op()));
    assert_eq!(undo["state"], "done", "{undo}");
    check("bulk book_add and its undo");
    cmd(&host, "sourcebook.subject.get", json!({"subject_id": group}), None).unwrap();
    link(&host, &group, &pairs[..2], false);
    check("unlink");
    let merge = run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": other, "into_subject_id": summer}), Some(&new_op()));
    assert_eq!(merge["state"], "done", "{merge}");
    assert_eq!(run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": merge["run_id"]}), Some(&new_op()))["state"], "done");
    let delete = run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": summer, "into_subject_id": null}), Some(&new_op()));
    assert_eq!(delete["state"], "done", "{delete}");
    assert_eq!(run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": delete["run_id"]}), Some(&new_op()))["state"], "done");
    check("merge, delete and their undo");
    let verify = cmd(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

/// 30 URL pairs: two YouTube URLs are one source for Sourcebook exactly when the engine treats
/// them as one known subscription (A08).
#[test]
fn wp0361_profile_links_agree_with_engine() {
    let _serial = serial();
    let rig = Rig::memory("engine_identity");
    let pairs: Vec<(String, String)> = [
        ("http://www.youtube.com/@ODD_YOUTH/shorts", "https://www.youtube.com/@ODD_YOUTH/shorts"),
        ("https://www.youtube.com/@chan02/videos", "https://m.youtube.com/@chan02/videos"),
        ("https://youtube.com/@chan03/videos", "https://www.youtube.com/@chan03/videos"),
        ("https://www.youtube.com/@Chan04/videos", "https://www.youtube.com/@chan04/videos"),
        ("https://www.youtube.com/@chan05/videos", "https://www.youtube.com/@chan05/videos?si=AbCdEf"),
        ("https://www.youtube.com/@chan06/shorts", "https://www.youtube.com/@chan06/shorts?feature=share"),
        ("https://www.youtube.com/@chan07/videos", "https://www.youtube.com/@chan07/videos?utm_source=x&utm_medium=y"),
        ("https://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/videos", "https://www.youtube.com/@\u{c740}\u{cc21}-summer/videos"),
        ("http://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/shorts", "https://www.youtube.com/@%EC%9D%80%EC%B0%A1-SUMMER/shorts"),
        ("http://www.youtube.com/playlist?list=PLpair10AbC", "https://www.youtube.com/playlist?list=PLpair10AbC"),
        ("https://www.youtube.com/playlist?list=PLpair11AbC", "https://www.youtube.com/playlist?list=PLpair11AbC&si=xyz"),
        ("https://www.youtube.com/channel/UCpair12AbCdEfGhIjKlMnOp/videos", "http://www.youtube.com/channel/UCpair12AbCdEfGhIjKlMnOp/videos"),
        ("https://www.youtube.com/c/Pair13Name/videos", "https://youtube.com/c/Pair13Name/videos"),
        ("https://www.youtube.com/user/Pair14Name/videos", "http://www.youtube.com/user/Pair14Name/videos"),
        ("https://www.youtube.com/@chan15/streams", "https://www.youtube.com/@chan15/streams?app=desktop"),
        ("https://www.youtube.com/@chan16/shorts", "https://www.youtube.com/@chan16/videos"),
        ("https://www.youtube.com/@chan17/videos", "https://www.youtube.com/@chan17/streams"),
        ("https://www.youtube.com/playlist?list=PLpair18abc", "https://www.youtube.com/playlist?list=PLpair18ABC"),
        ("https://www.youtube.com/@chan19a/videos", "https://www.youtube.com/@chan19b/videos"),
        ("https://www.youtube.com/c/Pair20Name/videos", "https://www.youtube.com/c/pair20name/videos"),
        ("https://www.youtube.com/channel/UCpair21AbCdEfGhIjKlMnOp/videos", "https://www.youtube.com/@chan21/videos"),
        ("https://www.youtube.com/playlist?list=PLpair22", "https://www.youtube.com/@chan22/videos"),
        ("https://www.youtube.com/@chan23/playlists", "https://www.youtube.com/@chan23/featured"),
        ("https://www.youtube.com/user/Pair24Name/videos", "https://www.youtube.com/user/pair24name/videos"),
        ("https://www.youtube.com/@chan25", "https://www.youtube.com/@chan25/videos"),
        ("https://www.youtube.com/@chan26/videos", "https://www.youtube.com/@chan26/videos?view=0"),
        ("https://www.youtube.com/@chan27/videos?view=0", "https://www.youtube.com/@chan27/videos?view=0&si=abc"),
        ("https://www.youtube.com/channel/UCpair28AbCdEfGhIjKlMnOp/shorts", "https://www.youtube.com/channel/UCpair28AbCdEfGhIjKlMnOp/videos"),
        ("https://www.youtube.com/@chan29/featured", "https://m.youtube.com/@CHAN29/featured"),
        ("https://www.youtube.com/playlist?list=PLpair30&index=2", "https://www.youtube.com/playlist?list=PLpair30"),
    ].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    assert_eq!(pairs.len(), 30);
    let subs: Vec<Sub> = pairs.iter().enumerate().map(|(i, (a, _))| Sub::new("youtube", a, &format!("pair {i}"))).collect();
    subs.iter().for_each(|s| subscription(rig.port(), s));
    let (mut same, mut different) = (0, 0);
    for ((a, b), sub) in pairs.iter().zip(&subs) {
        let engine = rig.store.desktop_find_known_youtube_subscription(&rig.paths, b).unwrap_or_else(|e| panic!("{b}: {e}"));
        let engine_same = engine.as_ref().is_some_and(|row| row.id == sub.id);
        let ours_same = voxvulgi_subjects::profile_link("youtube", a, None).link == voxvulgi_subjects::profile_link("youtube", b, None).link;
        assert_eq!(ours_same, engine_same, "{a} vs {b}: engine {engine_same}, Sourcebook {ours_same}");
        if engine_same { same += 1 } else { different += 1 }
    }
    assert!(same >= 10 && different >= 10, "both outcomes are covered: {same} same, {different} different");
}
