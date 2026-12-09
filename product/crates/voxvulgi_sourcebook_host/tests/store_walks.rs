//! WP-0363 MT-04 host store tests on the pinned server (in memory; started by the harness): every
//! colour state K01 to K42 end to end through the commands, with the fixtures' refresh evidence
//! published by the engine's own statement text (A29, A14); independent reads of sb_cell and sb_walk
//! against the seed's expectations, and the page, strip, event.get, depth.event and depth.sources
//! answers (A16, A31); a second run on the same day writes no cell (A11); no journal line and Check
//! now equal (A12); the archiver row hashes and the derived/jobs listing equal before and after
//! every write step (A13); triggers, the held exclusive run, Safe Mode and saves off (A18); the
//! stale cases (A19); out-of-reach linking, its refusal, Undo and the out-of-reach list with its
//! EXPLAIN (A20, A21); restore of a profile with cells and out-of-reach links (A12, A19, A45, K35);
//! the schema step's order and walks_index_ms (A33); the page and strip request counts with cells
//! (A15). Each test takes the serial lock and uses its own subjects. Folders are left in place.

mod adopt_fixture;
mod calendar_fixture;
mod walks_fixture;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use calendar_fixture::{assert_fields, cal, settle, wait, win};
use serde_json::{json, Value};
use voxvulgi_sourcebook_host::{ErrorCode, Host, StoreError, StorePort, Surface};
use walks_fixture::archiver_fixture::{last_seq, link, member, row_hashes, serial, source_of, subject, Sub};
use walks_fixture::store_harness::{copy_folder, primary_of, Rig};
use walks_fixture::{delete_by_operator, evidence_rows, fail, image_checked, items, kinds, migrated, new_sub, publish, row_time, Deletion, Receipt, Seed, Writer};

// ---- interface.commands answer fields (A16, A31) ----

const DEPTH: [&str; 10] = ["label", "n", "m", "out_of_reach", "since_day", "a", "b", "as_of_day", "action", "waiting"];
const DEPTH_EVENT: [&str; 16] = [
    "event_id", "upcoming", "colour", "colour_reason", "depth", "as_of_ms", "sources", "more_sources", "run_id", "sources.source_key", "sources.service",
    "sources.label", "sources.profile_link", "sources.group", "sources.state", "sources.reason",
];
const DEPTH_EVENT_SOURCE: [&str; 3] = ["sources.a", "sources.b", "sources.via_group"];
const DEPTH_SOURCES: [&str; 13] = [
    "subject_id", "sources", "counts.reachable", "counts.out_of_reach", "counts.read_to_end", "run_id", "elapsed_ms", "sources.source_key", "sources.service",
    "sources.label", "sources.profile_link", "sources.group", "sources.via",
];
const DEPTH_SOURCE_MORE: [&str; 3] = ["sources.group_subject_id", "sources.found", "sources.walk"];
const WALK: [&str; 21] = [
    "end", "qualifies", "reason", "a", "b", "read_day", "start_day", "start_proven", "later_reason", "later_a", "listed", "downloaded", "missing_dated",
    "missing_undated", "missing_unseen", "undated", "vanished", "operator_deleted", "stories", "subscriptions", "measured_at_ms",
];
const OUT_OF_REACH: [&str; 10] = [
    "sources", "total", "linked_total", "elapsed_ms", "sources.source_key", "sources.service", "sources.profile_link", "sources.label", "sources.linked", "sources.linked_to",
];
const REPORT: [&str; 22] = [
    "passes", "subjects", "sources", "subscriptions", "members_read", "receipts_read", "events", "cells_written", "cells_unchanged", "walks_written", "green",
    "amber", "grey", "chunks", "busy_waits", "max_hold_ms", "store_requests", "evidence_ms", "read_ms", "elapsed_ms", "put_back", "cancelled",
];
const SAFE_MODE: &str = "Calendar changes need normal mode.";

// ---- helpers ----

fn rig_host(name: &str) -> (Rig, Arc<Host>) {
    let rig = Rig::memory(name);
    let (host, _) = rig.host();
    host.start_upkeep();
    (rig, host)
}

fn op() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A command from the window (BUSY asked again), unwrapped.
fn w(host: &Host, command: &str, input: Value) -> Value {
    win(host, command, input, Host::mutates(command).then(op).as_deref())
}

/// Waits until no run runs and no colour run runs or waits.
fn quiet(host: &Host) {
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        settle(host);
        if voxvulgi_walks::pending_run().is_none() {
            settle(host);
            if voxvulgi_walks::pending_run().is_none() {
                return;
            }
        }
        assert!(Instant::now() < deadline, "the colour run did not end");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `sourcebook.depth.check` with `input`; waits for its run and every other run; answers the run record.
fn check(host: &Host, input: Value) -> Value {
    let started = w(host, "sourcebook.depth.check", input);
    assert_fields("depth.check", &started, &["run_id", "joined"]);
    let run = wait(host, &started["run_id"]);
    assert_eq!(run["state"], "done", "{run}");
    quiet(host);
    run
}

fn day_text(day: u32) -> String {
    format!("{}-{:02}-{:02}", day / 10_000, day / 100 % 100, day % 100)
}

/// A typed-in event (confirmed) from the window; answers its id.
fn event(host: &Host, name: &str, day: u32, subjects: &[&str]) -> String {
    let answer = w(host, "sourcebook.calendar.event.define", json!({"event_id": null, "name": name, "other_names": [], "kind": "fansign",
        "when": {"start": {"value": day_text(day), "precision": "date", "timezone": null, "basis": null, "confidence": null}, "end": null},
        "zone": null, "venue": "KSPO Dome", "city": "Seoul", "subject_ids": subjects}));
    answer["event_id"].as_str().expect("event_id").to_owned()
}

/// The stored cell of an event (independent read), or Null.
fn cell(rig: &Rig, event: &str) -> Value {
    rig.sql("SELECT * OMIT id FROM ONLY type::record('sb_cell', $k);", json!({"k": event}))[0].clone()
}

fn event_rev(rig: &Rig, event: &str) -> u64 {
    rig.sql("SELECT VALUE rev FROM ONLY type::record('sb_event', $k);", json!({"k": event}))[0].as_u64().expect("an event row")
}

/// `(record key -> rev)` of every record of `table`.
fn revs(rig: &Rig, table: &str) -> BTreeMap<String, u64> {
    let rows: Vec<(String, u64)> = serde_json::from_value(rig.sql(&format!("SELECT VALUE [record::id(id), rev] FROM {table};"), json!({}))[0].clone()).unwrap();
    rows.into_iter().collect()
}

/// SHA-256 per table of every row of the eleven archiver tables plus playlist_exclusion and job (A13).
fn archiver_hashes(rig: &Rig) -> BTreeMap<String, String> {
    use sha2::{Digest, Sha256};
    let mut out = row_hashes(rig.port());
    for table in ["playlist_exclusion", "job"] {
        let mut rows: Vec<Value> = rig.sql(&format!("SELECT * FROM {table};"), json!({}))[0].as_array().cloned().unwrap_or_default();
        rows.sort_by_key(|r| r["id"].to_string());
        let text: String = rows.iter().map(|r| r.to_string()).collect::<Vec<_>>().join("\n");
        out.insert(table.to_owned(), format!("{}:{}", rows.len(), hex::encode(Sha256::digest(text.as_bytes()))));
    }
    out
}

/// `(relative name, size)` of every file under the profile's derived/jobs folder.
fn jobs_listing(rig: &Rig) -> Vec<(String, u64)> {
    let root = rig.paths.base_dir.join("derived").join("jobs");
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                out.push((entry.path().strip_prefix(&root).unwrap().to_string_lossy().into_owned(), meta.len()));
            }
        }
    }
    out.sort();
    out
}

/// Every source key of `subject` that `link` linked (the subscription list's profile link).
fn link_subs(host: &Host, subject_id: &str, subs: &[&Sub]) {
    let pairs: Vec<(String, String)> = subs.iter().map(|s| source_of(host, &s.id)).collect();
    let mut seen = BTreeSet::new();
    let pairs: Vec<(&str, &str)> = pairs.iter().filter(|p| seen.insert((*p).clone())).map(|(s, l)| (s.as_str(), l.as_str())).collect();
    link(host, subject_id, &pairs, true);
}

/// The three out-of-reach accounts of a J1 bring-in through the product's own path; answers their profile links.
fn bring_in_accounts(rig: &Rig, host: &Host) -> Vec<String> {
    let job = adopt_fixture::build(&rig.root.join("jobs"), 0);
    let started = cal(host, "sourcebook.adopt.preview", json!({"job_root": job.task_dir.to_string_lossy()}), None, Surface::Window).unwrap();
    let preview = wait(host, &started["run_id"]);
    assert_eq!(preview["state"], "done", "{preview}");
    let start = json!({"preview_run_id": preview["run_id"], "report_hash": preview["report"]["report_hash"], "copy_allowed": false, "include_unlisted": false, "book_subject_id": null});
    let run = cal(host, "sourcebook.adopt.start", start, Some(&op()), Surface::Window).unwrap();
    assert_eq!(wait(host, &run["run_id"])["state"], "done");
    quiet(host);
    let links: Vec<String> = serde_json::from_value(rig.sql("SELECT VALUE profile_link FROM sb_source WHERE state = 'out_of_reach' ORDER BY profile_link;", json!({}))[0].clone()).unwrap();
    assert_eq!(links.len(), 3, "{links:?}");
    links
}

