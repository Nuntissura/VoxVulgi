//! Restore planners (WP-0364, VV-0364-TD-006 and TD-014): write the folded facts of a safety copy
//! into this profile only where this profile has no value (the fill rule), and count the rest.
//!
//! A field of an `sb_item` row has a value on this profile when its `field_save` names the field
//! (it was saved here) or, for `hash`, when the row holds a hash. A note has a value when its
//! `sb_note` row exists. An equal value counts `already`, another value `kept` (never
//! overwritten), a missing value is written and counts `written`. One journal entry per written
//! field, through the normal save sequence; at most 200 items, 200 entries and
//! [`MAX_CHUNK_BYTES`] per chunk.

use crate::items::{is_sha256_hex, ItemRow, ITEM_COMMIT_SQL};
use crate::notes::{normalise_note_text, note_key, NoteRow, NOTE_COMMIT_SQL};
use crate::plan::{check_chunk_bytes, draft, identity_key, replay, rows_param, ItemIdentity, PlanOutcome, Replay, SaveContext, WritePlan};
use crate::schema::{MAX_CHUNK_BYTES, MAX_ITEMS_PER_CHUNK};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{EntryDraft, EntryKind, ErrorCode, ItemId, SbError};

/// The item facts of one source item to restore; `None` means the copy holds no fact for it.
#[derive(Debug, Clone, Default)]
pub struct RestoreItemFields {
    pub hidden_everywhere: Option<bool>,
    pub hash: Option<String>,
    pub removed: Option<bool>,
}

/// Per kind wire name (`note.text`, `item.hidden_everywhere`, `item.hash`, `item.removed`, and
/// from WP-0360 `tag.name`, `tag.state`, `tag.link`, `tag.pos`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct RestoreTally {
    pub written: BTreeMap<String, u64>,
    pub already: BTreeMap<String, u64>,
    pub kept: BTreeMap<String, u64>,
}

impl RestoreTally {
    /// Count one line of `kind` (public from WP-0361 for `voxvulgi_subjects`).
    pub fn count(map: &mut BTreeMap<String, u64>, kind: EntryKind) {
        *map.entry(kind.as_str().to_owned()).or_default() += 1;
    }

    /// Add another chunk's tally.
    pub fn add(&mut self, other: &RestoreTally) {
        for (mine, theirs) in [(&mut self.written, &other.written), (&mut self.already, &other.already), (&mut self.kept, &other.kept)] {
            for (kind, n) in theirs {
                *mine.entry(kind.clone()).or_default() += n;
            }
        }
    }
}

enum Fill {
    Write,
    Already,
    Kept,
}

fn fill(has_value: bool, equal: bool) -> Fill {
    match (has_value, equal) {
        (false, _) => Fill::Write,
        (true, true) => Fill::Already,
        (true, false) => Fill::Kept,
    }
}

pub(crate) fn check_count(items: usize, what: &str) -> Result<(), SbError> {
    if items == 0 {
        return Err(SbError::invalid_input(format!("Send at least one {what} to restore.")));
    }
    if items > MAX_ITEMS_PER_CHUNK {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("Restore at most {MAX_ITEMS_PER_CHUNK} {what}s per save ({items} were sent)."),
        ));
    }
    Ok(())
}

fn check_entries(entries: &[EntryDraft]) -> Result<(), SbError> {
    if entries.len() > MAX_ITEMS_PER_CHUNK {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!(
                "This restore chunk would write {} safety-copy lines; send fewer items so a save holds at most {MAX_ITEMS_PER_CHUNK} lines and {MAX_CHUNK_BYTES} bytes.",
                entries.len()
            ),
        ));
    }
    check_chunk_bytes(entries)
}

pub(crate) fn outcome(rows: Vec<(String, u64, Value)>, entries: Vec<EntryDraft>, commit_sql: &'static str, tally: RestoreTally) -> Result<(PlanOutcome, RestoreTally), SbError> {
    if rows.is_empty() {
        let value = json!({"tally": tally, "journal_seqs": null, "retries": 0});
        return Ok((PlanOutcome::NothingToDo(value), tally));
    }
    check_entries(&entries)?;
    let (params, expected) = rows_param(rows);
    Ok((PlanOutcome::Planned(WritePlan { entries, commit_sql, params, expected }), tally))
}

