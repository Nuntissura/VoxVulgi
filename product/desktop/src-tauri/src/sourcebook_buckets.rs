//! Gallery corrections. Sorter Core owns definitions and decisions. SurrealDB owns physical homes.
use cui_image_manifest::{BucketDef, Origin};
use cui_sort_core::{Session, UNSORTED};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::Arc,
};
use tauri_plugin_opener::OpenerExt;
use voxvulgi_sourcebook_host::{book_key, filing, Host};

#[path = "sourcebook_filing_checked.rs"]
mod checked;
pub(super) use checked::{
    apply_checked, preview_checked, preview_undo_checked, status_checked, undo_checked,
    CheckedPreview, CheckedUndoPreview,
};

type Answer<T> = Result<T, String>;
fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn text<'a>(input: &'a Value, k: &str) -> Answer<&'a str> {
    input[k]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains(char::is_control))
        .ok_or_else(|| format!("Check {k} and try again."))
}
fn def<'a>(s: &'a Session, id: &str) -> Answer<&'a BucketDef> {
    s.config()
        .buckets
        .iter()
        .find(|b| b.id == id && !b.builtin)
        .ok_or("Refresh the bucket list.".into())
}
fn snapshot(defs: &[BucketDef], state: &Value, items: &[Value], accepted: Vec<Value>) -> Value {
    let mut books = HashSet::new();
    let mut hashes = HashSet::new();
    for row in accepted {
        if let (Some(hash), Some(book)) = (row["scrape_id"].as_str(), row["book_key"].as_str()) {
            hashes.insert(hash.to_owned());
            books.insert((hash.to_owned(), book.to_owned()));
        }
    }
    use sourcebook_kit::research::requirements::{counts, Filing};
    let totals = counts(items.iter().filter_map(|row| {
        let bucket = row["bucket_id"].as_str()?;
        let original = row["scrape_id"].as_str()?;
        let item = row["item_id"].as_str()?;
        let link = &state["links"][bucket];
        Some(Filing {
            bucket,
            original,
            accepted: link["subject_id"].as_str().map_or_else(
                || hashes.contains(original),
                |sub| books.contains(&(original.to_owned(), book_key(sub, item))),
            ),
            in_baseline: link["baseline"].get(original).is_some(),
        })
    }));
    let buckets:Vec<_>=defs.iter().filter(|b| !b.builtin).map(|b|{
        let link=&state["links"][&b.id];
        let (count,credited)=totals.get(b.id.as_str()).map(|c| (c.physical,c.credited)).unwrap_or_default();
        json!({"id":b.id,"label":b.label,"target":b.target.unwrap_or_default(),"criterion":link["criterion"],
        "subject_id":link["subject_id"],"task_id":link["task_id"],"count":count,"credited":credited})
    }).collect();
    json!({"items":items,"buckets":buckets,"can_undo":state["undo"].is_array()})
}

fn plan(s: &Session, state: &Value, items: &[Value], input: &Value) -> Answer<Vec<Value>> {
    let action = text(input, "action")?;
    let source = if action == "undo" {
        ""
    } else {
        def(s, text(input, "bucket_id")?)?.id.as_str()
    };
    let selected: Vec<Value> = match action {
        "undo" => serde_json::from_value(state["undo"].clone()).map_err(|_| "No move to undo.")?,
        "remove" => items
            .iter()
            .filter(|i| i["bucket_id"] == source)
            .cloned()
            .collect(),
        _ => input["items"]
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 2000)
            .ok_or("Select owned images.")?
            .clone(),
    };
    let by_id: HashMap<_, _> = items
        .iter()
        .map(|r| (r["item_id"].as_str().unwrap_or_default(), r))
        .collect();
    let mut seen = HashSet::new();
    let mut moves = Vec::new();
    for row in &selected {
        let item = text(row, "item_id")?;
        let old = by_id
            .get(item)
            .ok_or("Only Sourcebook downloads can move.")?;
        if !seen.insert(item) || old["revision"] != row["revision"] {
            return Err("Selection changed. Refresh Gallery.".into());
        }
        let to = match action {
            "remove" => {
                let id = text(input, "destination_id")?;
                if id == source {
                    return Err("Choose another destination.".into());
                }
                json!(id)
            }
            "undo" => row["bucket_id"].clone(),
            _ => json!(source),
        };
        if let Some(id) = to.as_str() {
            def(s, id)?;
        }
        if old["bucket_id"] != to {
            moves.push(json!({"item_id":item,"revision":old["revision"],"to":to,"from":old["bucket_id"],
                "hash":old["scrape_id"],"undo":action == "undo"}));
        }
    }
    Ok(moves)
}

