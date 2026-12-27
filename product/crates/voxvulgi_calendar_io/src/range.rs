//! Range counts use the event row once regardless of how many subjects share it.
use crate::{
    grid::parse,
    timeline::{scope_ids, summary},
};
use calendar_kit::logic::{Date, Day};
use serde_json::{json, Value};
use voxvulgi_calendar::{reads::timeline_events, rows::EventRow};
use voxvulgi_kernel::{store_ext::read_at, when::Precision, SbError, StorePort};
use voxvulgi_subjects::subject_id_input;

const RANGE: &str = "SELECT event_id, earliest_day, latest_day, precision, when_json, subjects_json
    FROM sb_event WHERE state = 'active' AND earliest_day <= $last AND latest_day >= $first
    ORDER BY earliest_day, latest_day, event_id;";

fn number(day: Day) -> u32 {
    day.year as u32 * 10000 + u32::from(day.month) * 100 + u32::from(day.day)
}

fn date(row: &EventRow) -> Date {
    let civil = |n: u32| Day::new((n / 10000) as i32, (n / 100 % 100) as u8, (n % 100) as u8);
    let (Some(a), Some(b)) = (civil(row.earliest_day), civil(row.latest_day)) else {
        return Date::Unknown;
    };
    match row.precision.as_str() {
        "month" if (a.year, a.month) == (b.year, b.month) => Date::Month(a.year, a.month),
        "year" if a.year == b.year => Date::Year(a.year),
        "date" | "minute" | "second" if a == b => Date::Day(a),
        "date" | "minute" | "second"
            if row.when().is_some_and(|(_, end)| {
                end.is_some_and(|t| {
                    matches!(
                        t.precision,
                        Precision::Date | Precision::Minute | Precision::Second
                    )
                })
            }) =>
        {
            Date::Span(a, b)
        }
        _ => Date::Unknown,
    }
}

pub(crate) fn fill(
    port: &dyn StorePort,
    input: &Value,
    answer: &mut Value,
    now: i64,
) -> Result<(), SbError> {
    let ids = match input["scope"].as_str() {
        Some("subject") => scope_ids(port, &subject_id_input(input, "subject_id")?)?,
        Some("combined" | "unassigned") if input["subject_id"].is_null() => vec![],
        _ => {
            return Err(SbError::invalid_input(
                "Choose a subject, combined or unassigned events.",
            ))
        }
    };
    let limit = input
        .get("limit")
        .unwrap_or(&json!(25))
        .as_u64()
        .filter(|n| (1..=50).contains(n))
        .ok_or_else(|| SbError::invalid_input("Use a limit of 1 to 50."))? as usize;
    let year = input["view"] == "year";
    let focus = parse(answer["focus"].as_str().unwrap_or_default())?;
    let first = Day {
        day: 1,
        month: if year { 1 } else { focus.month },
        ..focus
    };
    let last = if year {
        Day {
            month: 12,
            day: 31,
            ..focus
        }
    } else {
        Day {
            day: focus.days_in_month(),
            ..focus
        }
    };
    let rows = read_at::<Vec<EventRow>>(
        port,
        RANGE,
        json!({"first":number(first),"last":number(last)}),
        0,
    )?;
    let mut events = Vec::new();
    for row in rows {
        let links = row.subject_ids();
        if input["scope"] == "unassigned" && !links.is_empty() {
            continue;
        }
        if !ids.is_empty() && !ids.iter().any(|id| links.contains(id)) {
            continue;
        }
        events.push((date(&row), row.event_id));
    }
    let counted = |date: &Date| {
        matches!(date, Date::Day(_) | Date::Span(_, _))
            || (year && matches!(date, Date::Month(_, _)))
    };
    answer["period_total"] = json!(events.len());
    answer["partial_count"] = json!(events.iter().filter(|(d, _)| !counted(d)).count());
    for cell in answer["cells"].as_array_mut().into_iter().flatten() {
        let count = if let Some(text) = cell["day"].as_str() {
            let start = parse(text)?;
            let end = if year {
                Day {
                    day: start.days_in_month(),
                    ..start
                }
            } else {
                start
            };
            events
                .iter()
                .filter(|(d, _)| counted(d) && d.overlaps(start, end))
                .count()
        } else {
            0
        };
        cell["count"] = json!(count);
    }
    if let (false, Some(selected)) = (year, input["selected"].as_str()) {
        let day = parse(selected)?;
        events.retain(|(d, _)| counted(d) && d.overlaps(day, day));
    }
    answer["total"] = json!(events.len());
    let start = if input["cursor"].is_null() {
        0
    } else {
        events
            .iter()
            .position(|(_, id)| input["cursor"] == id.as_str())
            .ok_or_else(|| SbError::invalid_input("Refresh the calendar before loading more."))?
            + 1
    };
    let keys: Vec<_> = events
        .iter()
        .skip(start)
        .take(limit)
        .map(|(_, id)| id.clone())
        .collect();
    let details = timeline_events(port, &keys)?;
    let mut rows = Vec::new();
    for id in &keys {
        let Some(row) = details.get(id) else { continue };
        let links = row.event.subject_ids();
        let mut item = summary(row, ids.first().is_some_and(|s| !links.contains(s)), now);
        item["subject_ids"] = json!(links);
        rows.push(item);
    }
    answer["rows"] = json!(rows);
    answer["next_cursor"] = json!(keys.last().filter(|_| start + keys.len() < events.len()));
    Ok(())
}
