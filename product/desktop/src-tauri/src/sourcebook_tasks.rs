//! A task revision references its subject. Adoption binds the existing brief without copying it.
use super::{bad, field, history, update, ErrorCode, Host, Result, SbError};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use voxvulgi_sourcebook_host::read_store_rows;

const DEFAULT_INSTRUCTIONS: &str = concat!(
    "Build a rolling timeline of the subject’s public appearances from verifiable predebut activity through today. ",
    "Record evidenced future announcements separately as planned, with their sources and schedule dates. ",
    "Confirm the occurrence and the subject’s participation before marking attendance. ",
    "Keep group activity linked to its own identity and distinguish group-only evidence from individual participation.\n\n",
    "Reuse existing timeline entries, sources and local media. Revisit earlier dates and unresolved leads in relevant ",
    "local languages and international terms. Follow accounts, galleries and pagination, and save what you tried, ",
    "the evidence and the next step. Count only distinct source-native originals that you visually confirmed. ",
    "Keep frame goals separate. When frames are requested, check existing library videos and use the configured NAS first ",
    "before seeking new footage.",
);

fn conflict(message: &str) -> SbError {
    SbError::new(ErrorCode::RevConflict, message)
}

fn decode(row: &Value) -> Result<Value> {
    serde_json::from_str(row["body"].as_str().unwrap_or_default())
        .map_err(|_| bad("Invalid task revision."))
}

fn with_defaults(mut task: Value) -> Value {
    if let Some(fields) = task.as_object_mut() {
        fields
            .entry("instructions")
            .or_insert_with(|| json!(DEFAULT_INSTRUCTIONS));
        fields.entry("goals").or_insert_with(|| json!([]));
    }
    if let Some(task_id) = task["task_id"].as_str().map(str::to_owned) {
        for (index, goal) in task["goals"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if goal["kind"] == "frames" && goal["goal_id"].is_null() {
                goal["goal_id"] = json!(format!("{task_id}-{index}"));
            }
        }
    }
    task
}

pub(super) fn current(host: &Host, sub: &str) -> Result<Vec<Value>> {
    let rows: Vec<Value> = read_store_rows(
        host.port(),
        "SELECT body,revision FROM sb_named_task WHERE subject_id=string::slice($subject,1) ORDER BY revision ASC;",
        json!({"subject":format!("~{sub}")}),
    )?;
    let mut latest = BTreeMap::new();
    for row in rows {
        let task = decode(&row)?["task"].take();
        latest.insert(field(&task, "task_id")?.to_owned(), task);
    }
    Ok(latest.into_values().map(with_defaults).collect())
}

pub(super) fn list(host: &Host, sub: &str) -> Result<Value> {
    let tasks = current(host, sub)?;
    let brief_revision = history(host, sub, adopted(&tasks))?.len();
    Ok(
        json!({"tasks":tasks, "brief_revision":brief_revision, "default_instructions":DEFAULT_INSTRUCTIONS}),
    )
}

pub(super) fn subject(host: &Host, task_id: &str) -> Result<String> {
    let rows: Vec<Value> = read_store_rows(
        host.port(),
        "SELECT subject_id FROM sb_named_task WHERE task_id=string::slice($task,1) LIMIT 1;",
        json!({"task":format!("~{task_id}")}),
    )?;
    let row = rows
        .first()
        .ok_or_else(|| bad("Select an existing task."))?;
    Ok(field(row, "subject_id")?.to_owned())
}

pub(super) fn adopted(tasks: &[Value]) -> Option<&Value> {
    tasks.iter().find(|t| t["adopted"] == true)
}

pub(super) fn target<'a>(
    input: &Value,
    tasks: &'a [Value],
    write: bool,
) -> Result<Option<&'a Value>> {
    use sourcebook_kit::research::requirements::{resolve, Scope, SelectionError};
    let choose =
        || bad("Choose a task by task_id or use legacy:true for an unadopted subject brief.");
    let scope = match (input.get("task_id"), input.get("legacy")) {
        (None, None) => Scope::Implicit,
        (None, Some(Value::Bool(true))) => Scope::Unadopted,
        (Some(Value::String(id)), None) => Scope::Task(id),
        _ => return Err(choose()),
    };
    let rows = tasks.iter().map(|t| {
        (
            t["task_id"].as_str().unwrap_or_default(),
            t["adopted"] == true,
        )
    });
    resolve(rows, scope, write)
        .map(|index| index.map(|i| &tasks[i]))
        .map_err(|error| match error {
            SelectionError::ChooseTask => choose(),
            SelectionError::UnknownTask => bad("Select a task for this subject."),
        })
}

