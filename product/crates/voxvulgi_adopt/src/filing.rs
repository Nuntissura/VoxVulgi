//! A Sourcebook home change reserves the hash, renames outside the write gate,
//! then changes the library, every find and the requested book links together.
use std::{collections::BTreeMap, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
pub use voxvulgi_handoff::filing::folder;
use voxvulgi_kernel::{store_ext::read_last, ErrorCode, SbError, StorePort};

use crate::rows::normal_item_id;

#[path = "filing_checked.rs"]
mod checked;
pub use checked::{
    confirm_sorter, move_readback, move_status, preview_move, preview_undo, BookLink, FilingPreview, LinkAction, LinkChange,
    LinkPreview, MoveReadback, MoveReceipt, MoveState, UndoPreview,
};

#[derive(Serialize, Deserialize, PartialEq)]
struct Request {
    item_id: String,
    bucket_id: Option<String>,
    revision: u64,
    operation_id: String,
    actor: String,
    subject_id: Option<String>,
    old_subject_id: Option<String>,
    #[serde(default)]
    undo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked: Option<FilingPreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    undo_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    actor_verified: Option<bool>,
}

#[derive(Serialize, Deserialize)]
struct Intent {
    request: Request,
    hash: String,
    ext: String,
    old: String,
    new: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked_receipt: Option<MoveReceipt>,
}

fn conflict() -> SbError {
    SbError::new(ErrorCode::RevConflict, "The image home or owner changed. Refresh Sourcebook and check the pending move.")
}

fn review(e: impl std::fmt::Display) -> SbError {
    SbError::new(ErrorCode::StoreRefused, format!("Check the Sourcebook image before retrying the move ({e})."))
}

fn key(op: &str) -> String {
    hex::encode(Sha256::digest(op.as_bytes()))
}

pub fn owned(port: &dyn StorePort) -> Result<Vec<Value>, SbError> {
    let rows: Vec<Value> = read_last(port, r"
        SELECT item_id, scrape_id, (type::record('sb_home', scrape_id).bucket_id ?? NULL) AS bucket_id,
            (type::record('sb_home', scrape_id).revision ?? 0) AS revision
        FROM sb_fetched WHERE state = 'registered' AND how = 'stored' AND item_id != NULL;", json!({}))?;
    let mut items = BTreeMap::new();
    for mut row in rows {
        let hash = row["scrape_id"].as_str().ok_or_else(conflict)?.to_owned();
        let id = normal_item_id(row["item_id"].as_str().ok_or_else(conflict)?);
        row["item_id"] = json!(id);
        if items.insert(hash, row.clone()).is_some_and(|prev| prev != row) {
            return Err(conflict());
        }
    }
    Ok(items.into_values().collect())
}

const CHECK: &str = r"
LET $home = type::record('sb_home', $hash);
LET $move_row = type::record('sb_home_move', $digest);
LET $old_path = string::slice($before, 1);
LET $new_path = string::slice($after, 1);
LET $items = SELECT id, vv_id, media_path, created_at_ms, file_status FROM library_item
    WHERE media_path.?.lowercase() IN [string::lowercase($old_path), string::lowercase($new_path)];
LET $owner = SELECT VALUE item_id FROM sb_item WHERE hash = $hash AND removed != true AND <string>item_id = <string>$item;
LET $captures = SELECT VALUE fetch_id FROM sb_fetched WHERE scrape_id = $hash AND state = 'registered'
    AND how = 'stored' AND <string>item_id = <string>$item AND store_path = string::slice($prev, 1);
LET $subjects = SELECT VALUE subject_id FROM $links.map(|$s| type::record('sb_subject', $s)) WHERE sb_state = 'active';
LET $can_restore = array::len($items) = 1 AND $items[0].media_path = $old_path AND <string>$items[0].vv_id = <string>$item
    AND ($items[0].file_status ?? 'available') = 'available'
    AND array::len($owner) = 1 AND array::len($captures) > 0
    AND ($home.revision ?? 0) = $expected;
LET $can_move = $can_restore AND array::len($subjects) = array::len($links);
";

const RESERVE: &str = r"
LET $ready = $can_move AND ($home.pending ?? '') = '' AND $move_row.intent = NONE;
IF $ready {
    CREATE $move_row SET intent = string::slice($payload, 1), finished = false RETURN NONE;
    UPSERT $home SET pending = $digest, store_path = string::slice($prev, 1), revision = $expected RETURN NONE;
};
RETURN $ready;
";

const FINISH: &str = r"
LET $ready = $can_move AND $home.pending = $digest AND $move_row.finished = false;
IF $ready {
    LET $lib = $items[0].id;
    LET $target_visible = IF $target = NULL { false } ELSE {
        type::record('sb_book_item', $target_key).in_book = true
        AND type::record('sb_book_item', $target_key).hidden_in_book != true
    };
    UPDATE $lib SET media_path = $new_path RETURN NONE;
    UPDATE sb_fetched SET store_path = string::slice($dest, 1), rev = rev + 1 WHERE scrape_id = $hash RETURN NONE;
    IF $former != NULL AND $former != $target AND ($undo = false OR ($home.target_was_visible ?? false) = false) {
        UPDATE type::record('sb_book_item', $former_key) SET hidden_in_book = true, rev = rev + 1,
            field_save.book_hidden = $digest, last_op_id = NONE, last_op_hash = NONE RETURN NONE;
    };
    IF $target != NULL AND $target_visible = false AND type::record('sb_book_item', $target_key).basis.added = true {
        UPDATE type::record('sb_book_item', $target_key) SET hidden_in_book = false, in_book = true,
            rev = rev + 1, field_save.book_hidden = $digest, last_op_id = NONE, last_op_hash = NONE
            WHERE hidden_in_book = true OR in_book != true RETURN NONE;
    } ELSE IF $target != NULL AND $target_visible = false {
        LET $created = $items[0].created_at_ms;
        UPSERT type::record('sb_book_item', $target_key) SET subject_id = $target, item_id = $item,
            basis = {sources: (basis.sources ?? []), group_sources: (basis.group_sources ?? []), added: true},
            in_book = true, hidden_in_book = false, item_created_at_ms = $created, created_at_ms = created_at_ms ?? $created,
            book_when_ms = upload_at_ms ?? $created, when_basis = IF upload_at_ms != NONE AND upload_at_ms != NULL { 'upload' } ELSE { 'download' },
            rev = (rev ?? 0) + 1, field_save = {book_hidden: $digest, book_basis: $digest},
            last_op_id = NONE, last_op_hash = NONE RETURN NONE;
    };
    UPDATE $home SET revision = $expected + 1, pending = NULL, bucket_id = $bucket,
        target_was_visible = $target_visible, store_path = string::slice($dest, 1) RETURN NONE;
    UPDATE $move_row SET finished = true RETURN NONE;
};
RETURN $ready;
";

impl Intent {
    fn params(&self, root: &Path) -> Result<Value, SbError> {
        let r = &self.request;
        let base = std::fs::canonicalize(root).map_err(review)?;
        let path = |name: &str| format!("~{}", name.split('/').fold(base.clone(), |dir, part| dir.join(part)).to_string_lossy());
        let mut links = Vec::from_iter(r.subject_id.iter().chain(&r.old_subject_id));
        links.dedup();
        let book = |id: &Option<String>| id.as_ref().map(|s| voxvulgi_subjects::rows::book_key(s, &r.item_id));
        let mut params = json!({
            "hash": self.hash, "digest": key(&r.operation_id), "payload": format!("~{}", serde_json::to_string(self).map_err(review)?),
            "before": path(&self.old), "after": path(&self.new), "prev": format!("~{}", self.old), "dest": format!("~{}", self.new),
            "expected": r.revision, "item": r.item_id, "bucket": r.bucket_id, "links": links, "undo": r.undo,
            "former": r.old_subject_id, "target": r.subject_id, "former_key": book(&r.old_subject_id), "target_key": book(&r.subject_id)
        });
        if let (Some(preview), Some(receipt)) = (&r.checked, &self.checked_receipt) {
            let fence: Vec<_> = preview.links.iter().map(|link| json!({
                "key": voxvulgi_subjects::rows::book_key(&link.current.subject_id, &r.item_id),
                "current": link.current,
            })).collect();
            let changes: Vec<_> = receipt.links.iter().map(|change| {
                let mut field_saves = BTreeMap::new();
                if change.before.added != change.after.added || change.before.in_book != change.after.in_book {
                    field_saves.insert("book_basis", key(&r.operation_id));
                }
                if change.before.hidden != change.after.hidden || change.before.revision.is_none() {
                    field_saves.insert("book_hidden", key(&r.operation_id));
                }
                json!({"key": voxvulgi_subjects::rows::book_key(&change.after.subject_id, &r.item_id),
                    "after": change.after, "field_saves": field_saves})
            }).collect();
            let mut pending = receipt.clone();
            pending.state = MoveState::Pending;
            pending.after_revision = None;
            params["from_bucket"] = json!(receipt.from_bucket);
            params["book_fence"] = json!(fence);
            params["book_changes"] = json!(changes);
            params["pending_receipt"] = json!(pending);
            params["completed_receipt"] = json!(receipt);
            let mut cancelled = pending;
            cancelled.state = MoveState::Conflict;
            params["cancelled_receipt"] = json!(cancelled);
        }
        Ok(params)
    }

    fn save(&self, port: &dyn StorePort, root: &Path, sql: &str) -> Result<(), SbError> {
        let params = self.params(root)?;
        let statement = if self.checked_receipt.is_some() {
            checked::statement(sql)
        } else {
            format!("{CHECK}{sql}")
        };
        let mut saved = false;
        port.with_engine_write_lock(&mut || {
            saved = port.commit(&statement, params.clone())?.last() == Some(&Value::Bool(true));
            Ok(())
        })?;
        if saved { Ok(()) } else { Err(conflict()) }
    }

    fn finish(&self, port: &dyn StorePort, root: &Path) -> Result<(), SbError> {
        if self.checked_receipt.is_some() {
            let current: bool = read_last(port, &checked::statement(checked::CURRENT), self.params(root)?)?;
            if !current {
                return self.cancel_conflict(port, root);
            }
        }
        voxvulgi_handoff::filing::relocate(root, &self.hash, &self.ext, &self.old, &self.new).map_err(review)?;
        let sql = if self.checked_receipt.is_some() { checked::FINISH } else { FINISH };
        match self.save(port, root, sql) {
            Err(error) if self.checked_receipt.is_some() && error.code == ErrorCode::RevConflict =>
                self.cancel_conflict(port, root),
            result => result,
        }
    }

    fn cancel_conflict(&self, port: &dyn StorePort, root: &Path) -> Result<(), SbError> {
        self.save(port, root, checked::BEGIN_CANCEL)?;
        voxvulgi_handoff::filing::relocate(root, &self.hash, &self.ext, &self.new, &self.old).map_err(review)?;
        self.save(port, root, checked::FINISH_CANCEL)
    }

    fn answer(&self) -> Value {
        let revision = self.checked_receipt.as_ref()
            .and_then(|receipt| receipt.after_revision).unwrap_or(self.request.revision + 1);
        json!({"item_id": self.request.item_id, "scrape_id": self.hash, "bucket_id": self.request.bucket_id, "revision": revision})
    }
}

fn decode(row: &Value) -> Result<Intent, SbError> {
    serde_json::from_str(row["intent"].as_str().ok_or_else(conflict)?).map_err(review)
}

pub fn recover(port: &dyn StorePort, root: &Path) -> Result<(), SbError> {
    let rows: Vec<Value> = read_last(port, "SELECT intent FROM sb_home_move WHERE finished = false;", json!({}))?;
    let mut result = Ok(());
    for row in rows {
        match decode(&row) {
            Ok(intent) if intent.checked_receipt.is_some() => {
                // This reservation fences its own hash. An unresolved checked move
                // remains observable without blocking recovery of unrelated rows.
                let _ = intent.finish(port, root);
            }
            Ok(intent) => {
                if let Err(error) = intent.finish(port, root) { result = Err(error); }
            }
            Err(error) => result = Err(error),
        }
    }
    result
}

pub fn move_item(port: &dyn StorePort, root: &Path, input: &Value) -> Result<Value, SbError> {
    let r: Request = serde_json::from_value(input.clone()).map_err(|e| SbError::invalid_input(e.to_string()))?;
    if r.operation_id.trim().is_empty() || r.actor.trim().is_empty() || r.revision >= i64::MAX as u64
        || r.bucket_id.as_ref().is_some_and(|s| s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())) {
        return Err(SbError::invalid_input("Expected an operation, actor, home revision and opaque bucket ID or null."));
    }
    let previous: Vec<Value> = read_last(port, "SELECT intent, finished FROM type::record('sb_home_move', $digest);", json!({"digest": key(&r.operation_id)}))?;
    if let Some(row) = previous.first() {
        let intent = decode(row)?;
        if intent.request != r { return Err(conflict()); }
        if row["finished"] != true { intent.finish(port, root)?; }
        return Ok(intent.answer());
    }
    let rows: Vec<Value> = read_last(port, "SELECT scrape_id, type, store_path FROM sb_fetched WHERE state = 'registered' AND how = 'stored' AND <string>item_id = <string>$item LIMIT 1;", json!({"item": r.item_id}))?;
    let row = rows.first().ok_or_else(conflict)?;
    let hash = row["scrape_id"].as_str().filter(|h| voxvulgi_handoff::is_scrape_id(h)).ok_or_else(conflict)?;
    let ext = row["type"].as_str().ok_or_else(conflict)?;
    let old = row["store_path"].as_str().ok_or_else(conflict)?;
    let new = format!("{}/{}.{ext}", r.bucket_id.as_deref().unwrap_or(&hash[..3]), hash);
    let current = voxvulgi_handoff::filing::resolve(root, hash, ext).map_err(review)?;
    let name = current.strip_prefix(root).map_err(review)?.to_string_lossy().replace('\\', "/");
    if name != old || !current.is_file() {
        return Err(conflict());
    }
    let checked_receipt = checked::completed_receipt(port, &r, hash)?;
    let intent = Intent {request: r, hash: hash.into(), ext: ext.into(), old: old.into(), new, checked_receipt};
    let reserve = if intent.checked_receipt.is_some() { checked::RESERVE } else { RESERVE };
    intent.save(port, root, reserve)?;
    intent.finish(port, root)?;
    Ok(intent.answer())
}