fn link_accounts(host: &Host, subject_id: &str, links: &[String], linked: bool) -> Value {
    let pairs: Vec<(&str, &str)> = links.iter().map(|l| ("x", l.as_str())).collect();
    link(host, subject_id, &pairs, linked)
}

/// The fixture sources (decision fixtures), each with its own subscriptions and addresses.
struct Fx<'a> {
    rig: &'a Rig,
    seed: Seed,
    n: std::cell::Cell<usize>,
}

impl Fx<'_> {
    fn url(&self, service: &str, name: &str) -> String {
        self.n.set(self.n.get() + 1);
        let handle = format!("wp0363{name}{}", self.n.get());
        match service {
            "youtube" => format!("https://www.youtube.com/@{handle}/videos"),
            "instagram" => format!("https://www.instagram.com/{handle}/"),
            "tiktok" => format!("https://www.tiktok.com/@{handle}"),
            _ => format!("https://example.com/wp0363/{handle}/"),
        }
    }

    fn sub(&self, service: &'static str, name: &str) -> Sub {
        new_sub(self.rig, service, &self.url(service, name), &format!("{name} fixture"), self.seed.at(-900, 0))
    }

    fn t(&self, offset: i32) -> Option<i64> {
        Some(self.seed.at(offset, 0))
    }

    fn key(&self, name: &str) -> String {
        format!("{name}-{}", self.n.get())
    }

    /// F_full: every item dated and downloaded, first upload T-647, last full read T-7.
    fn full(&self, service: &'static str) -> Sub {
        let sub = self.sub(service, "full");
        let dates = [-647, -500, -300, -176, -120, -30];
        publish(self.rig, &sub, self.seed.at(-7, 0), &items(service, &self.key("full"), 6, |i| self.t(dates[i]), &[]), Receipt::Complete);
        sub
    }

    /// F_missing: two dated items of T-247 and T-246 not downloaded.
    fn missing(&self) -> Sub {
        let sub = self.sub("youtube", "missing");
        let dates = [-400, -247, -246, -100];
        publish(self.rig, &sub, self.seed.at(-7, 0), &items("youtube", &self.key("missing"), 4, |i| self.t(dates[i]), &[1, 2]), Receipt::Complete);
        sub
    }

    fn never(&self) -> Sub {
        self.sub("youtube", "never")
    }

    /// F_failed: no check ended well; the last one failed on T-6 (one source per writer).
    fn failed(&self, writer: Writer) -> Sub {
        let sub = self.sub(if writer == Writer::LegacyYoutube { "youtube" } else { "tiktok" }, "failed");
        fail(self.rig, &sub, self.seed.at(-6, 0), writer);
        sub
    }

    fn limited(&self) -> Sub {
        let sub = self.sub("youtube", "limited");
        publish(self.rig, &sub, self.seed.at(-7, 0), &items("youtube", &self.key("limited"), 3, |i| self.t(-300 + i as i32), &[]), Receipt::Requested(50));
        sub
    }

    fn no_receipt(&self) -> Sub {
        let sub = self.sub("youtube", "noreceipt");
        publish(self.rig, &sub, self.seed.at(-7, 0), &items("youtube", &self.key("noreceipt"), 3, |i| self.t(-300 + i as i32), &[]), Receipt::NoJob);
        sub
    }

    /// F_vanished: three earlier items left the listing with no record.
    fn vanished(&self) -> Sub {
        let sub = self.sub("youtube", "vanished");
        let all = items("youtube", &self.key("vanished"), 7, |i| self.t(-400 + i as i32 * 10), &[]);
        publish(self.rig, &sub, self.seed.at(-30, 0), &all, Receipt::Complete);
        publish(self.rig, &sub, self.seed.at(-7, 0), &all[..4], Receipt::Complete);
        sub
    }

    /// F_old: last full read T-221.
    fn old(&self) -> Sub {
        let sub = self.sub("youtube", "old");
        publish(self.rig, &sub, self.seed.at(-221, 0), &items("youtube", &self.key("old"), 3, |i| self.t(-400 + i as i32 * 50), &[]), Receipt::Complete);
        sub
    }

    /// F_late: first upload T-98, proven.
    fn late(&self) -> Sub {
        let sub = self.sub("youtube", "late");
        let dates = [-98, -60, -20];
        publish(self.rig, &sub, self.seed.at(-7, 0), &items("youtube", &self.key("late"), 3, |i| self.t(dates[i]), &[]), Receipt::Complete);
        sub
    }

    /// F_undated_held: six items without upload date, all downloaded.
    fn undated_held(&self) -> Sub {
        let sub = self.sub("youtube", "undatedheld");
        publish(self.rig, &sub, self.seed.at(-7, 0), &items("youtube", &self.key("undatedheld"), 6, |_| None, &[]), Receipt::Complete);
        sub
    }

    /// F_undated_missing: three items without upload date, not downloaded, first seen T-190.
    fn undated_missing(&self) -> Sub {
        let sub = self.sub("youtube", "undatedmissing");
        let list = items("youtube", &self.key("undatedmissing"), 3, |_| None, &[0, 1, 2]);
        publish(self.rig, &sub, self.seed.at(-190, 0), &list, Receipt::Complete);
        publish(self.rig, &sub, self.seed.at(-7, 0), &list, Receipt::Complete);
        sub
    }

    /// F_twice: one profile link subscribed twice; one check qualifies, the other failed.
    fn twice(&self) -> (Sub, Sub) {
        let https = self.url("youtube", "twice");
        let http = https.replacen("https://", "http://", 1);
        let good = new_sub(self.rig, "youtube", &https, "twice good", self.seed.at(-900, 0));
        let bad = new_sub(self.rig, "youtube", &http, "twice failed", self.seed.at(-900, 0));
        publish(self.rig, &good, self.seed.at(-7, 0), &items("youtube", &self.key("twice"), 3, |i| self.t(-300 + i as i32), &[]), Receipt::Complete);
        fail(self.rig, &bad, self.seed.at(-6, 0), Writer::Provider);
        (good, bad)
    }

    /// F_story: Instagram reading posts and reels: eight posts downloaded, four story ids not downloaded.
    fn story(&self) -> Sub {
        let sub = self.sub("instagram", "story");
        let key = self.key("story");
        let mut list = items("instagram", &format!("post{key}"), 8, |i| self.t(-300 + i as i32 * 20), &[]);
        list.extend(items("instagram", &format!("story{key}"), 4, |i| self.t(-180 + i as i32), &[0, 1, 2, 3]));
        publish(self.rig, &sub, self.seed.at(-7, 0), &list, Receipt::Complete);
        sub
    }

    /// F_vanished_ok: three earlier items gone, each recorded deleted by the operator in one of the three ways.
    fn vanished_ok(&self) -> Sub {
        let sub = self.sub("youtube", "vanishedok");
        let mut all = items("youtube", &self.key("vanishedok"), 6, |i| self.t(-400 + i as i32 * 10), &[3]);
        publish(self.rig, &sub, self.seed.at(-30, 0), &all, Receipt::Complete);
        delete_by_operator(self.rig, &sub, &all[3], Deletion::Removal);
        delete_by_operator(self.rig, &sub, &all[4], Deletion::ItemState);
        delete_by_operator(self.rig, &sub, &all[5], Deletion::LibraryStatus);
        all.truncate(3);
        publish(self.rig, &sub, self.seed.at(-7, 0), &all, Receipt::Complete);
        sub
    }

    fn image(&self) -> Sub {
        let sub = self.sub("image", "image");
        image_checked(self.rig, &sub, self.seed.at(-7, 0));
        sub
    }

    /// F_reels: an Instagram subscription with posts off; every listed reel downloaded.
    fn reels(&self) -> Sub {
        let sub = self.sub("instagram", "reels");
        kinds(self.rig, &sub, false, true);
        publish(self.rig, &sub, self.seed.at(-7, 0), &items("instagram", &self.key("reels"), 4, |i| self.t(-300 + i as i32 * 30), &[]), Receipt::Complete);
        sub
    }

    /// F_migrated: uuid-typed subscription with a success time, membership rows without times, no provider item.
    fn migrated(&self) -> Sub {
        let sub = self.sub("youtube", "migrated");
        migrated(self.rig, &sub, self.seed.at(-7, 0), &items("youtube", &self.key("migrated"), 3, |i| self.t(-300 + i as i32), &[]));
        sub
    }

    /// F_zero_date: two listed items not downloaded, one with date 0 and one negative, first seen T-190.
    fn zero_date(&self) -> Sub {
        let sub = self.sub("youtube", "zerodate");
        let dates = [Some(0), Some(-5)];
        let list = items("youtube", &self.key("zerodate"), 2, |i| dates[i], &[0, 1]);
        publish(self.rig, &sub, self.seed.at(-190, 0), &list, Receipt::Complete);
        publish(self.rig, &sub, self.seed.at(-7, 0), &list, Receipt::Complete);
        sub
    }

    /// F_ig_changed: Instagram reading both kinds, every item downloaded, its row changed one day after its success.
    fn ig_changed(&self) -> Sub {
        let sub = self.full("instagram");
        row_time(self.rig, &sub, self.seed.at(-6, 0));
        sub
    }
}

/// One expected state (interface.states; a and b as stored integers).
struct Want {
    k: &'static str,
    event: String,
    subject: Option<String>,
    colour: Option<&'static str>,
    label: &'static str,
    n: u32,
    m: u32,
    reason: &'static str,
    a: Option<i64>,
    b: Option<i64>,
    since_day: Option<u32>,
    oor: u32,
}

