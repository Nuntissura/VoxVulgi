//! `sb_item` (record key = the library item id): Hide everywhere and the item hash.

use crate::plan::{check_chunk_bytes, commit_sql, draft, identity_key, replay, rows_param, ItemIdentity, PlanOutcome, Replay, SaveContext, WritePlan};
use crate::schema::MAX_ITEMS_PER_CHUNK;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{EntryKind, ErrorCode, ItemId, SbError};

/// sb_item rows for `$item_ids` (strings); each answer row carries `item_id`. Missing rows are absent.
pub const READ_ITEMS_SQL: &str = "SELECT item_id, hash, hidden_everywhere, removed, field_save, rev, last_op_id, last_op_hash FROM $item_ids.map(|$i| type::record('sb_item', $i));";

/// The conditional commit for sb_item rows.
pub const ITEM_COMMIT_SQL: &str = commit_sql!("sb_item");

#[derive(Debug, Clone, Deserialize)]
pub struct ItemRow {
    pub hash: Option<String>,
    #[serde(default)]
    pub hidden_everywhere: bool,
    pub rev: u64,
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
    /// WP-0364: set by the removal check (`item.removed`).
    #[serde(default, deserialize_with = "null_as_default")]
    pub removed: bool,
    /// The save id of the last save of each field (`hidden_everywhere`, `hash`, `removed`); a field
    /// without an entry was never saved on this profile (restore's fill rule, VV-0364-TD-014).
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
}

/// A field the store answers as null reads as its default (rows written before WP-0364).
fn null_as_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(deserializer: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Fields every new sb_item row gets once (item_created_at_ms is copied from the library row).
fn new_row_fields(fields: &mut Value, identity: &ItemIdentity, ctx: &SaveContext) {
    fields["item_created_at_ms"] = json!(identity.created_at_ms);
    fields["removed"] = json!(false);
    fields["created_at_ms"] = json!(ctx.at_ms);
}

/// Plan `sourcebook.item.hidden.set` for 1 to 200 items. Items already in the wanted state are left
/// out and reported unchanged; one journal entry per changed item.
pub fn plan_hidden_set(items: &[(ItemIdentity, Option<ItemRow>)], hidden: bool, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    if items.is_empty() {
        return Err(SbError::invalid_input("Choose at least one item to hide or show."));
    }
    if items.len() > MAX_ITEMS_PER_CHUNK {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("Hide or show at most {MAX_ITEMS_PER_CHUNK} items at once ({} were sent).", items.len()),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut applied = Vec::new();
    let mut unchanged = Vec::new();
    let mut rows = Vec::new();
    let mut entries = Vec::new();
    for (identity, current) in items {
        let id = ItemId::try_from(identity.item_id.as_str())?;
        if !seen.insert(id.clone()) {
            return Err(SbError::invalid_input(format!("Item {id} is listed twice; send each item once.")));
        }
        if let Some(row) = current {
            if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
                applied.push(id.to_string());
                continue;
            }
        }
        if current.as_ref().map(|row| row.hidden_everywhere).unwrap_or(false) == hidden {
            unchanged.push(id.to_string());
            continue;
        }
        let expected = current.as_ref().map(|row| row.rev).unwrap_or(0);
        let rev = expected + 1;
        let mut fields = json!({
            "item_id": id.as_str(),
            "hidden_everywhere": hidden,
            "hidden_at_ms": if hidden { json!(ctx.at_ms) } else { Value::Null },
            "rev": rev,
            "field_save": {"hidden_everywhere": ctx.save_id},
            "last_op_id": ctx.op_id,
            "last_op_hash": ctx.op_hash,
            "updated_at_ms": ctx.at_ms,
        });
        if current.is_none() {
            new_row_fields(&mut fields, identity, ctx);
            if let Some(hash) = &identity.hash {
                fields["hash"] = json!(hash);
            }
        }
        let known_hash = current.as_ref().and_then(|row| row.hash.as_deref());
        let key = identity_key(identity, identity.hash.as_deref().or(known_hash));
        entries.push(draft(EntryKind::ItemHidden, key, rev, json!(hidden), ctx));
        rows.push((id.to_string(), expected, fields));
    }
    if rows.is_empty() {
        let value = json!({"changed": applied, "unchanged": unchanged, "journal_seqs": null, "retries": 0});
        return Ok(if applied.is_empty() { PlanOutcome::NothingToDo(value) } else { PlanOutcome::AlreadyApplied(value) });
    }
    check_chunk_bytes(&entries)?;
    let (params, expected) = rows_param(rows);
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql: ITEM_COMMIT_SQL, params, expected }))
}