fn instructions(value: &Value) -> Result<Value> {
    let text = value
        .as_str()
        .ok_or_else(|| bad("Enter task instructions."))?;
    if text.trim().is_empty()
        || text.len() > 8192
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
    {
        return Err(bad(
            "Enter nonblank task instructions up to 8192 UTF-8 bytes.",
        ));
    }
    Ok(value.clone())
}

fn goal(input: &Value) -> Result<Value> {
    let label = field(input, "label")?;
    let criterion = field(input, "criterion")?;
    let kind = field(input, "kind")?;
    let target = super::positive_target(input)?;
    if input.as_object().unwrap().keys().any(|k| {
        !matches!(
            k.as_str(),
            "label" | "criterion" | "kind" | "target" | "additional" | "fps" | "goal_id"
        )
    }) {
        return Err(bad("Check the fields for this goal."));
    }
    let additional = input
        .get("additional")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| bad("Use true or false for an additional goal."))
        })
        .transpose()?
        .unwrap_or(false);
    let mut goal = json!({"label":label,"criterion":criterion,"kind":kind,"target":target,"additional":additional});
    match (kind, input.get("fps")) {
        ("originals", None) if input.get("goal_id").is_none() => {}
        ("frames", fps) => {
            let rate = fps
                .map_or(Some(4.0), Value::as_f64)
                .filter(|rate| [0.5, 1.0, 4.0, 5.0].contains(rate))
                .ok_or_else(|| bad("Choose 0.5, 1, 4 or 5 fps for a frame goal."))?;
            goal["fps"] = json!(rate);
        }
        _ => {
            return Err(bad(
                "Choose originals or frames for this goal. Only frame goals have fps and goal_id.",
            ))
        }
    }
    Ok(goal)
}

fn revised_goals(value: &Value, previous: &Value, operation: &str) -> Result<Value> {
    let rows = value
        .as_array()
        .ok_or_else(|| bad("Send an array of task goals."))?;
    let previous = previous.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut supplied_ids = BTreeSet::new();
    let mut goals = Vec::with_capacity(rows.len());
    for (index, input) in rows.iter().enumerate() {
        let mut next = goal(input)?;
        if next["kind"] == "frames" {
            let mut id = format!("{operation}-{index}");
            if input.get("goal_id").is_some() {
                let old_id = field(input, "goal_id")?;
                if !supplied_ids.insert(old_id) {
                    return Err(bad("Use each existing frame goal only once."));
                }
                let old = previous
                    .iter()
                    .find(|row| row["goal_id"] == old_id && row["kind"] == "frames")
                    .ok_or_else(|| bad("Choose a current frame goal for this task."))?;
                if old["fps"] == next["fps"]
                    && old["additional"] == next["additional"]
                    && old["criterion"] == next["criterion"]
                {
                    id = old_id.to_owned();
                }
            }
            next["goal_id"] = json!(id);
        }
        goals.push(next);
    }
    Ok(json!(goals))
}

