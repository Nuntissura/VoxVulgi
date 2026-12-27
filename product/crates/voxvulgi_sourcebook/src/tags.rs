//! Tag and album reads (WP-0360 decisions tag-model, albums, link-rows; VV-0360-TD-004 to
//! TD-008): the tags Sourcebook wrote (records with `sb_state`), their link rows and the album
//! order around one member. Engine-written tag records (no `sb_state`) are never listed.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;
use serde_json::{json, Value};
use voxvulgi_annotations::tags::{link_key, LinkRow, TagKind, TagRow};
use voxvulgi_kernel::{ErrorCode, SbError, StorePort};

use crate::gallery_plans::{Cursor, ID_BATCH};
use crate::port::{count_of, decode, read_at};

/// The `tag` fields of a `TagRow` (the record's `vv_id` is the tag id).
pub const TAG_FIELDS: &str = "vv_id AS tag_id, name, name_fold, kind, sb_state, merged_into, rev, field_save, last_op_id, last_op_hash";
/// The `library_item_tag` fields of a `LinkRow`.
pub const LINK_FIELDS: &str = "item_id, sb_tag_id, linked, pos, item_created_at_ms, rev, field_save, last_op_id, last_op_hash";

pub const LIST_TAGS_SQL: &str = "SELECT vv_id AS tag_id, name, name_fold, kind, sb_state, merged_into, rev, field_save, last_op_id, last_op_hash FROM tag WHERE sb_state != NONE AND sb_state != NULL;";
pub const TAG_ROWS_SQL: &str = "SELECT vv_id AS tag_id, name, name_fold, kind, sb_state, merged_into, rev, field_save, last_op_id, last_op_hash FROM $ids.map(|$i| type::record('tag', $i)) WHERE sb_state != NONE AND sb_state != NULL;";
/// WP-0372 (VV-0372-TD-005): `$fold_g` guarded finds a fold stored as text, `$fold` as computed
/// finds one stored typed before WP-0372; a text row is preferred.
pub const ACTIVE_BY_FOLD_SQL: &str = "SELECT vv_id AS tag_id, name, name_fold, kind, sb_state, merged_into, rev, field_save, last_op_id, last_op_hash, type::is_string(name_fold) AS exact_fold FROM tag WHERE kind = $kind AND (name_fold = string::slice($fold_g, 1) OR name_fold = $fold) AND sb_state = 'active' ORDER BY exact_fold DESC LIMIT 1;";
pub const LINK_ROWS_SQL: &str = "SELECT item_id, sb_tag_id, linked, pos, item_created_at_ms, rev, field_save, last_op_id, last_op_hash FROM $keys.map(|$k| type::record('library_item_tag', $k)) WHERE sb_tag_id != NONE AND sb_tag_id != NULL;";
pub const ITEM_LINKS_SQL: &str = "SELECT item_id, sb_tag_id, linked, pos, item_created_at_ms, rev, field_save, last_op_id, last_op_hash FROM library_item_tag WHERE item_id = $i AND linked = true;";
pub const ALBUM_LAST_POS_SQL: &str = "SELECT VALUE pos FROM library_item_tag WHERE tag_id = $t ORDER BY pos DESC LIMIT 1;";
/// Before (ties of the key first) and after (ties first) one member, in (pos, item_id) order.
pub const ALBUM_NEIGHBOURS_SQL: &str = "\
SELECT VALUE pos FROM library_item_tag WHERE tag_id = $t AND pos = $p AND item_id < $id ORDER BY id DESC LIMIT 1;
SELECT VALUE pos FROM library_item_tag WHERE tag_id = $t AND pos < $p ORDER BY pos DESC, id DESC LIMIT 1;
SELECT VALUE pos FROM library_item_tag WHERE tag_id = $t AND pos = $p AND item_id > $id ORDER BY id ASC LIMIT 1;
SELECT VALUE pos FROM library_item_tag WHERE tag_id = $t AND pos > $p ORDER BY pos ASC, id ASC LIMIT 1;";
pub const LINKED_COUNT_SQL: &str = "SELECT count() FROM library_item_tag WHERE tag_id = $t GROUP ALL;";
/// Tags whose counts one read answers.
const COUNT_BATCH: usize = 50;

/// The linked rows of a tag after an item id, by item id (runs walk a whole tag with it).
pub fn linked_items_sql(after: bool, limit: usize) -> String {
    if after {
        format!("SELECT {LINK_FIELDS} FROM library_item_tag WHERE tag_id = $t AND item_id > $id ORDER BY item_id ASC LIMIT {limit};")
    } else {
        format!("SELECT {LINK_FIELDS} FROM library_item_tag WHERE tag_id = $t ORDER BY item_id ASC LIMIT {limit};")
    }
}