fn finish(host: &Host, root: &Path, s: &mut Session, state: &mut Value) -> Answer<()> {
    let pending = state["pending"].clone();
    let actor = text(&pending, "actor")?;
    let op = text(&pending, "op")?;
    let origin = if pending["gui"] == true {
        Origin::Gui
    } else {
        Origin::Headless
    };
    let mut undo = vec![];
    for (n, row) in pending["moves"]
        .as_array()
        .ok_or("Check the pending filing operation.")?
        .iter()
        .enumerate()
    {
        let subject = |k: &str| {
            row[k]
                .as_str()
                .map_or(Value::Null, |id| state["links"][id]["subject_id"].clone())
        };
        let next = filing::move_item(
            host.port(),
            root,
            &json!({"item_id":row["item_id"],"bucket_id":row["to"],"undo":row["undo"] == true,
            "revision":row["revision"],"operation_id":format!("{op}.{n}"),"actor":actor,
            "subject_id":subject("to"),"old_subject_id":if subject("to").is_null(){Value::Null}else{subject("from")}}),
        )
        .map_err(|e| e.message)?;
        s.assign(
            &[text(row, "hash")?.to_owned()],
            row["to"].as_str().unwrap_or(UNSORTED),
            None,
            origin.clone(),
            actor,
        )
        .map_err(message)?;
        undo.push(
            json!({"item_id":next["item_id"],"revision":next["revision"],"bucket_id":row["from"]}),
        );
    }
    match text(&pending, "action")? {
        "remove" => {
            let id = text(&pending, "id")?;
            if def(s, id).is_ok() {
                s.remove_bucket(id, origin, actor).map_err(message)?;
            }
            state["links"][id] = Value::Null;
            state["undo"] = Value::Null;
        }
        "undo" => state["undo"] = Value::Null,
        _ if !undo.is_empty() => state["undo"] = json!(undo),
        _ => (),
    }
    state["receipts"][op] = pending["fingerprint"].clone();
    state["pending"] = Value::Null;
    Ok(())
}

pub(super) fn recover(host: &Host) -> Answer<()> {
    let (root, dir, _) = host.sorter_paths();
    if dir.join("links.json").exists() {
        run(host, &json!({"action":"list"}), "startup", None)?;
    } else {
        filing::recover(host.port(), &root).map_err(|e| e.message)?;
    }
    Ok(())
}

pub(super) fn run(
    host: &Host,
    input: &Value,
    actor: &str,
    app: Option<&tauri::AppHandle>,
) -> Answer<Value> {
    apply(host, input, actor, app, None)
}

fn filing_guard(dir: &Path) -> Answer<fs::File> {
    fs::create_dir_all(dir).map_err(message)?;
    let guard = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("filing.lock"))
        .map_err(message)?;
    guard.try_lock().map_err(|_| "Another filing is active. Try again.")?;
    Ok(guard)
}

