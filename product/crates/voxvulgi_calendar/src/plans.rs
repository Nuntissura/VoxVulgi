//! Write plans of the calendar records (VV-0362-TD-008 to TD-011, TD-027, TD-031, TD-041; lead
//! decisions event-model, typed-strings, pacing-and-saves): each planner reads the current rows,
//! writes only rows whose values differ and one journal line per changed journaled part, all under
//! one conditional commit over rows of several tables ([`CALENDAR_COMMIT_SQL`]). Free text goes
//! through the `~` guard. No planner deletes a row.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Map, Value};
use voxvulgi_annotations::{check_chunk_bytes, draft, identity_key, replay, ItemIdentity, PlanOutcome, Replay, SaveContext, WritePlan};
use voxvulgi_kernel::{EntryDraft, EntryKind, ErrorCode, SbError, StorePort};

use crate::rows::{
    attachment_rows, event_map, event_subject_key, event_subject_rows, import_rows, origin_rows, placement_rows, vault_link_key, vault_link_rows,
    AttachmentRow, EventRow, EventSubjectRow, ImportRow, OriginRow, PlacementRow, VaultLinkRow,
};

/// The conditional commit over rows of the calendar tables: every row's rev must still equal its
/// expected rev, else nothing is applied; free text is stored through `string::slice($v, 1)`.
/// WP-0372: `text` (the actor too) is merged over the fields through `voxvulgi_kernel::text_merge!`.
pub const CALENDAR_COMMIT_SQL: &str = concat!("LET $current = $rows.map(|$r| (SELECT VALUE rev FROM ONLY type::record($r.table, $r.key)) ?? 0); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record($r.table, $r.key) MERGE ", voxvulgi_kernel::text_merge!(), " RETURN NONE; IF $r.table == 'sb_event' AND $r.text.name != NONE { UPDATE type::record($r.table, $r.key) SET name = string::slice($r.text.name, 1), zone = IF $r.text.zone != NONE { string::slice($r.text.zone, 1) } ELSE { NULL }, venue = IF $r.text.venue != NONE { string::slice($r.text.venue, 1) } ELSE { NULL }, city = IF $r.text.city != NONE { string::slice($r.text.city, 1) } ELSE { NULL } RETURN NONE; }; IF $r.table == 'sb_event_origin' AND $r.text.source_label != NONE { UPDATE type::record($r.table, $r.key) SET source_label = string::slice($r.text.source_label, 1), origin_key = string::slice($r.text.origin_key, 1) RETURN NONE; }; IF $r.table == 'sb_attachment' AND $r.text.link != NONE { UPDATE type::record($r.table, $r.key) SET link = string::slice($r.text.link, 1) RETURN NONE; }; IF $r.table == 'sb_cal_import' AND $r.text.label != NONE { UPDATE type::record($r.table, $r.key) SET label = string::slice($r.text.label, 1), task_id = string::slice($r.text.task_id, 1) RETURN NONE; }; IF $r.table == 'sb_vault_link' AND $r.text.vault_id != NONE { UPDATE type::record($r.table, $r.key) SET vault_id = string::slice($r.text.vault_id, 1) RETURN NONE; }; }; }; RETURN $current;");

/// The `~` guard of free text.
pub fn guard(text: &str) -> String {
    format!("~{text}")
}

/// One row of [`CALENDAR_COMMIT_SQL`]; `text` is an object of `~`-guarded free text (absent keys
/// of nullable text store null).
#[derive(Debug, Clone)]
pub struct CalRow {
    pub table: &'static str,
    pub key: String,
    pub expected_rev: u64,
    pub fields: Value,
    pub text: Value,
}

