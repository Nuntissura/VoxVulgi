//! A task resume includes existing group links and the first pages of subject-wide reads.
use super::{Host, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use voxvulgi_sourcebook_host::{
    add_days, calendar_default_offset, day_of, days_between, now_ms, CancelFlag, CommandRequest,
    Surface,
};

pub(super) fn extend(host: &Host, sub: &str, response: &mut Value) -> Result<()> {
    response["groups"] = json!(host.linked_group_context(sub)?);
    let read = |command: &str, input| {
        host.dispatch(CommandRequest {
            command: command.into(),
            input,
            operation_id: None,
            actor: "sourcebook.handoff".into(),
            actor_verified: false,
            surface: Surface::Bridge,
            cancel: CancelFlag::new(),
        })
    };
    let first = read(
        "sourcebook.calendar.resolve",
        json!({"subject_id":sub,"limit":25}),
    )?;
    let today = day_of(now_ms(), calendar_default_offset());
    let start_cursor = first["next_cursor"]
        .is_string()
        .then(|| format!("{:08}:{}", add_days(today, -1), "f".repeat(64)));
    let recent = start_cursor.as_ref().map(|cursor| {
        read(
            "sourcebook.calendar.resolve",
            json!({"subject_id":sub,"limit":25,"cursor":cursor}),
        )
    });
    let current = match recent.as_ref() {
        None => Some(&first),
        Some(Ok(page)) => Some(page),
        Some(Err(_)) => None,
    };
    response["timeline_summary"] = timeline_summary(&first, current, today);
    response["timeline_summary"]["current_page"]["start_cursor"] = json!(start_cursor);
    if let Some(Err(error)) = recent {
        response["timeline_summary"]["current_window_error"] = json!(error.message);
    }
    response["timeline"] = first;
    response["sources"] = read(
        "sourcebook.sources.list",
        json!({"subject_id":sub,"limit":25}),
    )?;
    for row in response["requirements"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        row["remaining"] = match (row["target"].as_u64(), row["credited"].as_u64()) {
            (Some(goal), Some(count)) if row["missing"] == false => {
                json!(goal.saturating_sub(count))
            }
            _ => Value::Null,
        };
    }
    response["research_guide"] = json!({
        "branch_save": "Keep the exact query, site_key, market, locale, alias, criterion and next_action. Record a search outside VoxVulgi with attempt (results, no_results, blocked or unsupported), provider and evidence. An external report documents the agent’s attempt. VoxVulgi visits have their own records.",
        "review_gap": "An independent reviewer can record attempt: review_gap with provider, evidence and next_action for the same task and lead.",
        "dig_report": "Read dig-report separately for the selected event or undated scope to see visits, evidence, revision and continuation before writing again.",
        "goal_credit": "For a commissioned originals goal, use job-amend with its exact label and criterion to establish a requirement. An unbound or ambiguous goal has no verified count. For commissioned frame sampling, pass its task_id and goal_id with the goal’s sampling rate."
    });
    response["next"] = json!("Read the task instructions and goals. Check each requirement for missing buckets and remaining credit. Continue timeline and sources with their separate next_cursor values. Use dig-report and task-next for a chosen date, including previous dates.");
    Ok(())
}

fn iso_day(day: u32) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        day / 10_000,
        day / 100 % 100,
        day % 100
    )
}

fn exact_day(row: &Value) -> Option<u32> {
    // Calendar already validates civil_day and leaves imprecise dates empty.
    row["civil_day"].as_str()?.replace('-', "").parse().ok()
}

fn event_reference(row: &Value) -> Value {
    json!({"event_id":row["event_id"],"name":row["name"],"kind":row["kind"],"civil_day":row["civil_day"],
        "time_text":row["time_text"],"zone":row["zone"],"timeline_state":row["timeline_state"],"group_only":row["group_only"],
        "evidence_url":row["evidence_url"],"published_on":row["published_on"]})
}

