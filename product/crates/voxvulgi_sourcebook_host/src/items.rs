//! `sourcebook.item.get`, `sourcebook.note.set` and `sourcebook.item.hidden.set`: identity reads
//! (library rows, lineage, source identity, Sourcebook rows) outside any lock, then the save
//! sequence.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_annotations::{
    note_key, plan_hash_set, plan_hidden_set, plan_note_set, normalise_note_text, ItemIdentity, ItemRow, NoteRow, NoteTarget,
    SaveContext, READ_ITEMS_SQL, READ_NOTE_SQL,
};
use voxvulgi_kernel::{CancelFlag, ErrorCode, ItemId, OperationId, SbError};

use crate::port_ext::{not_found, read_at, read_last};
use crate::save::{run_save, OnStale, SaveEnv, SaveResult, SaveJournal};
use crate::{canonical_sha256, new_uuid, Host};

/// Library facts of the items (record key = item id), their download lineage service and their
/// source identities; missing items are left out. A uuid-shaped id reaches a uuid key through the
/// port; each read also takes the other form (the text key of a uuid), and identity lookups use IN
/// lists of at most 32 ids, each other form LET-bound so the index serves it
/// (D-2026-12-04-wp0361-uuid-correction, VV-0361-TD-046).
fn identity_sql(chunks: usize) -> String {
    let other = |v: &str| format!("{v}.filter(|$i| type::is_uuid($i) OR string::is_uuid($i)).map(|$i| IF type::is_uuid($i) {{ <string>$i }} ELSE {{ <uuid>$i }})");
    let both = |t: &str| format!("array::concat($ids.map(|$i| type::record('{t}', $i)), {}.map(|$i| type::record('{t}', $i)))", other("$ids"));
    let mut sql = format!("SELECT vv_id, created_at_ms, media_path, title FROM {} WHERE vv_id != NONE;
SELECT VALUE [item_id, service] FROM {};
",
        both("library_item"), both("library_download_lineage"));
    for c in 0..chunks {
        sql.push_str(&format!("LET $o{c} = {};
SELECT VALUE [library_item_id, service, media_id] FROM media_source_identity WHERE library_item_id IN $c{c};
            SELECT VALUE [library_item_id, service, media_id] FROM media_source_identity WHERE library_item_id IN $o{c};
", other(&format!("$c{c}"))));
    }
    sql
}

/// `{ids, c<n>}`: the ids, whole and in chunks of 32.
pub(crate) fn id_params(ids: &[String]) -> (Value, usize) {
    let mut params = serde_json::Map::new();
    let chunks: Vec<&[String]> = ids.chunks(32).collect();
    for (c, chunk) in chunks.iter().enumerate() {
        params.insert(format!("c{c}"), json!(chunk));
    }
    params.insert("ids".into(), json!(ids));
    (Value::Object(params), chunks.len())
}

/// The results of `read` grouped: `sizes[i]` consecutive results flattened into one array each.
pub(crate) fn grouped(results: Vec<Value>, sizes: &[usize]) -> Result<Vec<Value>, SbError> {
    if results.len() != sizes.iter().sum::<usize>() {
        return Err(crate::port_ext::decode("a read answered the wrong number of results"));
    }
    let mut rest = results.into_iter().map(|r| r.as_array().cloned().unwrap_or_default());
    Ok(sizes.iter().map(|&n| Value::Array((0..n).flat_map(|_| rest.next().unwrap_or_default()).collect())).collect())
}

#[derive(Deserialize)]
struct LibraryFacts {
    vv_id: String,
    created_at_ms: i64,
    media_path: Option<String>,
    title: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ItemRowKeyed {
    pub item_id: String,
    #[serde(flatten)]
    pub row: ItemRow,
}

/// The identity the engine names an item by: the lineage service first, then YouTube, Instagram,
/// TikTok, then the smallest media id (as the gallery's hydration does).
fn preferred<'a>(candidates: &'a [(Option<String>, Option<String>)], lineage: Option<&str>) -> Option<&'a (Option<String>, Option<String>)> {
    candidates.iter().min_by_key(|(service, media_id)| {
        let lineage_rank = u8::from(service.as_deref() != lineage);
        let service_rank = match service.as_deref() {
            Some("youtube") => 0_u8,
            Some("instagram") => 1,
            Some("tiktok") => 2,
            _ => 3,
        };
        (lineage_rank, service_rank, media_id.clone(), service.clone())
    })
}

/// Identities of existing library items, keyed by item id, with each item's Sourcebook row.
pub(crate) fn identities(host: &Host, ids: &[String]) -> Result<BTreeMap<String, (ItemIdentity, Option<ItemRow>)>, SbError> {
    Ok(identities_titled(host, ids)?.into_iter().map(|(id, (identity, row, _))| (id, (identity, row))).collect())
}

/// `identities` with each item's library title (WP-0361 title matching).
pub(crate) fn identities_titled(host: &Host, ids: &[String]) -> Result<BTreeMap<String, (ItemIdentity, Option<ItemRow>, Option<String>)>, SbError> {
    let port = host.port();
    let (params, chunks) = id_params(ids);
    let mut results = grouped(port.read(&identity_sql(chunks), params)?, &[1, 1, 3 * chunks])?;
    let mut facts: Vec<LibraryFacts> = serde_json::from_value(results[0].take()).map_err(|e| crate::port_ext::decode(&e.to_string()))?;
    let mut seen = std::collections::HashSet::new();
    facts.retain(|f| seen.insert(f.vv_id.clone()));
    let lineage: Vec<(Option<String>, Option<String>)> = serde_json::from_value(results[1].take()).unwrap_or_default();
    let sources: Vec<(Option<String>, Option<String>, Option<String>)> = serde_json::from_value(results[2].take()).unwrap_or_default();
    let lineage: HashMap<String, Option<String>> = lineage.into_iter().filter_map(|(id, service)| Some((id?, service))).collect();
    let mut by_item: HashMap<String, Vec<(Option<String>, Option<String>)>> = HashMap::new();
    for (item, service, media_id) in sources {
        if let Some(item) = item {
            by_item.entry(item).or_default().push((service, media_id));
        }
    }
    let rows: Vec<ItemRowKeyed> = read_last(port, READ_ITEMS_SQL, json!({"item_ids": ids}))?;
    let mut rows: HashMap<String, ItemRow> = rows.into_iter().map(|r| (r.item_id, r.row)).collect();
    let mut out = BTreeMap::new();
    for fact in facts {
        let candidates = by_item.remove(&fact.vv_id).unwrap_or_default();
        let lineage_service = lineage.get(&fact.vv_id).cloned().flatten();
        let chosen = preferred(&candidates, lineage_service.as_deref()).cloned();
        let row = rows.remove(&fact.vv_id);
        let identity = ItemIdentity {
            item_id: fact.vv_id.clone(),
            media_path: fact.media_path,
            service: chosen.as_ref().and_then(|c| c.0.clone()).or(lineage_service),
            media_id: chosen.and_then(|c| c.1),
            hash: row.as_ref().and_then(|r| r.hash.clone()),
            created_at_ms: fact.created_at_ms,
        };
        out.insert(fact.vv_id, (identity, row, fact.title));
    }
    Ok(out)
}

fn item_id(input: &Value) -> Result<ItemId, SbError> {
    ItemId::try_from(input.get("item_id").and_then(Value::as_str).unwrap_or_default())
}

fn context(op: &OperationId, op_hash: String, actor: &str, actor_verified: bool) -> SaveContext {
    SaveContext {
        save_id: new_uuid(),
        op_id: op.as_str().to_owned(),
        op_hash,
        actor: actor.to_owned(),
        actor_verified,
        at_ms: voxvulgi_kernel::now_ms(),
    }
}

/// Runs a save with the host's gate, port, journal, trace and operation table.
pub(crate) fn host_save(
    host: &Host, command: &'static str, op: &str, actor: &str, items: usize, cancel: &CancelFlag,
    plan_fn: impl FnMut() -> Result<voxvulgi_annotations::PlanOutcome, SbError>, on_stale: OnStale,
) -> Result<SaveResult, SbError> {
    host_save_observed(host, command, op, actor, items, cancel, plan_fn, on_stale, &|_| {})
}

/// `host_save` that also hands each `sourcebook_save` trace row to `on_save` (bulk runs read the
/// gate hold from it, WP-0360 remediation D4).
#[allow(clippy::too_many_arguments)]
pub(crate) fn host_save_observed(
    host: &Host, command: &str, op: &str, actor: &str, items: usize, cancel: &CancelFlag,
    mut plan_fn: impl FnMut() -> Result<voxvulgi_annotations::PlanOutcome, SbError>, on_stale: OnStale, on_save: &dyn Fn(&Value),
) -> Result<SaveResult, SbError> {
    // D9: every album order key a link save writes is unique in its album (all link saves pass here).
    let plan_fn = || match plan_fn()? {
        voxvulgi_annotations::PlanOutcome::Planned(mut plan) if plan.commit_sql == voxvulgi_annotations::LINK_COMMIT_SQL => {
            crate::collections::unique_album_keys(host.port(), &mut plan)?;
            Ok(voxvulgi_annotations::PlanOutcome::Planned(plan))
        }
        other => Ok(other),
    };
    let journal = host.journal();
    let trace = |event: &str, details: Value, level: &str| {
        if event == "sourcebook_save" {
            on_save(&details);
        }
        host.emit(event, details, level)
    };
    let on_state = |state: &'static str| host.operations.set(op, state, cancel);
    let env = SaveEnv {
        gate: host.gate,
        port: host.port(),
        journal: journal.as_deref().map(|j| j as &dyn SaveJournal),
        saves: &host.saves,
        trace: &trace,
        on_state: &on_state,
        actor,
    };
    let result = run_save(&env, command, op, items, cancel, plan_fn, on_stale);
    if let Ok(SaveResult::Applied { plan, .. }) = &result {
        let created = plan.expected.iter().filter(|(_, rev)| *rev == 0).count() as u64;
        // Only sb_item and sb_note rows are counted (tag and link rows are not, WP-0360).
        let counted = plan.commit_sql.contains("'sb_note'") || plan.commit_sql.contains("'sb_item'");
        if created > 0 && counted {
            if let (Ok(mut counts), Some(journal)) = (host.row_counts.lock(), host.journal()) {
                let table = if plan.commit_sql.contains("'sb_note'") { "sb_note" } else { "sb_item" };
                *counts.entry(table.into()).or_insert(0) += created;
                journal.set_row_counts(counts.clone());
            }
        }
    }
    result
}

pub(crate) fn item_get(host: &Host, input: &Value) -> Result<Value, SbError> {
    let id = item_id(input)?;
    let ids = vec![id.as_str().to_owned()];
    let found = identities(host, &ids)?;
    let Some((_, row)) = found.get(id.as_str()) else { return Err(not_found(id.as_str())) };
    let note: Option<NoteRow> = read_at(host.port(), READ_NOTE_SQL, json!({"key": note_key(&id)}), 0)?;
    let (books, sources) = crate::subjects::item_books(host, id.as_str())?;
    Ok(json!({
        "item_id": id.as_str(),
        "note": note.map(|n| json!({"text": n.text, "rev": n.rev, "updated_at_ms": n.updated_at_ms})),
        "hidden_everywhere": row.as_ref().is_some_and(|r| r.hidden_everywhere),
        "item_rev": row.as_ref().map_or(0, |r| r.rev),
        "links": crate::collections::item_links(host, id.as_str())?,
        "books": books, "sources": sources, "brought_in": voxvulgi_adopt::brought_in_answer(host.port(), input)?,
        "events": voxvulgi_calendar::reads::item_events(host.port(), id.as_str())?,
    }))
}

pub(crate) fn note_set(host: &Host, input: &Value, op: &OperationId, actor: &str, actor_verified: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    // Exactly one of item_id and subject_id (WP-0361: a subject's note, VV-0361-TD-022).
    let set = |field: &str| input.get(field).is_some_and(|v| !v.is_null());
    let (field, target) = match (set("subject_id"), set("item_id")) {
        (true, true) => return Err(SbError::invalid_input("Send exactly one of item_id and subject_id.")),
        (true, false) => ("subject_id", crate::subjects::subject(host.port(), &crate::subjects::id_of(input, "subject_id")?)?.subject_id),
        _ => ("item_id", item_id(input)?.as_str().to_owned()),
    };
    let text = input.get("text").and_then(Value::as_str)
        .ok_or_else(|| SbError::invalid_input("Send the note as text (an empty text clears it)."))?;
    let expected_rev = input.get("expected_rev").and_then(Value::as_u64)
        .ok_or_else(|| SbError::invalid_input("Send expected_rev: the note's rev you edited, or 0 when there was no note."))?;
    let normalised = normalise_note_text(text)?;
    let op_hash = canonical_sha256(&json!({
        "command": "sourcebook.note.set", field: target, "text": normalised, "expected_rev": expected_rev,
    }));
    let ctx = context(op, op_hash, actor, actor_verified);
    let ids = vec![target.clone()];
    let plan = || {
        let target = match field {
            "item_id" => NoteTarget::Item(identities(host, &ids)?.remove(&target).ok_or_else(|| not_found(&target))?.0),
            _ => NoteTarget::Subject(target.clone()),
        };
        let current: Option<NoteRow> = read_at(host.port(), READ_NOTE_SQL, json!({"key": target.key()}), 0)?;
        plan_note_set(target, &normalised, expected_rev, current.as_ref(), &ctx)
    };
    match host_save(host, "sourcebook.note.set", op.as_str(), actor, 1, cancel, plan, OnStale::Conflict)? {
        SaveResult::Stored(value) => Ok(value),
        SaveResult::Applied { seqs, plan, saved_at_ms, .. } => Ok(json!({
            field: target,
            "rev": plan.expected.first().map_or(1, |(_, rev)| rev + 1),
            "saved_at_ms": saved_at_ms,
            "journal_seq": seqs.first(),
        })),
    }
}

pub(crate) fn hidden_set(host: &Host, input: &Value, op: &OperationId, actor: &str, actor_verified: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    let ids: Vec<String> = input.get("item_ids").and_then(Value::as_array)
        .ok_or_else(|| SbError::invalid_input("Send item_ids as a list of 1 to 200 item ids."))?
        .iter().map(|v| v.as_str().map(str::trim).map(str::to_owned)
            .ok_or_else(|| SbError::invalid_input("Every item id must be text.")))
        .collect::<Result<_, _>>()?;
    for id in &ids {
        ItemId::try_from(id.as_str())?;
    }
    let hidden = input.get("hidden").and_then(Value::as_bool)
        .ok_or_else(|| SbError::invalid_input("Send hidden as true (hide everywhere) or false (show again)."))?;
    let op_hash = canonical_sha256(&json!({"command": "sourcebook.item.hidden.set", "item_ids": ids, "hidden": hidden}));
    let ctx = context(op, op_hash, actor, actor_verified);
    let mut last_rows: BTreeMap<String, Option<ItemRow>> = BTreeMap::new();
    let plan = || {
        if ids.is_empty() {
            return Err(SbError::invalid_input("Choose at least one item to hide or show."));
        }
        if ids.len() > voxvulgi_annotations::MAX_ITEMS_PER_CHUNK {
            return Err(SbError::new(ErrorCode::TooLarge, format!(
                "Hide or show at most {} items at once ({} were sent).", voxvulgi_annotations::MAX_ITEMS_PER_CHUNK, ids.len(),
            )));
        }
        let found = identities(host, &ids)?;
        let mut items = Vec::with_capacity(ids.len());
        for id in &ids {
            let (identity, row) = found.get(id).ok_or_else(|| not_found(id))?;
            items.push((identity.clone(), row.clone()));
        }
        last_rows = items.iter().map(|(i, r)| (i.item_id.clone(), r.clone())).collect();
        plan_hidden_set(&items, hidden, &ctx)
    };
    let result = host_save(host, "sourcebook.item.hidden.set", op.as_str(), actor, ids.len(), cancel, plan, OnStale::Retry);
    match result? {
        SaveResult::Stored(value) => Ok(value),
        SaveResult::Applied { seqs, plan, retries, .. } => {
            let changed: Vec<&String> = ids.iter().filter(|id| {
                plan.expected.iter().any(|(key, _)| key == *id)
                    || last_rows.get(*id).and_then(|r| r.as_ref()).is_some_and(|r| r.last_op_id.as_deref() == Some(ctx.op_id.as_str()))
            }).collect();
            let unchanged: Vec<&String> = ids.iter().filter(|id| !changed.contains(id)).collect();
            Ok(json!({
                "changed": changed, "unchanged": unchanged,
                "journal_seqs": seqs.first().zip(seqs.last()).map(|(a, b)| json!([a, b])),
                "retries": retries,
            }))
        }
    }
}

/// The item's content hash, through the save sequence (journal kind `item.hash`).
pub(crate) fn hash_set(host: &Host, item: &str, hash: &str) -> Result<Value, SbError> {
    let op = new_uuid();
    let op_id = OperationId::try_from(op.as_str())?;
    let op_hash = canonical_sha256(&json!({"command": "register.hash", "item_id": item, "hash": hash}));
    let ctx = context(&op_id, op_hash, "voxvulgi", true);
    let ids = vec![item.to_owned()];
    let plan = || {
        let found = identities(host, &ids)?;
        let (identity, row) = found.get(item).ok_or_else(|| not_found(item))?;
        plan_hash_set(identity, hash, row.as_ref(), &ctx)
    };
    match host_save(host, "sourcebook.item.hash", &op, "voxvulgi", 1, &CancelFlag::new(), plan, OnStale::Retry)? {
        SaveResult::Stored(value) => Ok(value),
        SaveResult::Applied { seqs, .. } => Ok(json!({"item_id": item, "hash": hash, "journal_seq": seqs.first()})),
    }
}

pub(crate) fn require_operation(operation_id: Option<&str>) -> Result<OperationId, SbError> {
    let text = operation_id.map(str::trim).filter(|t| !t.is_empty())
        .ok_or_else(|| SbError::new(ErrorCode::InvalidInput, "Send operation_id (a UUID, reused on retry) with every change."))?;
    OperationId::try_from(text)
}