/// A plan of drafts and rows (rows of one record combined); `NothingToDo(nothing)` when both are empty.
pub fn calendar_plan(entries: Vec<EntryDraft>, rows: Vec<CalRow>, nothing: Value) -> Result<PlanOutcome, SbError> {
    let mut combined: Vec<CalRow> = Vec::new();
    for row in rows {
        match combined.iter_mut().find(|r| r.table == row.table && r.key == row.key) {
            Some(have) => {
                if let (Some(a), Some(b)) = (have.fields.as_object_mut(), row.fields.as_object()) {
                    a.extend(b.clone());
                }
                if let (Some(a), Some(b)) = (have.text.as_object_mut(), row.text.as_object()) {
                    a.extend(b.clone());
                }
            }
            None => combined.push(row),
        }
    }
    if entries.is_empty() && combined.is_empty() {
        return Ok(PlanOutcome::NothingToDo(nothing));
    }
    check_chunk_bytes(&entries)?;
    let expected = combined.iter().map(|r| (r.key.clone(), r.expected_rev)).collect();
    let rows: Vec<Value> = combined
        .into_iter()
        .map(|mut r| {
            voxvulgi_kernel::text::split_text(&mut r.fields, &mut r.text);
            json!({"table": r.table, "key": r.key, "expected_rev": r.expected_rev, "fields": r.fields, "text": r.text})
        })
        .collect();
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql: CALENDAR_COMMIT_SQL, params: json!({ "rows": rows }), expected }))
}

/// One plan of several calendar plans, entries and rows in order; an already applied part answers
/// for the whole; `NothingToDo(nothing)` when no part has anything to do.
pub fn merge_plans(outcomes: Vec<PlanOutcome>, nothing: Value) -> Result<PlanOutcome, SbError> {
    let (mut entries, mut rows) = (Vec::new(), Vec::new());
    for outcome in outcomes {
        match outcome {
            PlanOutcome::NothingToDo(_) => {}
            PlanOutcome::AlreadyApplied(v) => return Ok(PlanOutcome::AlreadyApplied(v)),
            PlanOutcome::Planned(plan) => {
                if plan.commit_sql != CALENDAR_COMMIT_SQL {
                    return Err(SbError::new(ErrorCode::StoreRefused, "A calendar save met a plan it cannot combine; check Diagnostics."));
                }
                entries.extend(plan.entries);
                for row in plan.params["rows"].as_array().cloned().unwrap_or_default() {
                    let table = TABLES.iter().chain(&["sb_meta"]).copied().find(|t| row["table"] == *t)
                        .ok_or_else(|| SbError::new(ErrorCode::StoreRefused, "A calendar save met a table it does not write; check Diagnostics."))?;
                    rows.push(CalRow {
                        table,
                        key: row["key"].as_str().unwrap_or_default().to_owned(),
                        expected_rev: row["expected_rev"].as_u64().unwrap_or(0),
                        fields: row["fields"].clone(),
                        text: row["text"].clone(),
                    });
                }
            }
        }
    }
    calendar_plan(entries, rows, nothing)
}

/// The seven calendar tables.
pub const TABLES: [&str; 7] = ["sb_event", "sb_event_origin", "sb_event_subject", "sb_placement", "sb_attachment", "sb_cal_import", "sb_vault_link"];

fn op_fields(fields: &mut Value, ctx: &SaveContext, new: bool) {
    fields["last_op_id"] = json!(ctx.op_id);
    fields["last_op_hash"] = json!(ctx.op_hash);
    fields["actor"] = json!(ctx.actor);
    fields["updated_at_ms"] = json!(ctx.at_ms);
    if new {
        fields["created_at_ms"] = json!(ctx.at_ms);
    }
}

fn saves(current: &BTreeMap<String, String>, fields: &[&str], ctx: &SaveContext) -> Value {
    let mut map = current.clone();
    for f in fields {
        map.insert((*f).to_owned(), ctx.save_id.clone());
    }
    json!(map)
}

/// An operation already applied to a row (VV-0356 idempotency): `Some(outcome)` to stop.
fn replayed(last_op_id: Option<&str>, last_op_hash: Option<&str>, ctx: &SaveContext) -> Result<Option<PlanOutcome>, SbError> {
    Ok(match replay(last_op_id, last_op_hash, ctx)? {
        Replay::Same => Some(PlanOutcome::AlreadyApplied(json!({"applied": true}))),
        Replay::Other => None,
    })
}

