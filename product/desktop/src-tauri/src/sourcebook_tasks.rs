//! A task revision references its subject. Adoption binds the existing brief without copying it.
use super::{bad, field, history, update, ErrorCode, Host, Result, SbError};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use voxvulgi_sourcebook_host::read_store_rows;

fn conflict(message: &str) -> SbError {
    SbError::new(ErrorCode::RevConflict, message)
}

fn decode(row: &Value) -> Result<Value> {
    serde_json::from_str(row["body"].as_str().unwrap_or_default())
        .map_err(|_| bad("Invalid task revision."))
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
    Ok(latest.into_values().collect())
}

pub(super) fn list(host: &Host, sub: &str) -> Result<Value> {
    let tasks = current(host, sub)?;
    let brief_revision = history(host, sub, adopted(&tasks))?.len();
    Ok(json!({"tasks":tasks, "brief_revision":brief_revision}))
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
    let choose = || bad("Choose a task by task_id or use legacy:true for an unadopted subject brief.");
    let scope = match (input.get("task_id"), input.get("legacy")) {
        (None, None) => Scope::Implicit,
        (None, Some(Value::Bool(true))) => Scope::Unadopted,
        (Some(Value::String(id)), None) => Scope::Task(id),
        _ => return Err(choose()),
    };
    let rows = tasks.iter().map(|t| {
        (t["task_id"].as_str().unwrap_or_default(), t["adopted"] == true)
    });
    resolve(rows, scope, write)
        .map(|index| index.map(|i| &tasks[i]))
        .map_err(|error| match error {
            SelectionError::ChooseTask => choose(),
            SelectionError::UnknownTask => bad("Select a task for this subject."),
        })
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
    let title = field(input, "title")?;
    let rev = input["revision"]
        .as_u64()
        .ok_or_else(|| bad("Send the current task revision."))?;
    let allowed = |key: &str| {
        matches!(key, "action" | "subject_id" | "title" | "revision")
            || matches!(
                (action, key),
                ("adopt", "brief_revision") | ("rename", "task_id")
            )
    };
    if input.as_object().unwrap().keys().any(|k| !allowed(k)) {
        return Err(bad("Check the fields for this task action."));
    }
    let (id, adopted) = match action {
        "create" | "adopt" => {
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
            (operation, action == "adopt")
        }
        "rename" => {
            let id = field(input, "task_id")?;
            let old = tasks
                .iter()
                .find(|t| t["task_id"] == id && t["subject_id"] == sub)
                .ok_or_else(|| bad("Select a task for this subject."))?;
            if old["revision"] != rev {
                return Err(conflict("Refresh the task before renaming it."));
            }
            (id, old["adopted"] == true)
        }
        _ => return Err(bad("Use create, adopt or rename.")),
    };
    Ok(
        json!({"actor":actor,"action":action,"brief_revision":input["brief_revision"],
        "task":{"subject_id":sub,"task_id":id,"title":title,"revision":rev+1,"adopted":adopted}}),
    )
}

fn replay(saved: Value, input: &Value, actor: &str) -> Result<Value> {
    if saved["actor"] != actor || saved["input"] != *input {
        return Err(bad("Operation already used for a different task change."));
    }
    Ok(saved["task"].clone())
}

pub(super) fn save(
    host: &Host,
    sub: &str,
    input: &Value,
    actor: &str,
    operation: &str,
    brief: u64,
) -> Result<Value> {
    let prior: Vec<Value> = read_store_rows(
        host.port(),
        "SELECT body FROM type::record('sb_named_task',string::slice($op,1));",
        json!({"op":format!("~{operation}")}),
    )?;
    if let Some(row) = prior.first() {
        return replay(decode(row)?, input, actor);
    }
    let mut row = revision(input, actor, operation, &current(host, sub)?, brief)?;
    row["input"] = input.clone();
    let task = &row["task"];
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
}
