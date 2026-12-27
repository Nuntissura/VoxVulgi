//! Find over note words (WP-0360 decision find-notes, VV-0360-TD-019): the engine's selection
//! snapshot in its own order, then items found only by their note, newest first. Only item notes
//! are read; an empty note never matches; the needle is the trimmed Find text lowercased, the
//! engine's substring rule.

use std::collections::HashSet;

use serde_json::json;
use voxvulgi_kernel::{SbError, StorePort};

use crate::gallery_plans::ID_BATCH;
use crate::port::read_at;

/// WP-0372 (VV-0372-TD-010): the needle is sent guarded; a note stored typed before WP-0372 is read
/// through `<string>`, so it never refuses the statement and is found by its rendered text.
pub const NOTE_FIND_SQL: &str = "SELECT VALUE target_id FROM sb_note WHERE target_kind = 'item' AND text != '' AND string::contains(string::lowercase(<string>(text ?? '')), string::slice($needle, 1)) LIMIT 20000;";
/// Creation times of existing library items (note hits are ordered newest first).
pub const CREATED_SQL: &str = concat!("SELECT VALUE [vv_id, created_at_ms] FROM ", crate::lib_records!("$ids", "$i"), " WHERE vv_id != NONE;");

/// The needle of a Find text: trimmed and lowercased (empty: no note step).
pub fn needle(text: &str) -> String {
    text.trim().to_lowercase()
}

/// Ids of items whose note holds the needle, newest first (by the library item's
/// `created_at_ms`, then id), at most `cap`; notes of items that no longer exist are left out.
pub fn note_hits(port: &dyn StorePort, needle_text: &str, cap: usize) -> Result<Vec<String>, SbError> {
    let needle = needle(needle_text);
    if needle.is_empty() || cap == 0 {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = read_at(port, NOTE_FIND_SQL, json!({"needle": voxvulgi_kernel::text::text(&needle)}), 0)?;
    let mut dated: Vec<(i64, String)> = Vec::with_capacity(ids.len());
    for batch in ids.chunks(ID_BATCH) {
        let rows: Vec<(String, Option<i64>)> = read_at(port, CREATED_SQL, json!({"ids": batch}), 0)?;
        dated.extend(rows.into_iter().map(|(id, ms)| (ms.unwrap_or(0), id)));
    }
    dated.sort_by(|a, b| b.cmp(a));
    dated.dedup_by(|a, b| a.1 == b.1);
    Ok(dated.into_iter().take(cap).map(|(_, id)| id).collect())
}

/// The Find list: the snapshot in its order, then the note hits not in it (in their order), and
/// the set of note-only ids (rows carry `sb_match: "note"`).
pub fn find_list(snapshot: &[String], note_hits_newest_first: &[String]) -> (Vec<String>, HashSet<String>) {
    let in_snapshot: HashSet<&str> = snapshot.iter().map(String::as_str).collect();
    let mut list = snapshot.to_vec();
    let mut note_only = HashSet::new();
    for id in note_hits_newest_first {
        if !in_snapshot.contains(id.as_str()) && note_only.insert(id.clone()) {
            list.push(id.clone());
        }
    }
    (list, note_only)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FakeStore;

    #[test]
    fn wp0360_find_list_note_only_after_snapshot() {
        let store = FakeStore::default();
        for (id, created) in [("old", 1), ("mid", 5), ("new", 9), ("also", 7)] {
            store.lib(id, created, &format!("m/{id}.jpg"));
        }
        store.note("old", "Red GOWN at the gala");
        store.note("new", "a red gown again");
        store.note("mid", "");
        store.note("also", "red gown, and the title matched too");
        store.note("removed-item", "red gown");
        let hits = note_hits(&store, "  RED gown ", 20_000).unwrap();
        assert_eq!(hits, ["new", "also", "old"], "newest first; empty notes and missing items never match");
        assert!(note_hits(&store, "   ", 10).unwrap().is_empty());
        assert_eq!(note_hits(&store, "red gown", 1).unwrap(), ["new"]);
        // The engine's snapshot keeps its order; note-only hits come after it.
        let snapshot: Vec<String> = ["also", "zeta"].iter().map(|s| s.to_string()).collect();
        let (list, note_only) = find_list(&snapshot, &hits);
        assert_eq!(list, ["also", "zeta", "new", "old"]);
        assert_eq!(note_only, ["new".to_owned(), "old".to_owned()].into_iter().collect());
        assert_eq!(needle(" ÉTÉ "), "été", "the needle lowercases as the engine's Find");
        assert!(NOTE_FIND_SQL.contains("target_kind = 'item'") && NOTE_FIND_SQL.contains("text != ''") && NOTE_FIND_SQL.ends_with("LIMIT 20000;"));
    }
}