fn want(k: &'static str, event: &str, subject: Option<&str>, colour: Option<&'static str>, label: &'static str, nm: (u32, u32), reason: &'static str, ab: (Option<i64>, Option<i64>)) -> Want {
    Want { k, event: event.to_owned(), subject: subject.map(str::to_owned), colour, label, n: nm.0, m: nm.1, reason, a: ab.0, b: ab.1, since_day: None, oor: 0 }
}

fn month_of(day: u32) -> (u64, u64) {
    (u64::from(day / 10_000), u64::from(day / 100 % 100))
}

/// The strip month of `day` in a strip answer.
fn strip_month(strip: &Value, day: u32) -> Value {
    let (year, month) = month_of(day);
    strip["years"].as_array().unwrap().iter().find(|y| y["year"] == year)
        .and_then(|y| y["months"].as_array().unwrap().iter().find(|m| m["month"] == month).cloned())
        .unwrap_or(Value::Null)
}

#[test]
fn wp0363_states_k01_to_k42() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0363_states");
    let seed = Seed::now();
    let today = seed.today;
    let d = |o: i32| Some(i64::from(seed.day(o)));
    let fx = Fx { rig: &rig, seed, n: std::cell::Cell::new(0) };

    // Fixture sources first (every archiver write), then the J1 bring-in and the pictures of K40/K41.
    let k04 = fx.full("youtube");
    let k05 = fx.never();
    let k06 = fx.failed(Writer::LegacyYoutube);
    let k07 = fx.limited();
    let k08 = fx.no_receipt();
    let k09 = fx.missing();
    let (k10a, k10b) = (fx.failed(Writer::Provider), fx.never());
    let (k11a, k11b) = (fx.full("youtube"), fx.missing());
    let (k12a, k12b) = (fx.full("youtube"), fx.vanished());
    let (k13a, k13b) = (fx.full("youtube"), fx.old());
    let k14 = fx.full("youtube");
    let k15 = fx.full("youtube");
    let (k16a, k16b) = (fx.full("youtube"), fx.undated_held());
    let k17 = fx.full("youtube");
    let (k18a, k18b) = (fx.full("youtube"), fx.late());
    let k19 = fx.undated_held();
    let k20 = fx.undated_missing();
    let k22 = fx.full("youtube");
    let (k23a, (k23b, k23c)) = (fx.full("youtube"), fx.twice());
    let k24 = fx.story();
    let k25 = fx.vanished_ok();
    let k26 = fx.full("tiktok");
    let (k27a, k27b) = (fx.full("youtube"), fx.image());
    let k28 = fx.full("youtube");
    let k32 = fx.failed(Writer::Provider);
    let (k33a, k33b) = (fx.full("youtube"), fx.failed(Writer::LegacyYoutube));
    let (k34a, k34b) = (fx.full("youtube"), fx.missing());
    let (k36a, k36b) = (fx.full("youtube"), fx.reels());
    let k37 = fx.migrated();
    let k38 = fx.zero_date();
    let k39 = fx.full("youtube");
    let (k42a, k42b) = (fx.full("youtube"), fx.ig_changed());
    // A14: the evidence rows of F_full and F_story, for MT-06's field-by-field comparison with seed_colours.py.
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/build_target/tool_artifacts/wp_runs/WP-0363/mt04");
    if out.is_dir() {
        std::fs::write(out.join("a14_store_test_evidence_rows.json"), serde_json::to_string_pretty(&json!({
            "today": today, "f_full_youtube": evidence_rows(&rig, &k04), "f_story_instagram": evidence_rows(&rig, &k24),
        })).unwrap()).unwrap();
    }
    let accounts = bring_in_accounts(&rig, &host);
    let pictures = walks_fixture::store_harness::seed_items(&rig, "wp0363-k40", 3, true);
    let hashes = archiver_hashes(&rig);
    let listing = jobs_listing(&rig);

    // Subjects, links, members and events, each state its own subject.
    let s = |name: &str| subject(&host, "person", &[(name, true)]);
    let mut wants: Vec<Want> = Vec::new();
    let mut add = |w: Want| wants.push(w);
    let k01_event = event(&host, "K01", seed.day(-176), &[]);
    add(want("K01", &k01_event, None, Some("grey"), "no_source", (0, 0), "no_subject", (None, None)));
    let k02 = s("K02 subject");
    add(want("K02", &event(&host, "K02", seed.day(-176), &[&k02]), Some(&k02), Some("grey"), "no_source", (0, 0), "no_source", (None, None)));
    let k03 = s("K03 subject");
    link_accounts(&host, &k03, &accounts, true);
    let k03_event = event(&host, "K03", seed.day(-176), &[&k03]);
    add(Want { oor: 3, ..want("K03", &k03_event, Some(&k03), Some("grey"), "no_source", (0, 3), "only_out_of_reach", (Some(3), None)) });
    let simple: Vec<(&str, Vec<&Sub>, i32, &str, &str, (u32, u32), &str, (Option<i64>, Option<i64>))> = vec![
        ("K05", vec![&k05], -176, "grey", "not_started", (0, 1), "never_checked", (None, None)),
        ("K06", vec![&k06], -176, "grey", "not_started", (0, 1), "failed", (d(-6), None)),
        ("K07", vec![&k07], -176, "grey", "not_started", (0, 1), "limited", (Some(50), None)),
        ("K08", vec![&k08], -176, "grey", "not_started", (0, 1), "not_measured", (None, None)),
        ("K09", vec![&k09], -247, "grey", "not_started", (0, 1), "not_downloaded", (Some(2), Some(0))),
        ("K10", vec![&k10a, &k10b], -176, "grey", "not_started", (0, 2), "several", (Some(2), None)),
        ("K12", vec![&k12a, &k12b], -176, "amber", "partly", (1, 2), "vanished", (Some(3), None)),
        ("K13", vec![&k13a, &k13b], -18, "amber", "partly", (1, 2), "not_read_since", (d(-221), None)),
        ("K14", vec![&k14], -3, "grey", "not_started", (0, 1), "not_read_since", (d(-7), None)),
        ("K18", vec![&k18a, &k18b], -176, "green", "dug", (1, 2), "dug", (None, None)),
        ("K19", vec![&k19], -911, "green", "dug", (1, 1), "dug", (None, None)),
        ("K23", vec![&k23a, &k23b, &k23c], -176, "green", "dug", (2, 2), "dug", (None, None)),
        ("K24", vec![&k24], -176, "green", "dug", (1, 1), "dug", (None, None)),
        ("K25", vec![&k25], -176, "green", "dug", (1, 1), "dug", (None, None)),
        ("K26", vec![&k26], -176, "green", "dug", (1, 1), "dug", (None, None)),
        ("K27", vec![&k27a, &k27b], -176, "amber", "partly", (1, 2), "image_pages", (Some(1), None)),
        ("K36", vec![&k36a, &k36b], -176, "amber", "partly", (1, 2), "partial_kinds", (Some(1), None)),
        ("K37", vec![&k37], -176, "grey", "not_started", (0, 1), "not_measured", (None, None)),
        ("K38", vec![&k38], -202, "grey", "not_started", (0, 1), "not_downloaded", (Some(2), Some(2))),
        ("K39", vec![&k39], -8, "grey", "not_started", (0, 1), "not_read_since", (d(-7), d(-6))),
        ("K42", vec![&k42a, &k42b], -176, "amber", "partly", (1, 2), "partial_kinds", (Some(4), None)),
    ];
    for (k, subs, offset, colour, label, nm, reason, ab) in simple {
        let subject_id = s(&format!("{k} subject"));
        link_subs(&host, &subject_id, &subs);
        let id = event(&host, k, seed.day(offset), &[&subject_id]);
        add(want(k, &id, Some(&subject_id), Some(colour), label, nm, reason, ab));
    }
    let k04s = s("K04 subject");
    link_subs(&host, &k04s, &[&k04]);
    add(Want { since_day: Some(seed.day(-647)), ..want("K04", &event(&host, "K04", seed.day(-911), &[&k04s]), Some(&k04s), Some("grey"), "before_start", (0, 1), "before_start", (None, None)) });
    let k11s = s("K11 subject");
    link_subs(&host, &k11s, &[&k11a, &k11b]);
    let k11_event = event(&host, "K11", seed.day(-247), &[&k11s]);
    add(want("K11", &k11_event, Some(&k11s), Some("amber"), "partly", (1, 2), "not_downloaded", (Some(2), Some(0))));
    let k15s = s("K15 subject");
    link_subs(&host, &k15s, &[&k15]);
    link(&host, &k15s, &[("youtube", "https://www.youtube.com/@wp0363nosubscription/videos")], true);
    add(want("K15", &event(&host, "K15", seed.day(-176), &[&k15s]), Some(&k15s), Some("amber"), "partly", (1, 2), "subscription_gone", (None, None)));
    let k16s = s("K16 subject");
    link_subs(&host, &k16s, &[&k16a, &k16b]);
    let k16_event = event(&host, "K16", seed.day(-176), &[&k16s]);
    add(want("K16", &k16_event, Some(&k16s), Some("green"), "dug", (2, 2), "dug", (None, None)));
    let k17s = s("K17 subject");
    link_subs(&host, &k17s, &[&k17]);
    link_accounts(&host, &k17s, &accounts, true);
    add(Want { oor: 3, ..want("K17", &event(&host, "K17", seed.day(-176), &[&k17s]), Some(&k17s), Some("green"), "dug", (1, 4), "dug", (None, None)) });
    let k20s = s("K20 subject");
    link_subs(&host, &k20s, &[&k20]);
    add(want("K20", &event(&host, "K20", seed.day(-202), &[&k20s]), Some(&k20s), Some("grey"), "not_started", (0, 1), "not_downloaded", (Some(3), Some(3))));
    add(want("K21", &event(&host, "K21", seed.day(-176), &[&k20s]), Some(&k20s), Some("green"), "dug", (1, 1), "dug", (None, None)));
    let (k22g, k22p) = (subject(&host, "group", &[("K22 group", true)]), s("K22 person"));
    link_subs(&host, &k22g, &[&k22]);
    member(&host, &k22g, &k22p, true);
    let k22_event = event(&host, "K22", seed.day(-176), &[&k22p]);
    add(want("K22", &k22_event, Some(&k22p), Some("green"), "dug", (1, 1), "dug", (None, None)));
    let k28s = s("K28 subject");
    link_subs(&host, &k28s, &[&k28]);
    let k28_event = event(&host, "K28", seed.day(-176), &[&k28s]);
    add(want("K28", &k28_event, Some(&k28s), Some("green"), "dug", (1, 1), "dug", (None, None)));
    // K29 to K32 on the K16 subject.
    let k29 = event(&host, "K29", seed.day(-160), &[&k16s]);
    w(&host, "sourcebook.calendar.event.confirm", json!({"event_ids": [k29], "confirmed": false}));
    add(want("K29", &k29, Some(&k16s), Some("green"), "dug", (2, 2), "dug", (None, None)));
    let k30 = event(&host, "K30", seed.day(12), &[&k16s]);
    let k31 = event(&host, "K31", seed.day(-175), &[&k16s]);
    let deleted = w(&host, "sourcebook.calendar.event.retire", json!({"event_id": k31, "into_event_id": null}));
    wait(&host, &deleted["run_id"]);
    let k32d = s("K32 deleted subject");
    link_subs(&host, &k32d, &[&k32]);
    let k32_event = event(&host, "K32", seed.day(-174), &[&k16s, &k32d]);
    let retired = w(&host, "sourcebook.subject.retire", json!({"subject_id": k32d, "into_subject_id": null}));
    assert_eq!(wait(&host, &retired["run_id"])["state"], "done");
    add(want("K32", &k32_event, Some(&k16s), Some("green"), "dug", (2, 2), "dug", (None, None)));
    let k33s = s("K33 subject");
    link_subs(&host, &k33s, &[&k33a, &k33b]);
    let (service, link_b) = source_of(&host, &k33b.id);
    link(&host, &k33s, &[(service.as_str(), link_b.as_str())], false);
    add(want("K33", &event(&host, "K33", seed.day(-176), &[&k33s]), Some(&k33s), Some("green"), "dug", (1, 1), "dug", (None, None)));
    let k34s = s("K34 subject");
    link_subs(&host, &k34s, &[&k34a, &k34b]);
    for (i, (offset, colour, label, nm, reason, ab)) in [
        (-247, "amber", "partly", (1, 2), "not_downloaded", (Some(2), Some(0))), (-232, "green", "dug", (2, 2), "dug", (None, None)),
        (-181, "green", "dug", (2, 2), "dug", (None, None)), (-171, "green", "dug", (2, 2), "dug", (None, None)),
        (-3, "grey", "not_started", (0, 2), "several", (Some(2), None)),
    ].into_iter().enumerate() {
        add(want("K34", &event(&host, &format!("K34 {i}"), seed.day(offset), &[&k34s]), Some(&k34s), Some(colour), label, nm, reason, ab));
    }
    let k34_upcoming = event(&host, "K34 upcoming", seed.day(33), &[&k34s]);
    // K40 and K41: placed pictures for the default strip; K41's unconfirmed event in the same month.
    for (event_id, item) in [(&k16_event, &pictures[0]), (&k11_event, &pictures[1]), (&k03_event, &pictures[2])] {
        let placed = w(&host, "sourcebook.calendar.placement.set", json!({"event_id": event_id, "action": "place", "item_ids": [item]}));
        wait(&host, &placed["run_id"]);
    }
    let k41 = event(&host, "K41 unconfirmed", seed.day(-173), &[&k03]);
    w(&host, "sourcebook.calendar.event.confirm", json!({"event_ids": [k41], "confirmed": false}));
    add(Want { oor: 3, ..want("K41", &k41, Some(&k03), Some("grey"), "no_source", (0, 3), "only_out_of_reach", (Some(3), None)) });
    quiet(&host);
    assert_eq!(archiver_hashes(&rig), hashes, "links, members, events and their colour runs change no archiver row (A13)");

    // The colour run of everything (A29), then a second one on the same day (A11, A12).
    let seq = last_seq(&host);
    let first = check(&host, json!({}));
    assert_fields("colour run report", &first["report"], &REPORT);
    let (cells_before, walks_before) = (revs(&rig, "sb_cell"), revs(&rig, "sb_walk"));
    let second = check(&host, json!({}));
    assert_eq!(second["report"]["cells_written"], 0, "a second run on the same day writes no cell: {second}");
    assert_eq!(revs(&rig, "sb_cell"), cells_before, "no cell rev moved (A11)");
    let walks_after = revs(&rig, "sb_walk");
    for (key, rev) in &walks_before {
        if key.ends_with(".clean") {
            assert_eq!(walks_after.get(key), Some(rev), "{key}: a clean record is not written again (A11)");
        }
    }
    assert!(walks_after.keys().all(|k| k.ends_with(".last") || k.ends_with(".clean")) && walks_after.len() >= walks_before.len());
    assert_eq!(last_seq(&host), seq, "colour runs append no journal line (A12)");
    assert_eq!(w(&host, "sourcebook.journal.verify", json!({}))["equal"], true, "Check now is equal (A12)");
    assert_eq!(archiver_hashes(&rig), hashes, "colour runs change no archiver row (A13)");
    assert_eq!(jobs_listing(&rig), listing, "derived/jobs is only read (A13)");
    let traces = rig.traced("sourcebook_colours");
    assert!(!traces.is_empty());
    for row in &traces {
        let text = row.to_string();
        assert!(!text.contains("youtube.com") && !text.contains("fixture") && !text.contains(&k16s), "counts and times only: {text}");
    }

    // Every state: the stored cell (independent read), then the answers (A16, A29, A31).
    for want in &wants {
        let stored = cell(&rig, &want.event);
        assert!(!stored.is_null(), "{}: no cell", want.k);
        let what = format!("{} {}", want.k, stored);
        assert_eq!(stored["ev_rev"].as_u64(), Some(event_rev(&rig, &want.event)), "{what}: the cell is for the event's rev");
        assert_eq!(stored["colour"].as_str(), want.colour, "{what}");
        assert_eq!(stored["label"], want.label, "{what}");
        assert_eq!((stored["n"].as_u64(), stored["m"].as_u64(), stored["oor"].as_u64()), (Some(u64::from(want.n)), Some(u64::from(want.m)), Some(u64::from(want.oor))), "{what}");
        assert_eq!(stored["reason"], want.reason, "{what}");
        assert_eq!((stored["a"].as_i64(), stored["b"].as_i64()), (want.a, want.b), "{what}");
        assert_eq!(stored["since_day"].as_u64(), want.since_day.map(u64::from), "{what}");
        let get = w(&host, "sourcebook.calendar.event.get", json!({"event_id": want.event, "today": today}));
        assert_eq!((get["colour"].as_str(), get["colour_reason"].as_str()), (want.colour, Some(want.reason)), "{} event.get", want.k);
        assert_fields(&format!("{} event.get depth", want.k), &get["depth"], &DEPTH);
        assert_eq!((get["depth"]["label"].as_str(), get["depth"]["n"].as_u64(), get["depth"]["m"].as_u64()), (Some(want.label), Some(u64::from(want.n)), Some(u64::from(want.m))), "{}", want.k);
        assert!(get["depth"]["action"].is_null() && get["depth"]["waiting"].is_null());
        let depth = w(&host, "sourcebook.depth.event", json!({"event_id": want.event, "today": today}));
        assert_fields(&format!("{} depth.event", want.k), &depth, &DEPTH_EVENT);
        assert_eq!((depth["colour"].as_str(), depth["colour_reason"].as_str(), depth["upcoming"].as_bool()), (want.colour, Some(want.reason), Some(false)), "{} depth.event", want.k);
        if let Some(subject_id) = &want.subject {
            let page = w(&host, "sourcebook.calendar.page", json!({"subject_id": subject_id, "show_all": true, "today": today, "limit": 100}));
            assert!(page.get("depth_run_id").is_some(), "the page names the colour run");
            let row = page["rows"].as_array().unwrap().iter().find(|r| r["event_id"] == want.event.as_str()).unwrap_or_else(|| panic!("{} not on its page", want.k));
            assert_eq!((row["colour"].as_str(), row["colour_reason"].as_str(), row["depth"]["label"].as_str()), (want.colour, Some(want.reason), Some(want.label)), "{} page row", want.k);
            assert_eq!(row.as_object().unwrap().keys().filter(|k| k.starts_with("colour")).count(), 2, "no other row field starts with colour");
        }
    }
    // Strip months (Show all): the month roll-up of the states' colours, with the ring.
    let mut months: BTreeMap<(String, (u64, u64)), (Vec<voxvulgi_annotations::depth::Colour>, bool)> = BTreeMap::new();
    for want in wants.iter().filter(|w| w.subject.is_some()) {
        let day: u32 = event_day(&rig, &want.event);
        let entry = months.entry((want.subject.clone().unwrap(), month_of(day))).or_default();
        entry.0.push(voxvulgi_annotations::depth::Colour::parse(want.colour.unwrap()).unwrap());
        entry.1 |= want.oor > 0;
    }
    for ((subject_id, (year, month)), (colours, ring)) in &months {
        let strip = w(&host, "sourcebook.calendar.strip", json!({"subject_id": subject_id, "show_all": true, "today": today}));
        let found = strip_month(&strip, (*year * 10_000 + *month * 100 + 1) as u32);
        let expected = voxvulgi_annotations::depth::month_colour(colours).map(|c| c.as_str());
        assert_eq!((found["colour"].as_str(), found["out_of_reach"].as_bool()), (expected, Some(*ring)), "{subject_id} {year}-{month}: {found}");
    }
    // K30 upcoming and K34's upcoming event: no colour; K31 deleted: no cell and no read.
    for upcoming in [&k30, &k34_upcoming] {
        let get = w(&host, "sourcebook.calendar.event.get", json!({"event_id": upcoming, "today": today}));
        assert!(get["colour"].is_null() && get["colour_reason"].is_null() && get["depth"].is_null(), "upcoming: {get}");
        let depth = w(&host, "sourcebook.depth.event", json!({"event_id": upcoming, "today": today}));
        assert_eq!(depth["upcoming"], true);
        assert!(depth["colour"].is_null() && depth["depth"].is_null());
    }
    let k34_strip = w(&host, "sourcebook.calendar.strip", json!({"subject_id": k34s, "show_all": true, "today": today}));
    assert!(strip_month(&k34_strip, seed.day(33))["colour"].is_null(), "a month of upcoming events only has no colour");
    assert!(cell(&rig, &k31).is_null(), "K31: a deleted event gets no cell");
    // K40 and K41: the default strip counts only confirmed events with a placed picture.
    for (subject_id, day, colour, ring) in [(&k16s, seed.day(-176), "green", false), (&k11s, seed.day(-247), "amber", false), (&k03, seed.day(-176), "grey", true)] {
        let strip = w(&host, "sourcebook.calendar.strip", json!({"subject_id": subject_id, "show_all": false, "today": today}));
        let found = strip_month(&strip, day);
        assert_eq!((found["colour"].as_str(), found["out_of_reach"].as_bool(), found["events"].as_u64()), (Some(colour), Some(ring), Some(1)), "default strip {subject_id}: {found}");
    }
    // K22: the group's source cell carries v true; K17: three out-of-reach entries; K28 below.
    let cells: Vec<Value> = serde_json::from_str(cell(&rig, &k22_event)["cells_json"].as_str().unwrap()).unwrap();
    assert!(cells.len() == 1 && cells[0]["v"] == true && cells[0]["g"] == "reachable", "{cells:?}");
    let k17_depth = w(&host, "sourcebook.depth.event", json!({"event_id": wants.iter().find(|w| w.k == "K17").unwrap().event, "today": today}));
    let groups: Vec<&str> = k17_depth["sources"].as_array().unwrap().iter().map(|s| s["group"].as_str().unwrap()).collect();
    assert_eq!(groups, ["reachable", "out_of_reach", "out_of_reach", "out_of_reach"], "{k17_depth}");
    assert_fields("depth.event source", &k17_depth, &DEPTH_EVENT_SOURCE);
    let k22_depth = w(&host, "sourcebook.depth.event", json!({"event_id": k22_event, "today": today}));
    assert_eq!(k22_depth["sources"][0]["via_group"], true, "{k22_depth}");
    // Walk records (independent read): F_full's clean walk, F_story's stories, F_vanished_ok's deletions.
    let walk_of = |sub: &Sub, slot: &str| -> Value {
        let (_, profile) = source_of(&host, &sub.id);
        let key = voxvulgi_subjects::source_key(&profile);
        rig.sql("SELECT * OMIT id FROM ONLY type::record('sb_walk', $k);", json!({"k": format!("{key}.{slot}")}))[0].clone()
    };
    let clean = walk_of(&k04, "clean");
    assert_eq!((clean["end"].as_str(), clean["qualifies"].as_bool(), clean["limit"].as_str(), clean["listed"].as_u64(), clean["downloaded"].as_u64()),
        (Some("true_end"), Some(true), Some("none"), Some(6), Some(6)), "{clean}");
    assert_eq!(clean["start_proven"], true);
    assert_eq!((walk_of(&k24, "last")["stories"].as_u64(), walk_of(&k25, "last")["operator_deleted"].as_u64()), (Some(4), Some(3)));
    assert!(walk_of(&k05, "clean").is_null(), "a never checked source has no clean walk");
    let facts: Value = serde_json::from_str(walk_of(&k07, "last")["facts_json"].as_str().unwrap()).unwrap();
    // The subscription id (and a job id when the walk names one) lives inside the JSON text only.
    assert!(facts["sub"].as_str().is_some_and(|s| uuid::Uuid::parse_str(s).is_ok()) && (facts["job"].is_null() || facts["job"].is_string()), "{facts}");
    // depth.sources answers (A31) with every listed field; an out-of-reach source has walk null.
    let sources = w(&host, "sourcebook.depth.sources", json!({"subject_id": k17s}));
    assert_fields("depth.sources", &sources, &DEPTH_SOURCES);
    assert_fields("depth.sources", &sources, &DEPTH_SOURCE_MORE);
    let reachable = sources["sources"].as_array().unwrap().iter().find(|s| s["group"] == "reachable").unwrap();
    assert_fields("depth.sources walk", &reachable["walk"], &WALK);
    assert_eq!((sources["counts"]["reachable"].as_u64(), sources["counts"]["out_of_reach"].as_u64(), sources["counts"]["read_to_end"].as_u64()), (Some(1), Some(3), Some(1)));
    assert!(sources["sources"].as_array().unwrap().iter().filter(|s| s["group"] == "out_of_reach").all(|s| s["walk"].is_null() && s["found"] == false));

    // K28: a failed attempt of T-5 after the clean check of T-7 keeps the event green (A29).
    fail(&rig, &k28, seed.at(-5, 0), Writer::Provider);
    let hashes = archiver_hashes(&rig);
    check(&host, json!({}));
    assert_eq!(cell(&rig, &k28_event)["colour"], "green", "K28 stays green after a failed attempt");
    let k28_depth = w(&host, "sourcebook.depth.event", json!({"event_id": k28_event, "today": today}));
    let source = &k28_depth["sources"][0];
    assert_eq!((source["reason"].as_str(), source["a"].as_i64(), source["b"].as_i64()), (Some("read_past_then_failed"), d(-7), d(-5)), "{k28_depth}");
    let k28_sources = w(&host, "sourcebook.depth.sources", json!({"subject_id": k28s}));
    assert_eq!(k28_sources["sources"][0]["walk"]["later_reason"], "failed", "{k28_sources}");
    assert_eq!(archiver_hashes(&rig), hashes);
    assert_eq!(last_seq(&host), seq, "no journal line from any colour run (A12)");
}