/// The parts of an event row a planner writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventPart {
    Def,
    Confirm,
    State,
}

fn def_fields(row: &EventRow) -> (Value, Value) {
    let fields = json!({
        "event_id": row.event_id, "origin": row.origin, "import_id": row.import_id, "names_json": row.names_json, "kind": row.kind, "when_json": row.when_json,
        "precision": row.precision, "earliest_day": row.earliest_day, "latest_day": row.latest_day, "sort_day": row.sort_day, "start_ms": row.start_ms,
        "offset_min": row.offset_min, "label_basis": row.label_basis, "folded": row.folded, "vault_status": row.vault_status, "timeline_state": row.timeline_state, "subjects_json": row.subjects_json,
    });
    let mut text = Map::new();
    text.insert("name".into(), json!(guard(&row.name)));
    for (key, value) in [("career_phase", &row.career_phase), ("evidence_url", &row.evidence_url), ("published_on", &row.published_on)] {
        text.insert(key.into(), voxvulgi_kernel::text::opt_text(value.as_deref()));
    }
    for (k, v) in [("zone", &row.zone), ("venue", &row.venue), ("city", &row.city)] {
        if let Some(v) = v {
            text.insert(k.into(), json!(guard(v)));
        }
    }
    (fields, Value::Object(text))
}

/// The `event.def` after of `row` without its definer (whether the fields differ).
fn def_fields_of(row: &EventRow) -> Value {
    let mut v = row.def_after();
    v["def_source"] = Value::Null;
    v
}

/// The start instant and offset of an event's `start` on its local `day` (WP-0362 D9): the value's
/// own offset, else `offset` (a zone's fixed offset or the operator's own-time offset); a time of
/// day without an offset gives no instant.
pub fn event_timing(start: &voxvulgi_kernel::when::When, offset: Option<i32>, day: u32) -> (Option<i64>, Option<i32>) {
    use voxvulgi_kernel::when::{epoch_ms_of, instant, Precision};
    if let Some((ms, off)) = instant(&start.value) {
        return (Some(ms), Some(off));
    }
    let timed = matches!(start.precision, Precision::Minute | Precision::Second);
    let minute = start.value.get(11..16).and_then(|t| Some(t.get(..2)?.parse::<u32>().ok()? * 60 + t.get(3..)?.parse::<u32>().ok()?));
    match (timed, minute, offset) {
        (true, Some(m), Some(o)) => (Some(epoch_ms_of(day, m, o)), Some(o)),
        _ => (None, offset),
    }
}