/// Plan the item facts of 1 to 200 mapped items under the fill rule (decision restore-fill).
pub fn plan_restore_items(items: &[(ItemIdentity, Option<ItemRow>, RestoreItemFields)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_count(items.len(), "item")?;
    let mut seen = BTreeSet::new();
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries) = (Vec::new(), Vec::new());
    for (identity, current, wanted) in items {
        let id = ItemId::try_from(identity.item_id.as_str())?;
        if !seen.insert(id.clone()) {
            return Err(SbError::invalid_input(format!("Item {id} is listed twice; send each item once.")));
        }
        if let Some(hash) = &wanted.hash {
            if !is_sha256_hex(hash) {
                return Err(SbError::invalid_input(format!("The safety copy's hash for item {id} is not 64 lowercase hex characters.")));
            }
        }
        if let Some(row) = current {
            if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
                // This chunk already committed: every fact of the item is there.
                for (kind, present) in [
                    (EntryKind::ItemHidden, wanted.hidden_everywhere.is_some()),
                    (EntryKind::ItemHash, wanted.hash.is_some()),
                    (EntryKind::ItemRemoved, wanted.removed.is_some()),
                ] {
                    if present {
                        RestoreTally::count(&mut tally.already, kind);
                    }
                }
                continue;
            }
        }
        let saved = |field: &str| current.as_ref().is_some_and(|row| row.field_save.contains_key(field));
        let mut fields = serde_json::Map::new();
        let mut written: Vec<(EntryKind, Value)> = Vec::new();
        let mut decide = |kind: EntryKind, has_value: bool, equal: bool, value: Value, tally: &mut RestoreTally| match fill(has_value, equal) {
            Fill::Write => {
                RestoreTally::count(&mut tally.written, kind);
                written.push((kind, value));
            }
            Fill::Already => RestoreTally::count(&mut tally.already, kind),
            Fill::Kept => RestoreTally::count(&mut tally.kept, kind),
        };
        if let Some(hidden) = wanted.hidden_everywhere {
            let now = current.as_ref().map(|r| r.hidden_everywhere).unwrap_or(false);
            decide(EntryKind::ItemHidden, saved("hidden_everywhere"), now == hidden, json!(hidden), &mut tally);
        }
        if let Some(hash) = &wanted.hash {
            let now = current.as_ref().and_then(|r| r.hash.as_deref());
            decide(EntryKind::ItemHash, saved("hash") || now.is_some(), now == Some(hash.as_str()), json!(hash), &mut tally);
        }
        if let Some(removed) = wanted.removed {
            let now = current.as_ref().map(|r| r.removed).unwrap_or(false);
            decide(EntryKind::ItemRemoved, saved("removed"), now == removed, json!(removed), &mut tally);
        }
        if written.is_empty() {
            continue;
        }
        let expected = current.as_ref().map(|row| row.rev).unwrap_or(0);
        let rev = expected + 1;
        let mut field_save = serde_json::Map::new();
        for (kind, value) in &written {
            let field = kind.field().expect("value kind");
            fields.insert(field.to_owned(), value.clone());
            field_save.insert(field.to_owned(), json!(ctx.save_id));
            if *kind == EntryKind::ItemHidden {
                fields.insert("hidden_at_ms".into(), if *value == json!(true) { json!(ctx.at_ms) } else { Value::Null });
            }
        }
        let mut fields = Value::Object(fields);
        fields["item_id"] = json!(id.as_str());
        fields["rev"] = json!(rev);
        fields["field_save"] = Value::Object(field_save);
        fields["last_op_id"] = json!(ctx.op_id);
        fields["last_op_hash"] = json!(ctx.op_hash);
        fields["updated_at_ms"] = json!(ctx.at_ms);
        if current.is_none() {
            fields["item_created_at_ms"] = json!(identity.created_at_ms);
            fields["created_at_ms"] = json!(ctx.at_ms);
            for (field, default) in [("hidden_everywhere", json!(false)), ("removed", json!(false))] {
                if fields.get(field).is_none() {
                    fields[field] = default;
                }
            }
            if fields.get("hidden_at_ms").is_none() {
                fields["hidden_at_ms"] = Value::Null;
            }
            if fields.get("hash").is_none() {
                if let Some(hash) = &identity.hash {
                    fields["hash"] = json!(hash);
                }
            }
        }
        let key_hash = written
            .iter()
            .find(|(kind, _)| *kind == EntryKind::ItemHash)
            .and_then(|(_, v)| v.as_str().map(str::to_owned))
            .or_else(|| current.as_ref().and_then(|r| r.hash.clone()))
            .or_else(|| identity.hash.clone());
        for (kind, value) in written {
            entries.push(draft(kind, identity_key(identity, key_hash.as_deref()), rev, value, ctx));
        }
        rows.push((id.to_string(), expected, fields));
    }
    outcome(rows, entries, ITEM_COMMIT_SQL, tally)
}

