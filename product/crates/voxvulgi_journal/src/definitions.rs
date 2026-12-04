//! Tag definitions (WP-0360, VV-0360-TD-011): the folded `tag.name` and `tag.state` of each tag
//! or album of a safety copy, per tag id, for restore and `vv`.
//!
//! As in [`crate::fold`]: the last value per (tag, field) that no void line names, a repair line
//! counting under the kind that owns its field. The kind is the latest `tag_kind` the tag's lines
//! name. Lines may be pushed with or without their void lines (voids only name earlier lines).

use crate::fold::FoldValue;
use crate::line::Line;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{value_kind_for_field, EntryKind};

/// What the safety copy knows of one tag or album.
#[derive(Debug, Clone, Serialize)]
pub struct TagFacts {
    pub tag_id: String,
    /// `tag` or `album` (empty when no line named it).
    pub kind: String,
    pub name: Option<FoldValue>,
    /// `active`, `deleted` or `merged:<tag_id>`.
    pub state: Option<FoldValue>,
}

#[derive(Default)]
pub struct DefinitionFolder {
    voided: BTreeSet<u64>,
    tags: BTreeMap<String, (String, Vec<FoldValue>, Vec<FoldValue>)>,
}

impl DefinitionFolder {
    /// Take one line (in seq order). Only `tag.name` and `tag.state` lines (and repairs of their
    /// fields) carry a definition; void lines are remembered.
    pub fn push(&mut self, line: &Line) {
        let kind = match line.kind {
            EntryKind::Void => {
                if let Some(of) = line.key.get("of_seq").and_then(Value::as_u64) {
                    self.voided.insert(of);
                }
                return;
            }
            EntryKind::Repair => match value_kind_for_field(&line.field) {
                Some(kind) => kind,
                None => return,
            },
            kind => kind,
        };
        if !matches!(kind, EntryKind::TagName | EntryKind::TagState) {
            return;
        }
        let Some(tag_id) = line.key.get("tag_id").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return };
        let (tag_kind, names, states) = self.tags.entry(tag_id.to_owned()).or_default();
        if let Some(text) = line.key.get("tag_kind").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            *tag_kind = text.to_owned();
        }
        let value = FoldValue { seq: line.seq, rev: line.rev, save_id: line.save_id.clone(), after: line.after.clone() };
        if kind == EntryKind::TagName {
            names.push(value);
        } else {
            states.push(value);
        }
    }

    /// The definitions per tag id; a tag left without a name and a state is not listed.
    pub fn finish(self) -> BTreeMap<String, TagFacts> {
        let voided = self.voided;
        let last = |history: Vec<FoldValue>| history.into_iter().rev().find(|v| !voided.contains(&v.seq));
        self.tags
            .into_iter()
            .filter_map(|(tag_id, (kind, names, states))| {
                let facts = TagFacts { tag_id: tag_id.clone(), kind, name: last(names), state: last(states) };
                (facts.name.is_some() || facts.state.is_some()).then_some((tag_id, facts))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{decode_line, encode_line, line_sha256, ZERO_PREV};
    use crate::test_support::{note, tag_line};
    use crate::{fold, ItemFolder};
    use serde_json::json;
    use voxvulgi_kernel::EntryDraft;

    const T1: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
    const T2: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";
    const T3: &str = "33333333-4444-4555-8666-777777777777";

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
    fn wp0360_definition_folder_with_voids_and_repairs() {
        let mut repair = tag_line(EntryKind::TagState, None, T2, "album", 4, json!("active"));
        repair.kind = EntryKind::Repair;
        let all = lines(vec![
            tag_line(EntryKind::TagName, None, T1, "tag", 1, json!("red")),            // 1
            tag_line(EntryKind::TagState, None, T1, "tag", 1, json!("active")),        // 2
            tag_line(EntryKind::TagName, None, T2, "album", 1, json!("best")),         // 3
            tag_line(EntryKind::TagState, None, T2, "album", 1, json!("active")),      // 4
            tag_line(EntryKind::TagName, None, T1, "tag", 2, json!("scarlet")),        // 5: voided by 7
            tag_line(EntryKind::TagLink, Some("i1"), T1, "tag", 1, json!(true)),       // 6: a link, not a definition
            void(5),                                                                  // 7
            tag_line(EntryKind::TagState, None, T2, "album", 3, json!(format!("merged:{T1}"))), // 8
            repair,                                                                   // 9: repair of T2's state
            note("i1", 1, "text"),                                                    // 10
            tag_line(EntryKind::TagName, None, T3, "tag", 1, json!("gone")),           // 11: voided by 12
            void(11),                                                                 // 12
            tag_line(EntryKind::TagState, None, T1, "tag", 3, json!("deleted")),       // 13
        ]);
        let mut folder = DefinitionFolder::default();
        all.iter().for_each(|l| folder.push(l));
        let defs = folder.finish();
        assert_eq!(defs.keys().collect::<Vec<_>>(), [T2, T1], "sorted by tag id; T3's only line is voided");
        let t1 = &defs[T1];
        assert_eq!(t1.kind, "tag");
        assert_eq!(t1.name.as_ref().map(|v| (v.seq, v.after.clone())), Some((1, json!("red"))), "the void brings back the first name");
        assert_eq!(t1.state.as_ref().map(|v| (v.seq, v.after.clone())), Some((13, json!("deleted"))));
        let t2 = &defs[T2];
        assert_eq!(t2.kind, "album");
        assert_eq!(t2.name.as_ref().map(|v| v.after.clone()), Some(json!("best")));
        assert_eq!(t2.state.as_ref().map(|v| (v.seq, v.after.clone())), Some((9, json!("active"))), "the repair line is the state");
        // the definitions agree with journal::fold per tag subject
        let folded = fold(&all);
        for (tag, facts) in &defs {
            assert_eq!(facts.name.as_ref(), folded.get(&(EntryKind::TagName, tag.clone(), "tag_name".into())));
            assert_eq!(facts.state.as_ref(), folded.get(&(EntryKind::TagState, tag.clone(), "tag_state".into())));
        }
        // pushing only the non-void lines plus the voids later gives the same (voids name earlier lines)
        let mut reordered = DefinitionFolder::default();
        all.iter().filter(|l| l.kind != EntryKind::Void).for_each(|l| reordered.push(l));
        all.iter().filter(|l| l.kind == EntryKind::Void).for_each(|l| reordered.push(l));
        let again = reordered.finish();
        assert_eq!(serde_json::to_value(&again).unwrap(), serde_json::to_value(&defs).unwrap());
        // the item folder ignores definitions; the definition folder ignores items
        let mut items = ItemFolder::default();
        all.iter().for_each(|l| items.push(l));
        let items = items.finish();
        assert_eq!(items.keys().collect::<Vec<_>>(), ["i1"]);
        assert!(items["i1"].links.contains_key(T1));
        assert!(DefinitionFolder::default().finish().is_empty());
    }
}