fn revision(
    input: &Value,
    actor: &str,
    operation: &str,
    tasks: &[Value],
    brief: u64,
) -> Result<Value> {
    let action = field(input, "action")?;
    let sub = field(input, "subject_id")?;
    let rev = input["revision"]
        .as_u64()
        .ok_or_else(|| bad("Send the current task revision."))?;
    let allowed = |key: &str| {
        matches!(key, "action" | "subject_id" | "revision")
            || matches!(
                (action, key),
                ("adopt", "brief_revision")
                    | ("rename" | "edit", "task_id")
                    | ("create" | "start" | "adopt" | "rename", "title")
                    | (
                        "create" | "start" | "adopt" | "edit",
                        "instructions" | "goals"
                    )
            )
    };
    if input.as_object().unwrap().keys().any(|k| !allowed(k)) {
        return Err(bad("Check the fields for this task action."));
    }
    let mut task = match action {
        "create" | "start" | "adopt" => {
            if rev != 0 {
                return Err(conflict("New tasks start at revision zero."));
            }
            if action == "adopt" {
                if tasks.iter().any(|t| t["adopted"] == true) {
                    return Err(conflict("This brief already belongs to a task."));
                }
                if brief == 0 || input["brief_revision"].as_u64() != Some(brief) {
                    return Err(conflict("Read the existing brief before adopting it."));
                }
            }
            with_defaults(
                json!({"subject_id":sub,"task_id":operation,"title":field(input, "title")?,"adopted":action == "adopt"}),
            )
        }
        "rename" | "edit" => {
            let id = field(input, "task_id")?;
            let old = tasks
                .iter()
                .find(|t| t["task_id"] == id && t["subject_id"] == sub)
                .ok_or_else(|| bad("Select a task for this subject."))?;
            if old["revision"] != rev {
                return Err(conflict(if action == "rename" {
                    "Refresh the task before renaming it."
                } else {
                    "Refresh the task before editing it."
                }));
            }
            let mut task = with_defaults(old.clone());
            if action == "rename" {
                task["title"] = json!(field(input, "title")?);
            } else if input.get("instructions").is_none() && input.get("goals").is_none() {
                return Err(bad("Send instructions or goals to edit the task."));
            }
            task
        }
        _ => return Err(bad("Use start, create, adopt, rename or edit.")),
    };
    if let Some(value) = input.get("instructions") {
        task["instructions"] = instructions(value)?;
    }
    if let Some(value) = input.get("goals") {
        task["goals"] = revised_goals(value, &task["goals"], operation)?;
    }
    task["revision"] = json!(rev + 1);
    Ok(
        json!({"actor":actor,"action":action,"brief_revision":input["brief_revision"],
        "task":task}),
    )
}

fn replay(mut saved: Value, input: &Value, actor: &str) -> Result<Value> {
    if saved["actor"] != actor || saved["input"] != *input {
        return Err(bad("Operation already used for a different task change."));
    }
    Ok(with_defaults(saved["task"].take()))
}

fn existing_start<'a>(tasks: &'a [Value], title: &Value) -> Result<Option<&'a Value>> {
    let mut matches = tasks.iter().filter(|task| task["title"] == *title);
    let found = matches.next();
    if matches.next().is_some() {
        return Err(conflict(
            "More than one task has this title. Use task-list and resume by task_id.",
        ));
    }
    Ok(found)
}

pub(super) fn save(
    host: &Host,
    input: &Value,
    actor: &str,
    operation: &str,
    brief: u64,
    tasks: &[Value],
) -> Result<Value> {
    let prior: Vec<Value> = read_store_rows(
        host.port(),
        "SELECT body FROM type::record('sb_named_task',string::slice($op,1)),type::record('sb_task_start',string::slice($op,1));",
        json!({"op":format!("~{operation}")}),
    )?;
    if let Some(row) = prior.first() {
        return replay(decode(row)?, input, actor);
    }
    let mut row = revision(input, actor, operation, tasks, brief)?;
    if row["action"] == "start" {
        if let Some(existing) = existing_start(tasks, &row["task"]["title"])? {
            // A retry after a rename must still return this revision without creating another task.
            let receipt = json!({"actor":actor,"input":input,"task":existing});
            host.port().with_engine_write_lock(&mut || {
                host.port().commit("CREATE type::record('sb_task_start',string::slice($op,1)) SET body=string::slice($body,1) RETURN NONE;",
                    json!({"op":format!("~{operation}"),"body":format!("~{receipt}")}))?;
                Ok(())
            })?;
            return Ok(existing.clone());
        }
    }
    row["input"] = input.clone();
    let task = &row["task"];
    let sub = field(task, "subject_id")?;
    // Only the adopting revision reserves the subject's one legacy brief.
    let key = if row["action"] == "adopt" {
        format!("subject:{sub}")
    } else {
        format!("op:{operation}")
    };
    let params = json!({"op":format!("~{operation}"),"subject":format!("~{sub}"),"binding":format!("~{key}"),
        "task":format!("~{}",field(task,"task_id")?), "rev":task["revision"],"body":format!("~{row}")});
    host.port().with_engine_write_lock(&mut || {
        host.port().commit("CREATE type::record('sb_named_task',string::slice($op,1)) SET subject_id=string::slice($subject,1),task_id=string::slice($task,1),binding_key=string::slice($binding,1),revision=$rev,body=string::slice($body,1) RETURN NONE;",params.clone())?;
        Ok(())
    })?;
    Ok(task.clone())
}

