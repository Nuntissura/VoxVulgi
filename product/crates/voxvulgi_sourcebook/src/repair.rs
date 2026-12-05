//! The startup repair planner and its row reads (moved from the host's schema.rs by WP-0360
//! decision split (b); WP-0359 decision repair): rows are the truth for committed state; the
//! repair voids lines that never committed and adds `repair` lines for commits whose outcome was
//! unknown, so that replay equals rows.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_journal::Line;
use voxvulgi_kernel::{now_ms, subject_of, value_kind_for_field, EntryDraft, EntryKind, SbError, StorePort};

use crate::gallery_plans::ID_BATCH;

use crate::port::read_at;

#[derive(Deserialize)]
struct RepairItemRow {
    item_id: String,
    hash: Option<String>,
    #[serde(default)]
    hidden_everywhere: bool,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RepairNoteRow {
    target_id: String,
    text: String,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RepairTagRow {
    vv_id: String,
    name: Option<String>,
    sb_state: Option<String>,
    merged_into: Option<String>,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RepairLinkRow {
    item_id: String,
    sb_tag_id: String,
    #[serde(default)]
    linked: bool,
    pos: Option<String>,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

/// (value kind, subject, field): the subject is `kernel::subject_of` (item id, tag id or
/// `<tag_id>.<item_id>`), so two tags on one item never collide.
pub type FieldKey = (EntryKind, String, String);

/// What a row holds for a field: the save that wrote it, its value and the row's rev.
#[derive(Debug, Clone, PartialEq)]
pub struct RowField {
    pub save: Option<String>,
    pub value: Value,
    pub rev: u64,
}

/// The decisions for one tail: lines to void and repair lines to add.
#[derive(Debug, Default)]
pub struct RepairPlan {
    pub voids: Vec<u64>,
    pub repairs: Vec<EntryDraft>,
    /// WP-0361: lines of a kind this build does not know (skipped, never voided).
    pub unknown_kind_lines: u64,
}

/// The value kind and subject of a value or repair line (None for void and checkpoint lines).
pub fn field_key(line: &Line) -> Option<FieldKey> {
    let kind = match line.kind {
        EntryKind::Void | EntryKind::Checkpoint => return None,
        EntryKind::Repair => value_kind_for_field(&line.field)?,
        kind => kind,
    };
    Some((kind, subject_of(kind, &line.key)?, line.field.clone()))
}

/// Kinds whose row may be gone with its library item (tag links, WP-0361: book rows).
fn is_link_kind(kind: EntryKind) -> bool {
    matches!(kind, EntryKind::TagLink | EntryKind::TagPos | EntryKind::BookMember | EntryKind::BookHidden)
}

/// Compares the tail lines of each (kind, subject, field) with the row's last save. A link row
/// that does not exist while its library item is gone (`items_gone`, item ids) keeps its lines:
/// the archive admin deleted the item and its links after they committed (VV-0360-TD-012).
pub fn plan_repair(lines: &[Line], rows: &BTreeMap<FieldKey, RowField>, items_gone: &HashSet<String>) -> RepairPlan {
    let voided: BTreeSet<u64> = lines.iter().filter(|l| l.kind == EntryKind::Void)
        .filter_map(|l| l.key.get("of_seq").and_then(Value::as_u64)).collect();
    let mut by_key: BTreeMap<FieldKey, Vec<&Line>> = BTreeMap::new();
    for line in lines {
        if let Some(key) = field_key(line) {
            by_key.entry(key).or_default().push(line);
        }
    }
    let mut plan = RepairPlan { unknown_kind_lines: lines.iter().filter(|l| l.kind.is_unknown()).count() as u64, ..RepairPlan::default() };
    for (key, key_lines) in by_key {
        let row = rows.get(&key);
        let row_save = row.and_then(|r| r.save.as_deref());
        let live: Vec<&&Line> = key_lines.iter().filter(|l| !voided.contains(&l.seq)).collect();
        if live.last().map(|l| l.save_id.as_str()) == row_save && row_save.is_some() {
            continue;
        }
        let Some(row_save) = row_save else {
            if row.is_none() && is_link_kind(key.0) {
                let item = key_lines.last().and_then(|l| l.key.get("item_id")).and_then(Value::as_str);
                if item.is_some_and(|item| items_gone.contains(item)) {
                    continue;
                }
            }
            // The row never got any of these saves: none committed.
            plan.voids.extend(live.iter().map(|l| l.seq));
            continue;
        };
        match key_lines.iter().rposition(|l| l.save_id == row_save) {
            Some(at) if !voided.contains(&key_lines[at].seq) => {
                plan.voids.extend(key_lines[at + 1..].iter().filter(|l| !voided.contains(&l.seq)).map(|l| l.seq));
            }
            _ => {
                let row = row.expect("row_save implies a row");
                let source = key_lines.last().expect("a key has lines");
                plan.repairs.push(EntryDraft {
                    kind: EntryKind::Repair,
                    key: source.key.clone(),
                    field: key.2.clone(),
                    rev: row.rev,
                    after: row.value.clone(),
                    save_id: row_save.to_owned(),
                    op_id: None,
                    actor: "voxvulgi".into(),
                    actor_verified: true,
                    at_ms: now_ms(),
                });
            }
        }
    }
    plan.voids.sort_unstable();
    plan.voids.dedup();
    plan
}

pub const ITEM_ROWS_SQL: &str = "SELECT item_id, hash, hidden_everywhere, removed, rev, field_save FROM $ids.map(|$i| type::record('sb_item', $i));";
pub const NOTE_ROWS_SQL: &str = "SELECT target_id, text, rev, field_save FROM $keys.map(|$k| type::record('sb_note', $k));";
pub const TAG_ROWS_SQL: &str = "SELECT vv_id, name, sb_state, merged_into, rev, field_save FROM $ids.map(|$i| type::record('tag', $i)) WHERE vv_id != NONE;";
pub const LINK_ROWS_SQL: &str = "SELECT item_id, sb_tag_id, linked, pos, rev, field_save FROM $keys.map(|$k| type::record('library_item_tag', $k)) WHERE sb_tag_id != NONE AND sb_tag_id != NULL;";
pub const ITEMS_PRESENT_SQL: &str = concat!("SELECT VALUE vv_id FROM ", crate::lib_records!("$ids", "$i"), " WHERE vv_id != NONE;");

/// The row fields of the given keys (any kind): item and note rows as WP-0359 read them, tag
/// rows by tag id (`tag_name` from `name`, `tag_state` from `sb_state` and `merged_into`) and
/// link rows by `<tag_id>.<item_id>` (`linked`, `tag_pos` from `pos`).
pub fn read_fields(port: &dyn StorePort, keys: &BTreeSet<FieldKey>) -> Result<BTreeMap<FieldKey, RowField>, SbError> {
    let mut items = BTreeSet::new();
    let mut notes = BTreeSet::new();
    let mut tags = BTreeSet::new();
    let mut links = BTreeSet::new();
    let mut owned = vec![BTreeSet::new(); crate::verify::READERS.len()];
    for (kind, subject, _) in keys {
        match (crate::verify::READERS.iter().position(|(owns, _)| owns(*kind, subject)), kind) {
            // WP-0361, WP-0365: kinds another crate reads (verify::READERS: subjects and subject notes; captures and batches).
            (Some(at), _) => { owned[at].insert((*kind, subject.clone())); }
            (_, k) if k.is_unknown() => {}
            (_, EntryKind::NoteText) => { notes.insert(format!("item.{subject}")); }
            (_, EntryKind::TagName | EntryKind::TagState) => { tags.insert(subject.clone()); }
            (_, EntryKind::TagLink | EntryKind::TagPos) => { links.insert(subject.clone()); }
            _ => { items.insert(subject.clone()); }
        }
    }
    let mut out = BTreeMap::new();
    for ((_, read), owned) in crate::verify::READERS.iter().zip(&owned).filter(|(_, o)| !o.is_empty()) {
        out.extend(read(port, owned)?.into_iter().map(|(key, (save, value, rev))| (key, RowField { save, value, rev })));
    }
    let items: Vec<String> = items.into_iter().collect();
    for batch in items.chunks(ID_BATCH) {
        let rows: Vec<RepairItemRow> = read_at(port, ITEM_ROWS_SQL, json!({"ids": batch}), 0)?;
        for row in rows {
            for (field, value) in [("hidden_everywhere", json!(row.hidden_everywhere)), ("hash", json!(row.hash)), ("removed", json!(row.removed))] {
                let kind = value_kind_for_field(field).expect("item field");
                out.insert((kind, row.item_id.clone(), field.to_owned()),
                    RowField { save: row.field_save.get(field).cloned(), value, rev: row.rev });
            }
        }
    }
    let notes: Vec<String> = notes.into_iter().collect();
    for batch in notes.chunks(ID_BATCH) {
        let rows: Vec<RepairNoteRow> = read_at(port, NOTE_ROWS_SQL, json!({"keys": batch}), 0)?;
        for row in rows {
            out.insert((EntryKind::NoteText, row.target_id.clone(), "text".into()),
                RowField { save: row.field_save.get("text").cloned(), value: json!(row.text), rev: row.rev });
        }
    }
    let tags: Vec<String> = tags.into_iter().collect();
    for batch in tags.chunks(ID_BATCH) {
        let rows: Vec<RepairTagRow> = read_at(port, TAG_ROWS_SQL, json!({"ids": batch}), 0)?;
        for row in rows.into_iter().filter(|r| r.sb_state.is_some()) {
            let state = match (row.sb_state.as_deref(), &row.merged_into) {
                (Some("merged"), Some(into)) => format!("merged:{into}"),
                (state, _) => state.unwrap_or_default().to_owned(),
            };
            out.insert((EntryKind::TagName, row.vv_id.clone(), "tag_name".into()),
                RowField { save: row.field_save.get("tag_name").cloned(), value: json!(row.name), rev: row.rev });
            out.insert((EntryKind::TagState, row.vv_id.clone(), "tag_state".into()),
                RowField { save: row.field_save.get("tag_state").cloned(), value: json!(state), rev: row.rev });
        }
    }
    let links: Vec<String> = links.into_iter().collect();
    for batch in links.chunks(ID_BATCH) {
        let rows: Vec<RepairLinkRow> = read_at(port, LINK_ROWS_SQL, json!({"keys": batch}), 0)?;
        for row in rows {
            let subject = format!("{}.{}", row.sb_tag_id, row.item_id);
            out.insert((EntryKind::TagLink, subject.clone(), "linked".into()),
                RowField { save: row.field_save.get("linked").cloned(), value: json!(row.linked), rev: row.rev });
            out.insert((EntryKind::TagPos, subject, "tag_pos".into()),
                RowField { save: row.field_save.get("tag_pos").cloned(), value: json!(row.pos), rev: row.rev });
        }
    }
    Ok(out)
}

/// The rows behind the tail's keys, and the library items (by id) that are gone among the items
/// of link subjects whose link row does not exist.
pub fn read_rows(port: &dyn StorePort, lines: &[Line]) -> Result<(BTreeMap<FieldKey, RowField>, HashSet<String>), SbError> {
    let keys: BTreeSet<FieldKey> = lines.iter().filter_map(field_key).collect();
    let rows = read_fields(port, &keys)?;
    let mut asked: BTreeSet<String> = BTreeSet::new();
    for line in lines {
        if field_key(line).is_some_and(|k| is_link_kind(k.0) && !rows.contains_key(&k)) {
            if let Some(item) = line.key.get("item_id").and_then(Value::as_str) {
                asked.insert(item.to_owned());
            }
        }
    }
    let asked: Vec<String> = asked.into_iter().collect();
    let mut present = HashSet::new();
    for batch in asked.chunks(ID_BATCH) {
        let found: Vec<String> = read_at(port, ITEMS_PRESENT_SQL, json!({"ids": batch}), 0)?;
        present.extend(found);
    }
    Ok((rows, asked.into_iter().filter(|id| !present.contains(id)).collect()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn line(seq: u64, kind: EntryKind, item: &str, field: &str, save: &str, after: Value) -> Line {
        let mut key = serde_json::Map::new();
        if kind == EntryKind::Void {
            key.insert("of_seq".into(), json!(after));
        } else {
            key.insert("item_id".into(), json!(item));
        }
        Line {
            v: 1, seq, prev: "0".repeat(64), at_ms: 1, save_id: save.into(), op_id: None, actor: "operator".into(),
            actor_verified: true, kind, key, field: field.into(), rev: 1,
            after: if kind == EntryKind::Void { Value::Null } else { after },
        }
    }

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    fn rows(entries: &[(&str, Option<&str>, Value)]) -> BTreeMap<FieldKey, RowField> {
        entries.iter().map(|(item, save, value)| (
            (EntryKind::NoteText, (*item).to_owned(), "text".to_owned()),
            RowField { save: save.map(str::to_owned), value: value.clone(), rev: 3 },
        )).collect()
    }

    #[test]
    fn wp0359_repair_plan_per_crash_state() {
        let t = EntryKind::NoteText;
        // 1. A line without its commit (crash between append and commit): void it.
        let lines = vec![line(1, t, "a", "text", "s1", json!("one")), line(2, t, "a", "text", "s2", json!("two"))];
        let plan = plan_repair(&lines, &rows(&[("a", Some("s1"), json!("one"))]), &none());
        assert_eq!((plan.voids.clone(), plan.repairs.len()), (vec![2], 0));
        // The row was never written at all: every live line goes.
        assert_eq!(plan_repair(&lines, &BTreeMap::new(), &none()).voids, vec![1, 2]);
        // 2. A commit whose void line was lost after a failed retry: same as 1.
        // 3. An unknown commit outcome, voided, then applied after all: add a repair line.
        let lines = vec![line(5, t, "b", "text", "s5", json!("five")), line(6, EntryKind::Void, "", "", "s5", json!(5))];
        let plan = plan_repair(&lines, &rows(&[("b", Some("s5"), json!("five"))]), &none());
        assert!(plan.voids.is_empty());
        assert_eq!(plan.repairs.len(), 1);
        let repair = &plan.repairs[0];
        assert_eq!((repair.kind, repair.field.as_str(), repair.save_id.as_str(), repair.rev), (EntryKind::Repair, "text", "s5", 3));
        assert_eq!(repair.after, json!("five"));
        assert_eq!(repair.key["item_id"], "b");
        // Agreement: nothing to do.
        let agree = plan_repair(&lines[..1], &rows(&[("b", Some("s5"), json!("five"))]), &none());
        assert!(agree.voids.is_empty() && agree.repairs.is_empty());
        // The row's save is older than the tail: a repair line pins the row value.
        let plan = plan_repair(&[line(9, t, "c", "text", "s9", json!("nine"))], &rows(&[("c", Some("s0"), json!("zero"))]), &none());
        assert_eq!((plan.voids.len(), plan.repairs.len()), (0, 1));
    }
}

#[cfg(test)]
#[path = "repair_tag_tests.rs"]
mod tag_tests;