/// The day of an event (independent read).
fn event_day(rig: &Rig, event: &str) -> u32 {
    rig.sql("SELECT VALUE earliest_day FROM ONLY type::record('sb_event', $k);", json!({"k": event}))[0].as_u64().unwrap() as u32
}

/// Triggers (A18), the held exclusive run (M3), the stale cases (A19 a, b, d, e) and the
/// three-subject book sync (A17).
#[test]
fn wp0363_triggers_and_stale_cells() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0363_triggers");
    let seed = Seed::now();
    let today = seed.today;
    let fx = Fx { rig: &rig, seed, n: std::cell::Cell::new(100) };
    let (full_a, full_b, full_c, full_g, shared) = (fx.full("youtube"), fx.full("youtube"), fx.full("youtube"), fx.full("youtube"), fx.full("youtube"));
    // A big source: its book sync runs for many chunks, holding the exclusive run table.
    let big = fx.sub("youtube", "big");
    let big_items = items("youtube", "wp0363-big", 3_000, |i| Some(seed.at(-600, i as u32 % 600)), &[]);
    publish(&rig, &big, seed.at(-7, 0), &big_items[..10], Receipt::Complete);
    let accounts = bring_in_accounts(&rig, &host);
    let hashes = archiver_hashes(&rig);
    let traced = |phase: &str| rig.traced("sourcebook_colours").iter().filter(|r| r["phase"] == phase).count();

    // A link starts a colour run (trace rows, cells): the subject's events get colours.
    let (a, b, c) = (subject(&host, "person", &[("Trig A", true)]), subject(&host, "person", &[("Trig B", true)]), subject(&host, "person", &[("Trig C", true)]));
    let (ea, eb, ec) = (event(&host, "Trig A", seed.day(-176), &[&a]), event(&host, "Trig B", seed.day(-176), &[&b]), event(&host, "Trig C", seed.day(-176), &[&c]));
    quiet(&host);
    assert_eq!(cell(&rig, &ea)["reason"], "no_source", "the define hook computed the event (compute only)");
    let starts = traced("start");
    link_subs(&host, &a, &[&full_a]);
    quiet(&host);
    assert!(traced("start") > starts, "a link starts a colour run");
    assert_eq!(cell(&rig, &ea)["colour"], "green", "the link's colour run measured the new source");
    // A three-subject book sync colours all three (A17): their sources linked while syncs are busy, then Update now.
    let (sb, sc) = (source_of(&host, &full_b.id), source_of(&host, &full_c.id));
    for (subject_id, (service, profile)) in [(&b, &sb), (&c, &sc)] {
        cmd_link(&host, subject_id, &[(service, profile)], true);
    }
    let update = w(&host, "sourcebook.book.sync", json!({"subject_id": null}));
    wait(&host, &update["run_id"]);
    quiet(&host);
    for (event_id, k) in [(&ea, "A"), (&eb, "B"), (&ec, "C")] {
        assert_eq!(cell(&rig, event_id)["colour"], "green", "subject {k}: the book sync of all subjects coloured it");
    }

    // A held exclusive run: a book sync of 2,990 new items; a link, an out-of-reach link and a
    // member change made meanwhile get no sync (busy), yet their cells change (M3).
    let (group, person, held, oor) = (subject(&host, "group", &[("Held group", true)]), subject(&host, "person", &[("Held person", true)]),
        subject(&host, "person", &[("Held link", true)]), subject(&host, "person", &[("Held oor", true)]));
    link_subs(&host, &group, &[&full_g]);
    let (ep, eh, eo) = (event(&host, "Held P", seed.day(-176), &[&person]), event(&host, "Held L", seed.day(-176), &[&held]), event(&host, "Held O", seed.day(-176), &[&oor]));
    assert_eq!(archiver_hashes(&rig), hashes, "links and syncs change no archiver row (A13)");
    let bigs = subject(&host, "person", &[("Big", true)]);
    link_subs(&host, &bigs, &[&big]);
    publish(&rig, &big, seed.at(-6, 0), &big_items, Receipt::Complete);
    quiet(&host);
    let hashes = archiver_hashes(&rig);
    let sync = w(&host, "sourcebook.book.sync", json!({"subject_id": bigs}));
    let member_answer = w(&host, "sourcebook.member.set", json!({"group_id": group, "person_id": person, "linked": true}));
    let (service, profile) = source_of(&host, &shared.id);
    let link_answer = w(&host, "sourcebook.source.link", json!({"subject_id": held, "profile_links": [{"service": service, "profile_link": profile}], "linked": true}));
    let oor_answer = w(&host, "sourcebook.source.link", json!({"subject_id": oor, "profile_links": [{"service": "x", "profile_link": accounts[0]}], "linked": true}));
    assert_eq!(run_state(&host, &sync["run_id"]), "running", "the book sync still holds the run table");
    for (what, answer) in [("member", &member_answer), ("link", &link_answer), ("out-of-reach link", &oor_answer)] {
        assert!(answer["sync_run_id"].is_null(), "{what}: the follow-up sync was refused as busy: {answer}");
    }
    wait(&host, &sync["run_id"]);
    quiet(&host);
    assert_eq!(cell(&rig, &ep)["colour"], "green", "the member change still coloured her event through the group");
    assert_eq!(cell(&rig, &eh)["colour"], "green", "the link still coloured the event");
    assert_eq!((cell(&rig, &eo)["m"].as_u64(), cell(&rig, &eo)["oor"].as_u64()), (Some(1), Some(1)), "the out-of-reach link counts in M");
    assert_eq!(archiver_hashes(&rig), hashes);

    // A19 (d): a source linked to two subjects and measured for one computes the other's events.
    let other = subject(&host, "person", &[("Shares a source", true)]);
    let eother = event(&host, "Shared", seed.day(-176), &[&other]);
    cmd_link(&host, &other, &[(&service, &profile)], true);
    quiet(&host);
    let before = cell(&rig, &eother);
    // A later check of the shared source that no longer lists its earlier items (vanished).
    publish(&rig, &shared, seed.at(-2, 0), &items("youtube", "wp0363-shared-late", 2, |_| Some(seed.at(-176, 0)), &[0, 1]), Receipt::Complete);
    let hashes = archiver_hashes(&rig);
    check(&host, json!({"subject_id": held}));
    let after = cell(&rig, &eother);
    assert_ne!(after["hash"], before["hash"], "the other subject's event was computed again when the shared walk changed");
    assert_eq!((before["colour"].as_str(), after["colour"].as_str()), (Some("green"), Some("grey")), "{after}");

    // A19 (a): an event changed while its request is lost (written without the save hook) reads
    // three nulls, and the first page on Everyone sweeps it, also for an event without a subject.
    // (This is the only Everyone first page of this test binary with the queue running, so the
    // process-wide throttle has not served it before.)
    let lone = event(&host, "No subject", seed.day(-176), &[]);
    quiet(&host);
    for event_id in [&ea, &lone] {
        bump_rev(&rig, event_id);
        let get = w(&host, "sourcebook.calendar.event.get", json!({"event_id": event_id, "today": today}));
        assert!(get["colour"].is_null() && get["colour_reason"].is_null() && get["depth"].is_null(), "a stale cell reads three nulls: {get}");
        let depth = w(&host, "sourcebook.depth.event", json!({"event_id": event_id, "today": today}));
        assert!(depth["colour"].is_null() && depth["depth"].is_null() && depth["sources"].as_array().unwrap().is_empty(), "{depth}");
    }
    let everyone = w(&host, "sourcebook.calendar.page", json!({"subject_id": null, "show_all": true, "today": today, "limit": 200}));
    assert!(everyone["depth_run_id"].is_string(), "the first page on Everyone started the sweep: {}", everyone["depth_run_id"]);
    quiet(&host);
    for event_id in [&ea, &lone] {
        assert_eq!(cell(&rig, event_id)["ev_rev"].as_u64(), Some(event_rev(&rig, event_id)), "the sweep wrote a cell for the event's rev");
    }
    // A subject's first page measures (a trace row) at most once in 10 minutes.
    let measured = traced("start");
    w(&host, "sourcebook.calendar.page", json!({"subject_id": c, "show_all": true, "today": today}));
    quiet(&host);
    let after_first = traced("start");
    w(&host, "sourcebook.calendar.page", json!({"subject_id": c, "show_all": true, "today": today}));
    quiet(&host);
    assert!(after_first > measured, "a subject's first page starts a colour run");
    assert_eq!(traced("start"), after_first, "a second first page within 10 minutes starts none (throttle)");

    // Event changes through the one save hook: edit, confirm, unconfirm, merge, delete (A18).
    let e1 = event(&host, "Hook 1", seed.day(-176), &[&a]);
    let e2 = event(&host, "Hook 2", seed.day(-170), &[&a]);
    quiet(&host);
    for step in ["edit", "unconfirm", "confirm"] {
        let rev = event_rev(&rig, &e1);
        match step {
            "edit" => { w(&host, "sourcebook.calendar.event.define", json!({"event_id": e1, "name": "Hook 1 edited", "other_names": [], "kind": "fansign",
                "when": {"start": {"value": day_text(seed.day(-176)), "precision": "date", "timezone": null, "basis": null, "confidence": null}, "end": null},
                "zone": null, "venue": "KSPO Dome", "city": "Seoul", "subject_ids": [a], "expected_rev": rev})); }
            other => { w(&host, "sourcebook.calendar.event.confirm", json!({"event_ids": [e1], "confirmed": other == "confirm"})); }
        }
        quiet(&host);
        assert_eq!(cell(&rig, &e1)["ev_rev"].as_u64(), Some(event_rev(&rig, &e1)), "{step}: the hook computed the event again");
    }
    let merged = w(&host, "sourcebook.calendar.event.retire", json!({"event_id": e2, "into_event_id": e1}));
    wait(&host, &merged["run_id"]);
    quiet(&host);
    assert_eq!(cell(&rig, &e1)["ev_rev"].as_u64(), Some(event_rev(&rig, &e1)), "merge");

    // A subject's deletion computes its events again (they lose its sources).
    let gone = subject(&host, "person", &[("Gone soon", true)]);
    link_subs(&host, &gone, &[&full_b]);
    let egone = event(&host, "Gone", seed.day(-176), &[&gone, &other]);
    quiet(&host);
    let retired = w(&host, "sourcebook.subject.retire", json!({"subject_id": gone, "into_subject_id": null}));
    wait(&host, &retired["run_id"]);
    quiet(&host);
    assert_eq!(cell(&rig, &egone)["ev_rev"].as_u64(), Some(event_rev(&rig, &egone)));

    // A19 (b): a cancelled pass leaves no cell for another rev, and the next request works it off.
    let many: Vec<String> = (0..120).map(|i| event(&host, &format!("Many {i}"), seed.day(-300 + i), &[&a])).collect();
    let run = w(&host, "sourcebook.depth.check", json!({}));
    let _ = cal(&host, "sourcebook.run.cancel", json!({"run_id": run["run_id"]}), None, Surface::Window);
    wait(&host, &run["run_id"]);
    quiet(&host);
    for event_id in &many {
        let stored = cell(&rig, event_id);
        assert!(stored.is_null() || stored["ev_rev"].as_u64() == Some(event_rev(&rig, event_id)), "never a cell for another rev: {stored}");
    }
    check(&host, json!({}));
    assert!(many.iter().all(|e| cell(&rig, e)["ev_rev"].as_u64() == Some(event_rev(&rig, e))), "the next run worked it off");
    // 'Check placements' measures (sourcebook.calendar.sync), and depth.check with an event id.
    let starts = traced("start");
    let placements = w(&host, "sourcebook.calendar.sync", json!({"subject_id": a}));
    wait(&host, &placements["run_id"]);
    quiet(&host);
    assert!(traced("start") > starts, "Check placements starts a colour run");
    check(&host, json!({"event_id": ea}));
    assert_eq!(archiver_hashes(&rig), hashes, "no archiver row changed by any trigger (A13)");
}