/// Plan the wanted event rows: a new event gets every part (def, confirm and state lines, rev 1); an
/// existing one only the `parts` whose after value differs (one line each, rev + 1); the subject
/// rows follow def and state changes. `def_source` names who wrote the fields (`agent`, `import`, `vault`,
/// `restore` or `operator`); it is written with changed fields only and travels in the `event.def`
/// line; an import rerun or notes refresh keeps the fields of an event whose `def_source` is
/// `operator`.
pub fn plan_event_parts(port: &dyn StorePort, wanted: &[EventRow], parts: &[EventPart], def_source: &str, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids: Vec<String> = wanted.iter().map(|r| r.event_id.clone()).collect();
    let current = event_map(port, &ids)?;
    let (mut entries, mut rows, mut moved, mut seen) = (Vec::new(), Vec::new(), Vec::new(), BTreeSet::new());
    for want in wanted {
        if !seen.insert(want.event_id.clone()) {
            continue;
        }
        let want = &EventRow { def_source: Some(def_source.to_owned()), ..want.clone() };
        let have = current.get(&want.event_id);
        if let Some(have) = have {
            // Check under the save gate, including retries. Restore replays all three parts.
            if def_source == "agent" && parts == [EventPart::Def] {
                if !have.is_active() || have.def_after() != want.def_after() {
                    return Err(SbError::new(ErrorCode::RevConflict, "This event already exists or was retired. Look it up before continuing."));
                }
                continue;
            }
            if let Some(stop) = replayed(have.last_op_id.as_deref(), have.last_op_hash.as_deref(), ctx)? {
                return Ok(stop);
            }
        }
        match have {
            None => {
                if want.name.trim().is_empty() || !crate::is_hex64(&want.event_id) {
                    return Err(SbError::invalid_input("An event needs a name and a 64-hex id; check the event."));
                }
                let (mut fields, text) = def_fields(want);
                for (k, v) in [("confirm_state", json!(want.confirm_state)), ("state", json!(want.state)), ("merged_into", json!(want.merged_into)), ("rev", json!(1))] {
                    fields[k] = v;
                }
                fields["field_save"] = saves(&BTreeMap::new(), &["event_def", "event_confirmed", "event_state"], ctx);
                fields["def_source"] = json!(def_source);
                op_fields(&mut fields, ctx, true);
                entries.push(draft(EntryKind::EventDef, want.key(), 1, want.def_after(), ctx));
                entries.push(draft(EntryKind::EventConfirm, want.key(), 1, want.confirm_after(), ctx));
                entries.push(draft(EntryKind::EventState, want.key(), 1, want.state_after(), ctx));
                rows.push(CalRow { table: "sb_event", key: want.event_id.clone(), expected_rev: 0, fields, text });
                moved.push((None, want.clone()));
            }
            Some(have) => {
                let rev = have.rev + 1;
                let (mut fields, mut text, mut written, mut changed) = (json!({}), json!({}), Vec::new(), have.clone());
                if parts.contains(&EventPart::Def) && def_fields_of(have) != def_fields_of(want) {
                    let (f, t) = def_fields(want);
                    fields = f;
                    text = t;
                    fields["def_source"] = json!(def_source);
                    entries.push(draft(EntryKind::EventDef, want.key(), rev, want.def_after(), ctx));
                    written.push("event_def");
                    changed = EventRow { confirm_state: have.confirm_state.clone(), state: have.state.clone(), merged_into: have.merged_into.clone(), ..want.clone() };
                }
                if parts.contains(&EventPart::Confirm) && have.confirm_after() != want.confirm_after() {
                    if parts == [EventPart::Confirm] && want.is_confirmed() && !have.can_confirm(ctx.at_ms) {
                        return Err(SbError::invalid_input("Only an active event that has already happened can be confirmed."));
                    }
                    fields["confirm_state"] = json!(want.confirm_state);
                    entries.push(draft(EntryKind::EventConfirm, want.key(), rev, want.confirm_after(), ctx));
                    written.push("event_confirmed");
                    changed.confirm_state = want.confirm_state.clone();
                }
                if parts.contains(&EventPart::State) && have.state_after() != want.state_after() {
                    fields["state"] = json!(want.state);
                    fields["merged_into"] = json!(want.merged_into);
                    entries.push(draft(EntryKind::EventState, want.key(), rev, want.state_after(), ctx));
                    written.push("event_state");
                    changed.state = want.state.clone();
                    changed.merged_into = want.merged_into.clone();
                }
                if written.is_empty() {
                    continue;
                }
                fields["rev"] = json!(rev);
                fields["field_save"] = saves(&have.field_save, &written, ctx);
                op_fields(&mut fields, ctx, false);
                rows.push(CalRow { table: "sb_event", key: want.event_id.clone(), expected_rev: have.rev, fields, text });
                if written.iter().any(|w| *w != "event_confirmed") {
                    moved.push((Some(have.clone()), changed));
                }
            }
        }
    }
    rows.extend(subject_rows(port, &moved)?);
    calendar_plan(entries, rows, json!({"events": 0}))
}

