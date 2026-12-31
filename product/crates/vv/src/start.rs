//! One commissioned research task, using the same seat and writes as the individual commands.
use super::{bad, call, parse, Failure};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) const GUIDE: &str = "For a commissioned person search run vv sourcebook start --person NAME [--group GROUP] first. Use the returned task_id and brief. Research public predebut through today and separately source announced future appearances. Follow original accounts, galleries and archives across languages. Record actual searches and unresolved leads, inspect images visually and hand off gaps. See vv sourcebook help.";

fn resolve(rows: &[Value], key: &str, kind: &str) -> Result<Option<String>, Failure> {
    let mut hits = rows.iter().filter(|row| row["key"] == key);
    let row = hits
        .next()
        .ok_or_else(|| bad("Incomplete subject lookup. Look up each name separately."))?;
    if hits.next().is_some() {
        return Err(bad(format!(
            "Ambiguous {kind}. Use lookup subject and supply the correct subject ID."
        )));
    }
    if row["known"] == false && voxvulgi_kernel::SaveId::try_from(key).is_err() {
        return Ok(None);
    }
    if row["kind"] != kind || row["active"] != true {
        return Err(bad(format!("Check the {kind} name or ID against lookup subject. Only active matching subjects can be used.")));
    }
    row["subject_id"]
        .as_str()
        .map(|id| Some(id.to_owned()))
        .ok_or_else(|| bad("Missing subject ID."))
}

pub(super) fn run(args: &[String]) -> Result<String, Failure> {
    let (words, flags) = parse(
        args,
        &["--person", "--group", "--title", "--root", "--seat"],
    )?;
    let get = |key| flags.get(key).map(|s| s.trim());
    let person = get("--person").unwrap_or("");
    let group = get("--group");
    let title = get("--title").unwrap_or("Public appearances and posts");
    if !words.is_empty()
        || group == Some(person)
        || [Some(person), group, Some(title)]
            .into_iter()
            .flatten()
            .any(|v| v.is_empty() || v.len() > 200 || v.chars().any(char::is_control))
    {
        return Err(bad(
            "Use start --person NAME [--group GROUP] [--title TASK] with distinct names or IDs.",
        ));
    }
    // Keep requests within the seat's two calls per second. A refused write is never retried here.
    let mut previous: Option<Instant> = None;
    let mut send = |command: &str, input: Value| -> Result<Value, Failure> {
        if let Some(last) = previous {
            std::thread::sleep(Duration::from_millis(525).saturating_sub(last.elapsed()));
        }
        previous = Some(Instant::now());
        Ok(call(&flags, command, &input)?.0)
    };
    let keys: Vec<_> = std::iter::once(person).chain(group).collect();
    let lookup = send("sourcebook.lookup", json!({"kind":"subject", "keys":keys}))?;
    if !lookup["next_cursor"].is_null() {
        return Err(bad(
            "Multiple matches. Resolve names with lookup subject and supply IDs.",
        ));
    }
    let rows = lookup["rows"]
        .as_array()
        .ok_or_else(|| bad("Subject lookup unavailable."))?;
    let person_id = resolve(rows, person, "person")?;
    let group_id = group
        .map(|g| resolve(rows, g, "group"))
        .transpose()?
        .flatten();
    let mut ensure = |id: Option<String>, name: &str, kind: &str| -> Result<String, Failure> {
        if let Some(id) = id {
            return Ok(id);
        }
        let subject = send(
            "sourcebook.subject.define",
            json!({"kind":kind,"names":[{"name":name}]}),
        )?;
        subject["subject_id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| {
                bad("Possible duplicate. Inspect lookup subject and use the matching ID.")
            })
    };
    let subject = ensure(person_id, person, "person")?;
    if let Some(group) = group {
        let group = ensure(group_id, group, "group")?;
        send(
            "sourcebook.member.set",
            json!({"person_id":subject,"group_id":group,"linked":true}),
        )?;
    }
    let task = send(
        "sourcebook.task.save",
        json!({"subject_id":subject,"action":"start","title":title,"revision":0}),
    )?;
    let id = task["task_id"]
        .as_str()
        .ok_or_else(|| bad("Check task-list before continuing."))?;
    let brief = send(
        "sourcebook.job.resume",
        json!({"subject_id":subject,"task_id":id}),
    )?;
    Ok(brief.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wp0387_ambiguous_retired_or_wrong_kind_never_creates() {
        let row = json!({"key":"A","known":true,"active":true,"kind":"person","subject_id":"one"});
        assert!(resolve(&[row.clone(), row.clone()], "A", "person").is_err());
        assert!(resolve(&[row.clone()], "A", "group").is_err());
        assert_eq!(
            resolve(&[row], "A", "person").unwrap().as_deref(),
            Some("one")
        );
        assert!(resolve(
            &[json!({"key":"A","known":true,"active":false,"kind":"person"})],
            "A",
            "person"
        )
        .is_err());
        assert!(resolve(&[json!({"key":"A","known":false})], "A", "person")
            .unwrap()
            .is_none());
    }
}