pub(super) fn apply(
    host: &Host,
    input: &Value,
    actor: &str,
    app: Option<&tauri::AppHandle>,
    requirement: Option<&Value>,
) -> Answer<Value> {
    let action = text(input, "action")?;
    let (_, dir, isolated) = host.sorter_paths();
    if !host.fetch_saves_ready() {
        return Err("Check Sourcebook save status before filing.".into());
    }
    let _guard = filing_guard(&dir)?;
    let (root, _, _) = host.sorter_paths();
    filing::recover(host.port(), &root).map_err(|e| e.message)?;
    let path = dir.join("links.json");
    let mut state: Value = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(message)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(message(e)),
    };
    let save = |data: &Value| cui_safe_fs::atomic_write_json(&path, data).map_err(message);
    let mut s =
        Session::open_with_buckets(&root, &dir, "gallery", true, Some(vec![])).map_err(message)?;
    let owned = || filing::owned(host.port()).map_err(|e| e.message);
    let mut items = owned()?;
    let keys = items
        .iter()
        .map(|i| text(i, "scrape_id").map(str::to_owned))
        .collect::<Answer<Vec<_>>>()?;
    s.sync_decision_keys(&keys).map_err(message)?;
    if !state["pending"].is_null() {
        finish(host, &root, &mut s, &mut state)?;
        save(&state)?;
        items = owned()?;
    }

    if action != "list" {
        let op = text(input, "operation_id")?;
        let fingerprint = format!("{:x}", Sha256::digest(format!("{actor}\0{input}")));
        if !state["receipts"][op].is_null() {
            if state["receipts"][op] != fingerprint {
                return Err("Operation ID already used.".into());
            }
        } else {
            if !input["task_id"].is_null() {
                let task = text(input, "task_id")?;
                let linked = match (action, requirement) {
                    ("create", Some(row)) => row["task_id"] == task,
                    ("assign" | "rename" | "duplicate" | "remove" | "open", None) => {
                        let bucket = text(input, "bucket_id")?;
                        let link = &state["links"][bucket];
                        match link["task_id"].as_str() {
                            Some(id) => id == task,
                            None if link["baseline"].is_object() => {
                                let sub = text(link, "subject_id")?;
                                super::sourcebook_jobs::bound_bucket_task(host, sub, bucket)
                                    .map_err(|e| e.message)?
                                    .as_deref()
                                    == Some(task)
                            }
                            None => false,
                        }
                    }
                    _ => false,
                };
                if !linked {
                    return Err("Choose a bucket belonging to this task.".into());
                }
            }
            match action {
                "create" | "duplicate" => {
                    let label = text(input, "label")?.to_owned();
                    let id = match requirement {
                        Some(r) => text(r, "bucket_id")?.to_owned(),
                        None => uuid::Uuid::new_v4().simple().to_string(),
                    };
                    let (link, target) = if action == "duplicate" {
                        let b = def(&s, text(input, "bucket_id")?)?;
                        let source = &state["links"][&b.id];
                        (
                            json!({"subject_id":source["subject_id"],"criterion":source["criterion"]}),
                            b.target,
                        )
                    } else {
                        let target = input["target"]
                            .as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or("Check the target.")?;
                        if !input["subject_id"].is_null() {
                            host.check_bucket_subject(text(input, "subject_id")?)
                                .map_err(|e| e.message)?;
                        }
                        (
                            json!({"subject_id":input["subject_id"],"criterion":text(input,"criterion")?}),
                            Some(target),
                        )
                    };
                    filing::folder(&root, &id).map_err(message)?;
                    state["links"][&id] = link;
                    if let Some(r) = requirement {
                        state["links"][&id]["baseline"] = r["baseline"].clone();
                        state["links"][&id]["task_id"] = r["task_id"].clone();
                    }
                    save(&state)?;
                    if !s.config().buckets.iter().any(|b| b.id == id) {
                        s.adopt_bucket(BucketDef {
                            id: id.clone(),
                            slug: id,
                            label,
                            key: None,
                            color: String::new(),
                            target,
                            for_training: false,
                            copy_over: None,
                            builtin: false,
                        })
                        .map_err(message)?;
                    }
                }
                "rename" => {
                    let mut b = def(&s, text(input, "bucket_id")?)?.clone();
                    b.label = text(input, "label")?.to_owned();
                    s.save_bucket(b).map_err(message)?;
                }
                "reorder" => {
                    let ids: Vec<String> =
                        serde_json::from_value(input["ids"].clone()).map_err(message)?;
                    s.reorder_buckets(&ids).map_err(message)?;
                }
                "open" => {
                    let app = app.ok_or("Open folders from Gallery.")?;
                    let folder = filing::folder(&root, &def(&s, text(input, "bucket_id")?)?.id)
                        .map_err(message)?;
                    if !isolated {
                        app.opener()
                            .open_path(folder.to_string_lossy().to_string(), None::<&str>)
                            .map_err(message)?;
                    }
                }

                "assign" | "remove" | "undo" => {
                    let moves = plan(&s, &state, &items, input)?;
                    state["pending"] = json!({"moves":moves,"actor":actor,"gui":app.is_some(),"action":action,"id":input["bucket_id"],"op":op,"fingerprint":fingerprint});
                    save(&state)?;
                    finish(host, &root, &mut s, &mut state)?;
                    items = owned()?;
                }
                _ => return Err("Unknown bucket action.".into()),
            }
            state["receipts"][op] = json!(fingerprint);
            save(&state)?;
        }
    }
    Ok(snapshot(
        &s.config().buckets,
        &state,
        &items,
        host.accepted_originals().map_err(|e| e.message)?,
    ))
}

