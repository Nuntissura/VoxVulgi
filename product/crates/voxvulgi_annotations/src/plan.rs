//! Plan types shared by notes and items, the conditional-commit shape and its outcome.

use crate::schema::MAX_CHUNK_BYTES;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use voxvulgi_kernel::{EntryDraft, EntryKind, ErrorCode, SbError};

/// What VoxVulgi knows of a library item; journal keys carry it so restore can map items by hash
/// or canonical id (VV-0356-TD-020, TD-023).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemIdentity {
    pub item_id: String,
    pub media_path: Option<String>,
    pub service: Option<String>,
    pub media_id: Option<String>,
    pub hash: Option<String>,
    pub created_at_ms: i64,
}

/// One save: ids made by the host, the operation hash (SHA-256 of the canonical input), who and when.
#[derive(Debug, Clone)]
pub struct SaveContext {
    pub save_id: String,
    pub op_id: String,
    pub op_hash: String,
    pub actor: String,
    pub actor_verified: bool,
    pub at_ms: i64,
}

/// Journal drafts plus one conditional transaction over `params.rows`
/// (`[{key, expected_rev, fields}]`); `expected` lists `(row key, expected rev)` in row order.
#[derive(Debug, Clone)]
pub struct WritePlan {
    pub entries: Vec<EntryDraft>,
    pub commit_sql: &'static str,
    pub params: Value,
    pub expected: Vec<(String, u64)>,
}

#[derive(Debug, Clone)]
pub enum PlanOutcome {
    Planned(WritePlan),
    /// The same operation already applied; the stored outcome, no new journal line.
    AlreadyApplied(Value),
    /// Nothing differs from the wanted state; the outcome, no journal line.
    NothingToDo(Value),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    Applied,
    /// A row's rev differed; nothing was applied. `current` pairs each row key with its rev now.
    Stale { current: Vec<(String, u64)> },
}

/// The conditional commit of the contract's commit_shape, for one table; free text (`$r.text`)
/// is stored through `string::slice` (WP-0372, `voxvulgi_kernel::text`).
macro_rules! commit_sql {
    ($table:literal) => {
        concat!(
            "LET $current = $rows.map(|$r| (SELECT VALUE rev FROM ONLY type::record('",
            $table,
            "', $r.key)) ?? 0); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record('",
            $table,
            "', $r.key) MERGE ",
            voxvulgi_kernel::text_merge!(),
            " RETURN NONE; }; }; RETURN $current;"
        )
    };
    ($table:literal, $setup:literal, $current:literal, $receipt:literal) => {
        concat!(
            $setup, "LET $current = $rows.map(|$r| ", $current,
            "); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record('",
            $table, "', $r.key) MERGE ", voxvulgi_kernel::text_merge!(),
            " RETURN NONE; }; ", $receipt, "}; RETURN $current;"
        )
    };
}
pub(crate) use commit_sql;

/// Read the last statement's result (the current revs) and compare it with the plan.
pub fn commit_outcome(plan: &WritePlan, results: &[Value]) -> Result<CommitOutcome, SbError> {
    let decode = |why: &str| {
        SbError::new(
            ErrorCode::StoreRefused,
            format!("The library store sent a commit answer Sourcebook cannot read ({why}); check Diagnostics."),
        )
    };
    let last = results.last().ok_or_else(|| decode("no result"))?;
    let last = match last {
        Value::Object(map) if map.contains_key("result") => &map["result"],
        other => other,
    };
    let revs = last.as_array().ok_or_else(|| decode("not a list of revs"))?;
    if revs.len() != plan.expected.len() {
        return Err(decode("wrong number of revs"));
    }
    let mut current = Vec::with_capacity(revs.len());
    for (rev, (key, _)) in revs.iter().zip(&plan.expected) {
        let rev = rev.as_u64().ok_or_else(|| decode("a rev is not a whole number"))?;
        current.push((key.clone(), rev));
    }
    if current.iter().zip(&plan.expected).all(|((_, now), (_, want))| now == want) {
        Ok(CommitOutcome::Applied)
    } else {
        Ok(CommitOutcome::Stale { current })
    }
}

/// The journal key of an item kind: item id, media path, service, media id, hash (absent as null).
/// Public from WP-0361 (book lines carry it plus `subject_id`), body unchanged.
pub fn identity_key(identity: &ItemIdentity, hash: Option<&str>) -> Map<String, Value> {
    let mut key = Map::new();
    key.insert("item_id".into(), json!(identity.item_id));
    key.insert("media_path".into(), json!(identity.media_path));
    key.insert("service".into(), json!(identity.service));
    key.insert("media_id".into(), json!(identity.media_id));
    key.insert("hash".into(), json!(hash.or(identity.hash.as_deref())));
    key
}

/// One journal draft of a value kind (public from WP-0361 for `voxvulgi_subjects`).
pub fn draft(kind: EntryKind, key: Map<String, Value>, rev: u64, after: Value, ctx: &SaveContext) -> EntryDraft {
    EntryDraft {
        kind,
        key,
        field: kind.field().unwrap_or_default().to_owned(),
        rev,
        after,
        save_id: ctx.save_id.clone(),
        op_id: Some(ctx.op_id.clone()),
        actor: ctx.actor.clone(),
        actor_verified: ctx.actor_verified,
        at_ms: ctx.at_ms,
    }
}