/// Plan the notes of 1 to 200 mapped items (`(identity, current note row, folded text)`): a note
/// is written only when this item has no `sb_note` row (an empty folded text restores the row of a
/// cleared note); an existing row counts `already` when its text is equal, else `kept`. Item notes
/// only: subject notes (WP-0361, key `target_kind` 'subject') never reach it (the item folder
/// skips them) and are restored by `voxvulgi_subjects`.
pub fn plan_restore_notes(items: &[(ItemIdentity, Option<NoteRow>, String)], ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally), SbError> {
    check_count(items.len(), "note")?;
    let mut seen = BTreeSet::new();
    let mut tally = RestoreTally::default();
    let (mut rows, mut entries) = (Vec::new(), Vec::new());
    for (identity, current, text) in items {
        let id = ItemId::try_from(identity.item_id.as_str())?;
        if !seen.insert(id.clone()) {
            return Err(SbError::invalid_input(format!("Item {id} is listed twice; send each item once.")));
        }
        let text = normalise_note_text(text)?;
        if let Some(row) = current {
            if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same || row.text == text {
                RestoreTally::count(&mut tally.already, EntryKind::NoteText);
            } else {
                RestoreTally::count(&mut tally.kept, EntryKind::NoteText);
            }
            continue;
        }
        RestoreTally::count(&mut tally.written, EntryKind::NoteText);
        let fields = json!({
            "target_kind": "item",
            "target_id": id.as_str(),
            "text": text,
            "rev": 1,
            "field_save": {"text": ctx.save_id},
            "last_op_id": ctx.op_id,
            "last_op_hash": ctx.op_hash,
            "actor": ctx.actor,
            "updated_at_ms": ctx.at_ms,
            "created_at_ms": ctx.at_ms,
        });
        entries.push(draft(EntryKind::NoteText, identity_key(identity, None), 1, json!(text), ctx));
        rows.push((note_key(&id), 0, fields));
    }
    outcome(rows, entries, NOTE_COMMIT_SQL, tally)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::test_support::{ctx, identity, stored};

    const OP: &str = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";
    const OTHER: &str = "11111111-2222-4333-8444-555555555555";

    fn row(rev: u64, saved: &[&str]) -> ItemRow {
        ItemRow {
            hash: None,
            hidden_everywhere: false,
            rev,
            last_op_id: Some(OTHER.into()),
            last_op_hash: Some("b".repeat(64)),
            removed: false,
            field_save: saved.iter().map(|f| (f.to_string(), "s-old".to_string())).collect(),
        }
    }

    fn note_row(text: &str) -> NoteRow {
        NoteRow { text: text.into(), rev: 2, last_op_id: Some(OTHER.into()), last_op_hash: Some("b".repeat(64)), updated_at_ms: 1 }
    }

    fn all(hidden: bool, hash: &str, removed: bool) -> RestoreItemFields {
        RestoreItemFields { hidden_everywhere: Some(hidden), hash: Some(hash.into()), removed: Some(removed) }
    }

    fn n(map: &BTreeMap<String, u64>, kind: &str) -> u64 {
        map.get(kind).copied().unwrap_or(0)
    }

    fn restore_ctx() -> SaveContext {
        let mut c = ctx(OP);
        c.actor = "restore".into();
        c
    }

    #[test]
    fn wp0364_restore_fill_writes_only_absent_fields() {
        let h = "a".repeat(64);
        // a: no row: every fact written, the new row is complete
        // b: row saved hidden here (hidden kept), hash and removed never saved: written
        // c: row with a hash but no field_save entry for it: the hash counts as this profile's value
        let mut b = row(3, &["hidden_everywhere"]);
        b.hidden_everywhere = false;
        let mut c = row(1, &[]);
        c.hash = Some("c".repeat(64));
        let items = vec![
            (identity("a"), None, all(true, &h, true)),
            (identity("b"), Some(b), all(true, &h, false)),
            (identity("c"), Some(c), RestoreItemFields { hash: Some(h.clone()), ..Default::default() }),
        ];
        let (outcome, tally) = plan_restore_items(&items, &restore_ctx()).unwrap();
        let plan = match outcome {
            PlanOutcome::Planned(p) => p,
            other => panic!("{other:?}"),
        };
        assert_eq!(plan.commit_sql, ITEM_COMMIT_SQL);
        assert_eq!(plan.expected, vec![("a".to_string(), 0), ("b".to_string(), 3)]);
        let rows = plan.params["rows"].as_array().unwrap();
        let a = &rows[0]["fields"];
        assert_eq!((a["hidden_everywhere"].clone(), a["hash"].clone(), a["removed"].clone()), (json!(true), json!(h), json!(true)));
        assert_eq!(a["field_save"], json!({"hidden_everywhere": ctx(OP).save_id, "hash": ctx(OP).save_id, "removed": ctx(OP).save_id}));
        assert_eq!(a["item_created_at_ms"], 1_700_000_000_000i64);
        assert_eq!(a["hidden_at_ms"], 1_764_000_000_000i64);
        assert_eq!(a["rev"], 1);
        let b = &rows[1]["fields"];
        assert!(b.get("hidden_everywhere").is_none(), "the saved hidden value is kept, never overwritten");
        assert_eq!((b["hash"].clone(), b["removed"].clone(), b["rev"].clone()), (json!(h), json!(false), json!(4)));
        assert_eq!(b["field_save"], json!({"hash": ctx(OP).save_id, "removed": ctx(OP).save_id}));
        // one entry per written field, actor restore, rev of the row
        let kinds: Vec<(EntryKind, String)> = plan.entries.iter().map(|e| (e.kind, e.key["item_id"].as_str().unwrap().to_owned())).collect();
        assert_eq!(
            kinds,
            vec![
                (EntryKind::ItemHidden, "a".into()),
                (EntryKind::ItemHash, "a".into()),
                (EntryKind::ItemRemoved, "a".into()),
                (EntryKind::ItemHash, "b".into()),
                (EntryKind::ItemRemoved, "b".into()),
            ]
        );
        assert!(plan.entries.iter().all(|e| e.actor == "restore" && e.key["hash"] == json!(h)));
        assert_eq!(plan.entries[3].rev, 4);
        assert_eq!(n(&tally.written, "item.hash"), 2);
        assert_eq!(n(&tally.written, "item.removed"), 2);
        assert_eq!(n(&tally.written, "item.hidden_everywhere"), 1);
        assert_eq!(n(&tally.kept, "item.hidden_everywhere"), 1);
        assert_eq!(n(&tally.kept, "item.hash"), 1, "c's own hash is kept");

        // notes: written only without a row; an empty folded text restores a cleared note's row
        let notes = vec![(identity("a"), None, "restored\r\ntext".to_string()), (identity("b"), None, String::new()), (identity("c"), Some(note_row("mine")), "old".into())];
        let (outcome, tally) = plan_restore_notes(&notes, &restore_ctx()).unwrap();
        let plan = match outcome {
            PlanOutcome::Planned(p) => p,
            other => panic!("{other:?}"),
        };
        assert_eq!(plan.commit_sql, NOTE_COMMIT_SQL);
        assert_eq!(plan.expected, vec![("item.a".to_string(), 0), ("item.b".to_string(), 0)]);
        assert_eq!(stored(&plan.params["rows"][0])["text"], "restored\ntext");
        assert_eq!(stored(&plan.params["rows"][1])["text"], "");
        assert_eq!(stored(&plan.params["rows"][0])["actor"], "restore");
        assert_eq!(plan.params["rows"][0]["text"]["text"], "~restored\ntext", "free text guarded (WP-0372)");
        assert_eq!(plan.entries.len(), 2);
        assert!(plan.entries.iter().all(|e| e.kind == EntryKind::NoteText && e.rev == 1));
        assert_eq!((n(&tally.written, "note.text"), n(&tally.kept, "note.text")), (2, 1));
    }

    #[test]
    fn wp0364_restore_tally_already_and_kept() {
        let h = "d".repeat(64);
        let mut same = row(5, &["hidden_everywhere", "hash", "removed"]);
        same.hidden_everywhere = true;
        same.hash = Some(h.clone());
        same.removed = true;
        let mut differs = same.clone();
        differs.hidden_everywhere = false;
        differs.hash = Some("e".repeat(64));
        differs.removed = false;
        let items = vec![(identity("s"), Some(same), all(true, &h, true)), (identity("d"), Some(differs), all(true, &h, true))];
        let (outcome, tally) = plan_restore_items(&items, &restore_ctx()).unwrap();
        assert!(matches!(outcome, PlanOutcome::NothingToDo(_)), "nothing written, nothing overwritten");
        for kind in ["item.hidden_everywhere", "item.hash", "item.removed"] {
            assert_eq!((n(&tally.already, kind), n(&tally.kept, kind), n(&tally.written, kind)), (1, 1, 0), "{kind}");
        }
        // the same chunk again after its commit (row carries this operation): already
        let mut done = row(2, &["hidden_everywhere"]);
        done.last_op_id = Some(OP.into());
        done.last_op_hash = Some("a".repeat(64));
        let (outcome, tally) = plan_restore_items(&[(identity("x"), Some(done), RestoreItemFields { hidden_everywhere: Some(true), ..Default::default() })], &restore_ctx()).unwrap();
        assert!(matches!(outcome, PlanOutcome::NothingToDo(_)));
        assert_eq!(n(&tally.already, "item.hidden_everywhere"), 1);
        // notes: equal text already, other text kept
        let notes = vec![(identity("a"), Some(note_row("same")), "same".to_string()), (identity("b"), Some(note_row("mine")), "theirs".to_string())];
        let (outcome, tally) = plan_restore_notes(&notes, &restore_ctx()).unwrap();
        assert!(matches!(outcome, PlanOutcome::NothingToDo(_)));
        assert_eq!((n(&tally.already, "note.text"), n(&tally.kept, "note.text"), n(&tally.written, "note.text")), (1, 1, 0));
        // tallies add up across chunks
        let mut total = RestoreTally::default();
        total.add(&tally);
        total.add(&tally);
        assert_eq!(n(&total.kept, "note.text"), 2);
        // an item listed twice and a bad hash are refused
        let twice = vec![(identity("a"), None, RestoreItemFields::default()), (identity("a"), None, RestoreItemFields::default())];
        assert_eq!(plan_restore_items(&twice, &restore_ctx()).unwrap_err().code, ErrorCode::InvalidInput);
        let bad = vec![(identity("a"), None, RestoreItemFields { hash: Some("XYZ".into()), ..Default::default() })];
        assert_eq!(plan_restore_items(&bad, &restore_ctx()).unwrap_err().code, ErrorCode::InvalidInput);
    }

    #[test]
    fn wp0364_restore_chunk_bytes_limit() {
        let h = "f".repeat(64);
        // 200 items is the item limit
        let items: Vec<_> = (0..200).map(|i| (identity(&format!("i{i:04}")), None, RestoreItemFields { hidden_everywhere: Some(true), ..Default::default() })).collect();
        assert!(matches!(plan_restore_items(&items, &restore_ctx()).unwrap().0, PlanOutcome::Planned(_)));
        let mut over = items.clone();
        over.push((identity("i9999"), None, RestoreItemFields::default()));
        assert_eq!(plan_restore_items(&over, &restore_ctx()).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(plan_restore_items(&[], &restore_ctx()).unwrap_err().code, ErrorCode::InvalidInput);
        // more than 200 lines (three facts each for 100 items) is too large for one save
        let lines: Vec<_> = (0..100).map(|i| (identity(&format!("l{i:04}")), None, all(true, &h, false))).collect();
        assert_eq!(plan_restore_items(&lines, &restore_ctx()).unwrap_err().code, ErrorCode::TooLarge);
        assert!(matches!(plan_restore_items(&lines[..66], &restore_ctx()).unwrap().0, PlanOutcome::Planned(_)));
        // notes: 20 long notes pass 262,144 bytes
        let long = "n".repeat(15_000);
        let notes: Vec<_> = (0..20).map(|i| (identity(&format!("n{i:04}")), None, long.clone())).collect();
        assert_eq!(plan_restore_notes(&notes, &restore_ctx()).unwrap_err().code, ErrorCode::TooLarge);
        assert!(matches!(plan_restore_notes(&notes[..16], &restore_ctx()).unwrap().0, PlanOutcome::Planned(_)));
        let many: Vec<_> = (0..201).map(|i| (identity(&format!("m{i:04}")), None, "x".to_string())).collect();
        assert_eq!(plan_restore_notes(&many, &restore_ctx()).unwrap_err().code, ErrorCode::TooLarge);
    }
}