#[tauri::command]
pub(super) async fn sourcebook_buckets(
    app: tauri::AppHandle,
    host: tauri::State<'_, Arc<Host>>,
    input: Value,
) -> Answer<Value> {
    let host = Arc::clone(&host);
    tauri::async_runtime::spawn_blocking(move || run(&host, &input, "operator", Some(&app)))
        .await
        .map_err(message)?
}

#[cfg(test)]
fn test_buckets() -> [BucketDef; 2] {
    ["base", "fansign"].map(|id| BucketDef {
        id: id.into(),
        label: id.into(),
        slug: id.into(),
        key: None,
        color: String::new(),
        target: Some(if id == "base" { 1 } else { 500 }),
        for_training: false,
        copy_over: None,
        builtin: false,
    })
}

#[test]
fn wp0378_distinct_credits_follow_the_home() {
    let defs = test_buckets();
    let state =
        json!({"links":{"base":{"subject_id":"subject"},"fansign":{"subject_id":"subject"}}});
    let mut items: Vec<_> = (0..501)
        .map(|i| {
            json!({"item_id":i.to_string(),"scrape_id":format!("{i:064x}"),
        "bucket_id":if i==0{"base"}else{"fansign"}})
        })
        .collect();
    let mut accepted:Vec<_>=items.iter().map(|r|json!({"scrape_id":r["scrape_id"],"book_key":book_key("subject",r["item_id"].as_str().unwrap())})).collect();
    accepted.push(accepted[0].clone());
    let totals = |rows: &[Value]| {
        snapshot(&defs, &state, rows, accepted.clone())["buckets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["credited"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(totals(&items), [1, 500]);
    items[1]["bucket_id"] = json!("base");
    assert_eq!(totals(&items), [2, 499]);
}

#[test]
fn wp0381_task_credit_follows_correction_and_excludes_prior_originals() {
    let defs = test_buckets();
    let state = json!({"links":{
        "base":{"subject_id":"subject","task_id":"first","baseline":{}},
        "fansign":{"subject_id":"subject","task_id":"second","baseline":{"prior":true}}
    }});
    let mut items = [
        json!({"item_id":"a","scrape_id":"prior","bucket_id":"base"}),
        json!({"item_id":"b","scrape_id":"new","bucket_id":"fansign"}),
    ];
    let accepted = vec![
        json!({"scrape_id":"prior","book_key":book_key("subject","a")}),
        json!({"scrape_id":"new","book_key":book_key("subject","b")}),
    ];
    let buckets =
        |rows: &[Value]| snapshot(&defs, &state, rows, accepted.clone())["buckets"].clone();
    let before = buckets(&items);
    assert_eq!(before[0]["task_id"], "first");
    assert_eq!(before[1]["task_id"], "second");
    assert_eq!(before[0]["credited"], 1);
    items[0]["bucket_id"] = json!("fansign");
    let corrected = buckets(&items);
    assert_eq!(corrected[0]["credited"], 0);
    assert_eq!(corrected[1]["count"], 2);
    assert_eq!(corrected[1]["credited"], 1);
    items[0]["bucket_id"] = json!("base");
    assert_eq!(buckets(&items), before);
}

#[test]
fn wp0386_duplicate_rows_credit_one_original() {
    let row = json!({"bucket_id":"base","item_id":"i","scrape_id":"abc"});
    let accepted = json!({"scrape_id":"abc","book_key":book_key("subject","i")});
    let state = json!({"links":{"base":{"subject_id":"subject"}}});
    let result = snapshot(&test_buckets(), &state, &[row.clone(), row], vec![accepted]);
    assert_eq!(result["buckets"][0]["count"], 2);
    assert_eq!(result["buckets"][0]["credited"], 1);
}
