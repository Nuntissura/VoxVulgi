//! WP-0367 MT-07 (A50, decision trigger, review-1 M1): an operator image subscription with the same URL as a
//! Sourcebook source. The operator's add again, stop, restart, edit and Check now never see or change the
//! sb_image_source row, and the operator row is byte-identical after a Sourcebook capture. Store tests on the pinned
//! server (ignored) plus one source test.

mod fetch_fixture;

use fetch_fixture::store_harness::{count, Rig};
use fetch_fixture::*;
use serde_json::{json, Value};
use voxvulgi_engine::surreal_trial_workers::SurrealTrialWorkers;
use voxvulgi_sourcebook_host::ProfileKind;

fn snapshot(rig: &Rig, table: &str) -> String {
    rig.sql(&format!("SELECT * FROM {table} ORDER BY id;"), json!({}))[0].to_string()
}

fn upsert(rig: &Rig, id: Option<&str>, title: &str, url: &str) -> String {
    let request = serde_json::from_value(json!({"id": id, "title": title, "source_url": url, "output_dir_override": null, "active": true,
        "refresh_interval_minutes": 60, "max_pages": 2, "delay_ms": 0, "allow_cross_domain": false, "follow_content_links": false})).unwrap();
    rig.store.desktop_upsert_image_subscription(request).expect("operator upsert").id
}

#[test]
fn wp0367_only_the_sourcebook_functions_name_sb_image_source() {
    // A50: no engine, src-tauri or frontend source names sb_image_source but surreal_trial_images.rs (and the engine's
    // own Sourcebook tests); among the crates the gates schema defines it.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut named = Vec::new();
    let mut stack: Vec<_> = ["engine/src", "desktop/src-tauri/src", "desktop/src"].iter().map(|d| root.join(d)).collect();
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            stack.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else if path.extension().is_some_and(|e| e == "rs" || e == "ts" || e == "tsx")
            && std::fs::read_to_string(&path).unwrap_or_default().contains("sb_image_source") {
            named.push(path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"));
        }
    }
    named.sort();
    assert_eq!(named, ["engine/src/sourcebook_fetch_tests.rs", "engine/src/surreal_trial_images.rs"], "only the engine's Sourcebook functions and their tests");
    assert!(voxvulgi_gates::GATE_SCHEMA.iter().any(|s| s.contains("TABLE IF NOT EXISTS sb_image_source")));
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_operator_rows_never_touch_sourcebook_sources() {
    let rig = Rig::memory("wp0367_operator_rows");
    queue_open(&rig);
    let fixture = Fixture::start();
    let pictures = [jpeg(41, 6_000), jpeg(42, 6_500)];
    fixture.route("/media/photo_one.jpg", 200, "image/jpeg", pictures[0].clone());
    fixture.route("/media/photo_two.jpg", 200, "image/jpeg", pictures[1].clone());
    fixture.page("/shared/", &["/media/photo_one.jpg", "/media/photo_two.jpg"]);
    let url = fixture.url("/shared/");
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    // The operator's source first, then a Sourcebook source with the same URL: two tables, no collision.
    let operator = upsert(&rig, None, "Shared", &url);
    let answer = start(&host, &url, 5).expect("start");
    assert_eq!((count(&rig, "image_subscription"), count(&rig, "sb_image_source")), (1, 1));
    let operator_before = snapshot(&rig, "image_subscription");
    // A Sourcebook capture leaves the operator's row byte-identical.
    let job = run_job(&rig, &fixture, answer["job_id"].as_str().unwrap(), false);
    assert_eq!(job["status"], "succeeded", "{job}");
    assert_eq!(fetched_rows(&rig).iter().filter(|r| r["state"] == "registered").count(), 2);
    assert_eq!(snapshot(&rig, "image_subscription"), operator_before, "the operator row is byte-identical after the capture");
    let sourcebook = snapshot(&rig, "sb_image_source");
    let unchanged = |action: &str| assert_eq!(snapshot(&rig, "sb_image_source"), sourcebook, "{action} changed the Sourcebook source");
    // The operator's list shows only the operator's row.
    let listed: Vec<String> = rig.store.desktop_image_subscriptions().unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(listed, [operator.clone()]);
    unchanged("the list");
    // Add again (the same URL): the operator's own row comes back.
    assert_eq!(upsert(&rig, None, "Shared", &url), operator);
    unchanged("add again");
    // Stop and restart.
    rig.store.desktop_set_subscription_stopped("image", &operator, true, "operator").expect("stop");
    unchanged("stop");
    rig.store.desktop_set_subscription_stopped("image", &operator, false, "operator").expect("restart");
    unchanged("restart");
    // Edit (upsert with its id).
    assert_eq!(upsert(&rig, Some(&operator), "Shared, renamed", &url), operator);
    unchanged("edit");
    // Check now: the operator's own job; the Sourcebook source is not named.
    let workers = SurrealTrialWorkers::start(&rig.store, &rig.paths.base_dir.canonicalize().unwrap(), Some(&fixture.origin()), false).unwrap();
    let checked = workers.enqueue_installed_image_subscription(&rig.store, &operator);
    workers.stop();
    eprintln!("Check now: {:?}", checked.as_ref().map(|jobs| jobs.len()));
    unchanged("Check now");
    for job in rig.sql("SELECT VALUE params_json FROM job;", json!({}))[0].as_array().unwrap() {
        let params: Value = serde_json::from_str(job.as_str().unwrap_or("{}")).unwrap_or_default();
        let owned = params["sb_owner"] == "sourcebook";
        assert_eq!(owned, params["sb_source_id"].is_string(), "{params}");
        assert!(!owned || params.get("source_subscription_id").is_none_or(Value::is_null), "{params}");
    }
    assert_eq!((count(&rig, "image_subscription"), count(&rig, "sb_image_source")), (1, 1));
}