/// The derived `sb_event_subject` rows of events whose subjects, state or day changed: linked when
/// the subject is in the event's list, state and sort day copied.
fn subject_rows(port: &dyn StorePort, moved: &[(Option<EventRow>, EventRow)]) -> Result<Vec<CalRow>, SbError> {
    let mut wanted: Vec<EventSubjectRow> = Vec::new();
    for (before, after) in moved {
        let now: BTreeSet<String> = after.subject_ids().into_iter().collect();
        let all: BTreeSet<String> = before.iter().flat_map(|b| b.subject_ids()).chain(now.iter().cloned()).collect();
        for subject_id in all {
            let linked = now.contains(&subject_id);
            wanted.push(EventSubjectRow { event_id: after.event_id.clone(), subject_id, linked, state: after.state.clone(), sort_day: after.sort_day, rev: 0 });
        }
    }
    let keys: Vec<String> = wanted.iter().map(|w| event_subject_key(&w.event_id, &w.subject_id)).collect();
    let current: HashMap<String, EventSubjectRow> = event_subject_rows(port, &keys)?.into_iter().map(|r| (event_subject_key(&r.event_id, &r.subject_id), r)).collect();
    let mut out = Vec::new();
    for (want, key) in wanted.iter().zip(keys) {
        let have = current.get(&key);
        if have.is_some_and(|h| (h.linked, &h.state, h.sort_day) == (want.linked, &want.state, want.sort_day)) {
            continue;
        }
        if have.is_none() && !want.linked {
            continue;
        }
        let rev = have.map_or(0, |h| h.rev);
        let fields = json!({"event_id": want.event_id, "subject_id": want.subject_id, "linked": want.linked, "state": want.state, "sort_day": want.sort_day, "rev": rev + 1});
        out.push(CalRow { table: "sb_event_subject", key, expected_rev: rev, fields, text: json!({}) });
    }
    Ok(out)
}

/// `event.def` (and, for a new event, `event.confirm` and `event.state`) of the wanted rows.
pub fn plan_event_define(port: &dyn StorePort, rows: &[EventRow], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    plan_event_parts(port, rows, &[EventPart::Def], "operator", ctx)
}

/// `event.confirm` of the wanted rows (`confirm_state`).
pub fn plan_event_confirm(port: &dyn StorePort, rows: &[EventRow], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    plan_event_parts(port, rows, &[EventPart::Confirm], "operator", ctx)
}

/// `event.state` of the wanted rows (`state`, `merged_into`).
pub fn plan_event_state(port: &dyn StorePort, rows: &[EventRow], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    plan_event_parts(port, rows, &[EventPart::State], "operator", ctx)
}

/// The derived subject rows of the wanted events (no journal line; `event.def` carries the ids).
pub fn plan_event_subjects(port: &dyn StorePort, rows: &[EventRow], _ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids: Vec<String> = rows.iter().map(|r| r.event_id.clone()).collect();
    let current = event_map(port, &ids)?;
    let moved: Vec<(Option<EventRow>, EventRow)> = rows.iter().map(|r| (current.get(&r.event_id).cloned(), r.clone())).collect();
    calendar_plan(Vec::new(), subject_rows(port, &moved)?, json!({"subject_links": 0}))
}

/// `event.origin` of the wanted origin rows (a new row rev 1, a changed one rev + 1).
pub fn plan_event_origin(port: &dyn StorePort, rows: &[OriginRow], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids: Vec<String> = rows.iter().map(|r| r.event_id.clone()).collect();
    let current: HashMap<String, OriginRow> = origin_rows(port, &ids)?.into_iter().map(|r| (r.event_id.clone(), r)).collect();
    let (mut entries, mut out) = (Vec::new(), Vec::new());
    for want in rows {
        let have = current.get(&want.event_id);
        if have.is_some_and(|h| h.after() == want.after() && (h.rows, h.truncated) == (want.rows, want.truncated)) {
            continue;
        }
        let rev = have.map_or(0, |h| h.rev) + 1;
        let mut fields = json!({
            "event_id": want.event_id, "import_id": want.import_id, "label_basis": want.label_basis, "folded": want.folded, "raw_json": want.raw_json,
            "rows": want.rows, "truncated": want.truncated, "rev": rev, "field_save": saves(&have.map(|h| h.field_save.clone()).unwrap_or_default(), &["event_origin"], ctx),
        });
        op_fields(&mut fields, ctx, have.is_none());
        let text = json!({"source_label": guard(&want.source_label), "origin_key": guard(&want.origin_key)});
        entries.push(draft(EntryKind::EventOrigin, crate::rows::EventRow { event_id: want.event_id.clone(), ..empty_event() }.key(), rev, want.after(), ctx));
        out.push(CalRow { table: "sb_event_origin", key: want.event_id.clone(), expected_rev: rev - 1, fields, text });
    }
    calendar_plan(entries, out, json!({"origins": 0}))
}