/// Operation replay against a row's last operation (decision save-sequence, idempotency).
#[derive(Debug, PartialEq, Eq)]
pub enum Replay {
    Other,
    Same,
}

/// Public from WP-0361 for `voxvulgi_subjects`.
pub fn replay(last_op_id: Option<&str>, last_op_hash: Option<&str>, ctx: &SaveContext) -> Result<Replay, SbError> {
    if last_op_id != Some(ctx.op_id.as_str()) {
        return Ok(Replay::Other);
    }
    if last_op_hash == Some(ctx.op_hash.as_str()) {
        Ok(Replay::Same)
    } else {
        Err(SbError::new(
            ErrorCode::OperationReused,
            "This operation_id was already used for a different change; send a new operation_id.",
        ))
    }
}

/// Refuse a chunk whose journal lines would pass MAX_CHUNK_BYTES (estimate: draft JSON plus the
/// line header of about 128 bytes each).
/// Public from WP-0361 for `voxvulgi_subjects`.
pub fn check_chunk_bytes(entries: &[EntryDraft]) -> Result<(), SbError> {
    let bytes: usize = entries
        .iter()
        .map(|e| serde_json::to_vec(e).map(|v| v.len()).unwrap_or(usize::MAX / 2) + 128)
        .sum();
    if bytes > MAX_CHUNK_BYTES {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            format!("This change is too large for one save ({bytes} bytes); save fewer items at once."),
        ));
    }
    Ok(())
}

/// `(params {rows}, expected)` of a conditional commit (public from WP-0361 for `voxvulgi_subjects`).
/// WP-0372: each row's free text moves from `fields` to the guarded `text`
/// (`voxvulgi_kernel::text::split_text`); the fold the tag commit checks (`fold_check`, taken out
/// of `fields`, else `name_fold`) rides as `fold` (guarded) and `fold_raw` (unguarded) for its
/// dual compare (VV-0372-TD-005).
pub fn rows_param(rows: Vec<(String, u64, Value)>) -> (Value, Vec<(String, u64)>) {
    let expected = rows.iter().map(|(key, rev, _)| (key.clone(), *rev)).collect();
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|(key, expected_rev, mut fields)| {
            let check = fields.as_object_mut().and_then(|f| f.remove("fold_check")).or_else(|| fields.get("name_fold").cloned());
            let mut text = Value::Null;
            voxvulgi_kernel::text::split_text(&mut fields, &mut text);
            let mut row = json!({"key": key, "expected_rev": expected_rev, "fields": fields, "text": text});
            if let Some(fold) = check.filter(Value::is_string) {
                row["fold"] = voxvulgi_kernel::text::text_leaves(&fold);
                row["fold_raw"] = fold;
            }
            row
        })
        .collect();
    (json!({ "rows": rows }), expected)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub fn ctx(op: &str) -> SaveContext {
        SaveContext {
            save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(),
            op_id: op.into(),
            op_hash: "a".repeat(64),
            actor: "operator".into(),
            actor_verified: true,
            at_ms: 1_764_000_000_000,
        }
    }

    /// A row's stored view: its fields with its guarded text as the commit stores it (WP-0372).
    pub fn stored(row: &Value) -> Value {
        let mut fields = row["fields"].clone();
        if let Some(map) = fields.as_object_mut() {
            map.extend(voxvulgi_kernel::text::unguarded(&row["text"]));
        }
        fields
    }

    pub fn identity(id: &str) -> ItemIdentity {
        ItemIdentity {
            item_id: id.into(),
            media_path: Some(format!("D_media/{id}.jpg")),
            service: Some("instagram".into()),
            media_id: Some(format!("m{id}")),
            hash: None,
            created_at_ms: 1_700_000_000_000,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(expected: &[(&str, u64)]) -> WritePlan {
        WritePlan {
            entries: vec![],
            commit_sql: commit_sql!("sb_item"),
            params: json!({}),
            expected: expected.iter().map(|(k, r)| (k.to_string(), *r)).collect(),
        }
    }

    #[test]
    fn wp0359_commit_outcome_applied_and_stale() {
        let p = plan(&[("a", 0), ("b", 3)]);
        assert_eq!(commit_outcome(&p, &[Value::Null, Value::Null, json!([0, 3])]).unwrap(), CommitOutcome::Applied);
        assert_eq!(
            commit_outcome(&p, &[json!({"result": [0, 4]})]).unwrap(),
            CommitOutcome::Stale { current: vec![("a".into(), 0), ("b".into(), 4)] }
        );
        for bad in [vec![], vec![json!(null)], vec![json!([0])], vec![json!([0, "3"])], vec![json!([0, -1])]] {
            assert_eq!(commit_outcome(&p, &bad).unwrap_err().code, ErrorCode::StoreRefused, "{bad:?}");
        }
    }

    #[test]
    fn wp0359_commit_sql_is_one_conditional_group() {
        let sql = commit_sql!("sb_note");
        assert!(sql.starts_with("LET $current = $rows.map("));
        assert!(sql.contains("type::record('sb_note', $r.key)"));
        assert!(sql.contains("IF $current == $rows.map(|$r| $r.expected_rev)"));
        assert!(sql.ends_with("RETURN $current;"));
        assert!(!sql.contains("THROW") && !sql.contains("BEGIN") && !sql.contains("COMMIT"));
    }
}