/// One read counting the available linked items of `n` tags (`$t0` .. `$t<n-1>`); statement
/// `2 i + 1` answers tag `i`.
pub fn counts_sql(n: usize) -> String {
    (0..n).map(|i| format!(
        "LET $l{i} = (SELECT VALUE item_id FROM library_item_tag WHERE tag_id = $t{i});\n\
         SELECT count() FROM array::concat($l{i}.map(|$x| type::record('library_item', $x)), $l{i}.filter(|$x| type::is_uuid($x) OR string::is_uuid($x)).map(|$x| type::record('library_item', IF type::is_uuid($x) {{ <string>$x }} ELSE {{ <uuid>$x }}))) WHERE file_status = 'available' GROUP ALL;\n"
    )).collect()
}

/// One tag of `sourcebook.tags.list`.
#[derive(Debug, Clone, Serialize)]
pub struct TagEntry {
    pub tag_id: String,
    pub kind: TagKind,
    pub name: String,
    pub state: String,
    pub merged_into: Option<String>,
    pub rev: u64,
    pub count: Option<u64>,
}

/// The journaled state text of a tag row: `active`, `deleted` or `merged:<tag_id>`.
pub fn state_text(row: &TagRow) -> String {
    match (row.sb_state.as_str(), &row.merged_into) {
        ("merged", Some(into)) => format!("merged:{into}"),
        (state, _) => state.to_owned(),
    }
}

/// Tags Sourcebook wrote, by folded name then id; retired ones only with `include_retired`;
/// counts are the available linked items (VV-0360-TD-037).
pub fn list_tags(port: &dyn StorePort, kind: Option<TagKind>, include_retired: bool, with_counts: bool) -> Result<Vec<TagEntry>, SbError> {
    let mut rows: Vec<TagRow> = read_at(port, LIST_TAGS_SQL, json!({}), 0)?;
    rows.retain(|r| kind.is_none_or(|k| r.kind == k) && (include_retired || r.sb_state == "active"));
    rows.sort_by(|a, b| (&a.name_fold, &a.tag_id).cmp(&(&b.name_fold, &b.tag_id)));
    let counts = if with_counts { available_counts(port, &rows.iter().map(|r| r.tag_id.clone()).collect::<Vec<_>>())? } else { HashMap::new() };
    Ok(rows.into_iter().map(|r| TagEntry {
        count: with_counts.then(|| counts.get(&r.tag_id).copied().unwrap_or(0)),
        tag_id: r.tag_id,
        kind: r.kind,
        name: r.name,
        state: r.sb_state,
        merged_into: r.merged_into,
        rev: r.rev,
    }).collect())
}

/// Available linked items per tag (read through `idx_sb_tag_item`, then the library rows).
pub fn available_counts(port: &dyn StorePort, tag_ids: &[String]) -> Result<HashMap<String, u64>, SbError> {
    let mut out = HashMap::new();
    for batch in tag_ids.chunks(COUNT_BATCH) {
        let params: serde_json::Map<String, Value> = batch.iter().enumerate().map(|(i, id)| (format!("t{i}"), json!(id))).collect();
        let results = port.read(&counts_sql(batch.len()), Value::Object(params))?;
        for (i, id) in batch.iter().enumerate() {
            let count = results.get(2 * i + 1).and_then(|rows| rows.get(0)).and_then(|row| row["count"].as_u64()).unwrap_or(0);
            out.insert(id.clone(), count);
        }
    }
    Ok(out)
}