pub(crate) fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Plan the item's content hash (register-by-hash, journal kind `item.hash`).
pub fn plan_hash_set(item: &ItemIdentity, hash: &str, current: Option<&ItemRow>, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let id = ItemId::try_from(item.item_id.as_str())?;
    if !is_sha256_hex(hash) {
        return Err(SbError::invalid_input("Send the hash as 64 lowercase hex characters (SHA-256)."));
    }
    let stored = |rev: u64| json!({"item_id": id.as_str(), "hash": hash, "rev": rev});
    if let Some(row) = current {
        if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
            return Ok(PlanOutcome::AlreadyApplied(stored(row.rev)));
        }
        if row.hash.as_deref() == Some(hash) {
            return Ok(PlanOutcome::NothingToDo(stored(row.rev)));
        }
    }
    let expected = current.map(|row| row.rev).unwrap_or(0);
    let rev = expected + 1;
    let mut fields = json!({
        "item_id": id.as_str(),
        "hash": hash,
        "rev": rev,
        "field_save": {"hash": ctx.save_id},
        "last_op_id": ctx.op_id,
        "last_op_hash": ctx.op_hash,
        "updated_at_ms": ctx.at_ms,
    });
    if current.is_none() {
        new_row_fields(&mut fields, item, ctx);
        fields["hidden_everywhere"] = json!(false);
        fields["hidden_at_ms"] = Value::Null;
    }
    let entries = vec![draft(EntryKind::ItemHash, identity_key(item, Some(hash)), rev, json!(hash), ctx)];
    check_chunk_bytes(&entries)?;
    let (params, expected) = rows_param(vec![(id.to_string(), expected, fields)]);
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql: ITEM_COMMIT_SQL, params, expected }))
}

/// Check 1 to [`MAX_ITEMS_PER_CHUNK`] items, each listed once; `what` names the action.
fn check_items<T>(items: &[(ItemIdentity, Option<ItemRow>, T)], what: &str) -> Result<Vec<ItemId>, SbError> {
    if items.is_empty() {
        return Err(SbError::invalid_input(format!("Choose at least one item to {what}.")));
    }
    if items.len() > MAX_ITEMS_PER_CHUNK {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("Send at most {MAX_ITEMS_PER_CHUNK} items to {what} at once ({} were sent).", items.len()),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut ids = Vec::with_capacity(items.len());
    for (identity, _, _) in items {
        let id = ItemId::try_from(identity.item_id.as_str())?;
        if !seen.insert(id.clone()) {
            return Err(SbError::invalid_input(format!("Item {id} is listed twice; send each item once.")));
        }
        ids.push(id);
    }
    Ok(ids)
}

/// A new sb_item row's fields beside the changed one: created times, visible, not removed, the
/// identity's hash when known.
fn new_item_row(fields: &mut Value, identity: &ItemIdentity, ctx: &SaveContext) {
    new_row_fields(fields, identity, ctx);
    if fields.get("hidden_everywhere").is_none() {
        fields["hidden_everywhere"] = json!(false);
        fields["hidden_at_ms"] = Value::Null;
    }
    if fields.get("hash").is_none() {
        if let Some(hash) = &identity.hash {
            fields["hash"] = json!(hash);
        }
    }
}

fn batch_outcome(rows: Vec<(String, u64, Value)>, entries: Vec<voxvulgi_kernel::EntryDraft>, applied: Vec<String>, unchanged: Vec<String>) -> Result<PlanOutcome, SbError> {
    if rows.is_empty() {
        let value = json!({"changed": applied, "unchanged": unchanged, "journal_seqs": null, "retries": 0});
        return Ok(if applied.is_empty() { PlanOutcome::NothingToDo(value) } else { PlanOutcome::AlreadyApplied(value) });
    }
    check_chunk_bytes(&entries)?;
    let (params, expected) = rows_param(rows);
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql: ITEM_COMMIT_SQL, params, expected }))
}

