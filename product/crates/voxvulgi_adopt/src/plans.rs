//! Write plans of the bring-in records (VV-0365-TD-016, TD-023): only rows whose values differ are
//! written; free text through the `~` guard. Every chunk is one conditional transaction over rows
//! of several tables (`table`, `key`, `expected_rev`, `fields`, `text`), the conditional-commit
//! shape of `voxvulgi_annotations` with the table named per row.

use std::collections::{BTreeSet, HashMap};

use serde_json::{json, Value};
use voxvulgi_annotations::{check_chunk_bytes, draft, PlanOutcome, SaveContext, WritePlan};
use voxvulgi_kernel::{EntryDraft, EntryKind, ErrorCode, SbError, StorePort};

use crate::rows::{batch_key, read_batches, read_captures, BatchRow, CaptureRow};

/// The conditional commit over rows of any table: every row's rev must still equal its expected
/// rev, else nothing is applied; batch rows store their free text through `string::slice($v, 1)`.
pub const ADOPT_COMMIT_SQL: &str = "LET $current = $rows.map(|$r| (SELECT VALUE rev FROM ONLY type::record($r.table, $r.key)) ?? 0); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record($r.table, $r.key) MERGE $r.fields RETURN NONE; IF $r.table == 'sb_adopt_batch' { UPDATE type::record($r.table, $r.key) SET label = string::slice($r.text.label, 1), root_display = string::slice($r.text.root_display, 1), store_root = string::slice($r.text.store_root, 1) RETURN NONE; }; }; }; RETURN $current;";

/// One row of [`ADOPT_COMMIT_SQL`].
pub(crate) struct AdoptRow {
    pub table: &'static str,
    pub key: String,
    pub expected_rev: u64,
    pub fields: Value,
    pub text: Option<Value>,
}

/// A plan of drafts and rows under [`ADOPT_COMMIT_SQL`] (`nothing` when both are empty).
pub(crate) fn adopt_plan(entries: Vec<EntryDraft>, rows: Vec<AdoptRow>, nothing: Value) -> Result<PlanOutcome, SbError> {
    if entries.is_empty() && rows.is_empty() {
        return Ok(PlanOutcome::NothingToDo(nothing));
    }
    check_chunk_bytes(&entries)?;
    let expected = rows.iter().map(|r| (r.key.clone(), r.expected_rev)).collect();
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|r| json!({"table": r.table, "key": r.key, "expected_rev": r.expected_rev, "fields": r.fields, "text": r.text}))
        .collect();
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql: ADOPT_COMMIT_SQL, params: json!({ "rows": rows }), expected }))
}

pub(crate) fn op_fields(fields: &mut Value, ctx: &SaveContext) {
    fields["last_op_id"] = json!(ctx.op_id);
    fields["last_op_hash"] = json!(ctx.op_hash);
    fields["actor"] = json!(ctx.actor);
    fields["updated_at_ms"] = json!(ctx.at_ms);
}

/// The fields of a capture row at `rev` (`created_at_ms` on a new row).
pub(crate) fn capture_fields(row: &CaptureRow, rev: u64, new: bool, ctx: &SaveContext) -> Value {
    let mut fields = row.after();
    for (k, v) in [
        ("capture_id", json!(row.capture_id)), ("batch_id", json!(row.batch_id)), ("scrape_id", json!(row.scrape_id)), ("item_id", json!(row.item_id)),
        ("rev", json!(rev)), ("field_save", json!({"capture": ctx.save_id})),
    ] {
        fields[k] = v;
    }
    if new {
        fields["created_at_ms"] = json!(ctx.at_ms);
    }
    op_fields(&mut fields, ctx);
    fields
}

/// The fields and `~`-guarded text of a batch row at `rev`.
pub(crate) fn batch_fields(row: &BatchRow, rev: u64, new: bool, ctx: &SaveContext) -> (Value, Value) {
    let mut fields = json!({
        "batch_id": row.batch_id, "format": row.format, "lists": row.lists, "state": row.state, "runs": row.runs,
        "started_at_ms": row.started_at_ms, "finished_at_ms": row.finished_at_ms, "planned": row.planned, "failed": row.failed, "book_subject_id": row.book_subject_id,
        "rev": rev, "field_save": {"batch_def": ctx.save_id},
    });
    if new {
        fields["created_at_ms"] = json!(ctx.at_ms);
    }
    op_fields(&mut fields, ctx);
    let text = json!({"label": format!("~{}", row.label), "root_display": format!("~{}", row.root_display), "store_root": format!("~{}", row.store_root)});
    (fields, text)
}