fn timeline_summary(first: &Value, current: Option<&Value>, today: u32) -> Value {
    let first_rows = first["rows"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let historical_days: Vec<_> = first_rows
        .iter()
        .filter_map(exact_day)
        .filter(|day| *day < today)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let gaps: Vec<_> = historical_days.windows(2).filter(|pair| days_between(pair[0], pair[1]) > 1)
        .map(|pair| json!({"from":iso_day(add_days(pair[0], 1)),"through":iso_day(add_days(pair[1], -1))})).collect();
    let predebut = first_rows.iter().find(|row| {
        row["event_id"].is_string()
            && row["evidence_url"].is_string()
            && row["group_only"] == false
            && matches!(
                row["timeline_state"].as_str(),
                Some("verified" | "confirmed")
            )
            && row["career_phase"].as_str().is_some_and(|phase| {
                matches!(
                    phase.trim().to_ascii_lowercase().as_str(),
                    "predebut" | "pre-debut" | "pre_debut" | "pre debut"
                )
            })
    });
    let near_rows = current.unwrap_or(first)["rows"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let today_entries: Vec<_> = near_rows
        .iter()
        .filter(|row| exact_day(row) == Some(today))
        .map(event_reference)
        .collect();
    let mut announced = near_rows
        .iter()
        .filter_map(|row| {
            let day = exact_day(row)?;
            (day > today
                && row["timeline_state"] == "planned"
                && row["evidence_url"].is_string()
                && row["event_id"].is_string()
                && !matches!(
                    row["kind"].as_str(),
                    Some("social_post" | "release" | "video" | "pictures" | "lead")
                ))
            .then_some((day, row))
        })
        .peekable();
    let next_day = announced.peek().map(|(day, _)| *day);
    let next_announced: Vec<_> = announced
        .take_while(|(day, _)| Some(*day) == next_day)
        .map(|(_, row)| event_reference(row))
        .collect();
    json!({
        "today":iso_day(today), "date_basis":"Asia/Seoul",
        "history_page":{"first_date":historical_days.first().copied().map(iso_day),
            "last_date":historical_days.last().copied().map(iso_day), "next_cursor":first["next_cursor"],
            "gaps_between_exact_dates":gaps,
            "undated_or_imprecise":first_rows.iter().filter(|row| exact_day(row).is_none()).count(),
            "missing_evidence_url":first_rows.iter().filter(|row| row["event_id"].is_string() && row["evidence_url"].is_null()).count()},
        "predebut":{"status":if predebut.is_some() { "evidence_found" } else { "still_to_check" },
            "evidence":predebut.map(event_reference)},
        "current_page":{"available":current.is_some(), "next_cursor":current.and_then(|page| page["next_cursor"].as_str())},
        "today_entries":today_entries, "next_announced_appearances":next_announced,
        "scope":"Each window summarizes the rows it loaded. Use current_page.start_cursor with resolve-timeline to inspect the full current page. Gaps between exact dates, missing evidence links and empty results leave coverage uncertain. A future announcement or group entry does not establish individual attendance."
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0388_resume_discloses_paged_gaps_and_keeps_announcements_separate() {
        let first = json!({"next_cursor":"historical-page-2","rows":[
            {"event_id":"early-group","civil_day":"2024-02-28","career_phase":"pre-debut", "timeline_state":"verified","group_only":true,"evidence_url":"https://example.org/group"},
            {"event_id":"later","civil_day":"2024-03-02"},
            {"event_id":null,"civil_day":null}
        ]});
        let current = json!({"next_cursor":"current-page-2","rows":[
            {"event_id":"today","civil_day":"2024-03-05","timeline_state":"confirmed"},
            {"event_id":"unclear","civil_day":"2024-03-06","timeline_state":"planned"},
            {"event_id":"post","civil_day":"2024-03-07","timeline_state":"planned","kind":"social_post","evidence_url":"https://example.org/post"},
            {"event_id":"next-group","civil_day":"2024-03-08","timeline_state":"planned","group_only":true,"evidence_url":"https://example.org/next"},
            {"event_id":"after","civil_day":"2024-03-09","timeline_state":"planned","evidence_url":"https://example.org/after"}
        ]});
        let result = timeline_summary(&first, Some(&current), 20240305);
        assert_eq!(
            result["history_page"]["gaps_between_exact_dates"],
            json!([
                {"from":"2024-02-29","through":"2024-03-01"}
            ])
        );
        assert_eq!(result["history_page"]["missing_evidence_url"], 1);
        assert_eq!(result["history_page"]["undated_or_imprecise"], 1);
        assert_eq!(result["history_page"]["next_cursor"], "historical-page-2");
        assert_eq!(result["current_page"]["next_cursor"], "current-page-2");
        assert_eq!(result["predebut"]["status"], "still_to_check");
        assert_eq!(result["today_entries"][0]["event_id"], "today");
        assert_eq!(
            result["next_announced_appearances"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            result["next_announced_appearances"][0]["event_id"],
            "next-group"
        );
        assert_eq!(result["next_announced_appearances"][0]["group_only"], true);

        let mut direct = first;
        direct["rows"][0]["group_only"] = json!(false);
        let unavailable = timeline_summary(&direct, None, 20240305);
        assert_eq!(unavailable["predebut"]["status"], "evidence_found");
        assert_eq!(unavailable["current_page"]["available"], false);
        assert_eq!(unavailable["next_announced_appearances"], json!([]));
    }
}