/// An event row with no values (a template for wanted rows and keys).
pub fn empty_event() -> EventRow {
    EventRow {
        event_id: String::new(), origin: String::new(), import_id: None, name: String::new(), names_json: "[]".into(), kind: "other".into(), when_json: String::new(),
        precision: String::new(), earliest_day: 0, latest_day: 0, sort_day: 0, start_ms: None, offset_min: None, zone: None, venue: None, city: None,
        confirm_state: "unconfirmed".into(), label_basis: None, folded: false, vault_status: None, career_phase: None, published_on: None, evidence_url: None, timeline_state: None, state: "active".into(), merged_into: None,
        subjects_json: "[]".into(), def_source: None, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, actor: None, created_at_ms: 0, updated_at_ms: 0,
    }
}

/// A wanted placement and the identity its journal key carries.
#[derive(Debug, Clone)]
pub struct PlacementWant {
    pub row: PlacementRow,
    pub identity: ItemIdentity,
}

/// A placement row with no values for `event_id` and `item_id` (a template).
pub fn new_placement(event_id: &str, item_id: &str, state: &str, how: &str, basis_day: u32) -> PlacementRow {
    PlacementRow {
        event_id: event_id.to_owned(), item_id: crate::rows::normal_id(item_id), state: state.to_owned(), how: how.to_owned(), basis_day,
        sources_json: "[]".into(), batch_id: None, named: false, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, actor: None,
        created_at_ms: 0, updated_at_ms: 0,
    }
}

