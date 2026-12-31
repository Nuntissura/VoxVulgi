//! Task-specific additive requirements and legacy subject briefs. The sorter owns physical homes.
use super::sourcebook_buckets::{apply, run};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use voxvulgi_sourcebook_host::{book_key, read_store_rows, ErrorCode, Host, SbError};

#[path = "sourcebook_handoff.rs"]
mod handoff;
#[path = "sourcebook_tasks.rs"]
pub(super) mod tasks;

type Result<T> = std::result::Result<T, SbError>;
static JOB: Mutex<()> = Mutex::new(());
fn bad(s: &str) -> SbError {
    SbError::invalid_input(s)
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains(char::is_control))
        .ok_or_else(|| bad(&format!("Check {k}.")))
}
fn positive_target(input: &Value) -> Result<u64> {
    input["target"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
        .ok_or_else(|| bad("Use a positive target."))
}
fn accepted(reviews: &std::collections::HashSet<(&str, &str)>, sub: &str, item: &Value) -> bool {
    let (Some(id), Some(hash)) = (item["item_id"].as_str(), item["scrape_id"].as_str()) else {
        return false;
    };
    reviews.contains(&(book_key(sub, id).as_str(), hash))
}
fn history(host: &Host, sub: &str, task: Option<&Value>) -> Result<Vec<Value>> {
    host.check_bucket_subject(sub)?;
    let owner = task
        .map(|t| field(t, "task_id"))
        .transpose()?
        .unwrap_or_default();
    let include_legacy = task.is_none_or(|t| t["adopted"] == true);
    let rows: Vec<Value> = read_store_rows(
        host.port(),
        "SELECT body,revision FROM sb_requirement WHERE subject_id=string::slice($subject,1)
         AND ((task_id = NONE AND $legacy) OR task_id = string::slice($owner,1)) ORDER BY revision ASC;",
        json!({"subject":format!("~{sub}"),"owner":format!("~{owner}"),"legacy":include_legacy}),
    )?;
    rows.into_iter()
        .map(|r| {
            serde_json::from_str(r["body"].as_str().unwrap_or(""))
                .map_err(|_| bad("Invalid requirement record."))
        })
        .collect()
}

pub(super) fn bound_bucket_task(host: &Host, sub: &str, bucket: &str) -> Result<Option<String>> {
    let tasks = tasks::current(host, sub)?;
    let Some(adopter) = tasks::adopted(&tasks) else {
        return Ok(None);
    };
    let rows = history(host, sub, Some(adopter))?;
    if rows
        .iter()
        .any(|r| r["bucket_id"] == bucket && r["task_id"].is_null())
    {
        return Ok(Some(field(adopter, "task_id")?.to_owned()));
    }
    Ok(None)
}

fn gallery(host: &Host) -> Result<Value> {
    run(host, &json!({"action":"list"}), "operator", None).map_err(SbError::invalid_input)
}

pub(crate) fn check_frame_goal(
    host: &Host,
    sub: &str,
    task_id: &str,
    goal_id: &str,
    fps: f64,
) -> Result<()> {
    let tasks = tasks::current(host, sub)?;
    let task = tasks::target(&json!({"task_id":task_id}), &tasks, true)?;
    let goal = task
        .into_iter()
        .flat_map(|task| task["goals"].as_array().into_iter().flatten())
        .find(|goal| goal["kind"] == "frames" && goal["goal_id"] == goal_id)
        .ok_or_else(|| bad("Choose a current frame goal for this subject and task."))?;
    if goal["fps"].as_f64() != Some(fps) {
        return Err(bad("Use the sampling rate saved with the frame goal."));
    }
    Ok(())
}

fn frame_credit(host: &Host, sub: &str, task: &str, goal: &str) -> Result<u64> {
    // The frame writer assigns a goal only to newly credited, distinct subject/hash pairs.
    let rows: Vec<Value> = read_store_rows(
        host.port(),
        "SELECT count() FROM sb_frame WHERE subject_id=string::slice($subject,1)
         AND task_id=string::slice($task,1) AND goal_id=string::slice($goal,1)
         AND sha256 != NONE AND sha256 != NULL GROUP ALL;",
        json!({"subject":format!("~{sub}"),"task":format!("~{task}"),"goal":format!("~{goal}")}),
    )?;
    rows.first().map_or(Ok(0), |row| {
        row["count"].as_u64().ok_or_else(|| {
            SbError::new(
                ErrorCode::StoreRefused,
                "The frame credit count could not be read.",
            )
        })
    })
}

fn goal_credits(
    goals: &[Value],
    requirements: &[Value],
    frame_count: impl Fn(&str) -> Option<u64>,
) -> Value {
    let rows: Vec<_> = goals
        .iter()
        .map(|original| {
            let mut goal = original.clone();
            let same_criterion = |row: &&Value| {
                row["label"] == goal["label"] && row["criterion"] == goal["criterion"]
            };
            let (credited, status, bucket_id) = if goal["kind"] == "frames" {
                let count = goal["goal_id"].as_str().and_then(&frame_count);
                (
                    count,
                    if count.is_some() {
                        "tracked"
                    } else {
                        "unavailable"
                    },
                    None,
                )
            } else {
                let mut matching = requirements.iter().filter(same_criterion);
                let requirement = matching.next();
                if matching.next().is_some()
                    || goals
                        .iter()
                        .filter(|row| row["kind"] == "originals" && same_criterion(row))
                        .count()
                        > 1
                {
                    (None, "ambiguous", None)
                } else if let Some(row) = requirement {
                    let bucket_id = row["bucket_id"].as_str();
                    if row["missing"] == true {
                        (None, "missing_bucket", bucket_id)
                    } else if let Some(credited) = row["credited"].as_u64() {
                        (Some(credited), "tracked", bucket_id)
                    } else {
                        (None, "unavailable", bucket_id)
                    }
                } else {
                    (None, "unbound", None)
                }
            };
            let remaining = credited
                .zip(goal["target"].as_u64())
                .map(|(count, target)| target.saturating_sub(count));
            goal["credited"] = json!(credited);
            goal["remaining"] = json!(remaining);
            goal["credit_status"] = json!(status);
            if let Some(bucket_id) = bucket_id {
                goal["bucket_id"] = json!(bucket_id);
            }
            goal
        })
        .collect();
    json!(rows)
}

fn measured_report(
    host: &Host,
    sub: &str,
    task: Option<&Value>,
    rows: Vec<Value>,
    snapshot: &Value,
) -> Value {
    let mut response = report(sub, task, rows, snapshot);
    if let Some(task) = task {
        let task_id = task["task_id"].as_str().unwrap_or_default();
        let goals = task["goals"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let requirements = response["requirements"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        response["goals"] = goal_credits(goals, requirements, |goal| {
            frame_credit(host, sub, task_id, goal).ok()
        });
    }
    response
}

fn linked_bucket<'a>(snapshot: &'a Value, sub: &str, requirement: &Value) -> Option<&'a Value> {
    snapshot["buckets"].as_array()?.iter().find(|b| {
        b["id"] == requirement["bucket_id"]
            && b["subject_id"] == sub
            && (requirement["task_id"].is_null() || b["task_id"] == requirement["task_id"])
    })
}

fn report(sub: &str, task: Option<&Value>, mut rows: Vec<Value>, snapshot: &Value) -> Value {
    for r in &mut rows {
        let bucket = linked_bucket(snapshot, sub, r);
        if let Some(obj) = r.as_object_mut() {
            obj.remove("baseline");
        }
        r["credited"] = bucket.map_or(json!(0), |b| b["credited"].clone());
        r["missing"] = json!(bucket.is_none());
    }
    let mut response = json!({"subject_id":sub,"revision":rows.len(),"requirements":rows,"next":"resolve-timeline, then dig-report and task-next for the selected event"});
    if let Some(t) = task {
        response["task_id"] = t["task_id"].clone();
        response["task_title"] = t["title"].clone();
        response["task_revision"] = t["revision"].clone();
        response["instructions"] = t["instructions"].clone();
        response["goals"] = t["goals"].clone();
    }
    response
}

fn resume(host: &Host, input: &Value) -> Result<Value> {
    let sub = match input.get("subject_id") {
        Some(_) => field(input, "subject_id")?.to_owned(),
        None => tasks::subject(host, field(input, "task_id")?)?,
    };
    let tasks = tasks::current(host, &sub)?;
    let task = tasks::target(input, &tasks, false)?;
    let rows = history(host, &sub, task)?;
    let snapshot = if rows.is_empty() {
        Value::Null
    } else {
        gallery(host)?
    };
    // Subject-only readers keep their original response even after a brief is linked.
    let named = task.filter(|_| input.get("task_id").is_some());
    let mut response = measured_report(host, &sub, named, rows, &snapshot);
    if named.is_some() {
        handoff::extend(host, &sub, &mut response)?;
    }
    Ok(response)
}

#[tauri::command]
pub(super) async fn sourcebook_job_resume(
    host: tauri::State<'_, Arc<Host>>,
    subject_id: String,
    task_id: Option<String>,
) -> std::result::Result<Value, String> {
    let host = Arc::clone(&host);
    let mut input = json!({"subject_id":subject_id});
    if let Some(task) = task_id {
        input["task_id"] = json!(task);
    }
    tauri::async_runtime::spawn_blocking(move || resume(&host, &input).map_err(|e| e.message))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(super) async fn sourcebook_job_amend(
    host: tauri::State<'_, Arc<Host>>,
    input: Value,
    operation_id: String,
) -> std::result::Result<Value, String> {
    let host = Arc::clone(&host);
    tauri::async_runtime::spawn_blocking(move || {
        field(&input, "subject_id")
            .and_then(|sub| {
                update(
                    &host,
                    "sourcebook.job.amend",
                    sub,
                    &input,
                    "operator",
                    &operation_id,
                )
            })
            .map_err(|e| e.message)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(super) fn dispatch(host: &Host, request: &Value, verified: bool) -> Result<Value> {
    let input = &request["input"];
    if request["command"] == "sourcebook.job.resume" {
        return resume(host, input);
    }
    let sub = field(input, "subject_id")?;
    if request["command"] == "sourcebook.task.list" {
        return tasks::list(host, sub);
    }
    if !verified {
        return Err(SbError::new(
            ErrorCode::NotPermitted,
            "Use a sourcing seat.",
        ));
    }
    let op = field(request, "operation_id")?;
    let actor = field(request, "actor_id")?;
    update(
        host,
        request["command"].as_str().unwrap_or_default(),
        sub,
        input,
        actor,
        op,
    )
}

fn update(
    host: &Host,
    command: &str,
    sub: &str,
    input: &Value,
    actor: &str,
    op: &str,
) -> Result<Value> {
    let id = uuid::Uuid::parse_str(op)
        .map_err(|_| bad("Use an operation UUID."))?
        .simple()
        .to_string();
    let _guard = JOB.try_lock().map_err(|_| {
        SbError::new(
            ErrorCode::Busy,
            "Another agent is updating this job. Refresh after it finishes.",
        )
        .with_retry_after(500)
    })?;
    let tasks = tasks::current(host, sub)?;
    if command == "sourcebook.task.save" {
        let brief = history(host, sub, tasks::adopted(&tasks))?.len();
        return tasks::save(host, input, actor, &id, brief as u64, &tasks);
    }
    let task = tasks::target(input, &tasks, true)?;
    let mut rows = history(host, sub, task)?;
    let snapshot = gallery(host)?;
    let items = snapshot["items"]
        .as_array()
        .ok_or_else(|| bad("Refresh Gallery."))?;
    let originals = host.accepted_originals()?;
    let reviews = originals
        .iter()
        .filter_map(|r| Some((r["book_key"].as_str()?, r["scrape_id"].as_str()?)))
        .collect();
    if command == "sourcebook.job.file" {
        let bucket = field(input, "bucket_id")?;
        let hash = field(input, "scrape_id")?;
        let r = rows
            .iter()
            .find(|r| r["bucket_id"] == bucket)
            .ok_or_else(|| bad("Choose a requirement for this task."))?;
        if linked_bucket(&snapshot, sub, r).is_none() {
            return Err(bad(
                "The linked bucket is missing. Check Gallery before filing.",
            ));
        }
        let item = items
            .iter()
            .find(|i| i["scrape_id"] == hash)
            .ok_or_else(|| bad("Use a saved original."))?;
        if r["baseline"].get(hash).is_some() || !accepted(&reviews, sub, item) {
            return Err(bad("Only newly accepted originals can count."));
        }
        if item["bucket_id"] == bucket {
            return Ok(measured_report(host, sub, task, rows, &snapshot));
        }
        if !item["bucket_id"].is_null() || item["revision"] != 0 {
            return Err(bad("Leave existing filing decisions to Gallery."));
        }
        let mut request = json!({"action":"assign","operation_id":op,"bucket_id":bucket,"items":[{"item_id":item["item_id"],"revision":item["revision"]}]});
        if let Some(task_id) = input.get("task_id") {
            request["task_id"] = task_id.clone();
        }
        let result = run(host, &request, actor, None).map_err(SbError::invalid_input)?;
        return Ok(measured_report(host, sub, task, rows, &result));
    }
    let label = field(input, "label")?;
    let criterion = field(input, "criterion")?;
    let target = positive_target(input)?;
    let rev = input["revision"]
        .as_u64()
        .ok_or_else(|| bad("Send the current revision."))?;
    let r = if let Some(row) = rows.iter().find(|r| r["bucket_id"] == id) {
        if row["actor"] != actor
            || row["criterion"] != criterion
            || row["label"] != label
            || row["target"] != target
            || row["revision"].as_u64().and_then(|n| n.checked_sub(1)) != Some(rev)
        {
            return Err(bad("Operation already used."));
        }
        row.clone()
    } else {
        if rev != rows.len() as u64 {
            return Err(SbError::new(
                ErrorCode::RevConflict,
                "Read job-resume before amending.",
            ));
        }
        let mut baseline = json!({});
        for i in items.iter().filter(|i| accepted(&reviews, sub, i)) {
            baseline[field(i, "scrape_id")?] = json!(true);
        }
        let mut row = json!({"actor":actor,"revision":rev+1,"criterion":criterion,"label":label,"target":target,"bucket_id":id,"baseline":baseline});
        let owner = task.map(|t| field(t, "task_id")).transpose()?;
        if let Some(task_id) = owner {
            row["task_id"] = json!(task_id);
        }
        let params = json!({
            "key":id, "subject":format!("~{sub}"), "owner":owner.map(|id|format!("~{id}")),
            "rev":rev+1, "body":format!("~{row}")
        });
        host.port().with_engine_write_lock(&mut || {
            host.port().commit(
                "CREATE type::record('sb_requirement',$key) SET subject_id=string::slice($subject,1),
                 task_id=IF $owner = NULL { NONE } ELSE { string::slice($owner,1) },
                 revision=$rev,body=string::slice($body,1) RETURN NONE;",
                params.clone(),
            )?;
            Ok(())
        })?;
        rows.push(row.clone());
        row
    };
    let mut request = json!({"action":"create","label":label,"subject_id":sub,"target":target,"criterion":criterion,"operation_id":op});
    if !r["task_id"].is_null() {
        request["task_id"] = r["task_id"].clone();
    }
    let result = apply(host, &request, actor, None, Some(&r)).map_err(SbError::invalid_input)?;
    Ok(measured_report(host, sub, task, rows, &result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0381_task_history_preserves_independent_credits() {
        let task = json!({"task_id":"a","title":"A","adopted":true});
        let rows = vec![
            json!({"bucket_id":"old","baseline":{"private":true}}),
            json!({"bucket_id":"new","task_id":"a","label":"Fansigns"}),
            json!({"bucket_id":"other","task_id":"a","label":"Fansigns"}),
            json!({"bucket_id":"wrong","task_id":"a"}),
            json!({"bucket_id":"missing","task_id":"a"}),
        ];
        let snapshot = json!({"buckets":[
            {"id":"old","subject_id":"s","credited":3},
            {"id":"new","subject_id":"s","task_id":"a","credited":2},
            {"id":"other","subject_id":"s","task_id":"b","credited":1},
            {"id":"wrong","subject_id":"x","task_id":"a","credited":4}
        ]});
        let result = report("s", Some(&task), rows, &snapshot);
        assert_eq!(result["revision"], 5);
        assert_eq!(result["task_id"], "a");
        let reqs = result["requirements"].as_array().unwrap();
        assert!(reqs[0].get("baseline").is_none());
        assert_eq!(reqs[0]["credited"], 3);
        assert_eq!(reqs[1]["credited"], 2);
        assert!(reqs[2..]
            .iter()
            .all(|r| r["missing"] == true && r["credited"] == 0));
    }

    #[test]
    fn wp0387_task_handoff_separates_goals_from_requirement_history() {
        let task = json!({"task_id":"a","title":"A","revision":2,"instructions":"Follow public appearances", "goals":[{"kind":"frames","target":2000000,"fps":4}]});
        let history = vec![json!({"bucket_id":"existing","task_id":"a","label":"Brand originals"})];
        let snapshot =
            json!({"buckets":[{"id":"existing","subject_id":"s","task_id":"a","credited":3}]});
        let response = report("s", Some(&task), history, &snapshot);
        assert_eq!(response["task_revision"], 2);
        assert_eq!(response["revision"], 1);
        assert_eq!(response["instructions"], task["instructions"]);
        assert_eq!(response["goals"], task["goals"]);
        assert_eq!(response["requirements"][0]["credited"], 3);
    }

    #[test]
    fn wp0387_goal_credits_distinguish_real_zero_missing_and_ambiguity() {
        let goals = json!([
            {"kind":"originals","label":"Brand originals","criterion":"Exact criterion","target":20,"additional":true},
            {"kind":"originals","label":"Brand originals","criterion":"Different criterion","target":10},
            {"kind":"originals","label":"Missing bucket","criterion":"Camera","target":10},
            {"kind":"originals","label":"No matches","criterion":"Zone","target":10},
            {"kind":"originals","label":"Duplicate requirement","criterion":"In store twice","target":10},
            {"kind":"frames","goal_id":"active-frame-cohort","target":15},
            {"kind":"frames","goal_id":"other-frame-cohort","target":15}
        ]);
        let requirements = json!([
            {"label":"Brand originals","criterion":"Exact criterion","bucket_id":"brand","credited":3,"missing":false},
            {"label":"Brand originals","criterion":"Different criterion","bucket_id":"originals","credited":0,"missing":false},
            {"label":"Missing bucket","criterion":"Camera","bucket_id":"lost","credited":0,"missing":true},
            {"label":"Duplicate requirement","criterion":"In store twice","bucket_id":"one","credited":1,"missing":false},
            {"label":"Duplicate requirement","criterion":"In store twice","bucket_id":"two","credited":2,"missing":false}
        ]);
        let projected = goal_credits(
            goals.as_array().unwrap(),
            requirements.as_array().unwrap(),
            |id| (id == "active-frame-cohort").then_some(16),
        );
        assert_eq!(projected[0]["credited"], 3);
        assert_eq!(projected[0]["remaining"], 17);
        assert_eq!(projected[0]["bucket_id"], "brand");
        assert_eq!(projected[1]["credited"], 0);
        assert_eq!(projected[1]["credit_status"], "tracked");
        for (index, status) in [
            (2, "missing_bucket"),
            (3, "unbound"),
            (4, "ambiguous"),
            (6, "unavailable"),
        ] {
            assert_eq!(projected[index]["credit_status"], status);
            assert!(projected[index]["credited"].is_null());
            assert!(projected[index]["remaining"].is_null());
        }
        assert_eq!(projected[5]["credited"], 16);
        assert_eq!(projected[5]["remaining"], 0);

        let repeated = vec![goals[0].clone(), goals[0].clone()];
        let projected = goal_credits(&repeated, requirements.as_array().unwrap(), |_| None);
        assert_eq!(projected[0]["credit_status"], "ambiguous");
        assert_eq!(projected[1]["credit_status"], "ambiguous");
    }

    #[test]
    fn wp0381_task_scope_resolves_explicit_and_unadopted() {
        let tasks = [
            json!({"task_id":"a","adopted":false}),
            json!({"task_id":"b","adopted":true}),
        ];
        assert!(tasks::target(&json!({}), &tasks[..1], false)
            .unwrap()
            .is_none());
        assert_eq!(
            tasks::target(&json!({}), &tasks, false).unwrap(),
            Some(&tasks[1])
        );
        assert_eq!(
            tasks::target(&json!({"task_id":"a"}), &tasks, true).unwrap(),
            Some(&tasks[0])
        );
        for invalid in [
            json!({}),
            json!({"task_id":"unknown"}),
            json!({"task_id":"a","legacy":true}),
            json!({"legacy":true}),
        ] {
            assert!(tasks::target(&invalid, &tasks, true).is_err());
        }
    }
}
