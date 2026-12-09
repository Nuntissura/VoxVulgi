//! WP-0363 MT-04 typed-strings probe (decision typed-strings, A28): after real colour runs on the
//! pinned server (in memory), every field of every sb_walk and sb_cell record is read back over
//! /rpc with its type: words, record keys and JSON texts are strings (no datetime, record or uuid),
//! times, days and counts are integers, absent numbers are null; the uuid-shaped subscription and
//! job ids live only inside the JSON texts; source keys of sb_source read back as 32 hex; subject
//! ids are normalised. The statements and answers go to wp_runs/WP-0363/mt04/a28_typed_strings.json.

mod calendar_fixture;
mod walks_fixture;

use std::collections::{BTreeMap, BTreeSet};

use calendar_fixture::{settle, wait, win};
use serde_json::{json, Value};
use voxvulgi_sourcebook_host::Host;
use walks_fixture::archiver_fixture::{link, serial, source_of, subject};
use walks_fixture::store_harness::Rig;
use walks_fixture::{fail, items, new_sub, publish, Receipt, Seed, Writer};

const TYPES: &str = "SELECT VALUE [record::id(id), object::entries($this).filter(|$e| $e[0] != 'id').map(|$e| [$e[0], type::of($e[1])])] FROM type::table($t);";

fn op() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn day_text(day: u32) -> String {
    format!("{}-{:02}-{:02}", day / 10_000, day / 100 % 100, day % 100)
}

fn w(host: &Host, command: &str, input: Value) -> Value {
    win(host, command, input, Host::mutates(command).then(op).as_deref())
}

#[test]
fn wp0363_typed_strings_round_trip() {
    let _serial = serial();
    let rig = Rig::memory("wp0363_typed_strings");
    let (host, _) = rig.host();
    host.start_upkeep();
    let seed = Seed::now();
    // Sources whose walks carry every field filled and empty: a full read, a failed one, missing items.
    let full = new_sub(&rig, "youtube", "https://www.youtube.com/@wp0363probefull/videos", "probe full", seed.at(-900, 0));
    publish(&rig, &full, seed.at(-7, 0), &items("youtube", "probe-full", 4, |i| Some(seed.at(-400 + i as i32 * 50, 0)), &[]), Receipt::Requested(40));
    publish(&rig, &full, seed.at(-6, 0), &items("youtube", "probe-full", 4, |i| Some(seed.at(-400 + i as i32 * 50, 0)), &[]), Receipt::Complete);
    let failed = new_sub(&rig, "tiktok", "https://www.tiktok.com/@wp0363probefailed", "probe failed", seed.at(-900, 0));
    fail(&rig, &failed, seed.at(-5, 0), Writer::Provider);
    let missing = new_sub(&rig, "youtube", "https://www.youtube.com/@wp0363probemissing/videos", "probe missing", seed.at(-900, 0));
    publish(&rig, &missing, seed.at(-7, 0), &items("youtube", "probe-missing", 4, |i| if i < 2 { Some(seed.at(-176, 0)) } else { None }, &[0, 1, 2]), Receipt::Complete);
    let summer = subject(&host, "person", &[("Probe Summer", true)]);
    for sub in [&full, &failed, &missing] {
        let (service, profile) = source_of(&host, &sub.id);
        link(&host, &summer, &[(service.as_str(), profile.as_str())], true);
    }
    let events: Vec<String> = [-176, -300, -3].iter().map(|o| {
        w(&host, "sourcebook.calendar.event.define", json!({"event_id": null, "name": format!("Probe {o}"), "other_names": [], "kind": "fansign",
            "when": {"start": {"value": day_text(seed.day(*o)), "precision": "date", "timezone": null, "basis": null, "confidence": null}, "end": null},
            "zone": null, "venue": "KSPO Dome", "city": "Seoul",
            "subject_ids": [summer]}))["event_id"].as_str().unwrap().to_owned()
    }).collect();
    let started = w(&host, "sourcebook.depth.check", json!({}));
    assert_eq!(wait(&host, &started["run_id"])["state"], "done");
    settle(&host);
    while voxvulgi_walks::pending_run().is_some() {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    let mut answers = BTreeMap::new();
    let mut seen_types: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for table in ["sb_walk", "sb_cell"] {
        let rows: Vec<(String, Vec<(String, String)>)> = serde_json::from_value(rig.sql(TYPES, json!({"t": table}))[0].clone()).unwrap();
        assert!(!rows.is_empty(), "{table} has records");
        for (key, fields) in &rows {
            assert_eq!(rig.sql("SELECT VALUE type::of(record::id(id)) FROM type::table($t) WHERE record::id(id) = $k;", json!({"t": table, "k": key}))[0][0], "string",
                "{table}:{key}: the record key is text");
            for (field, kind) in fields {
                seen_types.entry(format!("{table}.{field}")).or_default().insert(kind.clone());
                assert!(!["datetime", "record", "uuid", "duration", "decimal", "float"].contains(&kind.as_str()), "{table}:{key} {field} is {kind}");
                let text_fields = ["walk_key", "slot", "via", "end", "reason", "limit", "facts_json", "hash", "event_id", "colour", "label", "cells_json"];
                if text_fields.contains(&field.as_str()) {
                    assert_eq!(kind, "string", "{table}:{key} {field}");
                }
            }
        }
        answers.insert(table, json!(rows));
    }
    // The uuid-shaped ids are inside the JSON texts only; the hash and event ids are 64 hex.
    let walk: Value = rig.sql("SELECT facts_json, hash FROM sb_walk LIMIT 1;", json!({}))[0][0].clone();
    let facts: Value = serde_json::from_str(walk["facts_json"].as_str().unwrap()).unwrap();
    assert!(facts["sub"].as_str().is_some_and(|s| uuid::Uuid::parse_str(s).is_ok()), "{facts}");
    assert!(walk["hash"].as_str().is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())));
    for event in &events {
        let cell: Value = rig.sql("SELECT event_id, cells_json FROM ONLY type::record('sb_cell', $k);", json!({"k": event}))[0].clone();
        assert_eq!(cell["event_id"].as_str(), Some(event.as_str()));
        let cells: Vec<Value> = serde_json::from_str(cell["cells_json"].as_str().unwrap()).unwrap();
        assert!(cells.iter().all(|c| c["k"].as_str().is_some_and(|k| k.len() == 32)), "source keys stay plain text inside cells_json: {cells:?}");
    }
    let keys: Vec<(String, String)> = serde_json::from_value(rig.sql("SELECT VALUE [source_key, type::of(source_key)] FROM sb_source;", json!({}))[0].clone()).unwrap();
    assert!(keys.iter().all(|(k, t)| t == "string" && k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())), "{keys:?}");
    // Subject ids are stored as uuid values and read back normalised: depth.sources answers the
    // subject's text id and finds its three sources.
    let stored: Vec<String> = serde_json::from_value(rig.sql("SELECT VALUE type::of(subject_id) FROM sb_source_link;", json!({}))[0].clone()).unwrap();
    let sources = w(&host, "sourcebook.depth.sources", json!({"subject_id": summer}));
    assert_eq!((sources["subject_id"].as_str(), sources["sources"].as_array().map(Vec::len)), (Some(summer.as_str()), Some(3)), "{sources} (stored as {stored:?})");
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/build_target/tool_artifacts/wp_runs/WP-0363/mt04");
    if out.is_dir() {
        std::fs::write(out.join("a28_typed_strings.json"), serde_json::to_string_pretty(&json!({
            "statement": TYPES, "types_seen": seen_types, "records": answers,
        })).unwrap()).unwrap();
    }
}