/// Links through the command, waiting for any sync it started.
fn cmd_link(host: &Host, subject_id: &str, pairs: &[(&String, &String)], linked: bool) -> Value {
    let links: Vec<Value> = pairs.iter().map(|(s, l)| json!({"service": s, "profile_link": l})).collect();
    let answer = w(host, "sourcebook.source.link", json!({"subject_id": subject_id, "profile_links": links, "linked": linked}));
    wait(host, &answer["sync_run_id"]);
    answer
}

fn run_state(host: &Host, run_id: &Value) -> String {
    cal(host, "sourcebook.run.status", json!({"run_id": run_id}), None, Surface::Window).unwrap()["state"].as_str().unwrap_or_default().to_owned()
}

/// An event row changed without the save hook (as when the queue was lost): its rev moves.
fn bump_rev(rig: &Rig, event: &str) {
    rig.write("UPDATE type::record('sb_event', $k) SET rev += 1 RETURN NONE;", json!({"k": event}));
}

/// Safe Mode, saves off, a write without an operation id, and the schema step (A18, A32, A33).
#[test]
fn wp0363_gates_and_schema() {
    let _serial = serial();
    // Safe Mode: a host without the queue. Reads answer; the check is refused; nothing starts.
    let rig = Rig::memory("wp0363_safe_mode");
    let (host, report) = rig.host();
    assert!(report.walks_index_ms < 10_000);
    let traced = rig.traced("sourcebook_schema");
    assert!(traced[0].get("walks_index_ms").is_some(), "{:?}", traced[0]);
    let info = rig.sql("INFO FOR DB;", json!({}));
    assert!(info[0]["tables"].get("sb_walk").is_some() && info[0]["tables"].get("sb_cell").is_some());
    let refused = cal(&host, "sourcebook.depth.check", json!({}), Some(&op()), Surface::Window).unwrap_err();
    assert_eq!(refused.message, SAFE_MODE, "{refused:?}");
    let missing = cal(&host, "sourcebook.depth.check", json!({}), None, Surface::Window).unwrap_err();
    assert_eq!(missing.code, ErrorCode::InvalidInput, "a write without an operation id is refused (A32)");
    let summer = subject(&host, "person", &[("Safe Summer", true)]);
    assert!(w(&host, "sourcebook.depth.sources", json!({"subject_id": summer}))["sources"].as_array().unwrap().is_empty());
    assert!(w(&host, "sourcebook.depth.out_of_reach", json!({"subject_id": null, "query": null}))["sources"].as_array().unwrap().is_empty());
    let page = w(&host, "sourcebook.calendar.page", json!({"subject_id": summer, "show_all": true, "today": Seed::now().today}));
    assert!(page["depth_run_id"].is_null(), "no colour run in Safe Mode");
    assert!(rig.traced("sourcebook_colours").is_empty() && voxvulgi_walks::pending_run().is_none());
    // No colour run starts by itself at startup (A33).
    drop(host);

    // Saves off: the data root is not available; the check answers the saves-off sentence.
    let rig = Rig::memory("wp0363_saves_off");
    std::fs::write(rig.paths.config_dir().join("sourcebook_data_dir.txt"), "Q:\\wp0363_not_a_folder\\nowhere\n").unwrap();
    let (host, report) = rig.host();
    assert!(!report.saves_enabled, "{report:?}");
    host.start_upkeep();
    let refused = cal(&host, "sourcebook.depth.check", json!({}), Some(&op()), Surface::Window).unwrap_err();
    assert_eq!(refused.code, ErrorCode::JournalUnavailable, "{refused:?}");
    assert_eq!(Some(refused.message), report.reason, "the existing saves-off sentence");
    let off = subject_or_none(&host);
    w(&host, "sourcebook.calendar.page", json!({"subject_id": off, "show_all": true, "today": Seed::now().today}));
    std::thread::sleep(Duration::from_millis(300));
    assert!(rig.traced("sourcebook_colours").is_empty(), "no colour run while saves are off");
}