#[tauri::command]
pub(crate) async fn sourcebook_task_list(
    host: tauri::State<'_, Arc<Host>>,
    subject_id: String,
) -> std::result::Result<Value, String> {
    let host = Arc::clone(&host);
    tauri::async_runtime::spawn_blocking(move || list(&host, &subject_id).map_err(|e| e.message))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn sourcebook_task_save(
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
                    "sourcebook.task.save",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0380_titles_are_not_identity_and_writes_need_exact_targets() {
        let create = json!({"subject_id":"brand","action":"create","revision":0,"title":"한글 🎥"});
        let first = revision(&create, "a", "first", &[], 0).unwrap();
        let second = revision(&create, "a", "second", &[], 0).unwrap();
        let tasks = [first["task"].clone(), second["task"].clone()];
        assert_eq!(tasks[0]["title"], "한글 🎥");
        assert_ne!(tasks[0]["task_id"], tasks[1]["task_id"]);
        assert!(target(&json!({}), &tasks, true).is_err());
        assert!(target(&json!({"legacy":true}), &tasks, true).is_ok());
        assert!(target(&json!({"task_id":"first"}), &tasks, true).is_ok());
        let mut rename = json!({"action":"rename","subject_id":"brand","task_id":"second","revision":1,"title":"2"});
        let saved = revision(&rename, "a", "op", &tasks, 0).unwrap();
        assert_eq!(saved["task"]["task_id"], "second");
        assert_eq!(saved["task"]["revision"], 2);
        assert!(revision(&rename, "a", "op2", &[saved["task"].clone()], 0).is_err());
        rename["subject_id"] = json!("other");
        assert!(revision(&rename, "a", "op3", &tasks, 0).is_err());
        rename["subject_id"] = json!("brand");
        rename["title"] = json!("  ");
        assert!(revision(&rename, "a", "op4", &tasks, 0).is_err());
    }

    #[test]
    fn wp0380_one_legacy_binding_and_immutable_replay() {
        let input = json!({"subject_id":"sub","title":"A","action":"adopt","revision":0,"brief_revision":2});
        assert!(revision(&input, "a", "id", &[], 1).is_err());
        let mut saved = revision(&input, "a", "id", &[], 2).unwrap();
        saved["input"] = input.clone();
        let tasks = [saved["task"].clone()];
        assert!(revision(&input, "a", "other", &tasks, 2).is_err());
        assert!(target(&json!({"task_id":"id"}), &tasks, true).is_ok());
        assert!(target(&json!({"legacy":true}), &tasks, true).is_err());
        assert_eq!(replay(saved.clone(), &input, "a").unwrap(), tasks[0]);
        assert!(replay(saved.clone(), &input, "b").is_err());
        let mut changed = input;
        changed["title"] = json!("B");
        assert!(replay(saved, &changed, "a").is_err());
    }

    #[test]
    fn wp0387_task_settings_are_revisioned_and_goals_start_empty() {
        let legacy = json!({"task_id":"existing","subject_id":"sub","title":"Public appearances","revision":1,"adopted":true});
        assert_eq!(
            with_defaults(legacy.clone())["instructions"],
            DEFAULT_INSTRUCTIONS
        );
        assert_eq!(with_defaults(legacy.clone())["goals"], json!([]));

        let instructions = "한글\nPreserve the calendar’s announced events.";
        let edit = json!({"action":"edit","subject_id":"sub","task_id":"existing","revision":1,
        "instructions":instructions,"goals":[
            {"label":"Originals","criterion":"Distinct visually checked originals","kind":"originals","target":500000},
            {"label":"Brands","criterion":"Additional brand photographs","kind":"originals","target":20000,"additional":true},
            {"label":"Frames","criterion":"Additional frames from existing NAS videos","kind":"frames","target":2000000,"additional":true}
        ]});
        let mut saved = revision(&edit, "seat-a", "edit-op", &[legacy], 0).unwrap();
        saved["input"] = edit.clone();
        let task = replay(saved.clone(), &edit, "seat-a").unwrap();
        assert_eq!(task["revision"], 2);
        assert_eq!(task["adopted"], true);
        assert_eq!(task["instructions"], instructions);
        assert_eq!(task["goals"][0]["additional"], false);
        assert_eq!(task["goals"][1]["additional"], true);
        assert_eq!(task["goals"][2]["fps"].as_f64(), Some(4.0));
        assert!(revision(&edit, "seat-a", "stale-op", std::slice::from_ref(&task), 0).is_err());
        assert!(replay(saved, &edit, "seat-b").is_err());

        let rename = json!({"action":"rename","subject_id":"sub","task_id":"existing","revision":2,"title":"Updated title"});
        let renamed = revision(
            &rename,
            "seat-a",
            "rename-op",
            std::slice::from_ref(&task),
            0,
        )
        .unwrap();
        assert_eq!(renamed["task"]["goals"], task["goals"]);
        assert_eq!(renamed["task"]["instructions"], instructions);

        let clear = json!({"action":"edit","subject_id":"sub","task_id":"existing","revision":3,"goals":[]});
        let cleared =
            revision(&clear, "seat-a", "clear-op", &[renamed["task"].clone()], 0).unwrap();
        assert_eq!(cleared["task"]["goals"], json!([]));
        assert_eq!(cleared["task"]["instructions"], instructions);
    }

    #[test]
    fn wp0387_task_start_matches_exact_title_and_refuses_ambiguity() {
        let started = json!({"action":"start","subject_id":"sub","title":"  Public appearances  ","revision":0});
        let task = revision(&started, "seat-a", "first", &[], 0).unwrap()["task"].clone();
        assert_eq!(task["title"], "Public appearances");
        assert_eq!(task["goals"], json!([]));
        assert!(
            existing_start(std::slice::from_ref(&task), &json!("Public Appearances"))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            existing_start(std::slice::from_ref(&task), &task["title"]).unwrap(),
            Some(&task)
        );

        let second = revision(&started, "seat-b", "second", &[], 0).unwrap()["task"].clone();
        assert!(existing_start(&[task.clone(), second], &task["title"]).is_err());
    }

    #[test]
    fn wp0387_task_goal_validation_keeps_frame_options_separate() {
        let valid = json!({"label":"Sampled frames","criterion":"Local videos","target":1,"kind":"frames","fps":0.5});
        assert_eq!(goal(&valid).unwrap()["fps"].as_f64(), Some(0.5));
        for (field, invalid) in [
            ("kind", json!("originals")),
            ("target", json!(0)),
            ("fps", json!(3)),
            ("additional", Value::Null),
        ] {
            let mut input = valid.clone();
            input[field] = invalid;
            assert!(goal(&input).is_err(), "{field}");
        }
        for invalid in [json!("  "), json!("a\u{0000}b"), json!("한".repeat(2731))] {
            assert!(instructions(&invalid).is_err());
        }
    }

    #[test]
    fn wp0387_frame_goal_identity_tracks_the_credit_cohort() {
        let task = with_defaults(json!({"task_id":"existing","goals":[
            {"label":"Frames","criterion":"Older local videos","target":15,"kind":"frames","additional":true,"fps":4.0}
        ]}));
        let mut frame = task["goals"][0].clone();
        assert_eq!(frame["goal_id"], "existing-0");
        frame["label"] = json!("Video stills");
        frame["target"] = json!(28);
        let reordered = json!([
            {"label":"Originals","criterion":"Photos","target":50,"kind":"originals"},
            frame
        ]);
        let saved = revised_goals(&reordered, &task["goals"], "edit").unwrap();
        assert_eq!(saved[1]["goal_id"], "existing-0");

        for (field, value) in [
            ("fps", json!(5.0)),
            ("criterion", json!("New campaigns")),
            ("additional", json!(false)),
        ] {
            let mut changed = reordered.clone();
            changed[1][field] = value;
            assert_eq!(
                revised_goals(&changed, &saved, "followup").unwrap()[1]["goal_id"],
                "followup-1"
            );
        }
        assert!(revised_goals(&reordered, &json!([]), "another-task").is_err());
        assert!(revised_goals(&json!([saved[1], saved[1]]), &saved, "repeat").is_err());
    }
}