/// Plan the capture rows of one batch that differ from the store: a new row rev 1, a changed one
/// rev + 1, one `capture.def` line each. An existing capture keeps its `how` (how the picture first
/// came in) and its item. `NothingToDo` when none differs.
pub fn plan_captures(port: &dyn StorePort, batch: &BatchRow, rows: &[CaptureRow], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    if rows.iter().any(|r| r.batch_id != batch.batch_id) {
        return Err(SbError::invalid_input("A capture belongs to another batch; check again."));
    }
    let ids: Vec<String> = rows.iter().map(|r| r.capture_id.clone()).collect();
    let existing: HashMap<String, CaptureRow> = read_captures(port, &ids)?.into_iter().map(|r| (r.capture_id.clone(), r)).collect();
    let (mut entries, mut out, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for row in rows {
        if !seen.insert(row.capture_id.clone()) {
            continue;
        }
        let mut wanted = row.clone();
        match existing.get(&row.capture_id) {
            None => {
                entries.push(draft(EntryKind::CaptureDef, wanted.key(), 1, wanted.after(), ctx));
                out.push(AdoptRow { table: "sb_capture", key: wanted.capture_id.clone(), expected_rev: 0, fields: capture_fields(&wanted, 1, true, ctx), text: None });
            }
            Some(current) => {
                wanted.how = current.how.clone();
                if wanted.item_id.is_empty() {
                    wanted.item_id = current.item_id.clone();
                }
                if current.after() != wanted.after() {
                    let rev = current.rev + 1;
                    entries.push(draft(EntryKind::CaptureDef, wanted.key(), rev, wanted.after(), ctx));
                    out.push(AdoptRow { table: "sb_capture", key: wanted.capture_id.clone(), expected_rev: current.rev, fields: capture_fields(&wanted, rev, false, ctx), text: None });
                } else if current.item_id != wanted.item_id {
                    // the item is not journaled (restore maps it by scrape id): the row only
                    out.push(AdoptRow { table: "sb_capture", key: wanted.capture_id.clone(), expected_rev: current.rev, fields: json!({"item_id": wanted.item_id}), text: None });
                }
            }
        }
    }
    adopt_plan(entries, out, json!({"captures": 0}))
}

/// Plan the batch row when its after value differs (one `batch.def` line; rev + 1); a change of
/// only the run counts writes the row without a line. `NothingToDo` otherwise.
pub fn plan_batch(port: &dyn StorePort, batch: &BatchRow, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let current = read_batches(port, std::slice::from_ref(&batch.batch_id))?.into_iter().next();
    let (entries, rows) = match current {
        None => {
            let (fields, text) = batch_fields(batch, 1, true, ctx);
            (vec![draft(EntryKind::BatchDef, batch_key(&batch.batch_id), 1, batch.after(), ctx)], vec![AdoptRow { table: "sb_adopt_batch", key: batch.batch_id.clone(), expected_rev: 0, fields, text: Some(text) }])
        }
        Some(current) if current.after() != batch.after() => {
            let rev = current.rev + 1;
            let (fields, text) = batch_fields(batch, rev, false, ctx);
            (vec![draft(EntryKind::BatchDef, batch_key(&batch.batch_id), rev, batch.after(), ctx)], vec![AdoptRow { table: "sb_adopt_batch", key: batch.batch_id.clone(), expected_rev: current.rev, fields, text: Some(text) }])
        }
        Some(current) if (current.planned, current.failed) != (batch.planned, batch.failed) => {
            (Vec::new(), vec![AdoptRow { table: "sb_adopt_batch", key: batch.batch_id.clone(), expected_rev: current.rev, fields: json!({"planned": batch.planned, "failed": batch.failed}), text: None }])
        }
        Some(_) => (Vec::new(), Vec::new()),
    };
    adopt_plan(entries, rows, json!({"batch": 0}))
}

/// The table of a plan's commit shape (None: [`ADOPT_COMMIT_SQL`], whose rows name theirs).
fn table_of(sql: &str) -> Result<Option<&'static str>, SbError> {
    match sql {
        ADOPT_COMMIT_SQL => Ok(None),
        s if s == voxvulgi_annotations::ITEM_COMMIT_SQL => Ok(Some("sb_item")),
        s if s == voxvulgi_subjects::plan::SOURCE_COMMIT_SQL => Ok(Some("sb_source")),
        s if s == voxvulgi_subjects::plan::BOOK_COMMIT_SQL => Ok(Some("sb_book_item")),
        _ => Err(SbError::new(ErrorCode::StoreRefused, "A bring-in save met a plan it cannot combine; check Diagnostics.")),
    }
}

/// One plan of several, entries and rows in order, under [`ADOPT_COMMIT_SQL`]; plans of the
/// `voxvulgi_annotations` item shape and the `voxvulgi_subjects` source and book shapes are
/// accepted (their table named per row). `NothingToDo(nothing)` when no part has anything to do.
pub fn merge_plans(outcomes: Vec<PlanOutcome>, nothing: Value) -> Result<PlanOutcome, SbError> {
    let (mut entries, mut rows, mut expected) = (Vec::new(), Vec::new(), Vec::new());
    for outcome in outcomes {
        let PlanOutcome::Planned(plan) = outcome else { continue };
        let table = table_of(plan.commit_sql)?;
        for row in plan.params["rows"].as_array().cloned().unwrap_or_default() {
            let mut row = row;
            if let Some(table) = table {
                row["table"] = json!(table);
                row["text"] = Value::Null;
            }
            rows.push(row);
        }
        entries.extend(plan.entries);
        expected.extend(plan.expected);
    }
    if entries.is_empty() && rows.is_empty() {
        return Ok(PlanOutcome::NothingToDo(nothing));
    }
    check_chunk_bytes(&entries)?;
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql: ADOPT_COMMIT_SQL, params: json!({ "rows": rows }), expected }))
}