/// Live calendar writes recheck eligibility under the save gate. Restore may replay
/// historical placements before their event rows are available in the store.
pub fn plan_live_placements(port: &dyn StorePort, wanted: &[PlacementWant], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids: Vec<String> = wanted.iter().filter(|w| w.row.state == "confirmed").map(|w| w.row.event_id.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    if !ids.is_empty() {
        let events = event_map(port, &ids)?;
        if events.len() != ids.len() || events.values().any(|e| !e.can_confirm_placement(ctx.at_ms)) {
            return Err(SbError::invalid_input("Choose a confirmed event that has already happened."));
        }
    }
    plan_placements(port, wanted, ctx)
}

/// Plan the wanted placements that differ (one `event.place` line each, key the item identity plus
/// `event_id`). A `by_date` row whose event is not confirmed and active in this read is left out
/// (VV-0362-TD-031: no placement on an unconfirmed or retired event).
pub fn plan_placements(port: &dyn StorePort, wanted: &[PlacementWant], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let keys: Vec<String> = wanted.iter().map(|w| w.row.key()).collect();
    let current: HashMap<String, PlacementRow> = placement_rows(port, &keys)?.into_iter().map(|r| (r.key(), r)).collect();
    let events: Vec<String> = wanted.iter().filter(|w| w.row.state == "by_date").map(|w| w.row.event_id.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let placeable: BTreeSet<String> = event_map(port, &events)?.into_values().filter(|e| e.can_confirm_placement(ctx.at_ms)).map(|e| e.event_id).collect();
    let (mut entries, mut rows, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (want, key) in wanted.iter().zip(keys) {
        if !seen.insert(key.clone()) || (want.row.state == "by_date" && !placeable.contains(&want.row.event_id)) {
            continue;
        }
        let have = current.get(&key);
        if have.is_some_and(|h| h.after() == want.row.after()) {
            continue;
        }
        let rev = have.map_or(0, |h| h.rev) + 1;
        let r = &want.row;
        let mut fields = json!({
            "event_id": r.event_id, "item_id": r.item_id, "state": r.state, "how": r.how, "basis_day": r.basis_day, "sources_json": r.sources_json,
            "batch_id": r.batch_id, "named": r.named, "rev": rev, "field_save": saves(&have.map(|h| h.field_save.clone()).unwrap_or_default(), &["placement"], ctx),
        });
        op_fields(&mut fields, ctx, have.is_none());
        let mut journal_key = identity_key(&want.identity, None);
        journal_key.insert("item_id".into(), json!(r.item_id));
        journal_key.insert("event_id".into(), json!(r.event_id));
        entries.push(draft(EntryKind::EventPlace, journal_key, rev, r.after(), ctx));
        rows.push(CalRow { table: "sb_placement", key, expected_rev: rev - 1, fields, text: json!({}) });
    }
    calendar_plan(entries, rows, json!({"placements": 0}))
}

/// Plan the wanted attachment rows that differ (one `event.attach` line each).
pub fn plan_attachment(port: &dyn StorePort, rows: &[AttachmentRow], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids: Vec<String> = rows.iter().map(|r| r.attachment_id.clone()).collect();
    let current: HashMap<String, AttachmentRow> = attachment_rows(port, &ids)?.into_iter().map(|r| (r.attachment_id.clone(), r)).collect();
    let (mut entries, mut out) = (Vec::new(), Vec::new());
    for want in rows {
        let have = current.get(&want.attachment_id);
        if let Some(have) = have {
            if let Some(stop) = replayed(have.last_op_id.as_deref(), have.last_op_hash.as_deref(), ctx)? {
                return Ok(stop);
            }
            if have.after() == want.after() {
                continue;
            }
        }
        let rev = have.map_or(0, |h| h.rev) + 1;
        let mut fields = json!({
            "attachment_id": want.attachment_id, "event_id": want.event_id, "kind": want.kind, "scrape_id": want.scrape_id, "type": want.file_type, "size": want.size,
            "state": want.state, "added_at_ms": have.map_or(want.added_at_ms, |h| h.added_at_ms), "rev": rev,
            "field_save": saves(&have.map(|h| h.field_save.clone()).unwrap_or_default(), &["attachment"], ctx),
        });
        if want.link.is_none() {
            fields["link"] = Value::Null;
        }
        op_fields(&mut fields, ctx, have.is_none());
        let text = want.link.as_ref().map_or_else(|| json!({}), |l| json!({"link": guard(l)}));
        entries.push(draft(EntryKind::EventAttach, want.key(), rev, want.after(), ctx));
        out.push(CalRow { table: "sb_attachment", key: want.attachment_id.clone(), expected_rev: rev - 1, fields, text });
    }
    calendar_plan(entries, out, json!({"attachments": 0}))
}

/// Plan the import record: one `calendar.import` line when its after value differs; a change of
/// only the rows without an event writes the row alone.
pub fn plan_import_record(port: &dyn StorePort, rows: &[ImportRow], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids: Vec<String> = rows.iter().map(|r| r.import_id.clone()).collect();
    let current: HashMap<String, ImportRow> = import_rows(port, &ids)?.into_iter().map(|r| (r.import_id.clone(), r)).collect();
    let (mut entries, mut out) = (Vec::new(), Vec::new());
    for want in rows {
        let have = current.get(&want.import_id);
        let line = have.is_none_or(|h| h.after() != want.after());
        if !line && have.is_some_and(|h| h.rows_without_event_json == want.rows_without_event_json) {
            continue;
        }
        let rev = have.map_or(0, |h| h.rev) + u64::from(line);
        let mut fields = json!({
            "import_id": want.import_id, "files_json": want.files_json, "subject_id": want.subject_id, "counts_json": want.counts_json, "state": want.state,
            "rows_without_event_json": want.rows_without_event_json, "runs": want.runs, "started_at_ms": want.started_at_ms, "finished_at_ms": want.finished_at_ms,
            "rev": rev,
        });
        if line {
            fields["field_save"] = saves(&have.map(|h| h.field_save.clone()).unwrap_or_default(), &["cal_import"], ctx);
            op_fields(&mut fields, ctx, have.is_none());
            entries.push(draft(EntryKind::CalendarImport, want.key(), rev, want.after(), ctx));
        }
        let text = json!({"label": guard(&want.label), "task_id": guard(&want.task_id)});
        out.push(CalRow { table: "sb_cal_import", key: want.import_id.clone(), expected_rev: have.map_or(0, |h| h.rev), fields, text });
    }
    calendar_plan(entries, out, json!({"imports": 0}))
}

/// Plan the notes matches that differ (one `vault.link` line each).
pub fn plan_vault_links(port: &dyn StorePort, rows: &[VaultLinkRow], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids: Vec<String> = rows.iter().map(|r| r.vault_id.clone()).collect();
    let current: HashMap<String, VaultLinkRow> = vault_link_rows(port, &ids)?.into_iter().map(|r| (r.vault_id.clone(), r)).collect();
    let (mut entries, mut out) = (Vec::new(), Vec::new());
    for want in rows {
        let have = current.get(&want.vault_id);
        if have.is_some_and(|h| h.after() == want.after()) {
            continue;
        }
        let rev = have.map_or(0, |h| h.rev) + 1;
        let mut fields = json!({"subject_id": want.subject_id, "by": want.by, "rev": rev, "field_save": saves(&have.map(|h| h.field_save.clone()).unwrap_or_default(), &["vault_link"], ctx)});
        op_fields(&mut fields, ctx, have.is_none());
        entries.push(draft(EntryKind::VaultLink, want.key(), rev, want.after(), ctx));
        out.push(CalRow { table: "sb_vault_link", key: vault_link_key(&want.vault_id), expected_rev: rev - 1, fields, text: json!({"vault_id": guard(&want.vault_id)}) });
    }
    calendar_plan(entries, out, json!({"vault_links": 0}))
}

/// One undoable change of a run: the row before and after (VV-0362-TD-011).
#[derive(Debug, Clone)]
pub enum Change {
    /// An event's confirm or state part (Undo writes `before`'s part back while the row still holds
    /// `after`'s).
    Event { part: EventPart, before: EventRow, after: EventRow },
    /// A placement (`before` None: new; Undo marks it withdrawn).
    Placement { before: Option<PlacementRow>, after: PlacementRow, identity: ItemIdentity },
    /// An attachment's state.
    Attachment { before: AttachmentRow, after: AttachmentRow },
    /// An import record's state.
    Import { before: ImportRow, after: ImportRow },
}

/// Runs whose change lists are kept for Undo in this process.
const KEEP_RUNS: usize = 20;

fn kept() -> &'static Mutex<Vec<(String, Vec<Change>)>> {
    static KEPT: OnceLock<Mutex<Vec<(String, Vec<Change>)>>> = OnceLock::new();
    KEPT.get_or_init(|| Mutex::new(Vec::new()))
}

/// Keeps a finished run's change list (at most `MAX_RETIRE_CHANGES` changes, else none) for
/// `sourcebook.calendar.undo` in this process; the last 20 runs are kept.
pub fn keep_changes(run_id: &str, changes: Vec<Change>) {
    if changes.is_empty() || changes.len() > crate::MAX_RETIRE_CHANGES {
        return;
    }
    if let Ok(mut runs) = kept().lock() {
        runs.retain(|(id, _)| id != run_id);
        runs.push((run_id.to_owned(), changes));
        let excess = runs.len().saturating_sub(KEEP_RUNS);
        runs.drain(..excess);
    }
}

/// The kept change list of a run (None: unknown, e.g. after a restart, or already undone).
pub fn changes_of(run_id: &str) -> Option<Vec<Change>> {
    kept().lock().ok()?.iter().find(|(id, _)| id == run_id).map(|(_, c)| c.clone())
}

/// Forgets a run's change list (after its Undo).
pub fn forget_changes(run_id: &str) {
    if let Ok(mut runs) = kept().lock() {
        runs.retain(|(id, _)| id != run_id);
    }
}