/// Out-of-reach linking (A20), the out-of-reach list and its EXPLAIN (A21).
#[test]
fn wp0363_out_of_reach_accounts() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0363_out_of_reach");
    let seed = Seed::now();
    let fx = Fx { rig: &rig, seed, n: std::cell::Cell::new(200) };
    let full = fx.full("youtube");
    let accounts = bring_in_accounts(&rig, &host);
    let (group, summer) = (subject(&host, "group", &[("OOR group", true)]), subject(&host, "person", &[("OOR Summer", true)]));
    member(&host, &group, &summer, true);
    link_subs(&host, &summer, &[&full]);
    let event_id = event(&host, "OOR event", seed.day(-176), &[&summer]);
    quiet(&host);
    let sources_before: Vec<Value> = rig.sql("SELECT * FROM sb_source ORDER BY source_key;", json!({}))[0].as_array().cloned().unwrap();
    let books_before = rig.sql("SELECT * FROM sb_book_item ORDER BY id;", json!({}));
    let seq = last_seq(&host);
    // Link two accounts to the group and one to her: one source.link line each, no source row changed.
    let linked = link_accounts(&host, &group, &accounts[..2], true);
    assert_eq!(linked["changed"].as_array().unwrap().len(), 2, "{linked}");
    link_accounts(&host, &summer, &accounts[2..], true);
    let kinds = walks_fixture::archiver_fixture::kinds_after(&host, seq);
    assert_eq!(kinds, ["source.link", "source.link", "source.link"], "one source.link line per account, no source.def");
    assert_eq!(rig.sql("SELECT * FROM sb_source ORDER BY source_key;", json!({}))[0].as_array().cloned().unwrap(), sources_before, "no source row defined or changed");
    quiet(&host);
    assert_eq!(rig.sql("SELECT * FROM sb_book_item ORDER BY id;", json!({})), books_before, "the book syncs write nothing for them");
    let walks: Vec<String> = serde_json::from_value(rig.sql("SELECT VALUE walk_key FROM sb_walk;", json!({}))[0].clone()).unwrap();
    for link in &accounts {
        let key = voxvulgi_subjects::source_key(link);
        assert!(!walks.iter().any(|w| w.starts_with(&key)), "no walk record for an out-of-reach account");
    }
    check(&host, json!({}));
    let stored = cell(&rig, &event_id);
    assert_eq!((stored["colour"].as_str(), stored["n"].as_u64(), stored["m"].as_u64(), stored["oor"].as_u64()), (Some("green"), Some(1), Some(4), Some(3)),
        "her own account and the group's two count in M, never in N: {stored}");
    // The list: every out-of-reach source once, linked to the subject or not, linked_to and linked_total.
    let list = w(&host, "sourcebook.depth.out_of_reach", json!({"subject_id": group, "query": null}));
    assert_fields("depth.out_of_reach", &list, &OUT_OF_REACH);
    assert_eq!((list["total"].as_u64(), list["linked_total"].as_u64()), (Some(3), Some(3)), "{list}");
    let linked_here: Vec<bool> = list["sources"].as_array().unwrap().iter().map(|s| s["linked"].as_bool().unwrap()).collect();
    assert_eq!(linked_here.iter().filter(|l| **l).count(), 2);
    let filtered = w(&host, "sourcebook.depth.out_of_reach", json!({"subject_id": null, "query": accounts[0].trim_start_matches("x:@")}));
    assert_eq!(filtered["sources"].as_array().unwrap().len(), 1, "{filtered}");
    // A21: the list statement is an index scan on idx_sb_source_state without Sort.
    let explain = rig.sql(&format!("{} EXPLAIN;", voxvulgi_subjects::reads::SOURCES_IN_STATE_SQL.trim_end_matches(';')), json!({"st": "out_of_reach", "n": 2_000}));
    let text = explain[0].to_string();
    write_out("a21_out_of_reach_explain.json", &json!({"statement": voxvulgi_subjects::reads::SOURCES_IN_STATE_SQL, "explain": explain[0]}));
    assert!(text.contains("idx_sb_source_state") && !text.contains("\"Sort\"") && !text.contains("TableScan"), "{text}");
    // All or nothing: one unknown service among good entries refuses the call and writes nothing.
    let seq = last_seq(&host);
    let refused = cal(&host, "sourcebook.source.link", json!({"subject_id": summer, "linked": true, "profile_links": [
        {"service": "x", "profile_link": accounts[0]}, {"service": "x", "profile_link": "x:@not_from_any_job"}]}), Some(&op()), Surface::Window).unwrap_err();
    assert_eq!(refused.message, "Only accounts named in a brought-in old job can be linked as out of reach.");
    assert_eq!(last_seq(&host), seq, "nothing written, not even the good entry");
    // Undo: unlinking exactly the linked accounts (as the status line's Undo does).
    link_accounts(&host, &group, &accounts[..2], false);
    quiet(&host);
    check(&host, json!({}));
    assert_eq!((cell(&rig, &event_id)["m"].as_u64(), cell(&rig, &event_id)["oor"].as_u64()), (Some(2), Some(1)), "after Undo only her own account counts");
    let list = w(&host, "sourcebook.depth.out_of_reach", json!({"subject_id": null, "query": null}));
    assert_eq!(list["linked_total"], 1);
}

