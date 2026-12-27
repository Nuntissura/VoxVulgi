//! Picture filing uses the same book and placement plans as the desktop. Both journal entries
//! and the book's attribution belong to one conditional save.

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Value};
use voxvulgi_annotations::{check_chunk_bytes, ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_calendar::plans::{new_placement, plan_placements, PlacementWant, CALENDAR_COMMIT_SQL};
use voxvulgi_calendar::rows::{event_rows, placement_key, placement_rows, EventRow};
use voxvulgi_kernel::{now_ms, store_ext::read_last, text::{opt_text, text}, CancelFlag, ErrorCode, SbError, StorePort};
use voxvulgi_subjects::{plan::plan_book, reads, sync::save_context, BookDates, SyncHost};

pub const SCHEMA: &[&str] = &[
    "DEFINE INDEX IF NOT EXISTS idx_sb_book_added_day ON sb_book_item FIELDS added_by, added_day, added_verified;",
];

fn required<'a>(row: &'a Value, key: &str) -> Result<&'a str, SbError> {
    row[key].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| SbError::invalid_input(format!("Missing {key}.")))
}

fn day_of(input: &Value) -> Result<String, SbError> {
    let day = input["day"].as_str().map(str::to_owned).unwrap_or_else(|| input["day"].to_string());
    if day.len() != 8 || !day.parse::<u32>().is_ok_and(voxvulgi_kernel::when::is_real_day) {
        return Err(SbError::invalid_input("Send day as YYYYMMDD."));
    }
    Ok(day)
}

pub(super) fn placeable_event(port: &dyn StorePort, event: &str, now: i64) -> Result<EventRow, SbError> {
    let event = event_rows(port, &[event.to_owned()])?.pop().filter(|e| e.is_active())
        .ok_or_else(|| SbError::invalid_input("This event is missing or inactive. Reload the calendar."))?;
    if !event.can_confirm_placement(now) {
        return Err(SbError::invalid_input("Choose a confirmed event that has already occurred, or save the picture without an event."));
    }
    Ok(event)
}

fn place(port: &dyn StorePort, event: &str, identity: &ItemIdentity, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let event = placeable_event(port, event, now_ms())?;
    let key = placement_key(&event.event_id, &identity.item_id);
    if let Some(row) = placement_rows(port, &[key])?.pop() {
        if !row.is_placed() {
            return Err(SbError::new(ErrorCode::RevConflict, "This placement was rejected or withdrawn. Check the calendar."));
        }
        return Ok(PlanOutcome::NothingToDo(Value::Null));
    }
    let how = if ctx.actor == "operator" && ctx.actor_verified { "operator" } else { "agent" };
    let row = new_placement(&event.event_id, &identity.item_id, "confirmed", how, event.earliest_day);
    let plan = plan_placements(port, &[PlacementWant { row, identity: identity.clone() }], ctx)?;
    // A concurrent decision between our two reads must survive, even when it is a rejection.
    if matches!(&plan, PlanOutcome::Planned(p) if p.expected.iter().any(|(_, rev)| *rev != 0)) {
        return Err(SbError::new(ErrorCode::RevConflict, "The placement changed. Reload the calendar."));
    }
    Ok(plan)
}

fn combine(book: PlanOutcome, event: PlanOutcome) -> Result<PlanOutcome, SbError> {
    let PlanOutcome::Planned(mut book) = book else { return Ok(event) };
    if let PlanOutcome::Planned(event) = event {
        // The calendar's conditional commit accepts the same guarded rows with explicit tables.
        let rows = book.params["rows"].as_array_mut().expect("book plan rows");
        for row in rows.iter_mut() { row["table"] = json!("sb_book_item"); }
        rows.extend(event.params["rows"].as_array().expect("placement plan rows").iter().cloned());
        book.entries.extend(event.entries);
        check_chunk_bytes(&book.entries)?;
        book.expected.extend(event.expected);
        book.commit_sql = CALENDAR_COMMIT_SQL;
    }
    Ok(PlanOutcome::Planned(book))
}

