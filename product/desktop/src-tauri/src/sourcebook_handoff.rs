//! A task resume includes the first pages of the existing subject-wide reads.
use super::{Host, Result};
use serde_json::{json, Value};
use voxvulgi_sourcebook_host::{CancelFlag, CommandRequest, Surface};

pub(super) fn extend(host: &Host, sub: &str, response: &mut Value) -> Result<()> {
    for (field, command) in [
        ("timeline", "sourcebook.calendar.resolve"),
        ("sources", "sourcebook.sources.list"),
    ] {
        response[field] = host.dispatch(CommandRequest {
            command: command.into(),
            input: json!({"subject_id":sub,"limit":25}),
            operation_id: None,
            actor: "sourcebook.handoff".into(),
            actor_verified: false,
            surface: Surface::Bridge,
            cancel: CancelFlag::new(),
        })?;
    }
    for row in response["requirements"].as_array_mut().into_iter().flatten() {
        row["remaining"] = match (row["target"].as_u64(), row["credited"].as_u64()) {
            (Some(goal), Some(count)) if row["missing"] == false => json!(goal.saturating_sub(count)),
            _ => Value::Null,
        };
    }
    response["next"] = json!("Check each missing bucket and remaining target. Continue timeline and sources with their separate next_cursor values. Use dig-report and task-next for a chosen date, including previous dates.");
    Ok(())
}
