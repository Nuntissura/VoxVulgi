//! WP-0362 D12 measurement on a copied profile: opens the copy's store with the app's own owned
//! SurrealDB runtime (the profile's pinned server, surrealkv on disk) and times
//! `sourcebook.calendar.page` (Summer, Show all, limit 50) directly with the time of each store
//! request, and through the host's dispatch. `sql <plan.json>` times named statements instead, with
//! `"@events"` / `"@items"` parameters standing for the first page's events and placed items.
//!
//! cargo run --release --example d12_profile_page -- <profile> <surreal.exe> <out.json> [page <n> | shape | sql <plan.json>]
//! The profile must be a copy (never the installed app data); its credentials are read by the
//! engine, not printed.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{json, Value};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_desktop_runtime::DesktopSurrealRuntime;
use voxvulgi_sourcebook_host::{CancelFlag, CommandRequest, Host, ProfileKind, StoreError, StorePort, Surface};

struct Timed<'a>(&'a dyn StorePort, Mutex<Vec<(String, u64)>>);

impl StorePort for Timed<'_> {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let started = Instant::now();
        let out = self.0.read(sql, params);
        self.1.lock().unwrap().push((sql.chars().take(60).collect(), started.elapsed().as_micros() as u64));
        out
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

fn median(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    v[v.len() / 2]
}