/// Plan the removal check's marks (VV-0364-TD-006, TD-019) for 1 to 200 items: `(identity, row,
/// removed)`. Items already in that state (no row counts as not removed) are left out; one
/// `item.removed` entry per change. A new row takes `item_created_at_ms` from the identity (the
/// caller passes 0 when the library row is gone).
pub fn plan_removed_set(items: &[(ItemIdentity, Option<ItemRow>, bool)], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids = check_items(items, "mark removed")?;
    let (mut applied, mut unchanged, mut rows, mut entries) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ((identity, current, removed), id) in items.iter().zip(ids) {
        if let Some(row) = current {
            if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
                applied.push(id.to_string());
                continue;
            }
        }
        if current.as_ref().map(|row| row.removed).unwrap_or(false) == *removed {
            unchanged.push(id.to_string());
            continue;
        }
        let expected = current.as_ref().map(|row| row.rev).unwrap_or(0);
        let rev = expected + 1;
        let mut fields = json!({
            "item_id": id.as_str(),
            "removed": removed,
            "rev": rev,
            "field_save": {"removed": ctx.save_id},
            "last_op_id": ctx.op_id,
            "last_op_hash": ctx.op_hash,
            "updated_at_ms": ctx.at_ms,
        });
        if current.is_none() {
            new_item_row(&mut fields, identity, ctx);
            fields["removed"] = json!(removed);
        }
        let known_hash = current.as_ref().and_then(|row| row.hash.as_deref());
        let key = identity_key(identity, identity.hash.as_deref().or(known_hash));
        entries.push(draft(EntryKind::ItemRemoved, key, rev, json!(removed), ctx));
        rows.push((id.to_string(), expected, fields));
    }
    batch_outcome(rows, entries, applied, unchanged)
}