/// Restore (A12, A19 c, A45, K35): a profile with cells and two linked out-of-reach accounts is
/// restored into a fresh one without archiver rows: sb_walk and sb_cell hold nothing until the
/// first run, after it nothing is Dug; the out-of-reach links come back by profile link; a second
/// restore writes nothing; Check now equal; and a restore that wrote events and no subject starts
/// the all-events run.
#[test]
fn wp0363_restore_profiles() {
    let _serial = serial();
    let (a, host_a) = rig_host("wp0363_restore_a");
    let seed = Seed::now();
    let fx = Fx { rig: &a, seed, n: std::cell::Cell::new(300) };
    let full = fx.full("youtube");
    let accounts = bring_in_accounts(&a, &host_a);
    let summer = subject(&host_a, "person", &[("Restore Summer", true)]);
    link_subs(&host_a, &summer, &[&full]);
    link_accounts(&host_a, &summer, &accounts[..2], true);
    let dug = event(&host_a, "Dug in A", seed.day(-176), &[&summer]);
    let lone = event(&host_a, "No subject in A", seed.day(-170), &[]);
    check(&host_a, json!({}));
    assert_eq!(cell(&a, &dug)["colour"], "green");

    assert_eq!(w(&host_a, "sourcebook.journal.verify", json!({}))["equal"], true, "Check now on A");
    host_a.shutdown(Duration::from_secs(2));

    // B: fresh, no archiver rows; nothing in sb_walk or sb_cell until the first run.
    let (b, host_b) = rig_host("wp0363_restore_b");
    let source = b.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source);
    let report = restore_run(&host_b, &source);
    assert!(report["book_sync_run_id"].is_string(), "{report}");
    assert_eq!((walks_fixture::store_harness::count(&b, "sb_walk"), walks_fixture::store_harness::count(&b, "sb_cell")), (0, 0), "no walk or cell restored");
    quiet(&host_b);
    let restored_links: Vec<String> = serde_json::from_value(b.sql("SELECT VALUE source_key FROM sb_source_link WHERE linked = true AND subject_id = $s;", json!({"s": summer}))[0].clone()).unwrap();
    let oor_keys: BTreeSet<String> = accounts[..2].iter().map(|l| voxvulgi_subjects::source_key(l)).collect();
    assert!(oor_keys.iter().all(|k| restored_links.contains(k)), "the out-of-reach links are back by profile link: {restored_links:?}");
    check(&host_b, json!({}));
    for event_id in [&dug, &lone] {
        let stored = cell(&b, event_id);
        assert!(stored["colour"] == "grey" && stored["label"] != "dug", "K35: nothing is Dug that B's archiver does not prove: {stored}");
    }
    assert_eq!(cell(&b, &dug)["oor"], 2);
    let seq = last_seq(&host_b);
    let again = restore_run(&host_b, &source);
    assert_eq!(last_seq(&host_b), seq, "a second restore writes no line: {again}");
    assert_eq!(w(&host_b, "sourcebook.journal.verify", json!({}))["equal"], true, "Check now on B");

    // R1: a restore over existing cells that writes events and no subject still asks for every event.
    let (e, host_e) = rig_host("wp0363_restore_e");
    let only = event(&host_e, "Events only", seed.day(-160), &[]);
    host_e.shutdown(Duration::from_secs(2));
    let (c, host_c) = rig_host("wp0363_restore_c");
    let own = event(&host_c, "C's own", seed.day(-150), &[]);
    check(&host_c, json!({}));
    let own_rev = cell(&c, &own)["rev"].clone();
    let source = c.paths.base_dir.join("copy_of_e");
    copy_folder(&primary_of(&e), &source);
    let starts = c.traced("sourcebook_colours").iter().filter(|r| r["phase"] == "start").count();
    let report = restore_run(&host_c, &source);
    assert!(report["book_sync_run_id"].is_null(), "no subject restored, no book sync: {report}");
    // The wait thread asks once the restore run has ended (it polls every 50 ms).
    let deadline = Instant::now() + Duration::from_secs(20);
    while c.traced("sourcebook_colours").iter().filter(|r| r["phase"] == "start").count() == starts && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    quiet(&host_c);
    assert!(c.traced("sourcebook_colours").iter().filter(|r| r["phase"] == "start").count() > starts, "the restore asked for the all-events run");
    assert_eq!(cell(&c, &only)["ev_rev"].as_u64(), Some(event_rev(&c, &only)), "the restored event without a subject has its cell");
    assert_eq!(cell(&c, &own)["rev"], own_rev, "an unchanged event's cell is not written again");
}