const TODAY: u32 = 20_261_206;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (profile, cli, out) = (PathBuf::from(&args[1]), PathBuf::from(&args[2]), PathBuf::from(&args[3]));
    let mode = args.get(4).map_or("page", String::as_str);
    let started = Instant::now();
    let mut runtime = DesktopSurrealRuntime::start(&profile, &cli).expect("the copied profile's store starts");
    let store = runtime.store().clone();
    let port: &dyn StorePort = &store;
    let read = |sql: &str, params: Value| port.read(sql, params).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    let open_ms = started.elapsed().as_millis() as u64;
    let summer = read("SELECT VALUE subject_id FROM sb_subject WHERE name = 'Summer';", json!({}))[0][0].as_str().expect("Summer").to_owned();
    let input = json!({"subject_id": summer, "show_all": true, "today": TODAY, "limit": 50});
    let req: voxvulgi_calendar::reads::PageRequest = serde_json::from_value(input.clone()).unwrap();
    let first = voxvulgi_calendar::reads::calendar_page(port, &req).expect("page");
    let mut kept = first.clone();
    kept.as_object_mut().unwrap().remove("elapsed_ms");
    std::fs::write(out.with_extension("answer.json"), serde_json::to_string_pretty(&kept).unwrap()).unwrap();
    let events: Vec<String> = first["rows"].as_array().unwrap().iter().map(|r| r["event_id"].as_str().unwrap().to_owned()).collect();
    let placed = read(voxvulgi_calendar::reads::PLACED_SQL, json!({"ids": events}));
    let items: Vec<String> = placed[0].as_array().unwrap().iter().map(|p| p["item_id"].as_str().unwrap().to_owned()).collect::<BTreeSet<_>>().into_iter().collect();
    let mut result = json!({"wp": "WP-0362", "defect": "D12", "profile": profile, "mode": mode, "open_ms": open_ms, "subject": summer,
        "page_rows": events.len(), "page_items": items.len()});
    match mode {
        "shape" => {
            let mut counts = serde_json::Map::new();
            for table in ["library_item", "sb_item", "sb_placement", "sb_event", "sb_event_subject", "sb_subject", "sb_attachment", "sb_book_item", "sb_cal_import"] {
                counts.insert(table.into(), read(&format!("SELECT count() FROM {table} GROUP ALL;"), json!({}))[0][0]["count"].clone());
            }
            let sample = read("SELECT * FROM library_item LIMIT 200;", json!({}));
            let rows = sample[0].as_array().unwrap();
            let bytes: usize = rows.iter().map(|r| r.to_string().len()).sum();
            let keys: BTreeSet<String> = rows.iter().flat_map(|r| r.as_object().unwrap().keys().cloned()).collect();
            let page_lib = read("SELECT * FROM $ids.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE;", json!({"ids": items}));
            let page_rows = page_lib[0].as_array().unwrap();
            let page_bytes: usize = page_rows.iter().map(|r| r.to_string().len()).sum();
            let forms = read("RETURN [$ids.filter(|$i| type::record('library_item', $i).vv_id != NONE).len(), $ids.filter(|$i| type::is_uuid($i) OR string::is_uuid($i)).len()];", json!({"ids": items}));
            let sb_sample = read("SELECT * FROM sb_item LIMIT 50;", json!({}));
            let sb_bytes: usize = sb_sample[0].as_array().unwrap().iter().map(|r| r.to_string().len()).sum();
            result["shape"] = json!({"counts": counts, "library_sample_rows": rows.len(), "library_avg_bytes": bytes / rows.len().max(1), "library_keys": keys,
                "page_library_rows_direct_key": page_rows.len(), "page_library_avg_bytes": page_bytes / page_rows.len().max(1),
                "page_items_found_direct_and_uuid_like": forms[0], "sb_item_avg_bytes": sb_bytes / 50,
                "item_id_sample": items.iter().take(3).collect::<Vec<_>>(), "library_row_sample": rows.first()});
        }
        "sql" => {
            let plan: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&args[5]).unwrap()).unwrap();
            let mut timings = Vec::new();
            for step in plan {
                let mut params = step["params"].clone();
                if let Some(map) = params.as_object_mut() {
                    for v in map.values_mut() {
                        match v.as_str() {
                            Some("@events") => *v = json!(events),
                            Some("@items") => *v = json!(items),
                            _ => {}
                        }
                    }
                }
                let sql = step["sql"].as_str().unwrap();
                let n = step["n"].as_u64().unwrap_or(9);
                let mut times = Vec::new();
                let mut answer = Vec::new();
                for _ in 0..n {
                    let t = Instant::now();
                    answer = read(sql, params.clone());
                    times.push(t.elapsed().as_micros() as u64);
                }
                let sizes: Vec<usize> = answer.iter().map(|a| a.as_array().map_or(1, Vec::len)).collect();
                let bytes: usize = answer.iter().map(|a| a.to_string().len()).sum();
                timings.push(json!({"label": step["label"], "median_us": median(times.clone()), "us": times, "result_sizes": sizes, "answer_bytes": bytes}));
            }
            result["sql"] = json!(timings);
        }
        _ => {
            let n: usize = args.get(5).and_then(|n| n.parse().ok()).unwrap_or(11);
            let (mut direct, mut elapsed, mut breakdown) = (Vec::new(), Vec::new(), Vec::new());
            for _ in 0..n {
                let timed = Timed(port, Mutex::new(Vec::new()));
                let t = Instant::now();
                let answer = voxvulgi_calendar::reads::calendar_page(&timed, &req).expect("page");
                direct.push(t.elapsed().as_millis() as u64);
                elapsed.push(answer["elapsed_ms"].as_u64().unwrap_or(0));
                assert_eq!(answer["rows"].as_array().unwrap().len(), 50);
                breakdown.push(timed.1.into_inner().unwrap());
            }
            let requests: Vec<Value> = (0..breakdown[0].len()).map(|i| {
                let us: Vec<u64> = breakdown.iter().filter_map(|b| b.get(i).map(|r| r.1)).collect();
                json!({"sql": breakdown[0][i].0, "median_us": median(us.clone()), "us": us})
            }).collect();
            let paths = AppPaths::new(profile.clone());
            let trace: voxvulgi_sourcebook_host::TraceSink = Arc::new(|_: &str, _: Value, _: &str| {});
            let (host, _) = Host::schema_step_with_report(Arc::new(store.clone()), &paths, ProfileKind::Headless, trace, voxvulgi_sourcebook_host::REPAIR_BUDGET).expect("schema step");
            let (mut wall, mut host_elapsed) = (Vec::new(), Vec::new());
            for _ in 0..n {
                let t = Instant::now();
                let answer = host.dispatch(CommandRequest { command: "sourcebook.calendar.page".into(), input: input.clone(), operation_id: None, actor: "operator".into(),
                    actor_verified: true, surface: Surface::Bridge, cancel: CancelFlag::new() }).expect("host page");
                wall.push(t.elapsed().as_millis() as u64);
                host_elapsed.push(answer["elapsed_ms"].as_u64().unwrap_or(0));
            }
            result["page"] = json!({"n": n, "direct_wall_median_ms": median(direct.clone()), "direct_wall_ms": direct, "direct_elapsed_median_ms": median(elapsed.clone()),
                "host_wall_median_ms": median(wall.clone()), "host_wall_ms": wall, "host_elapsed_median_ms": median(host_elapsed.clone()), "host_elapsed_ms": host_elapsed,
                "requests": requests, "first_row": {"event_id": first["rows"][0]["event_id"], "pictures": first["rows"][0]["pictures"], "hidden": first["rows"][0]["hidden"]},
                "plan": first["plan"]});
        }
    }
    let text = serde_json::to_string_pretty(&result).unwrap();
    println!("{text}");
    std::fs::write(&out, text).unwrap();
    if let Err(e) = runtime.shutdown() { eprintln!("shutdown: {e}"); }
}
