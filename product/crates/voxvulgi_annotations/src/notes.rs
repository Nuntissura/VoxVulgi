//! Notes under the item (decision notes): one note per item, record key `item.<library item id>`,
//! plain text up to 20,000 characters after line endings are normalised; an empty note keeps its row.

use crate::plan::{check_chunk_bytes, commit_sql, draft, identity_key, replay, rows_param, ItemIdentity, PlanOutcome, Replay, SaveContext, WritePlan};
use crate::schema::MAX_NOTE_CHARS;
use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_kernel::{EntryKind, ErrorCode, ItemId, SbError};

/// One item's note row; params `{key}` (see [`note_key`]). Answers the row or NONE.
pub const READ_NOTE_SQL: &str =
    "SELECT text, rev, last_op_id, last_op_hash, updated_at_ms FROM ONLY type::record('sb_note', $key);";

/// The conditional commit for sb_note rows.
pub const NOTE_COMMIT_SQL: &str = commit_sql!("sb_note");

#[derive(Debug, Clone, Deserialize)]
pub struct NoteRow {
    pub text: String,
    pub rev: u64,
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
    pub updated_at_ms: i64,
}

pub fn note_key(item: &ItemId) -> String {
    format!("item.{}", item.as_str())
}

/// `\r\n` and `\r` become `\n`; NUL is refused; more than MAX_NOTE_CHARS characters is TOO_LARGE.
pub fn normalise_note_text(text: &str) -> Result<String, SbError> {
    if text.contains('\0') {
        return Err(SbError::invalid_input("Remove the NUL character from the note and save again."));
    }
    let normalised = text.replace("\r\n", "\n").replace('\r', "\n");
    let chars = normalised.chars().count();
    if chars > MAX_NOTE_CHARS {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("The note has {chars} characters; shorten it to {MAX_NOTE_CHARS} or fewer."),
        ));
    }
    Ok(normalised)
}

fn outcome(item_id: &str, rev: u64, saved_at_ms: Option<i64>) -> Value {
    json!({"item_id": item_id, "rev": rev, "saved_at_ms": saved_at_ms, "journal_seq": null})
}