/// Plan content hashes for 1 to 200 items (`(identity, row, hash)`), the chunk form of
/// [`plan_hash_set`]: items whose row already holds that hash are left out; one `item.hash` entry
/// per change.
pub fn plan_hashes_set(items: &[(ItemIdentity, Option<ItemRow>, String)], ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let ids = check_items(items, "hash")?;
    if items.iter().any(|(_, _, hash)| !is_sha256_hex(hash)) {
        return Err(SbError::invalid_input("Send each hash as 64 lowercase hex characters (SHA-256)."));
    }
    let (mut applied, mut unchanged, mut rows, mut entries) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ((identity, current, hash), id) in items.iter().zip(ids) {
        if let Some(row) = current {
            if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
                applied.push(id.to_string());
                continue;
            }
            if row.hash.as_deref() == Some(hash.as_str()) {
                unchanged.push(id.to_string());
                continue;
            }
        }
        let expected = current.as_ref().map(|row| row.rev).unwrap_or(0);
        let rev = expected + 1;
        let mut fields = json!({
            "item_id": id.as_str(),
            "hash": hash,
            "rev": rev,
            "field_save": {"hash": ctx.save_id},
            "last_op_id": ctx.op_id,
            "last_op_hash": ctx.op_hash,
            "updated_at_ms": ctx.at_ms,
        });
        if current.is_none() {
            new_item_row(&mut fields, identity, ctx);
        }
        entries.push(draft(EntryKind::ItemHash, identity_key(identity, Some(hash)), rev, json!(hash), ctx));
        rows.push((id.to_string(), expected, fields));
    }
    batch_outcome(rows, entries, applied, unchanged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::test_support::{ctx, identity};

    const OP: &str = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";
    const OTHER: &str = "11111111-2222-4333-8444-555555555555";

    fn row(hidden: bool, rev: u64, op: &str) -> ItemRow {
        ItemRow { hash: None, hidden_everywhere: hidden, rev, last_op_id: Some(op.into()), last_op_hash: Some("a".repeat(64)), removed: false, field_save: BTreeMap::new() }
    }

    fn planned(outcome: PlanOutcome) -> WritePlan {
        match outcome {
            PlanOutcome::Planned(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        }
    }

    #[test]
    fn wp0359_hide_unchanged_items_left_out() {
        let items = vec![
            (identity("a"), None),                       // new row, changes
            (identity("b"), Some(row(true, 2, OTHER))),  // already hidden
            (identity("c"), Some(row(false, 5, OTHER))), // changes
        ];
        let plan = planned(plan_hidden_set(&items, true, &ctx(OP)).unwrap());
        assert_eq!(plan.entries.len(), 2);
        assert_eq!(plan.expected, vec![("a".to_string(), 0), ("c".to_string(), 5)]);
        assert_eq!(plan.commit_sql, ITEM_COMMIT_SQL);
        let rows = plan.params["rows"].as_array().unwrap();
        assert_eq!(rows[0]["fields"]["rev"], 1);
        assert_eq!(rows[0]["fields"]["item_created_at_ms"], 1_700_000_000_000i64, "copied from the library row");
        assert_eq!(rows[0]["fields"]["removed"], false);
        assert_eq!(rows[0]["fields"]["hidden_at_ms"], 1_764_000_000_000i64);
        assert_eq!(rows[1]["fields"]["rev"], 6);
        assert!(rows[1]["fields"].get("item_created_at_ms").is_none(), "only when the row is first written");
        assert_eq!(rows[1]["fields"]["field_save"], json!({"hidden_everywhere": ctx(OP).save_id}));

        // unhide is the same command with hidden false
        let back = planned(plan_hidden_set(&[(identity("b"), Some(row(true, 2, OTHER)))], false, &ctx(OP)).unwrap());
        assert_eq!(back.params["rows"][0]["fields"]["hidden_everywhere"], false);
        assert_eq!(back.params["rows"][0]["fields"]["hidden_at_ms"], Value::Null);
        assert_eq!(back.entries[0].after, json!(false));

        // all in the wanted state: nothing to do, unchanged listed
        match plan_hidden_set(&[(identity("b"), Some(row(false, 2, OTHER))), (identity("z"), None)], false, &ctx(OP)).unwrap() {
            PlanOutcome::NothingToDo(v) => {
                assert_eq!(v["changed"], json!([]));
                assert_eq!(v["unchanged"], json!(["b", "z"]));
            }
            other => panic!("{other:?}"),
        }
        // a replay of the same operation returns the stored outcome without lines
        match plan_hidden_set(&[(identity("c"), Some(row(true, 6, OP)))], true, &ctx(OP)).unwrap() {
            PlanOutcome::AlreadyApplied(v) => assert_eq!(v["changed"], json!(["c"])),
            other => panic!("{other:?}"),
        }
        let mut reused = row(false, 6, OP);
        reused.last_op_hash = Some("b".repeat(64));
        assert_eq!(plan_hidden_set(&[(identity("c"), Some(reused))], true, &ctx(OP)).unwrap_err().code, ErrorCode::OperationReused);
        assert_eq!(
            plan_hidden_set(&[(identity("a"), None), (identity("a"), None)], true, &ctx(OP)).unwrap_err().code,
            ErrorCode::InvalidInput
        );
    }

    #[test]
    fn wp0359_hide_chunk_limit_200() {
        assert_eq!(plan_hidden_set(&[], true, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        let make = |n: usize| (0..n).map(|i| (identity(&format!("item{i:04}")), None)).collect::<Vec<_>>();
        let plan = planned(plan_hidden_set(&make(200), true, &ctx(OP)).unwrap());
        assert_eq!(plan.entries.len(), 200);
        assert_eq!(plan.params["rows"].as_array().unwrap().len(), 200);
        assert_eq!(plan_hidden_set(&make(201), true, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        // 200 items with very long paths pass the chunk byte limit
        let long: Vec<_> = (0..200)
            .map(|i| {
                let mut id = identity(&format!("item{i:04}"));
                id.media_path = Some("p".repeat(2_000));
                (id, None)
            })
            .collect();
        assert_eq!(plan_hidden_set(&long, true, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
    }

    #[test]
    fn wp0359_plan_entries_carry_identity_keys() {
        let mut ident = identity("i9");
        ident.hash = Some("c".repeat(64));
        let plan = planned(plan_hidden_set(&[(ident.clone(), None)], true, &ctx(OP)).unwrap());
        let entry = &plan.entries[0];
        assert_eq!(entry.kind, EntryKind::ItemHidden);
        assert_eq!(entry.field, "hidden_everywhere");
        assert_eq!(entry.rev, 1);
        assert_eq!(entry.op_id.as_deref(), Some(OP));
        assert_eq!(entry.actor, "operator");
        assert!(entry.actor_verified);
        assert_eq!(
            serde_json::Value::Object(entry.key.clone()),
            json!({"item_id": "i9", "media_path": "D_media/i9.jpg", "service": "instagram", "media_id": "mi9", "hash": "c".repeat(64)})
        );
        // absent values are null; a known row hash fills the key
        let mut bare = identity("i8");
        bare.media_path = None;
        bare.service = None;
        bare.media_id = None;
        let mut known = row(false, 1, OTHER);
        known.hash = Some("d".repeat(64));
        let plan = planned(plan_hidden_set(&[(bare.clone(), Some(known))], true, &ctx(OP)).unwrap());
        assert_eq!(
            serde_json::Value::Object(plan.entries[0].key.clone()),
            json!({"item_id": "i8", "media_path": null, "service": null, "media_id": null, "hash": "d".repeat(64)})
        );
        // note entries carry the same item key, nothing else
        let note = match crate::notes::plan_note_set(&ident, "hi", 0, None, &ctx(OP)).unwrap() {
            PlanOutcome::Planned(p) => p,
            other => panic!("{other:?}"),
        };
        assert_eq!(note.entries[0].kind, EntryKind::NoteText);
        assert_eq!(note.entries[0].field, "text");
        assert_eq!(note.entries[0].key, plan_hidden_set(&[(ident.clone(), None)], true, &ctx(OP)).map(|o| match o {
            PlanOutcome::Planned(p) => p.entries[0].key.clone(),
            _ => unreachable!(),
        }).unwrap());
        // hash plan: the new hash in key and after; a new row starts visible
        let hash = "e".repeat(64);
        let plan = planned(plan_hash_set(&bare, &hash, None, &ctx(OP)).unwrap());
        assert_eq!(plan.entries[0].kind, EntryKind::ItemHash);
        assert_eq!(plan.entries[0].key["hash"], json!(hash));
        assert_eq!(plan.entries[0].after, json!(hash));
        assert_eq!(plan.params["rows"][0]["fields"]["hidden_everywhere"], false);
        assert!(matches!(plan_hash_set(&bare, &hash, Some(&ItemRow { hash: Some(hash.clone()), ..row(false, 1, OTHER) }), &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        assert_eq!(plan_hash_set(&bare, &"E".repeat(64), None, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
    }

    #[test]
    fn wp0364_item_row_reads_removed_and_field_save() {
        let row: ItemRow = serde_json::from_value(json!({"hash": null, "hidden_everywhere": true, "rev": 3, "last_op_id": null, "last_op_hash": null,
            "removed": true, "field_save": {"hidden_everywhere": "s1", "removed": "s2"}})).unwrap();
        assert!(row.removed);
        assert_eq!(row.field_save.get("removed").map(String::as_str), Some("s2"));
        // rows written before WP-0364: the fields are absent or null
        for old in [json!({"rev": 1, "hash": null, "last_op_id": null, "last_op_hash": null}),
                    json!({"rev": 1, "hash": null, "last_op_id": null, "last_op_hash": null, "removed": null, "field_save": null})] {
            let row: ItemRow = serde_json::from_value(old).unwrap();
            assert!(!row.removed && row.field_save.is_empty());
        }
        assert!(READ_ITEMS_SQL.contains("removed") && READ_ITEMS_SQL.contains("field_save"));
    }

    #[test]
    fn wp0364_plan_removed_set_unchanged_left_out() {
        let mut removed_row = row(false, 4, OTHER);
        removed_row.removed = true;
        let mut gone = identity("g");
        gone.created_at_ms = 0;
        gone.media_path = None;
        gone.hash = Some("f".repeat(64));
        let items = vec![
            (identity("a"), Some(row(false, 2, OTHER)), true), // marks removed
            (identity("b"), Some(removed_row.clone()), true),   // already removed
            (identity("c"), None, false),                       // no row: not removed already
            (identity("d"), Some(removed_row), false),          // back to present
            (gone, None, true),                                 // library row gone: new row
        ];
        let plan = planned(plan_removed_set(&items, &ctx(OP)).unwrap());
        assert_eq!(plan.expected, vec![("a".to_string(), 2), ("d".to_string(), 4), ("g".to_string(), 0)]);
        assert_eq!(plan.entries.len(), 3);
        assert!(plan.entries.iter().all(|e| e.kind == EntryKind::ItemRemoved && e.field == "removed"));
        assert_eq!(plan.entries.iter().map(|e| e.after.clone()).collect::<Vec<_>>(), vec![json!(true), json!(false), json!(true)]);
        let rows = plan.params["rows"].as_array().unwrap();
        assert_eq!(rows[0]["fields"]["removed"], true);
        assert_eq!(rows[0]["fields"]["field_save"], json!({"removed": ctx(OP).save_id}));
        assert!(rows[0]["fields"].get("item_created_at_ms").is_none());
        assert_eq!(rows[1]["fields"]["removed"], false);
        assert_eq!(rows[2]["fields"]["removed"], true, "a new row keeps the mark");
        assert_eq!(rows[2]["fields"]["item_created_at_ms"], 0);
        assert_eq!(rows[2]["fields"]["hidden_everywhere"], false);
        assert_eq!(rows[2]["fields"]["hash"], json!("f".repeat(64)));
        assert_eq!(plan.entries[2].key["media_path"], Value::Null);
        assert_eq!(plan.entries[2].key["hash"], json!("f".repeat(64)));
        // all unchanged: nothing to do
        match plan_removed_set(&[(identity("c"), None, false)], &ctx(OP)).unwrap() {
            PlanOutcome::NothingToDo(v) => assert_eq!(v["unchanged"], json!(["c"])),
            other => panic!("{other:?}"),
        }
        assert_eq!(plan_removed_set(&[], &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        let many: Vec<_> = (0..201).map(|i| (identity(&format!("r{i:04}")), None, true)).collect();
        assert_eq!(plan_removed_set(&many, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(planned(plan_removed_set(&many[..200], &ctx(OP)).unwrap()).entries.len(), 200);
    }

    #[test]
    fn wp0364_plan_hashes_set_chunk_200() {
        let hash = |i: usize| format!("{i:064x}");
        let make = |n: usize| (0..n).map(|i| (identity(&format!("h{i:04}")), None, hash(i))).collect::<Vec<_>>();
        let plan = planned(plan_hashes_set(&make(200), &ctx(OP)).unwrap());
        assert_eq!(plan.entries.len(), 200);
        assert!(plan.entries.iter().enumerate().all(|(i, e)| e.kind == EntryKind::ItemHash && e.after == json!(hash(i)) && e.key["hash"] == json!(hash(i))));
        assert_eq!(plan.params["rows"][0]["fields"]["field_save"], json!({"hash": ctx(OP).save_id}));
        assert_eq!(plan.params["rows"][0]["fields"]["removed"], false);
        assert_eq!(plan_hashes_set(&make(201), &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(plan_hashes_set(&[], &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        // the same hash is left out; a new hash replaces another
        let mut same = row(false, 2, OTHER);
        same.hash = Some(hash(1));
        let mut other = row(true, 5, OTHER);
        other.hash = Some(hash(9));
        let plan = planned(plan_hashes_set(&[(identity("x"), Some(same), hash(1)), (identity("y"), Some(other), hash(2))], &ctx(OP)).unwrap());
        assert_eq!(plan.expected, vec![("y".to_string(), 5)]);
        assert!(plan.params["rows"][0]["fields"].get("hidden_everywhere").is_none(), "an existing row keeps its other fields");
        let bad = vec![(identity("z"), None, "A".repeat(64))];
        assert_eq!(plan_hashes_set(&bad, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
        let twice = vec![(identity("z"), None, hash(1)), (identity("z"), None, hash(2))];
        assert_eq!(plan_hashes_set(&twice, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
    }
}