/// Sourcebook tag rows of the given ids, in the given order; unknown ids are left out.
pub fn tag_rows(port: &dyn StorePort, ids: &[String]) -> Result<Vec<TagRow>, SbError> {
    let mut found: HashMap<String, TagRow> = HashMap::new();
    for batch in ids.chunks(ID_BATCH) {
        let rows: Vec<TagRow> = read_at(port, TAG_ROWS_SQL, json!({"ids": batch}), 0)?;
        found.extend(rows.into_iter().map(|r| (r.tag_id.clone(), r)));
    }
    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

/// One Sourcebook tag row, or NOT_FOUND with a sentence.
pub fn tag_row(port: &dyn StorePort, tag_id: &str) -> Result<TagRow, SbError> {
    tag_rows(port, &[tag_id.to_owned()])?.pop()
        .ok_or_else(|| SbError::new(ErrorCode::NotFound, "This tag or album does not exist; reload the tag list."))
}

/// The active tag of a kind holding a folded name (`idx_sb_tag_name`). A fold stored typed before
/// WP-0372 reads back in its rendered form; the row answers with the fold it was found by.
pub fn active_by_fold(port: &dyn StorePort, kind: TagKind, fold: &str) -> Result<Option<TagRow>, SbError> {
    let rows: Vec<TagRow> = read_at(port, ACTIVE_BY_FOLD_SQL, json!({"kind": kind, "fold": fold, "fold_g": voxvulgi_kernel::text::text(fold)}), 0)?;
    Ok(rows.into_iter().next().map(|row| TagRow { name_fold: fold.to_owned(), ..row }))
}

/// The link rows of one tag for the given items, in the given order (None: no row yet).
pub fn link_rows(port: &dyn StorePort, tag_id: &str, item_ids: &[String]) -> Result<Vec<Option<LinkRow>>, SbError> {
    let mut found: HashMap<String, LinkRow> = HashMap::new();
    for batch in item_ids.chunks(ID_BATCH) {
        let keys: Vec<String> = batch.iter().map(|id| link_key(tag_id, id)).collect();
        let rows: Vec<LinkRow> = read_at(port, LINK_ROWS_SQL, json!({"keys": keys}), 0)?;
        found.extend(rows.into_iter().filter(|r| r.sb_tag_id == tag_id).map(|r| (r.item_id.clone(), r)));
    }
    Ok(item_ids.iter().map(|id| found.get(id).cloned()).collect())
}

/// Up to `limit` linked rows of a tag after `after.item_id`, by item id.
pub fn linked_items(port: &dyn StorePort, tag_id: &str, after: Option<&Cursor>, limit: usize) -> Result<Vec<LinkRow>, SbError> {
    let params = match after {
        Some(cursor) => json!({"t": tag_id, "id": cursor.item_id}),
        None => json!({"t": tag_id}),
    };
    read_at(port, &linked_items_sql(after.is_some(), limit), params, 0)
}

/// Every linked row of a tag, at most `cap + 1` (a run refuses more than `cap` before writing).
pub fn all_linked(port: &dyn StorePort, tag_id: &str, cap: usize) -> Result<Vec<LinkRow>, SbError> {
    const PAGE: usize = 2_000;
    let mut out: Vec<LinkRow> = Vec::new();
    loop {
        let after = out.last().map(|r| Cursor::new(0, r.item_id.clone()));
        let page = linked_items(port, tag_id, after.as_ref(), PAGE)?;
        let done = page.len() < PAGE;
        out.extend(page);
        if done || out.len() > cap {
            out.truncate(cap + 1);
            return Ok(out);
        }
    }
}

/// Members in album order: (pos, item_id) ascending, compared byte by byte.
pub fn album_sorted(mut rows: Vec<LinkRow>) -> Vec<LinkRow> {
    rows.sort_by(|a, b| (a.pos.as_deref().unwrap_or(""), a.item_id.as_str()).cmp(&(b.pos.as_deref().unwrap_or(""), b.item_id.as_str())));
    rows
}

/// The order keys of the members just before and just after `item_id` in an album.
pub fn album_neighbours(port: &dyn StorePort, album_id: &str, item_id: &str) -> Result<(Option<String>, Option<String>), SbError> {
    let row = link_rows(port, album_id, &[item_id.to_owned()])?.pop().flatten().filter(|r| r.linked);
    let pos = row.and_then(|r| r.pos)
        .ok_or_else(|| SbError::new(ErrorCode::NotFound, "This item is not in the album; reload the album."))?;
    let results = port.read(ALBUM_NEIGHBOURS_SQL, json!({"t": album_id, "p": pos, "id": item_id}))?;
    let first = |index: usize| -> Result<Option<String>, SbError> {
        let value = results.get(index).cloned().ok_or_else(|| decode("a statement result is missing"))?;
        let list: Vec<Option<String>> = serde_json::from_value(value).map_err(|e| decode(&e.to_string()))?;
        Ok(list.into_iter().flatten().next())
    };
    Ok((first(0)?.or(first(1)?), first(2)?.or(first(3)?)))
}

/// The order key of an album's last member.
pub fn album_last_pos(port: &dyn StorePort, album_id: &str) -> Result<Option<String>, SbError> {
    let keys: Vec<Option<String>> = read_at(port, ALBUM_LAST_POS_SQL, json!({"t": album_id}), 0)?;
    Ok(keys.into_iter().flatten().next())
}

/// The linked rows of one item (every tag and album).
pub fn item_links(port: &dyn StorePort, item_id: &str) -> Result<Vec<LinkRow>, SbError> {
    read_at(port, ITEM_LINKS_SQL, json!({"i": item_id}), 0)
}

/// Linked rows of a tag (any availability), through `idx_sb_tag_item`.
pub fn linked_count(port: &dyn StorePort, tag_id: &str) -> Result<u64, SbError> {
    count_of(port, LINKED_COUNT_SQL, json!({"t": tag_id}))
}

/// Linked tags of kind tag per item (for the 64-tags limit).
pub fn tags_per_item(port: &dyn StorePort, item_ids: &[String]) -> Result<BTreeMap<String, usize>, SbError> {
    Ok(crate::gallery_plans::tag_marks(port, item_ids)?.into_iter().map(|(id, (shown, more))| (id, shown.len() + more)).collect())
}