/// Plan `sourcebook.note.set`. `expected_rev` 0 means "no note yet"; a current rev that differs is
/// REV_CONFLICT before any lock. A replay of the same operation returns the stored outcome.
pub fn plan_note_set(
    item: &ItemIdentity,
    text: &str,
    expected_rev: u64,
    current: Option<&NoteRow>,
    ctx: &SaveContext,
) -> Result<PlanOutcome, SbError> {
    let id = ItemId::try_from(item.item_id.as_str())?;
    let text = normalise_note_text(text)?;
    if let Some(row) = current {
        if replay(row.last_op_id.as_deref(), row.last_op_hash.as_deref(), ctx)? == Replay::Same {
            return Ok(PlanOutcome::AlreadyApplied(outcome(id.as_str(), row.rev, Some(row.updated_at_ms))));
        }
    }
    let current_rev = current.map(|row| row.rev).unwrap_or(0);
    if current_rev != expected_rev {
        return Err(SbError::new(
            ErrorCode::RevConflict,
            format!("The note changed elsewhere (current rev {current_rev}); reload it before saving."),
        ));
    }
    match current {
        Some(row) if row.text == text => {
            return Ok(PlanOutcome::NothingToDo(outcome(id.as_str(), row.rev, Some(row.updated_at_ms))))
        }
        None if text.is_empty() => return Ok(PlanOutcome::NothingToDo(outcome(id.as_str(), 0, None))),
        _ => {}
    }
    let rev = current_rev + 1;
    let key = note_key(&id);
    let mut fields = json!({
        "target_kind": "item",
        "target_id": id.as_str(),
        "text": text,
        "rev": rev,
        "field_save": {"text": ctx.save_id},
        "last_op_id": ctx.op_id,
        "last_op_hash": ctx.op_hash,
        "actor": ctx.actor,
        "updated_at_ms": ctx.at_ms,
    });
    if current.is_none() {
        fields["created_at_ms"] = json!(ctx.at_ms);
    }
    let entries = vec![draft(EntryKind::NoteText, identity_key(item, None), rev, json!(text), ctx)];
    check_chunk_bytes(&entries)?;
    let (params, expected) = rows_param(vec![(key, current_rev, fields)]);
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql: NOTE_COMMIT_SQL, params, expected }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::test_support::{ctx, identity};

    const OP: &str = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";

    fn row(text: &str, rev: u64, op: Option<&str>) -> NoteRow {
        NoteRow { text: text.into(), rev, last_op_id: op.map(str::to_owned), last_op_hash: Some("a".repeat(64)), updated_at_ms: 42 }
    }

    fn planned(outcome: PlanOutcome) -> WritePlan {
        match outcome {
            PlanOutcome::Planned(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        }
    }

    #[test]
    fn wp0359_note_text_normalised_and_limited() {
        assert_eq!(normalise_note_text("a\r\nb\rc\n").unwrap(), "a\nb\nc\n");
        assert_eq!(normalise_note_text("").unwrap(), "");
        assert_eq!(normalise_note_text("x\0y").unwrap_err().code, ErrorCode::InvalidInput);
        let limit = "é".repeat(MAX_NOTE_CHARS);
        assert_eq!(normalise_note_text(&limit).unwrap().chars().count(), MAX_NOTE_CHARS, "characters, not bytes");
        assert_eq!(normalise_note_text(&format!("{limit}x")).unwrap_err().code, ErrorCode::TooLarge);
        // \r\n counts as one character after normalising
        let crlf = format!("{}\r\n", "a".repeat(MAX_NOTE_CHARS - 1));
        assert!(normalise_note_text(&crlf).is_ok());

        let plan = planned(plan_note_set(&identity("i1"), "one\r\ntwo", 0, None, &ctx(OP)).unwrap());
        assert_eq!(plan.params["rows"][0]["fields"]["text"], "one\ntwo");
        assert_eq!(plan.params["rows"][0]["key"], "item.i1");
        assert_eq!(plan.params["rows"][0]["expected_rev"], 0);
        assert_eq!(plan.params["rows"][0]["fields"]["rev"], 1);
        assert_eq!(plan.params["rows"][0]["fields"]["created_at_ms"], 1_764_000_000_000i64);
        assert_eq!(plan.params["rows"][0]["fields"]["field_save"]["text"], ctx(OP).save_id);
        assert_eq!(plan.commit_sql, NOTE_COMMIT_SQL);
        assert_eq!(plan.expected, vec![("item.i1".to_string(), 0)]);

        // clearing a note keeps its row with text ""
        let other = "11111111-2222-4333-8444-555555555555";
        let clear = planned(plan_note_set(&identity("i1"), "", 4, Some(&row("old", 4, Some(other))), &ctx(OP)).unwrap());
        assert_eq!(clear.params["rows"][0]["fields"]["text"], "");
        assert_eq!(clear.params["rows"][0]["fields"]["rev"], 5);
        assert!(clear.params["rows"][0]["fields"].get("created_at_ms").is_none());
        assert_eq!(clear.entries[0].after, json!(""));

        // no note and nothing typed, or the same text: nothing to do, no journal line
        assert!(matches!(plan_note_set(&identity("i1"), "", 0, None, &ctx(OP)).unwrap(), PlanOutcome::NothingToDo(_)));
        assert!(matches!(
            plan_note_set(&identity("i1"), "old", 4, Some(&row("old", 4, Some(other))), &ctx(OP)).unwrap(),
            PlanOutcome::NothingToDo(_)
        ));
        assert_eq!(plan_note_set(&identity("bad id"), "x", 0, None, &ctx(OP)).unwrap_err().code, ErrorCode::InvalidInput);
    }

    #[test]
    fn wp0359_note_stale_rev_conflicts() {
        let other = "11111111-2222-4333-8444-555555555555";
        let err = plan_note_set(&identity("i1"), "new", 2, Some(&row("old", 3, Some(other))), &ctx(OP)).unwrap_err();
        assert_eq!(err.code, ErrorCode::RevConflict);
        assert!(err.message.contains("current rev 3"));
        // expected a note that does not exist
        assert_eq!(plan_note_set(&identity("i1"), "new", 1, None, &ctx(OP)).unwrap_err().code, ErrorCode::RevConflict);
        // expected none while one exists
        assert_eq!(plan_note_set(&identity("i1"), "new", 0, Some(&row("old", 1, Some(other))), &ctx(OP)).unwrap_err().code, ErrorCode::RevConflict);
    }

    #[test]
    fn wp0359_note_same_operation_returns_stored() {
        // the retry carries the old expected_rev; the row already holds this operation
        match plan_note_set(&identity("i1"), "new", 2, Some(&row("new", 3, Some(OP))), &ctx(OP)).unwrap() {
            PlanOutcome::AlreadyApplied(value) => {
                assert_eq!(value, json!({"item_id": "i1", "rev": 3, "saved_at_ms": 42, "journal_seq": null}))
            }
            other => panic!("expected the stored outcome, got {other:?}"),
        }
    }

    #[test]
    fn wp0359_note_operation_reused() {
        let mut stored = row("new", 3, Some(OP));
        stored.last_op_hash = Some("b".repeat(64));
        let err = plan_note_set(&identity("i1"), "other", 3, Some(&stored), &ctx(OP)).unwrap_err();
        assert_eq!(err.code, ErrorCode::OperationReused);
    }
}
