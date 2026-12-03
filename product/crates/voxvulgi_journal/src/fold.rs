//! Replay: the last value per (kind, item, field), so "replay equals rows" can be checked.

use crate::line::Line;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{value_kind_for_field, EntryKind};

/// (value kind, library item id, field).
pub type FoldKey = (EntryKind, String, String);
pub type Fold = BTreeMap<FoldKey, FoldValue>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FoldValue {
    pub seq: u64,
    pub rev: u64,
    pub save_id: String,
    pub after: Value,
}

/// Fold lines in order: void lines remove the lines they name (`key.of_seq`); repair lines count
/// as values of the kind that owns their field; checkpoints carry nothing.
pub fn fold(lines: &[Line]) -> Fold {
    let voided: BTreeSet<u64> = lines
        .iter()
        .filter(|l| l.kind == EntryKind::Void)
        .filter_map(|l| l.key.get("of_seq").and_then(Value::as_u64))
        .collect();
    let mut out = Fold::new();
    for line in lines {
        if voided.contains(&line.seq) {
            continue;
        }
        let kind = match line.kind {
            EntryKind::Void | EntryKind::Checkpoint => continue,
            EntryKind::Repair => match value_kind_for_field(&line.field) {
                Some(kind) => kind,
                None => continue,
            },
            kind => kind,
        };
        let Some(item) = line.key.get("item_id").and_then(Value::as_str) else { continue };
        out.insert(
            (kind, item.to_owned(), line.field.clone()),
            FoldValue { seq: line.seq, rev: line.rev, save_id: line.save_id.clone(), after: line.after.clone() },
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{decode_line, encode_line, line_sha256, ZERO_PREV};
    use crate::test_support::{hidden, note};
    use serde_json::json;
    use voxvulgi_kernel::EntryDraft;

    fn lines(drafts: Vec<EntryDraft>) -> Vec<Line> {
        let mut prev = ZERO_PREV.to_string();
        drafts
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let bytes = encode_line(i as u64 + 1, &prev, d).unwrap();
                prev = line_sha256(&bytes);
                decode_line(&bytes).unwrap()
            })
            .collect()
    }

    fn void(of: u64) -> EntryDraft {
        let mut d = note("x", 0, "");
        d.kind = EntryKind::Void;
        d.key = serde_json::Map::from_iter([("of_seq".to_string(), json!(of))]);
        d.field = String::new();
        d.after = Value::Null;
        d
    }

    #[test]
    fn wp0359_fold_last_value_void_and_repair() {
        let mut repair = note("b", 7, "repaired");
        repair.kind = EntryKind::Repair;
        repair.save_id = "11111111-2222-4333-8444-555555555555".into();
        let mut checkpoint = note("a", 0, "");
        checkpoint.kind = EntryKind::Checkpoint;
        checkpoint.key = serde_json::Map::new();
        checkpoint.field = String::new();
        checkpoint.after = json!({"last_seq": 6, "rows": {"sb_item": 1, "sb_note": 2}});
        let folded = fold(&lines(vec![
            note("a", 1, "first"),   // 1
            note("a", 2, "second"),  // 2, voided by 4
            note("b", 1, "b one"),   // 3
            void(2),                 // 4
            hidden("a", 1, true),    // 5
            repair,                  // 6: repair of b's text counts as its value
            checkpoint,              // 7
            hidden("a", 2, false),   // 8, voided by 9
            void(8),                 // 9
        ]));
        assert_eq!(folded.len(), 3);
        let a_text = &folded[&(EntryKind::NoteText, "a".into(), "text".into())];
        assert_eq!((a_text.seq, a_text.rev, a_text.after.clone()), (1, 1, json!("first")));
        let b_text = &folded[&(EntryKind::NoteText, "b".into(), "text".into())];
        assert_eq!((b_text.seq, b_text.rev, b_text.after.clone()), (6, 7, json!("repaired")));
        assert_eq!(b_text.save_id, "11111111-2222-4333-8444-555555555555");
        let a_hidden = &folded[&(EntryKind::ItemHidden, "a".into(), "hidden_everywhere".into())];
        assert_eq!((a_hidden.seq, a_hidden.after.clone()), (5, json!(true)));
        assert!(fold(&[]).is_empty());
    }

    #[test]
    fn wp0364_item_removed_folds_repairs_and_verifies() {
        let removed = |item: &str, rev: u64, value: bool| {
            let mut d = note(item, rev, "");
            d.kind = EntryKind::ItemRemoved;
            d.field = "removed".into();
            d.after = json!(value);
            d
        };
        let mut repair = note("b", 4, "");
        repair.kind = EntryKind::Repair;
        repair.field = "removed".into();
        repair.after = json!(false);
        let drafts = vec![removed("a", 1, true), removed("b", 1, true), removed("a", 2, false), void(3), repair];
        // encode, decode and chain like the WP-0359 kinds (line version 1)
        let mut prev = ZERO_PREV.to_string();
        let mut pairs = Vec::new();
        for (i, d) in drafts.iter().enumerate() {
            let bytes = encode_line(i as u64 + 1, &prev, d).unwrap();
            prev = line_sha256(&bytes);
            let line = decode_line(&bytes).unwrap();
            assert_eq!(line.v, 1);
            pairs.push((bytes, line));
        }
        assert!(std::str::from_utf8(&pairs[0].0).unwrap().contains(r#""kind":"item.removed""#));
        crate::line::verify_chain(&pairs).unwrap();
        let folded = fold(&pairs.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>());
        assert_eq!(folded[&(EntryKind::ItemRemoved, "a".into(), "removed".into())].after, json!(true), "the void brings back seq 1");
        let b = &folded[&(EntryKind::ItemRemoved, "b".into(), "removed".into())];
        assert_eq!((b.seq, b.after.clone()), (5, json!(false)), "a repair of field removed folds under item.removed");
    }
}