pub fn file(port: &dyn StorePort, host: &dyn SyncHost, run: &Value, item: &Value) -> Result<(), SbError> {
    let subject_id = required(run, "subject_id")?;
    let item_id = required(item, "item_id")?.to_owned();
    let day = day_of(run)?;
    let ctx = save_context(host, now_ms());
    if run["actor"] != ctx.actor || run["verified"] != ctx.actor_verified {
        return Err(SbError::new(ErrorCode::NotPermitted, "The caller does not match the picture run."));
    }
    let ids = std::slice::from_ref(&item_id);
    host.save("sourcebook.pictures.get", 1, &CancelFlag::new(), &mut || {
        let subject = reads::subject_row(port, subject_id)?.filter(|s| s.is_active())
            .ok_or_else(|| SbError::invalid_input("This subject is missing or inactive. Reload the subjects."))?;
        let identity = host.identities(ids)?.pop().ok_or_else(|| SbError::new(ErrorCode::NotFound, "The picture is missing from the library."))?;
        let current = reads::book_rows(port, subject_id, ids)?.pop().flatten();
        let mut book = PlanOutcome::NothingToDo(Value::Null);
        if !current.as_ref().is_some_and(|row| row.in_book) {
            let dates = current.as_ref().map(|r| r.dates()).unwrap_or(BookDates { upload_at_ms: None, item_created_at_ms: identity.created_at_ms });
            let mut basis = current.as_ref().map(|r| r.basis.clone()).unwrap_or_default();
            basis.added = true;
            book = plan_book(&[(identity.clone(), current, Some(basis), None, dates)], &subject, &ctx)?;
            if let PlanOutcome::Planned(plan) = &mut book {
                let row = &mut plan.params["rows"][0];
                row["fields"]["added_verified"] = json!(ctx.actor_verified);
                row["fields"]["added_day"] = json!(day);
                row["fields"]["added_save"] = json!(ctx.save_id);
                row["fields"]["added_run"] = run["run_id"].clone();
                row["text"]["added_by"] = text(&ctx.actor);
                for key in ["page_link", "picture_link", "source_id", "source_url"] {
                    row["text"][key] = opt_text(item[key].as_str());
                }
            }
        }
        let event = match run["event_id"].as_str() {
            Some(id) => place(port, id, &identity, &ctx)?,
            None => PlanOutcome::NothingToDo(Value::Null),
        };
        combine(book, event)
    })?;
    Ok(())
}

const DAY_ADDS: &str = "SELECT subject_id, item_id, added_save FROM sb_book_item WHERE added_by = string::slice($seat, 1) AND added_day = $day AND added_verified = true AND basis.added = true;";

/// Remove just the explicit additions still owned by this seat. The field save guards
/// against removing a later operator add, even when the item and subject are unchanged.
pub fn reject(port: &dyn StorePort, host: &dyn SyncHost, input: &Value) -> Result<Value, SbError> {
    if host.actor() != ("operator".to_owned(), true) {
        return Err(SbError::new(ErrorCode::NotPermitted, "Only the operator can remove a seat's day."));
    }
    let seat = voxvulgi_budget::Caller::of(required(input, "seat")?, true, false)?.added_by;
    let day = day_of(input)?;
    let rows: Vec<Value> = read_last(port, DAY_ADDS, json!({"seat": text(&seat), "day": day}))?;
    let mut subjects = BTreeMap::<String, Vec<(String, String)>>::new();
    for row in rows {
        subjects.entry(required(&row, "subject_id")?.into()).or_default()
            .push((required(&row, "item_id")?.into(), required(&row, "added_save")?.into()));
    }
    let (mut removed, mut kept, mut skipped) = (0, 0, 0);
    for (subject_id, adds) in subjects {
        for chunk in adds.chunks(voxvulgi_subjects::schema::CHUNK_ITEMS) {
            let ids: Vec<_> = chunk.iter().map(|(id, _)| id.clone()).collect();
            let ctx = save_context(host, now_ms());
            let mut changed = (0, 0);
            let saved = host.save("sourcebook.seat_day.reject", ids.len(), &CancelFlag::new(), &mut || {
                let Some(subject) = reads::subject_row(port, &subject_id)?.filter(|s| s.is_active()) else {
                    return Ok(PlanOutcome::NothingToDo(Value::Null));
                };
                let mut identities: HashMap<_, _> = host.identities(&ids)?.into_iter().map(|i| (i.item_id.clone(), i)).collect();
                let mut items = Vec::new();
                let mut still = 0;
                for ((id, save), current) in chunk.iter().zip(reads::book_rows(port, &subject_id, &ids)?) {
                    let (Some(row), Some(identity)) = (current, identities.remove(id)) else { continue };
                    if !row.basis.added || row.field_save.get("book_basis") != Some(save) { continue; }
                    let mut basis = row.basis.clone();
                    basis.added = false;
                    if basis.in_book() { still += 1; }
                    let dates = row.dates();
                    items.push((identity, Some(row), Some(basis), None, dates));
                }
                if items.is_empty() { return Ok(PlanOutcome::NothingToDo(Value::Null)); }
                changed = (items.len(), still);
                plan_book(&items, &subject, &ctx)
            })?;
            if saved.applied {
                removed += changed.0 - changed.1;
                kept += changed.1;
                skipped += ids.len() - changed.0;
            } else {
                skipped += ids.len();
            }
        }
    }
    Ok(json!({"seat": seat, "day": day, "removed": removed, "still_from_source": kept, "skipped": skipped}))
}