/// A subject id for a page (no subject can be made while saves are off; a page of an unknown
/// subject answers no rows).
fn subject_or_none(_host: &Host) -> String {
    uuid::Uuid::new_v4().to_string()
}

fn restore_run(host: &Host, source: &std::path::Path) -> Value {
    let started = w(host, "sourcebook.restore.run", json!({"source_dir": source}));
    let run = wait(host, &started["run_id"]);
    assert_eq!(run["state"], "done", "{run}");
    wait(host, &run["report"]["book_sync_run_id"]);
    run["report"].clone()
}

fn write_out(name: &str, value: &Value) {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/build_target/tool_artifacts/wp_runs/WP-0363/mt04");
    if out.is_dir() {
        std::fs::write(out.join(name), serde_json::to_string_pretty(value).unwrap()).unwrap();
    }
}

/// A StorePort in front of the rig's store that counts requests and reads in flight.
struct Counting<'a> {
    inner: &'a dyn StorePort,
    requests: AtomicU64,
    in_flight: AtomicU64,
    peak: AtomicU64,
}

impl Counting<'_> {
    fn enter(&self) {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
    }
    fn leave(&self) {
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

impl StorePort for Counting<'_> {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.enter();
        std::thread::sleep(Duration::from_millis(5));
        let out = self.inner.read(sql, params);
        self.leave();
        out
    }
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.enter();
        let out = self.inner.commit(sql, params);
        self.leave();
        out
    }
    fn define(&self, statements: &[&str]) -> Result<(), StoreError> {
        self.inner.define(statements)
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.inner.with_engine_write_lock(work)
    }
}

/// A15: with a cell on every past event the small page is still 6 store requests, the strip 1 and
/// the peak in flight 2 (the counts of voxvulgi_calendar_io/tests/wp0362_placement.rs, here on the
/// pinned server with real cells); the cell readers are by record key.
#[test]
fn wp0363_page_and_strip_requests_with_cells() {
    let _serial = serial();
    let (rig, host) = rig_host("wp0363_requests");
    let seed = Seed::now();
    let fx = Fx { rig: &rig, seed, n: std::cell::Cell::new(400) };
    let full = fx.full("youtube");
    let summer = subject(&host, "person", &[("Counted Summer", true)]);
    link_subs(&host, &summer, &[&full]);
    let pictures = walks_fixture::store_harness::seed_items(&rig, "wp0363-a15", 2, true);
    let first = event(&host, "Counted 1", seed.day(-176), &[&summer]);
    event(&host, "Counted 2", seed.day(-170), &[&summer]);
    let placed = w(&host, "sourcebook.calendar.placement.set", json!({"event_id": first, "action": "place", "item_ids": pictures}));
    wait(&host, &placed["run_id"]);
    check(&host, json!({}));
    assert_eq!(cell(&rig, &first)["colour"], "green");
    let counting = Counting { inner: rig.port(), requests: AtomicU64::new(0), in_flight: AtomicU64::new(0), peak: AtomicU64::new(0) };
    let mut result = Vec::new();
    for subject_id in [Some(summer.clone()), None] {
        let req: voxvulgi_calendar::reads::PageRequest = serde_json::from_value(json!({"subject_id": subject_id, "show_all": false, "today": seed.today})).unwrap();
        counting.peak.store(0, Ordering::SeqCst);
        let before = counting.requests.load(Ordering::SeqCst);
        let page = voxvulgi_calendar::reads::calendar_page(&counting, &req).unwrap();
        let (page_requests, peak) = (counting.requests.load(Ordering::SeqCst) - before, counting.peak.load(Ordering::SeqCst));
        let row = page["rows"].as_array().unwrap().iter().find(|r| r["event_id"] == first.as_str()).cloned().unwrap();
        assert_eq!(row["colour"], "green", "{row}");
        let strip_req: voxvulgi_calendar::reads::StripRequest = serde_json::from_value(json!({"subject_id": subject_id, "show_all": true, "today": seed.today})).unwrap();
        let before = counting.requests.load(Ordering::SeqCst);
        let strip = voxvulgi_calendar::reads::strip(&counting, &strip_req).unwrap();
        let strip_requests = counting.requests.load(Ordering::SeqCst) - before;
        assert_eq!(strip_month(&strip, seed.day(-176))["colour"], "green");
        result.push(json!({"subject": subject_id.is_some(), "page_requests": page_requests, "peak_in_flight": peak, "strip_requests": strip_requests}));
        assert_eq!((page_requests, strip_requests, peak), (6, 1, 2), "{subject_id:?}");
    }
    write_out("a15_requests_with_cells.json", &json!(result));
    for statement in [voxvulgi_calendar::reads::CELL_SQL, voxvulgi_calendar::reads::CELL_VIEW_SQL] {
        assert!(statement.contains("$ids.map(|$k| type::record('sb_cell', $k))"), "{statement}");
    }
}
